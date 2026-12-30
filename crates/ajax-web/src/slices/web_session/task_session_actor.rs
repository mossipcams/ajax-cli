use super::background_jobs::{
    hold_with_active_runs, read_background, Step, IDLE_POLL_EVERY, POLL_MAX_AGE,
};
use super::delegate_run_store::has_active_runs;
use super::execution_ownership::ExecutionOwnership;
use super::session_evidence::LiveActivitySlot;
use super::startup_recovery::persisted_chat_running_for;
use super::task_session::{
    agent_client_name, AttachSnapshot, EvictionSnapshot, OutboundBatch, TaskSessionState,
};
use super::task_session_exit::{
    self, cancel, retry_pending_exit_interruption, settle_running_activity_on_end,
};
use super::task_session_pump::pump;
use super::task_session_restart::{resume_queued_after_release, submit_prompt_after_release};
use super::task_session_spawn;
use super::{SessionError, SessionServerEvent, SessionStorage};
use crate::adapters::web_session_store::{self, prompt_ledger::PromptLedger};
use ajax_core::models::AgentClient;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Instant, SystemTime},
};
use tokio::sync::{mpsc, oneshot};

pub(super) type DeferredActivityPending = Arc<dyn Fn(&str) -> bool + Send + Sync>;

const COMMAND_CAPACITY: usize = 32;

pub(super) enum TaskSessionCommand {
    Acquire {
        worktree_path: PathBuf,
        model: String,
        agent: AgentClient,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    Release {
        reply: oneshot::Sender<()>,
    },
    SubmitPrompt {
        client_message_id: String,
        text: String,
        content_blocks: Vec<super::prompt_content::PromptContentBlockWire>,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    HoldUnsentPrompt {
        client_message_id: String,
        text: String,
        content_blocks: Vec<super::prompt_content::PromptContentBlockWire>,
        error: String,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    Cancel {
        keep_queue: bool,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    AnswerPermission {
        request_id: String,
        approved: bool,
        reason: Option<String>,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    AnswerElicitation {
        request_id: String,
        action: String,
        content: Option<serde_json::Value>,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    ApplyConfigOption {
        config_id: String,
        value: crate::adapters::web_session_acp::SessionConfigValue,
        reply: oneshot::Sender<Result<task_session_spawn::ApplyConfigOptionResult, SessionError>>,
    },
    ResetHarness {
        worktree_path: PathBuf,
        model: String,
        agent: AgentClient,
        reply: oneshot::Sender<Result<u64, SessionError>>,
    },
    ClearContext {
        worktree_path: PathBuf,
        take_holder: bool,
        reply: oneshot::Sender<Result<u64, SessionError>>,
    },
    Restart {
        worktree_path: PathBuf,
        reply: oneshot::Sender<Result<bool, SessionError>>,
    },
    AttachSnapshot {
        model: String,
        client_cursor: Option<usize>,
        reply: oneshot::Sender<AttachSnapshot>,
    },
    #[cfg(test)]
    ReadFrom {
        cursor: usize,
        reply: oneshot::Sender<(Vec<SessionServerEvent>, usize)>,
    },
    CollectOutbound {
        cursor: usize,
        generation: u64,
        reply: oneshot::Sender<OutboundBatch>,
    },
    #[cfg(test)]
    Record {
        event: SessionServerEvent,
        reply: oneshot::Sender<()>,
    },
    #[cfg(test)]
    ChildId {
        reply: oneshot::Sender<Option<u32>>,
    },
    #[cfg(test)]
    KillHostForTest {
        reply: oneshot::Sender<()>,
    },
    #[cfg(test)]
    Pump,
    EvictionSnapshot {
        reply: oneshot::Sender<EvictionSnapshot>,
    },
    Flush {
        reply: oneshot::Sender<()>,
    },
    Shutdown {
        close: bool,
    },
}

pub(super) fn spawn_task_session(
    qualified_handle: String,
    storage: SessionStorage,
    report_activity: Option<super::ReportSessionActivity>,
    deferred_activity_pending: Option<DeferredActivityPending>,
    ownership: std::sync::Arc<ExecutionOwnership>,
    live_activity: LiveActivitySlot,
) -> (TaskSessionSender, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = mpsc::channel(COMMAND_CAPACITY);
    let (prompt_ledger, ledger_unusable) = match web_session_store::prompt_ledger::try_load(
        &storage.registry_store(),
        &storage.state_dir,
        &qualified_handle,
    ) {
        Ok(ledger) => (ledger, None),
        Err(error) => (PromptLedger::default(), Some(error.to_string())),
    };
    let join = tokio::spawn(async move {
        let mut state = TaskSessionState::new(
            qualified_handle,
            storage,
            report_activity,
            Some(live_activity),
            prompt_ledger,
            ledger_unusable,
            ownership,
        );
        let persisted_running =
            persisted_chat_running_for(&state.storage.registry_store(), &state.qualified_handle);
        let deferred_pending =
            deferred_activity_pending.is_some_and(|pending| pending(&state.qualified_handle));
        let shim_adoptable = persisted_running
            && super::shim_adoption::adoptable(
                &state.storage.registry_store(),
                &state.storage.state_dir,
                &state.qualified_handle,
            )
            .is_some();
        if let Some(attach) = super::session_activity::first_attach_activity(
            persisted_running,
            deferred_pending,
            shim_adoptable,
        ) {
            state.evidence.report(&state.qualified_handle, attach);
        }
        let mut poll = tokio::time::interval(std::time::Duration::from_millis(50));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut close_on_exit = false;

        loop {
            tokio::select! {
                cmd = rx.recv() => {
                    match cmd {
                        Some(TaskSessionCommand::Shutdown { close }) => {
                            close_on_exit = close;
                            break;
                        }
                        None => break,
                        Some(cmd) => handle_command(&mut state, cmd).await,
                    }
                }
                _ = poll.tick() => {
                    retry_pending_exit_interruption(&mut state);
                    super::task_session_restart::force_stop_overdue_turn(&mut state).await;
                    state.evidence.retry_pending_activity_report(
                        &state.qualified_handle,
                        std::time::Instant::now(),
                    );
                    state.retry_unpersisted_backlog();
                    if state.acp.agent.client().is_some() {
                        pump(&mut state);
                    }
                    resume_queued_after_release(&mut state).await;
                    poll_background_jobs(&mut state).await;
                }
            }
        }
        flush_pending_persistence(&mut state);
        if close_on_exit {
            state.prompts.queued.clear();
            state.prompts.prompt_ledger.remove_queued();
            let _ = task_session_exit::persist_prompt_ledger(&state);
        }
        if let Some(mut client) = state.acp.agent.take_client() {
            state.prompts.suppress_exit_evidence = true;
            if !client.host_exited() {
                if let Some(active) = state.prompts.active_prompt.as_mut() {
                    active.mark_cancel_requested();
                }
                let _ = client.cancel();
            }
            let message = if close_on_exit {
                client.shutdown()
            } else {
                client.detach()
            };
            state.prompts.suppress_exit_evidence = false;
            if let Some(message) = message {
                let _ = state.append_to_log(vec![SessionServerEvent::Error { message }]);
            }
            state.prompts.child_exit_reconciled = true;
        }
        if !close_on_exit {
            settle_running_activity_on_end(&mut state);
        }
        state.warn_if_backlog_dropped();
        if let Some(live) = &state.evidence.live_activity {
            live.retire(&state.qualified_handle);
        }
    });
    (tx, join)
}

async fn handle_command(state: &mut TaskSessionState, command: TaskSessionCommand) {
    match command {
        TaskSessionCommand::Acquire {
            worktree_path,
            model,
            agent,
            reply,
        } => {
            let result = task_session_spawn::acquire(state, &worktree_path, &model, agent).await;
            let _ = reply.send(result);
        }
        TaskSessionCommand::Release { reply } => {
            state.holders.0 = state.holders.0.saturating_sub(1);
            if state.holders.0 == 0 {
                state.last_released = Some(Instant::now());
            }
            let _ = reply.send(());
        }
        TaskSessionCommand::SubmitPrompt {
            client_message_id,
            text,
            content_blocks,
            reply,
        } => {
            let result =
                submit_prompt_after_release(state, client_message_id, text, content_blocks).await;
            let _ = reply.send(result);
        }
        TaskSessionCommand::HoldUnsentPrompt {
            client_message_id,
            text,
            content_blocks,
            error,
            reply,
        } => {
            let result = if state.acp.agent.client().is_some() {
                submit_prompt_after_release(state, client_message_id, text, content_blocks).await
            } else {
                super::unsent_prompt::hold_unsent_prompt(
                    state,
                    client_message_id,
                    text,
                    content_blocks,
                    error,
                )
            };
            let _ = reply.send(result);
        }
        TaskSessionCommand::Cancel { keep_queue, reply } => {
            let _ = reply.send(cancel(state, keep_queue));
        }
        TaskSessionCommand::AnswerPermission {
            request_id,
            approved,
            reason,
            reply,
        } => {
            let result = super::task_session_answers::answer_permission(
                state,
                &request_id,
                approved,
                reason.as_deref(),
            );
            let _ = reply.send(result);
        }
        TaskSessionCommand::AnswerElicitation {
            request_id,
            action,
            content,
            reply,
        } => {
            let result = super::task_session_answers::answer_elicitation(
                state,
                &request_id,
                &action,
                content.as_ref(),
            );
            let _ = reply.send(result);
        }
        TaskSessionCommand::ApplyConfigOption {
            config_id,
            value,
            reply,
        } => {
            let result = task_session_spawn::apply_config_option(state, &config_id, value).await;
            if result.is_ok() && config_id == "model" {
                let _ = state.append_to_log(vec![SessionServerEvent::UsageReset]);
            }
            let _ = reply.send(result);
        }
        TaskSessionCommand::ResetHarness {
            worktree_path,
            model,
            agent,
            reply,
        } => {
            let result =
                task_session_spawn::reset_harness_context(state, &worktree_path, &model, agent)
                    .await;
            let _ = reply.send(result);
        }
        TaskSessionCommand::ClearContext {
            worktree_path,
            take_holder,
            reply,
        } => {
            let result =
                task_session_spawn::clear_session_context(state, &worktree_path, take_holder).await;
            let _ = reply.send(result);
        }
        TaskSessionCommand::Restart {
            worktree_path,
            reply,
        } => {
            let result = super::task_session_restart::restart_child(state, &worktree_path).await;
            let _ = reply.send(result);
        }
        TaskSessionCommand::AttachSnapshot {
            model,
            client_cursor,
            reply,
        } => {
            drop(model);
            let snapshot = super::task_session_outbound::attach_snapshot(state, client_cursor);
            let _ = reply.send(snapshot);
        }
        #[cfg(test)]
        TaskSessionCommand::ReadFrom { cursor, reply } => {
            pump(state);
            let _ = reply.send(state.read_from(cursor));
        }
        TaskSessionCommand::CollectOutbound {
            cursor,
            generation,
            reply,
        } => {
            let batch = super::task_session_outbound::collect_outbound(state, cursor, generation);
            let _ = reply.send(batch);
        }
        #[cfg(test)]
        TaskSessionCommand::Record { event, reply } => {
            let _ = state.append_to_log(vec![event]);
            let _ = reply.send(());
        }
        #[cfg(test)]
        TaskSessionCommand::ChildId { reply } => {
            let _ = reply.send(state.acp.agent.client().map(|client| client.child_id()));
        }
        #[cfg(test)]
        TaskSessionCommand::KillHostForTest { reply } => {
            if let Some(client) = state.acp.agent.client_mut() {
                client.kill_host_for_test();
            }
            let _ = reply.send(());
        }
        #[cfg(test)]
        TaskSessionCommand::Pump => {
            state.retry_unpersisted_backlog_now();
            pump(state);
        }
        TaskSessionCommand::EvictionSnapshot { reply } => {
            let persisted_session_id = web_session_store::try_load::<SessionServerEvent>(
                &state.storage.registry_store(),
                &state.storage.state_dir,
                &state.qualified_handle,
                agent_client_name(state.agent),
            )
            .is_ok_and(|stored| stored.acp_session_id.is_some());
            let _ = reply.send(EvictionSnapshot {
                evictable: state.holders.0 == 0
                    && !state.busy()
                    && !state.evidence.activity_reporter.background_held()
                    && state.acp.restore_advertised
                    && persisted_session_id
                    && state.unpersisted.is_empty()
                    && state.evidence.transcript_durability_fault.is_none(),
                holders: state.holders.0,
            });
        }
        TaskSessionCommand::Flush { reply } => {
            flush_pending_persistence(state);
            let _ = reply.send(());
        }
        TaskSessionCommand::Shutdown { .. } => {}
    }
}

fn flush_pending_persistence(state: &mut TaskSessionState) {
    state
        .evidence
        .flush_pending_activity_report(&state.qualified_handle);
    state.flush_unpersisted_backlog();
}

pub(super) type TaskSessionSender = mpsc::Sender<TaskSessionCommand>;
async fn poll_background_jobs(state: &mut TaskSessionState) {
    let root = state
        .acp
        .agent
        .client()
        .and_then(|client| client.child_pid());
    let now = Instant::now();
    let turn_finished = state.evidence.activity_reporter.turn_finished();
    let held = state.evidence.activity_reporter.background_held();
    let (level, at) = match state.background.step(root, turn_finished, held, now) {
        Step::Skip => return,
        Step::Clear => (false, SystemTime::now()),
        Step::Poll(pid) => {
            let max_age = if held { POLL_MAX_AGE } else { IDLE_POLL_EVERY };
            let worktree = state.worktree_path.clone();
            let read = tokio::task::spawn_blocking(move || {
                read_background(Some(pid), worktree.as_deref(), max_age)
            })
            .await
            .ok()
            .flatten();
            let read = hold_with_active_runs(
                read,
                has_active_runs(&state.storage, &state.qualified_handle),
            );
            let next = state.background.record_poll(read, held, now);
            if next == held {
                return;
            }
            (next, SystemTime::now())
        }
    };
    if let Some(activity) = state.evidence.activity_reporter.set_background(level, at) {
        state.evidence.report(&state.qualified_handle, activity);
    }
}

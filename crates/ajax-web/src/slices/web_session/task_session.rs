use super::acp_slot::AcpSlot;
use super::agent_slot::AgentSlot;
use super::background_jobs::{
    hold_with_active_runs, read_background, BackgroundLevel, PROBE_MAX_AGE,
};
use super::delegate_runs::has_active_runs;
use super::execution_ownership::ExecutionOwnership;
use super::normalize::StreamNormalizer;
use super::prompt_queue::PromptQueue;
use super::protocol::{SessionEventEnvelope, SessionSnapshot};
use super::session_evidence::SessionEvidence;
use super::startup_recovery::persisted_chat_running_for;
use super::task_session_commit::BacklogRetryBackoff;
use super::task_session_spawn;
use super::transcript::{rate_limit_note, TranscriptLog};
use super::{
    acp_drain::{drain_acp_events_with_prompt_cancel, normalize_session_events},
    SessionError, SessionServerEvent, SessionStorage, ToolContent,
};
use crate::adapters::web_session_store::{self, prompt_ledger::PromptLedger};
use ajax_core::models::AgentClient;
use std::{path::PathBuf, time::Instant};
use tokio::sync::{mpsc, oneshot};

use super::task_session_adopt::{
    release_finished_adopted_client, resume_queued_after_release, submit_prompt_after_release,
};
use super::task_session_exit::{
    self, cancel, is_acp_exit_error, reconcile_unexpected_child_exit,
    retry_pending_exit_interruption, settle_running_activity_on_end, try_dispatch_next_if_idle,
    try_finalize_active_prompt,
};

const COMMAND_CAPACITY: usize = 32;
pub(crate) struct AttachSnapshot {
    pub generation: u64,
    pub snapshot: SessionSnapshot,
    pub replayed: Vec<SessionEventEnvelope>,
}

pub(crate) struct OutboundBatch {
    pub generation: u64,
    pub cursor: usize,
    pub snapshot: Option<SessionSnapshot>,
    pub events: Vec<SessionEventEnvelope>,
}

pub(crate) enum TaskSessionCommand {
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

pub(crate) struct EvictionSnapshot {
    pub evictable: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub holders: usize,
}

pub(super) struct HolderCount(pub(super) usize);

pub(crate) struct TaskSessionState {
    pub(super) qualified_handle: String,
    pub(super) storage: SessionStorage,
    pub(super) acp: AcpSlot,
    pub(super) prompts: PromptQueue,
    pub(super) evidence: SessionEvidence,
    pub(super) background: BackgroundLevel,
    pub(super) generation: u64,
    pub(super) holders: HolderCount,
    pub(super) log: TranscriptLog,
    pub(super) stored_loaded: bool,
    pub(super) unpersisted: Vec<SessionServerEvent>,
    pub(super) backlog_retry: BacklogRetryBackoff,
    pub(super) stream_normalizer: StreamNormalizer,
    pub(super) last_released: Option<Instant>,
    pub(super) agent: AgentClient,
    pub(super) worktree_path: Option<PathBuf>,
    pub(super) ownership: std::sync::Arc<ExecutionOwnership>,
}

pub(super) fn agent_client_name(agent: AgentClient) -> &'static str {
    match agent {
        AgentClient::Claude => "claude",
        AgentClient::Codex => "codex",
        AgentClient::Cursor => "cursor",
        AgentClient::Pi => "pi",
        AgentClient::Other => "other",
    }
}
impl TaskSessionState {
    pub(super) fn mark_agent_live(&mut self) {
        self.acp.agent.mark_live();
        self.prompts.child_exit_reconciled = false;
        self.prompts.stop_deadline = None;
    }

    pub(super) fn new(
        qualified_handle: String,
        storage: SessionStorage,
        report_activity: Option<super::ReportSessionActivity>,
        live_activity: Option<super::task_session_directory::LiveActivitySlot>,
        prompt_ledger: PromptLedger,
        ledger_unusable: Option<String>,
        ownership: std::sync::Arc<ExecutionOwnership>,
    ) -> Self {
        Self {
            qualified_handle,
            storage,
            acp: AcpSlot {
                agent: AgentSlot::Absent,
                model: String::new(),
                applied_model: String::new(),
                restore_advertised: false,
                session_config_options: None,
                pending_config_snapshot: None,
                session_available_commands: None,
                pending_commands_snapshot: None,
                session_prompt_capabilities: None,
                pending_capabilities_snapshot: None,
                pending_model_snapshot: None,
                session_title: None,
                pending_title_snapshot: false,
                usage_deduper: super::acp_usage::UsageDeduper::default(),
                session_id_unsaved: false,
            },
            prompts: PromptQueue {
                prompt_ledger,
                active_prompt: None,
                queued: std::collections::VecDeque::new(),
                queue_persist_error_reported: false,
                ledger_unusable,
                pending_exit_interruption: None,
                suppress_exit_evidence: false,
                child_exit_reconciled: false,
                stop_deadline: None,
            },
            evidence: SessionEvidence {
                activity_reporter: super::SessionActivityReporter::default(),
                pending_activity_report: None,
                report_activity,
                activity_report_fault: None,
                pending_activity_report_error_snapshot: false,
                last_logged_spawn_error_id: None,
                transcript_durability_fault: None,
                pending_transcript_error_snapshot: false,
                transcript_corruption: None,
                live_activity,
                activity_retry: None,
            },
            background: BackgroundLevel::default(),
            generation: 0,
            holders: HolderCount(0),
            log: TranscriptLog::default(),
            stored_loaded: false,
            unpersisted: Vec::new(),
            backlog_retry: BacklogRetryBackoff::default(),
            stream_normalizer: StreamNormalizer::default(),
            last_released: None,
            agent: AgentClient::Cursor,
            worktree_path: None,
            ownership,
        }
    }

    pub(super) fn acquire_holder(&mut self) {
        self.holders.0 += 1;
    }

    pub(super) fn reset_holders_to_one(&mut self) {
        self.holders.0 = 1;
    }

    pub(super) fn filter_events_for_log(
        &self,
        events: Vec<SessionServerEvent>,
    ) -> Vec<SessionServerEvent> {
        let spawn_error_id = |event: &SessionServerEvent| match event {
            SessionServerEvent::Error { message } => {
                SessionError::spawn_error_id(self.generation, message)
            }
            _ => None,
        };
        let mut last_spawn_error_id = self
            .unpersisted
            .iter()
            .rev()
            .find_map(spawn_error_id)
            .or_else(|| self.evidence.last_logged_spawn_error_id.clone());
        events
            .into_iter()
            .filter(|event| {
                let Some(id) = spawn_error_id(event) else {
                    return true;
                };
                if last_spawn_error_id.as_ref() == Some(&id) {
                    return false;
                }
                last_spawn_error_id = Some(id);
                true
            })
            .collect()
    }

    pub(super) fn report_committed_events(&mut self, events: &[SessionServerEvent]) {
        self.evidence
            .flush_pending_activity_report(&self.qualified_handle);
        let root = self
            .acp
            .agent
            .client()
            .and_then(|client| client.child_pid());
        let worktree = self.worktree_path.clone();
        let mut read_level = || {
            let read = hold_with_active_runs(
                read_background(root, worktree.as_deref(), PROBE_MAX_AGE),
                has_active_runs(&self.storage, &self.qualified_handle),
            );
            self.background.record_turn_end(read, Instant::now());
            read
        };
        for event in events {
            self.evidence
                .should_skip_duplicate_spawn_error(self.generation, event);
            self.evidence.report_activity_for_event_with_probe(
                &self.qualified_handle,
                event,
                &mut read_level,
            );
        }
    }

    pub(super) fn append_to_log(
        &mut self,
        events: Vec<SessionServerEvent>,
    ) -> Result<(), SessionError> {
        if events.is_empty() {
            return Ok(());
        }
        self.persist_log_batch(events)
    }

    pub(super) fn persist_log_batch(
        &mut self,
        events: Vec<SessionServerEvent>,
    ) -> Result<(), SessionError> {
        let events = self.filter_events_for_log(events);
        let mut filtered = std::mem::take(&mut self.unpersisted);
        filtered.extend(events);
        if filtered.is_empty() {
            return Ok(());
        }

        self.log.stamp_messages_for_persist(&mut filtered);

        offload_tool_images(
            &self.storage.state_dir,
            &self.qualified_handle,
            &mut filtered,
        );

        let cursors = self.log.superseded_cursors_for(&filtered);
        let rewrites: Vec<(usize, SessionServerEvent)> = cursors
            .iter()
            .filter_map(|&c| self.log.marker_for(c).map(|m| (c, m)))
            .collect();
        let appended = super::task_session_commit::off_worker(|| {
            web_session_store::try_append_events_with_rewrites(
                &self.storage.registry_store(),
                &self.storage.state_dir,
                &self.qualified_handle,
                agent_client_name(self.agent),
                &filtered,
                &rewrites,
            )
        });
        if let Err(error) = appended {
            self.unpersisted = filtered;
            self.backlog_retry
                .record_failure_if_unscheduled(Instant::now());
            let reason = format!("transcript could not be saved: {error}");
            if self.evidence.transcript_durability_fault.as_ref() != Some(&reason) {
                self.evidence
                    .note_transcript_durability_fault(reason.clone());
            }
            return Err(SessionError::persist(reason));
        }
        self.backlog_retry.record_success();
        self.evidence.clear_transcript_durability_fault();
        self.report_committed_events(&filtered);
        self.log.mark_superseded(&cursors);
        self.log.append(filtered);
        Ok(())
    }

    pub(super) fn busy(&self) -> bool {
        let client_busy = self
            .acp
            .agent
            .client()
            .is_some_and(|client| client.prompt_in_flight());
        self.prompts.busy(client_busy)
    }

    pub(super) fn pump(&mut self) {
        retry_pending_exit_interruption(self);
        self.evidence
            .retry_pending_activity_report(&self.qualified_handle, std::time::Instant::now());
        let prompt_cancel = self
            .prompts
            .active_prompt
            .as_ref()
            .map(super::prompt_queue::ActivePrompt::drain_cancel_context);
        let outcome = match self.acp.agent.client_mut() {
            Some(client) => drain_acp_events_with_prompt_cancel(
                client,
                &mut self.acp.usage_deduper,
                prompt_cancel,
            ),
            None => return,
        };
        self.acp.apply_drain_outcome(&outcome);
        let mut events = outcome.events;
        for message in &outcome.rate_limited {
            tracing::warn!(
                handle = %self.qualified_handle,
                harness = agent_client_name(self.agent),
                %message,
                "harness rate limited"
            );
            if let Some(activity) = self.evidence.activity_reporter.activity_for_rate_limit() {
                self.evidence.report(&self.qualified_handle, activity);
            }
            events.push(rate_limit_note(
                self.stream_normalizer.fresh_item_id(),
                agent_client_name(self.agent),
                message,
            ));
        }
        let turn_ended = !outcome.prompt_terminals.is_empty();
        let mut orphan_events = Vec::new();
        for terminal in outcome.prompt_terminals {
            match self.prompts.active_prompt.as_mut() {
                Some(active) => {
                    active.capture_terminal(terminal);
                }
                None => orphan_events.extend(terminal.events),
            }
        }
        let host_gone = self.acp.host_gone(outcome.host_exited);
        events.extend(orphan_events);
        if self.prompts.suppress_exit_evidence || self.prompts.child_exit_reconciled {
            events.retain(|event| !is_acp_exit_error(event));
        }
        if !events.is_empty() {
            let normalized = normalize_session_events(&mut self.stream_normalizer, events);
            if let Err(error) = self.append_to_log(normalized) {
                tracing::warn!(%error, handle = %self.qualified_handle, "transcript events retained for retry");
            }
        }
        if turn_ended {
            self.stream_normalizer.close_reply_lanes();
            self.prompts.stop_deadline = None;
        }
        if host_gone && !self.prompts.child_exit_reconciled {
            reconcile_unexpected_child_exit(self, outcome.host_exited);
        } else {
            try_finalize_active_prompt(self);
            if host_gone {
                self.acp.agent.mark_exited();
            }
        }
        release_finished_adopted_client(self);
        try_dispatch_next_if_idle(self);
    }

    #[cfg(test)]
    fn read_from(&self, cursor: usize) -> (Vec<SessionServerEvent>, usize) {
        self.log.read_from(cursor)
    }
}

pub(crate) fn spawn_task_session(
    qualified_handle: String,
    storage: SessionStorage,
    report_activity: Option<super::ReportSessionActivity>,
    deferred_activity_pending: Option<super::task_session_directory::DeferredActivityPending>,
    ownership: std::sync::Arc<ExecutionOwnership>,
    live_activity: super::task_session_directory::LiveActivitySlot,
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
                        state.pump();
                    }
                    resume_queued_after_release(&mut state).await;
                    state.poll_background_jobs().await;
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
            state.pump();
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
            state.pump();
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

pub(crate) fn offload_tool_images(
    state_dir: &std::path::Path,
    handle: &str,
    events: &mut [SessionServerEvent],
) {
    for event in events.iter_mut() {
        let SessionServerEvent::ToolCall { content, .. } = event else {
            continue;
        };
        for block in content.iter_mut() {
            let ToolContent::Image {
                mime_type,
                uri,
                data,
            } = block
            else {
                continue;
            };
            let (None, Some(b64)) = (&*uri, data.as_deref()) else {
                continue;
            };
            let Some(file_name) =
                web_session_store::try_store_inline_image(state_dir, handle, mime_type, b64)
            else {
                continue;
            };
            *uri = Some(web_session_store::image_uri_for(handle, &file_name));
            *data = None;
        }
    }
}

fn flush_pending_persistence(state: &mut TaskSessionState) {
    state
        .evidence
        .flush_pending_activity_report(&state.qualified_handle);
    state.flush_unpersisted_backlog();
}

pub(crate) type TaskSessionSender = mpsc::Sender<TaskSessionCommand>;

#[cfg(test)]
pub(crate) use super::prompt_queue::ActivePrompt;

use super::acp_slot::AcpSlot;
use super::agent_slot::{AgentLifecycle, AgentSlot};
use super::background_jobs::{
    hold_with_active_runs, read_background, BackgroundLevel, PROBE_MAX_AGE,
};
use super::delegate_run_store::has_active_runs;
use super::execution_ownership::ExecutionOwnership;
use super::normalize::StreamNormalizer;
use super::prompt_queue::PromptQueue;
use super::protocol::{SessionEventEnvelope, SessionSnapshot};
use super::session_evidence::SessionEvidence;
use super::task_session_commit::BacklogRetryBackoff;
use super::transcript::TranscriptLog;
use super::{SessionError, SessionServerEvent, SessionStorage, ToolContent};
use crate::adapters::web_session_store::{self, prompt_ledger::PromptLedger};
use ajax_core::models::AgentClient;
use std::{path::PathBuf, time::Instant};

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

pub(crate) struct EvictionSnapshot {
    pub evictable: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub holders: usize,
}

pub(crate) struct TaskSessionState {
    pub(super) qualified_handle: String,
    pub(super) storage: SessionStorage,
    pub(super) acp: AcpSlot,
    pub(super) lifecycle: AgentLifecycle,
    pub(super) prompts: PromptQueue,
    pub(super) evidence: SessionEvidence,
    pub(super) background: BackgroundLevel,
    generation: u64,
    holders: usize,
    pub(super) log: TranscriptLog,
    stored_loaded: bool,
    pub(super) unpersisted: Vec<SessionServerEvent>,
    backlog_retry: BacklogRetryBackoff,
    pub(super) stream_normalizer: StreamNormalizer,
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
        self.lifecycle.installed();
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn reset_generation(&mut self) {
        self.generation = 0;
    }

    pub(super) fn advance_generation(&mut self) {
        self.generation = self.generation.saturating_add(1);
    }

    pub(super) fn stored_loaded(&self) -> bool {
        self.stored_loaded
    }

    pub(super) fn mark_stored_loaded(&mut self) {
        self.stored_loaded = true;
    }

    pub(super) fn new(
        qualified_handle: String,
        storage: SessionStorage,
        report_activity: Option<super::ReportSessionActivity>,
        live_activity: Option<super::session_evidence::LiveActivitySlot>,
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
            },
            lifecycle: AgentLifecycle::default(),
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
            holders: 0,
            log: TranscriptLog::default(),
            stored_loaded: false,
            unpersisted: Vec::new(),
            backlog_retry: BacklogRetryBackoff::default(),
            stream_normalizer: StreamNormalizer::default(),
            agent: AgentClient::Cursor,
            worktree_path: None,
            ownership,
        }
    }

    pub(super) fn acquire_holder(&mut self) {
        self.holders += 1;
    }

    pub(super) fn release_holder(&mut self) {
        self.holders = self.holders.saturating_sub(1);
    }

    pub(super) fn holders(&self) -> usize {
        self.holders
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

    fn report_committed_events(&mut self, events: &[SessionServerEvent]) {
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
        let turn_ended = events
            .iter()
            .any(|event| matches!(event, SessionServerEvent::TurnEnd { .. }));
        for event in events {
            self.evidence
                .should_skip_duplicate_spawn_error(self.generation, event);
            self.evidence.report_activity_for_event_with_probe(
                &self.qualified_handle,
                event,
                &mut read_level,
            );
        }
        if turn_ended {
            if let Some(worktree) = worktree {
                crate::adapters::sbx_program::commits::schedule_fetch_commits(worktree);
            }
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

    #[cfg(test)]
    pub(super) fn read_from(&self, cursor: usize) -> (Vec<SessionServerEvent>, usize) {
        self.log.read_from(cursor)
    }

    pub(super) fn commit_ledger_with_events(
        &mut self,
        update: impl FnOnce(&mut crate::adapters::web_session_store::prompt_ledger::PromptLedger),
        events: Vec<SessionServerEvent>,
    ) -> Result<(), SessionError> {
        let mut next = self.prompts.prompt_ledger.clone();
        update(&mut next);

        let mut filtered = self.unpersisted.clone();
        filtered.extend(self.filter_events_for_log(events));
        self.log.stamp_messages_for_persist(&mut filtered);

        let cursors = self.log.superseded_cursors_for(&filtered);
        let rewrites: Vec<(usize, SessionServerEvent)> = cursors
            .iter()
            .filter_map(|&c| self.log.marker_for(c).map(|m| (c, m)))
            .collect();
        crate::adapters::web_session_store::prompt_ledger::try_persist_with_events_and_rewrites(
            &self.storage.registry_store(),
            &self.storage.state_dir,
            &self.qualified_handle,
            &next,
            &filtered,
            &rewrites,
        )
        .map_err(|error| {
            SessionError::persist(format!("failed to persist prompt ownership: {error}"))
        })?;

        self.prompts.prompt_ledger = next;
        self.unpersisted.clear();
        self.backlog_retry.record_success();
        self.evidence.clear_transcript_durability_fault();
        self.report_committed_events(&filtered);
        self.log.mark_superseded(&cursors);
        self.log.append(filtered);

        Ok(())
    }

    pub(super) fn terminal_commit_pending(&self) -> bool {
        self.prompts
            .active_prompt
            .as_ref()
            .is_some_and(|active| active.terminal.is_some())
    }

    pub(super) fn retry_unpersisted_backlog(&mut self) {
        if self.unpersisted.is_empty() || self.terminal_commit_pending() {
            return;
        }
        let now = Instant::now();
        if !self.backlog_retry.is_due(now) {
            return;
        }
        if self.persist_log_batch(Vec::new()).is_err() {
            self.backlog_retry.record_failure(now);
        }
    }

    #[cfg(test)]
    pub(super) fn retry_unpersisted_backlog_now(&mut self) {
        self.backlog_retry = BacklogRetryBackoff::default();
        self.retry_unpersisted_backlog();
    }

    pub(super) fn warn_if_backlog_dropped(&self) {
        if !self.unpersisted.is_empty() {
            tracing::warn!(
                handle = %self.qualified_handle,
                dropped = self.unpersisted.len(),
                "transcript backlog dropped at shutdown"
            );
        }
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

#[cfg(test)]
pub(crate) use super::prompt_queue::ActivePrompt;

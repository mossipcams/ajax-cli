use super::acp_drain::{PromptTerminal, PromptTerminalOutcome};
use super::prompt_content::{self, PromptContentBlockWire};
use super::prompt_queue::{ActivePrompt, PendingExitInterruption};
use super::task_session::{agent_client_name, TaskSessionState};
use super::{
    apply_cancel_to_queue, QueuedPrompt, SessionError, SessionServerEvent, MAX_QUEUED_PROMPTS,
};
use crate::adapters::session_shim;
use crate::adapters::web_session_store;
use crate::adapters::web_session_store::prompt_ledger::{
    PromptLedger, PromptLedgerEntry, PromptPhase,
};

use std::time::Duration;

pub(super) const ACP_PROCESS_EXITED: &str = "ACP process exited";
const STOP_GRACE: Duration = Duration::from_secs(3);
const AGENT_PROCESS_EXITED: &str = "Agent process exited";

fn accepted_event(client_message_id: impl Into<String>) -> SessionServerEvent {
    SessionServerEvent::PromptAccepted {
        client_message_id: client_message_id.into(),
    }
}

fn error_event(message: impl Into<String>) -> SessionServerEvent {
    SessionServerEvent::Error {
        message: message.into(),
    }
}

pub(super) fn is_acp_exit_error(event: &SessionServerEvent) -> bool {
    matches!(
        event,
        SessionServerEvent::Error { message }
            if message == ACP_PROCESS_EXITED || message == AGENT_PROCESS_EXITED
    )
}

pub(super) fn settle_running_activity_on_end(state: &mut TaskSessionState) {
    if !state.evidence.activity_reporter.last_reported_running() {
        return;
    }
    state
        .evidence
        .report(&state.qualified_handle, super::SessionActivity::TurnFailed);
}

pub(super) fn persist_prompt_ledger(state: &TaskSessionState) -> Result<(), SessionError> {
    persist_ledger(state, &state.prompts.prompt_ledger)
}

fn persist_ledger(state: &TaskSessionState, ledger: &PromptLedger) -> Result<(), SessionError> {
    crate::adapters::web_session_store::prompt_ledger::try_persist(
        &state.storage.registry_store(),
        &state.storage.state_dir,
        &state.qualified_handle,
        ledger,
    )
    .map_err(|error| SessionError::persist(format!("failed to persist prompt ownership: {error}")))
}

fn persist_ledger_update(
    state: &mut TaskSessionState,
    update: impl FnOnce(&mut PromptLedger),
) -> Result<(), SessionError> {
    let mut next = state.prompts.prompt_ledger.clone();
    update(&mut next);
    persist_ledger(state, &next)?;
    state.prompts.prompt_ledger = next;
    Ok(())
}

pub(super) fn has_healthy_client(state: &mut TaskSessionState) -> bool {
    if !state.acp.agent.is_live() {
        return false;
    }
    let Some(client) = state.acp.agent.client_mut() else {
        return false;
    };
    if client.host_exited() {
        state.acp.agent.mark_exited();
        false
    } else {
        true
    }
}

pub(super) fn retry_pending_exit_interruption(state: &mut TaskSessionState) {
    let Some(pending) = state.prompts.pending_exit_interruption.clone() else {
        return;
    };
    match persist_ledger_update(state, |ledger| {
        ledger.mark_interrupted(&pending.client_message_id);
    }) {
        Ok(()) => {
            report_exit_interruption(state, &pending.client_message_id, true);
            state.prompts.active_prompt = None;
            state.prompts.pending_exit_interruption = None;
            try_dispatch_next_if_idle(state);
        }
        Err(error) => {
            let Some(slot) = state.prompts.pending_exit_interruption.as_mut() else {
                return;
            };
            if !slot.persist_error_reported {
                slot.persist_error_reported = true;
                let _ = state.append_to_log(vec![error_event(error.to_string())]);
            }
        }
    }
}

pub(super) fn reconcile_unexpected_child_exit(
    state: &mut TaskSessionState,
    host_exit_from_drain: bool,
) {
    if state.prompts.child_exit_reconciled {
        return;
    }
    state.prompts.child_exit_reconciled = true;
    state.acp.agent.mark_exited();

    if !state.prompts.suppress_exit_evidence && !host_exit_from_drain {
        let _ = state.append_to_log(vec![error_event(ACP_PROCESS_EXITED)]);
    }

    let active = state.prompts.active_prompt.as_ref();
    let client_message_id = active.and_then(|active| active.client_message_id.clone());
    let terminal_outcome =
        active.and_then(|active| active.terminal.as_ref().map(|terminal| terminal.outcome));

    if matches!(
        terminal_outcome,
        Some(PromptTerminalOutcome::Success | PromptTerminalOutcome::Cancelled)
    ) {
        try_finalize_active_prompt(state);
        return;
    }

    let Some(client_message_id) = client_message_id else {
        state.prompts.active_prompt = None;
        return;
    };

    if terminal_outcome.is_some() {
        try_finalize_active_prompt(state);
    }

    match persist_ledger_update(state, |ledger| {
        ledger.mark_interrupted(&client_message_id);
    }) {
        Ok(()) => {
            report_exit_interruption(state, &client_message_id, false);
            state.prompts.active_prompt = None;
            state.prompts.pending_exit_interruption = None;
        }
        Err(error) => {
            state.prompts.pending_exit_interruption = Some(PendingExitInterruption {
                client_message_id,
                persist_error_reported: false,
                interruption_error_reported: false,
            });
            if let Some(active) = state.prompts.active_prompt.as_mut() {
                if !active.persist_error_reported {
                    active.persist_error_reported = true;
                    let _ = state.append_to_log(vec![error_event(error.to_string())]);
                }
            }
        }
    }
}

fn report_exit_interruption(
    state: &mut TaskSessionState,
    client_message_id: &str,
    from_retry: bool,
) {
    if from_retry {
        let Some(pending) = state.prompts.pending_exit_interruption.as_mut() else {
            return;
        };
        if pending.interruption_error_reported {
            return;
        }
        pending.interruption_error_reported = true;
    }
    let _ = state.append_to_log(vec![SessionServerEvent::Error {
        message: format!(
            "Prompt {client_message_id} was interrupted because the ACP process exited and was not retried."
        ),
    }]);
}

pub(super) fn interrupt_active_prompt(state: &mut TaskSessionState) -> Result<(), SessionError> {
    if state
        .prompts
        .active_prompt
        .as_ref()
        .is_some_and(|active| active.terminal.is_some())
    {
        try_finalize_active_prompt(state);
        if state.prompts.active_prompt.is_none() {
            return Ok(());
        }
        return Err(SessionError::persist(
            "failed to persist prompt terminal state",
        ));
    }
    let Some(client_message_id) = state
        .prompts
        .active_prompt
        .as_ref()
        .and_then(|active| active.client_message_id.clone())
    else {
        state.prompts.active_prompt = None;
        return Ok(());
    };
    persist_ledger_update(state, |ledger| {
        ledger.mark_interrupted(&client_message_id);
    })?;
    state.prompts.active_prompt = None;
    Ok(())
}

pub(super) fn try_finalize_active_prompt(state: &mut TaskSessionState) {
    let Some(active) = state.prompts.active_prompt.as_ref() else {
        return;
    };
    let Some(terminal) = active.terminal.as_ref() else {
        return;
    };
    let client_message_id = active.client_message_id.clone();
    let outcome = terminal.outcome;
    let cut_off = active.was_cut_off();

    if let Some(client_message_id) = client_message_id {
        let result = state.commit_ledger_with_events(
            |ledger| match outcome {
                PromptTerminalOutcome::Success | PromptTerminalOutcome::Cancelled if cut_off => {
                    ledger.mark_interrupted(&client_message_id);
                }
                PromptTerminalOutcome::Success | PromptTerminalOutcome::Cancelled => {
                    ledger.mark_completed(&client_message_id);
                }
                PromptTerminalOutcome::Failed => {
                    ledger.mark_interrupted(&client_message_id);
                }
            },
            terminal.events.clone(),
        );
        if let Err(error) = result {
            let active = state
                .prompts
                .active_prompt
                .as_mut()
                .expect("active prompt retained");
            if !active.persist_error_reported {
                active.persist_error_reported = true;
                let events = vec![error_event(error.to_string())];
                if state.unpersisted.is_empty() {
                    let _ = state.append_to_log(events);
                } else {
                    let filtered = state.filter_events_for_log(events);
                    state.unpersisted.extend(filtered);
                }
            }
            return;
        }

        state.prompts.active_prompt = None;
        return;
    }

    let terminal = state
        .prompts
        .active_prompt
        .take()
        .and_then(|active| active.terminal)
        .expect("terminal prompt retained");
    let _ = state.append_to_log(terminal.events);
}

pub(super) fn recover_prompt_ledger(state: &mut TaskSessionState) -> Result<(), SessionError> {
    retry_pending_exit_interruption(state);
    if state.prompts.pending_exit_interruption.is_some() {
        return Err(SessionError::persist("prompt ownership recovery pending"));
    }
    if state.prompts.active_prompt.is_some() {
        return Err(SessionError::persist(
            "active prompt ownership is not durable",
        ));
    }

    state.prompts.prompt_ledger = crate::adapters::web_session_store::prompt_ledger::try_load(
        &state.storage.registry_store(),
        &state.storage.state_dir,
        &state.qualified_handle,
    )
    .map_err(|error| SessionError::persist(error.to_string()))?;
    state.prompts.ledger_unusable = None;
    let (queued_entries, interrupted) = state.prompts.prompt_ledger.recover_after_restart();
    if !interrupted.is_empty() {
        persist_prompt_ledger(state)?;
    }
    let mut recovery_events = Vec::new();
    for id in interrupted {
        recovery_events.extend(super::startup_recovery::interrupted_by_restart_events(&id));
    }
    restore_queued_prompts(state, queued_entries)?;
    if !recovery_events.is_empty() {
        state
            .evidence
            .activity_reporter
            .commit(super::SessionActivity::TurnStarted);
        let _ = state.append_to_log(recovery_events);
    }
    Ok(())
}

pub(super) fn restore_queued_prompts(
    state: &mut TaskSessionState,
    queued_entries: Vec<PromptLedgerEntry>,
) -> Result<(), SessionError> {
    let caps = state
        .acp
        .session_prompt_capabilities
        .clone()
        .unwrap_or_else(prompt_content::default_prompt_capabilities);
    state.prompts.queued.clear();
    for entry in queued_entries {
        let wire_blocks: Vec<PromptContentBlockWire> = entry
            .content_blocks
            .iter()
            .filter_map(|value| serde_json::from_value(value.clone()).ok())
            .collect();
        let payload = prompt_content::build_prompt_payload(&entry.prompt_text, &wire_blocks, &caps)
            .map_err(SessionError::protocol)?;
        state.prompts.queued.push_back(QueuedPrompt {
            client_message_id: entry.client_message_id,
            transcript_text: entry.transcript_text,
            prompt_text: entry.prompt_text,
            wire_blocks,
            blocks: payload.blocks,
        });
    }
    Ok(())
}

pub(super) fn submit_prompt(
    state: &mut TaskSessionState,
    client_message_id: String,
    text: String,
    content_blocks: Vec<prompt_content::PromptContentBlockWire>,
) -> Result<(), SessionError> {
    if let Err(message) = state.ownership.check() {
        return Err(SessionError::operator(message));
    }
    if let Some(reason) = &state.prompts.ledger_unusable {
        return Err(SessionError::persist(format!(
            "prompt ownership unavailable: {reason}"
        )));
    }
    if let Some(reason) = &state.evidence.transcript_durability_fault {
        return Err(SessionError::persist(reason.clone()));
    }
    if text.trim().is_empty() && content_blocks.is_empty() && !client_message_id.is_empty() {
        return withdraw_queued_prompt(state, client_message_id);
    }
    let caps = state
        .acp
        .session_prompt_capabilities
        .clone()
        .unwrap_or_else(prompt_content::default_prompt_capabilities);
    let payload = prompt_content::build_prompt_payload(&text, &content_blocks, &caps)
        .map_err(SessionError::protocol)?;
    if state.acp.agent.client().is_none() {
        return Err(SessionError::protocol("session slot missing"));
    }
    if !client_message_id.is_empty() {
        if let Some(entry) = state.prompts.prompt_ledger.entry(&client_message_id) {
            match entry.phase {
                PromptPhase::Interrupted => {
                    state.append_to_log(vec![accepted_event(client_message_id.clone())])?;
                    return Err(SessionError::operator(format!(
                        "prompt {client_message_id} was interrupted and was not executed"
                    )));
                }
                PromptPhase::Queued => {
                    return update_queued_prompt(
                        state,
                        client_message_id,
                        text,
                        content_blocks,
                        payload,
                    );
                }
                PromptPhase::Completed | PromptPhase::Dispatching => {
                    state.append_to_log(vec![accepted_event(client_message_id)])?;
                    return Ok(());
                }
            }
        }
    }
    state.stream_normalizer.close_reply_lanes();
    let in_flight = state.prompts.active_prompt.is_some()
        || state
            .acp
            .agent
            .client()
            .is_some_and(|client| client.prompt_in_flight());
    let user_event = user_prompt_event(&client_message_id, &payload.transcript_text, state);
    if in_flight {
        if state.prompts.queued.len() >= MAX_QUEUED_PROMPTS {
            return Err(SessionError::operator("prompt queue is full"));
        }
        if !client_message_id.is_empty() {
            state.commit_ledger_with_events(
                |ledger| {
                    ledger.upsert_queued(
                        client_message_id.clone(),
                        payload.transcript_text.clone(),
                        text.trim().to_string(),
                        wire_blocks_to_json(&content_blocks),
                    );
                },
                vec![
                    user_event.clone(),
                    accepted_event(client_message_id.clone()),
                ],
            )?;
        }
        state.prompts.queued.push_back(super::QueuedPrompt {
            client_message_id: client_message_id.clone(),
            transcript_text: payload.transcript_text,
            prompt_text: text.trim().to_string(),
            wire_blocks: content_blocks,
            blocks: payload.blocks,
        });
        if client_message_id.is_empty() {
            state.append_to_log(vec![user_event])?;
        }
        return Ok(());
    }
    if !client_message_id.is_empty() {
        let shim_offset = dispatch_shim_offset(state);
        let user_event_cursor = state.log.absolute_next_cursor() + state.unpersisted.len() + 1;
        state.commit_ledger_with_events(
            |ledger| {
                ledger.upsert_queued(
                    client_message_id.clone(),
                    payload.transcript_text.clone(),
                    text.trim().to_string(),
                    wire_blocks_to_json(&content_blocks),
                );
                ledger.mark_dispatching(&client_message_id);
                ledger.record_dispatch_marks(
                    &client_message_id,
                    shim_offset,
                    user_event_cursor as u64,
                );
            },
            vec![user_event],
        )?;
    } else {
        state.append_to_log(vec![user_event])?;
    }
    let Some(client) = state.acp.agent.client_mut() else {
        return Err(SessionError::protocol("session slot missing"));
    };
    let request_id = match client.begin_prompt(&payload.blocks) {
        Ok(request_id) => request_id,
        Err(error) => {
            retain_begin_failure(
                state,
                (!client_message_id.is_empty()).then_some(client_message_id),
                error.clone(),
                false,
            );
            return Err(SessionError::protocol(error));
        }
    };
    persist_fresh_session_id(state);
    state.prompts.active_prompt = Some(ActivePrompt::new(
        request_id,
        (!client_message_id.is_empty()).then_some(client_message_id.clone()),
    ));
    if !client_message_id.is_empty() {
        state.append_to_log(vec![accepted_event(client_message_id)])?;
    }
    Ok(())
}

fn persist_fresh_session_id(state: &mut TaskSessionState) {
    if !state.acp.session_id_unsaved {
        return;
    }
    let Some(client) = state.acp.agent.client() else {
        return;
    };
    let session_id = client.session_id().to_string();
    match web_session_store::save_acp_session_id(
        &state.storage.registry_store(),
        &state.storage.state_dir,
        &state.qualified_handle,
        agent_client_name(state.agent),
        &session_id,
    ) {
        Ok(()) => state.acp.session_id_unsaved = false,
        Err(error) => {
            tracing::warn!(%error, "failed to save fresh ACP session id after first prompt")
        }
    }
}

fn dispatch_shim_offset(state: &TaskSessionState) -> Option<u64> {
    state
        .worktree_path
        .as_deref()
        .and_then(session_shim::spawn::log_offset)
}

fn dispatch_queued_prompt(
    state: &mut TaskSessionState,
    next: &super::QueuedPrompt,
) -> Result<(), SessionError> {
    if let Err(message) = state.ownership.check() {
        return Err(SessionError::operator(message));
    }
    if let Some(reason) = &state.evidence.transcript_durability_fault {
        return Err(SessionError::persist(reason.clone()));
    }
    if !next.client_message_id.is_empty() {
        let shim_offset = dispatch_shim_offset(state);
        let cursor = state.log.absolute_next_cursor() as u64;
        persist_ledger_update(state, |ledger| {
            ledger.mark_dispatching(&next.client_message_id);
            ledger.record_dispatch_marks(&next.client_message_id, shim_offset, cursor);
        })?;
    }
    state.stream_normalizer.close_reply_lanes();
    let Some(client) = state.acp.agent.client_mut() else {
        return Err(SessionError::protocol("session slot missing"));
    };
    match client.begin_prompt(&next.blocks) {
        Ok(request_id) => {
            state.prompts.active_prompt = Some(ActivePrompt::new(
                request_id,
                (!next.client_message_id.is_empty()).then_some(next.client_message_id.clone()),
            ));
            persist_fresh_session_id(state);
            Ok(())
        }
        Err(error) => {
            retain_begin_failure(
                state,
                (!next.client_message_id.is_empty()).then_some(next.client_message_id.clone()),
                format!("queued prompt failed: {error}"),
                true,
            );
            Ok(())
        }
    }
}

pub(super) fn begin_failure_events(
    client_message_id: Option<&str>,
    message: String,
    acknowledged: bool,
) -> Vec<SessionServerEvent> {
    let mut events = Vec::new();
    if let Some(client_message_id) = client_message_id.filter(|_| !acknowledged) {
        events.push(accepted_event(client_message_id));
    }
    events.push(error_event(message));
    events
}

fn retain_begin_failure(
    state: &mut TaskSessionState,
    client_message_id: Option<String>,
    message: String,
    acknowledged: bool,
) {
    let events = begin_failure_events(client_message_id.as_deref(), message, acknowledged);
    let mut active = ActivePrompt::new(0, client_message_id);
    active.capture_terminal(PromptTerminal {
        request_id: 0,
        outcome: PromptTerminalOutcome::Failed,
        events,
    });
    state.prompts.active_prompt = Some(active);
    try_finalize_active_prompt(state);
}

pub(super) fn wire_blocks_to_json(
    blocks: &[prompt_content::PromptContentBlockWire],
) -> Vec<serde_json::Value> {
    blocks
        .iter()
        .filter_map(|block| serde_json::to_value(block).ok())
        .collect()
}

fn queued_user_item_id(client_message_id: &str, state: &mut TaskSessionState) -> String {
    if client_message_id.is_empty() {
        state.stream_normalizer.fresh_item_id()
    } else {
        format!("u:{client_message_id}")
    }
}

fn user_prompt_event(
    client_message_id: &str,
    transcript_text: &str,
    state: &mut TaskSessionState,
) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: "user".to_string(),
        text: transcript_text.to_string(),
        content_blocks: Vec::new(),
        item_id: queued_user_item_id(client_message_id, state),
        message_id: None,
        at_ms: Some(super::wall_clock_ms()),
    }
}

fn update_queued_prompt(
    state: &mut TaskSessionState,
    client_message_id: String,
    text: String,
    content_blocks: Vec<prompt_content::PromptContentBlockWire>,
    payload: prompt_content::PromptPayload,
) -> Result<(), SessionError> {
    persist_ledger_update(state, |ledger| {
        ledger.upsert_queued(
            client_message_id.clone(),
            payload.transcript_text.clone(),
            text.trim().to_string(),
            wire_blocks_to_json(&content_blocks),
        );
    })?;
    if let Some(queued) = state
        .prompts
        .queued
        .iter_mut()
        .find(|entry| entry.client_message_id == client_message_id)
    {
        queued.transcript_text = payload.transcript_text.clone();
        queued.prompt_text = text.trim().to_string();
        queued.wire_blocks = content_blocks;
        queued.blocks = payload.blocks;
    }
    let transcript = payload.transcript_text.clone();
    state.stream_normalizer.close_reply_lanes();
    let user_event = user_prompt_event(&client_message_id, &transcript, state);
    state.append_to_log(vec![
        user_event,
        SessionServerEvent::PromptAccepted { client_message_id },
    ])?;
    Ok(())
}

fn withdraw_queued_prompt(
    state: &mut TaskSessionState,
    client_message_id: String,
) -> Result<(), SessionError> {
    let Some(entry) = state.prompts.prompt_ledger.entry(&client_message_id) else {
        return Ok(());
    };
    if entry.phase != PromptPhase::Queued {
        state.append_to_log(vec![accepted_event(client_message_id)])?;
        return Ok(());
    }
    state.commit_ledger_with_events(
        |ledger| {
            ledger.remove_entry(&client_message_id);
        },
        vec![
            withdrawal_marker(&client_message_id),
            accepted_event(client_message_id.clone()),
        ],
    )?;
    state
        .prompts
        .queued
        .retain(|entry| entry.client_message_id != client_message_id);
    Ok(())
}

fn withdrawal_marker(client_message_id: &str) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: "user".to_string(),
        text: String::new(),
        content_blocks: Vec::new(),
        item_id: format!("u:{client_message_id}"),
        message_id: None,
        at_ms: None,
    }
}

pub(super) fn cancel(state: &mut TaskSessionState, keep_queue: bool) -> Result<(), SessionError> {
    if !keep_queue {
        let markers: Vec<SessionServerEvent> = state
            .prompts
            .queued
            .iter()
            .filter(|entry| !entry.client_message_id.is_empty())
            .map(|entry| withdrawal_marker(&entry.client_message_id))
            .collect();
        state.commit_ledger_with_events(|ledger| ledger.remove_queued(), markers)?;
    }
    apply_cancel_to_queue(&mut state.prompts.queued, keep_queue);
    let Some(client) = state.acp.agent.client_mut() else {
        return Err(SessionError::protocol("session slot missing"));
    };
    let running = state.prompts.active_prompt.is_some() || client.abortable();
    let cancelled = client.cancel().map_err(SessionError::protocol)?;
    if let Some(active) = state.prompts.active_prompt.as_mut() {
        active.mark_cancel_requested();
    }
    if running {
        state
            .prompts
            .stop_deadline
            .get_or_insert(std::time::Instant::now() + STOP_GRACE);
    }
    let mut resolved = Vec::new();
    for request_id in cancelled.permissions {
        resolved.push(SessionServerEvent::PermissionResolved {
            request_id,
            approved: false,
        });
    }
    for request_id in cancelled.elicitations {
        resolved.push(SessionServerEvent::ElicitationResolved {
            request_id,
            action: "cancel".to_string(),
        });
    }
    state.append_to_log(resolved)?;
    Ok(())
}

pub(super) fn try_dispatch_next_if_idle(state: &mut TaskSessionState) {
    if state.ownership.check().is_err() {
        return;
    }
    if state.prompts.active_prompt.is_some() || state.prompts.pending_exit_interruption.is_some() {
        return;
    }
    if !has_healthy_client(state) {
        return;
    }
    let Some(client) = state.acp.agent.client() else {
        return;
    };
    if client.prompt_in_flight() {
        return;
    }
    let Some(next) = state.prompts.queued.front().cloned() else {
        return;
    };
    if let Err(error) = dispatch_queued_prompt(state, &next) {
        if !state.prompts.queue_persist_error_reported {
            state.prompts.queue_persist_error_reported = true;
            let _ = state.append_to_log(vec![error_event(error.to_string())]);
        }
        return;
    }
    state.prompts.queued.pop_front();
    state.prompts.queue_persist_error_reported = false;
}

#[cfg(test)]
pub(super) fn ledger_phase(
    state_dir: &std::path::Path,
    handle: &str,
    id: &str,
) -> Option<crate::adapters::web_session_store::prompt_ledger::PromptPhase> {
    crate::adapters::web_session_store::prompt_ledger::load(state_dir, handle)
        .ok()?
        .entry(id)
        .map(|entry| entry.phase)
}
impl TaskSessionState {
    pub(super) fn flush_unpersisted_backlog(&mut self) {
        if self.unpersisted.is_empty() {
            return;
        }
        if self.terminal_commit_pending() {
            try_finalize_active_prompt(self);
        } else {
            let _ = self.persist_log_batch(Vec::new());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_acp_exit_error_matches_native_exit_1336() {
        let acp = SessionServerEvent::Error {
            message: ACP_PROCESS_EXITED.to_string(),
        };
        let native = SessionServerEvent::Error {
            message: AGENT_PROCESS_EXITED.to_string(),
        };
        assert!(is_acp_exit_error(&acp));
        assert!(is_acp_exit_error(&native));
    }
}

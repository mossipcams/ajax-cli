use super::acp_drain::{drain_acp_events_with_prompt_cancel, normalize_session_events};
use super::task_session::{agent_client_name, TaskSessionState};
use super::task_session_exit::{
    is_acp_exit_error, reconcile_unexpected_child_exit, retry_pending_exit_interruption,
    try_dispatch_next_if_idle, try_finalize_active_prompt,
};
use super::transcript::rate_limit_note;

pub(super) fn pump(state: &mut TaskSessionState) {
    retry_pending_exit_interruption(state);
    state
        .evidence
        .retry_pending_activity_report(&state.qualified_handle, std::time::Instant::now());
    let prompt_cancel = state
        .prompts
        .active_prompt
        .as_ref()
        .map(super::prompt_queue::ActivePrompt::drain_cancel_context);
    let outcome = match state.acp.agent.client_mut() {
        Some(client) => {
            drain_acp_events_with_prompt_cancel(client, &mut state.acp.usage_deduper, prompt_cancel)
        }
        None => return,
    };
    state.acp.apply_drain_outcome(&outcome);
    let mut events = outcome.events;
    for message in &outcome.rate_limited {
        tracing::warn!(
            handle = %state.qualified_handle,
            harness = agent_client_name(state.agent),
            %message,
            "harness rate limited"
        );
        if let Some(activity) = state.evidence.activity_reporter.activity_for_rate_limit() {
            state.evidence.report(&state.qualified_handle, activity);
        }
        events.push(rate_limit_note(
            state.stream_normalizer.fresh_item_id(),
            agent_client_name(state.agent),
            message,
        ));
    }
    let turn_ended = !outcome.prompt_terminals.is_empty();
    let mut orphan_events = Vec::new();
    for terminal in outcome.prompt_terminals {
        match state.prompts.active_prompt.as_mut() {
            Some(active) => {
                active.capture_terminal(terminal);
            }
            None => orphan_events.extend(terminal.events),
        }
    }
    let host_gone = state.acp.host_gone(outcome.host_exited);
    events.extend(orphan_events);
    if state.prompts.suppress_exit_evidence || state.prompts.child_exit_reconciled {
        events.retain(|event| !is_acp_exit_error(event));
    }
    if !events.is_empty() {
        let normalized = normalize_session_events(&mut state.stream_normalizer, events);
        if let Err(error) = state.append_to_log(normalized) {
            tracing::warn!(%error, handle = %state.qualified_handle, "transcript events retained for retry");
        }
    }
    if turn_ended {
        state.stream_normalizer.close_reply_lanes();
        state.prompts.stop_deadline = None;
    }
    if host_gone && !state.prompts.child_exit_reconciled {
        reconcile_unexpected_child_exit(state, outcome.host_exited);
    } else {
        try_finalize_active_prompt(state);
        if host_gone {
            state.acp.agent.mark_exited();
        }
    }
    release_finished_adopted_client(state);
    try_dispatch_next_if_idle(state);
}

fn release_finished_adopted_client(state: &mut TaskSessionState) {
    let client = state.acp.agent.client();
    let finished = state.prompts.active_prompt.is_none()
        && client.is_some_and(|client| client.is_adopted() && !client.prompt_in_flight());
    if !finished {
        return;
    }
    if let Some(mut client) = state.acp.agent.take_client() {
        let _ = client.shutdown();
    }
}

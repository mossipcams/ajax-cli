use super::prompt_content::PromptContentBlockWire;
use super::task_session::TaskSessionState;
use super::task_session_exit::{has_healthy_client, submit_prompt, try_dispatch_next_if_idle};
use super::task_session_spawn;
use super::{SessionActivity, SessionError, SessionServerEvent};
use crate::adapters::web_session_store::prompt_ledger::PromptPhase;
use std::path::Path;
use std::time::Instant;

struct InFlightPrompt {
    client_message_id: String,
    prompt_text: String,
    content_blocks: Vec<PromptContentBlockWire>,
}

pub(super) async fn restart_child(
    state: &mut TaskSessionState,
    worktree_path: &Path,
) -> Result<bool, SessionError> {
    let in_flight = in_flight_prompt(state);
    let model = state.acp.model.clone();
    if state.acp.agent.client().is_some() {
        task_session_spawn::respawn(state, worktree_path, &model, true).await?;
    } else {
        let agent = state.agent;
        let holders = state.holders.0;
        let acquired = task_session_spawn::acquire(state, worktree_path, &model, agent).await;
        state.holders.0 = holders;
        acquired?;
    }

    if let Some(prompt) = &in_flight {
        if phase(state, &prompt.client_message_id) == Some(PromptPhase::Dispatching) {
            state.commit_ledger_with_events(
                |ledger| {
                    ledger.mark_interrupted(&prompt.client_message_id);
                },
                Vec::new(),
            )?;
        }
    }
    let resend = in_flight
        .filter(|prompt| phase(state, &prompt.client_message_id) == Some(PromptPhase::Interrupted));
    let resent = resend.is_some();

    let mut notes = vec![host_note("Agent restarted.", state)];
    notes.extend(resent.then(|| host_note("Re-sent your last prompt.", state)));
    state.append_to_log(notes)?;

    try_dispatch_next_if_idle(state);
    if let Some(prompt) = resend {
        submit_prompt(
            state,
            format!("{}-restart", prompt.client_message_id),
            prompt.prompt_text,
            prompt.content_blocks,
        )?;
    }

    let activity = if resent || state.prompts.active_prompt.is_some() {
        SessionActivity::TurnStarted
    } else if state.evidence.activity_reporter.last_reported() == Some(SessionActivity::TurnFailed)
    {
        state.evidence.activity_reporter.reset_turn();
        SessionActivity::TurnEnded
    } else {
        return Ok(resent);
    };
    state.evidence.report(&state.qualified_handle, activity);
    Ok(resent)
}

pub(super) async fn force_stop_overdue_turn(state: &mut TaskSessionState) {
    if state
        .prompts
        .stop_deadline
        .is_none_or(|deadline| Instant::now() < deadline)
    {
        return;
    }
    state.prompts.stop_deadline = None;
    let prompted = state
        .prompts
        .active_prompt
        .as_ref()
        .is_some_and(|active| active.terminal.is_none());
    let unprompted = !prompted
        && state
            .acp
            .agent
            .client()
            .is_some_and(|client| client.abortable());
    let Some(worktree) = state
        .worktree_path
        .clone()
        .filter(|_| prompted || unprompted)
    else {
        return;
    };
    tracing::warn!(handle = %state.qualified_handle, "turn ignored Stop; restarting the agent");
    let model = state.acp.model.clone();
    let mut events = Vec::new();
    match task_session_spawn::respawn(state, &worktree, &model, true).await {
        Ok(_) => {
            events.extend(unprompted.then(|| SessionServerEvent::TurnEnd {
                stop_reason: Some("cancelled".to_string()),
            }));
            events.push(host_note(
                "The agent didn't stop, so Ajax restarted it.",
                state,
            ));
        }
        Err(error) => events.push(SessionServerEvent::Error {
            message: error.to_string(),
        }),
    }
    let _ = state.append_to_log(events);
    try_dispatch_next_if_idle(state);
}

fn in_flight_prompt(state: &TaskSessionState) -> Option<InFlightPrompt> {
    let entry = state
        .prompts
        .prompt_ledger
        .entries
        .iter()
        .find(|entry| state.holders.0 != 0 && entry.phase == PromptPhase::Dispatching)?;
    let content_blocks: Vec<PromptContentBlockWire> =
        serde_json::from_value(serde_json::Value::Array(entry.content_blocks.clone())).ok()?;
    Some(InFlightPrompt {
        client_message_id: entry.client_message_id.clone(),
        prompt_text: entry.prompt_text.clone(),
        content_blocks,
    })
}

fn phase(state: &TaskSessionState, client_message_id: &str) -> Option<PromptPhase> {
    state
        .prompts
        .prompt_ledger
        .entry(client_message_id)
        .map(|entry| entry.phase)
}

fn host_note(text: &str, state: &mut TaskSessionState) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: "note".to_string(),
        text: text.to_string(),
        content_blocks: Vec::new(),
        item_id: state.stream_normalizer.fresh_item_id(),
        message_id: None,
        at_ms: None,
    }
}

pub(super) async fn resume_queued_after_release(state: &mut TaskSessionState) {
    if state.prompts.queued.is_empty() || state.acp.agent.client().is_some() || state.holders.0 == 0
    {
        return;
    }
    if let Err(error) = revive_child(state).await {
        state.prompts.queued.clear();
        let _ = state.append_to_log(vec![SessionServerEvent::Error {
            message: error.to_string(),
        }]);
    }
}

pub(super) async fn submit_prompt_after_release(
    state: &mut TaskSessionState,
    client_message_id: String,
    text: String,
    content_blocks: Vec<PromptContentBlockWire>,
) -> Result<(), SessionError> {
    if !has_healthy_client(state)
        && adds_new_prompt(state, &client_message_id, &text, &content_blocks)
    {
        revive_child(state).await?;
        try_dispatch_next_if_idle(state);
    }
    submit_prompt(state, client_message_id, text, content_blocks)
}

fn adds_new_prompt(
    state: &TaskSessionState,
    client_message_id: &str,
    text: &str,
    content_blocks: &[PromptContentBlockWire],
) -> bool {
    let entry = state.prompts.prompt_ledger.entry(client_message_id);
    let queued = entry.is_some_and(|entry| entry.phase == PromptPhase::Queued);
    client_message_id.is_empty()
        || (!queued && !(text.trim().is_empty() && content_blocks.is_empty()))
}

async fn revive_child(state: &mut TaskSessionState) -> Result<(), SessionError> {
    let Some(worktree) = state.worktree_path.clone() else {
        return Ok(());
    };
    let holders = state.holders.0;
    let model = state.acp.model.clone();
    let agent = state.agent;
    let resumed = task_session_spawn::acquire(state, &worktree, &model, agent).await;
    state.holders.0 = holders;
    resumed
}

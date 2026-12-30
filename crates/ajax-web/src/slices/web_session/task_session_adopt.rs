use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;

use crate::adapters::session_shim::{self, shim_paths};
use crate::adapters::web_session_acp::{SessionClient, ADOPTED_PROMPT_REQUEST_ID};
use crate::adapters::web_session_store;
use crate::adapters::web_session_store::prompt_ledger::{self as ledger_module, PromptPhase};
use ajax_core::registry::{Registry, SqliteRegistryStore};

use super::normalize::StreamNormalizer;
use super::prompt_queue::ActivePrompt;
use super::shim_adoption::{adoptable, Adoptable};
use super::startup_recovery::interrupted_by_restart_events;
use super::task_session::{agent_client_name, TaskSessionState};
use super::task_session_exit::restore_queued_prompts;
use super::transcript::TranscriptLog;
use super::{SessionError, SessionServerEvent};

pub(crate) fn adoptable_handles(store: &SqliteRegistryStore, state_dir: &Path) -> Vec<String> {
    let Ok(registry) = store.load_tasks_only() else {
        return Vec::new();
    };
    registry
        .list_tasks()
        .into_iter()
        .map(|task| task.qualified_handle())
        .filter(|handle| adoptable(store, state_dir, handle).is_some())
        .collect()
}

pub(super) fn try_adopt(state: &mut TaskSessionState) -> Result<bool, SessionError> {
    let store = state.storage.registry_store();
    let Some(adoptable) = adoptable(&store, &state.storage.state_dir, &state.qualified_handle)
    else {
        return Ok(false);
    };
    if let Err(error) = adopt(state, &adoptable) {
        tracing::warn!(
            handle = %state.qualified_handle,
            %error,
            "live session shim could not be adopted; interrupting its prompt"
        );
        send_shutdown(&state.storage.state_dir, &adoptable.worktree);
        state.prompts.prompt_ledger = ledger_module::try_load(
            &state.storage.registry_store(),
            &state.storage.state_dir,
            &state.qualified_handle,
        )
        .map_err(|error| SessionError::persist(error.to_string()))?;
        state.commit_ledger_with_events(
            |ledger| {
                ledger.mark_interrupted(&adoptable.client_message_id);
            },
            interrupted_by_restart_events(&adoptable.client_message_id),
        )?;
        return Ok(false);
    }
    Ok(true)
}

fn adopt(state: &mut TaskSessionState, adoptable: &Adoptable) -> Result<(), SessionError> {
    let store = state.storage.registry_store();
    let mut stored = web_session_store::try_load::<SessionServerEvent>(
        &store,
        &state.storage.state_dir,
        &state.qualified_handle,
        agent_client_name(state.agent),
    )
    .map_err(|error| SessionError::persist(format!("stored session is unreadable: {error}")))?;
    let session_id = stored
        .acp_session_id
        .clone()
        .filter(|_| stored.harness == agent_client_name(state.agent))
        .ok_or_else(|| SessionError::persist("live session shim has no stored session id"))?;
    let shim_pid = store
        .latest_run_for_task(&state.qualified_handle)
        .map_err(|error| SessionError::persist(format!("run row could not be read: {error}")))?
        .and_then(|run| u32::try_from(run.child?.0).ok())
        .ok_or_else(|| SessionError::persist("live session shim has no recorded pid"))?;
    let Some(handle) = adoptable.worktree.to_str() else {
        return Err(SessionError::protocol("worktree path is not valid UTF-8"));
    };

    let stream = attach_stream(&state.storage.state_dir, handle, adoptable.shim_offset)?;
    let answered = session_shim::answered_requests(&state.storage.state_dir, handle);
    let client = SessionClient::adopt(
        state.agent,
        stream,
        shim_pid,
        session_id,
        answered,
        &stored.model,
    )
    .map_err(SessionError::protocol)?;

    let after_cursor = web_session_store::try_events_after::<SessionServerEvent>(
        &store,
        &state.qualified_handle,
        adoptable.transcript_cursor,
    )
    .map_err(|error| SessionError::persist(format!("transcript could not be read: {error}")))?;
    let Some(through_cursor) = stored.events.len().checked_sub(after_cursor.len()) else {
        return Err(SessionError::persist("transcript changed while adopting"));
    };
    stored.events.truncate(through_cursor);
    let kept: Vec<_> = after_cursor.into_iter().filter(outlives_rollback).collect();

    let ledger = ledger_module::try_load(&store, &state.storage.state_dir, &state.qualified_handle)
        .map_err(|error| SessionError::persist(error.to_string()))?;
    let queued = ledger
        .entries
        .iter()
        .filter(|entry| entry.phase == PromptPhase::Queued);
    restore_queued_prompts(state, queued.cloned().collect())?;

    state.acp.agent.install(client);
    state
        .record_child_identity()
        .and_then(|()| {
            web_session_store::try_replace_events_after(
                &store,
                &state.storage.state_dir,
                &state.qualified_handle,
                agent_client_name(state.agent),
                adoptable.transcript_cursor,
                &kept,
            )
            .map_err(|error| {
                SessionError::persist(format!("transcript could not be rolled back: {error}"))
            })
        })
        .inspect_err(|_| {
            let _ = state.acp.agent.take_client();
        })?;
    stored.events.extend(kept);
    state.log = TranscriptLog::from_events(stored.events, stored.dropped);
    state.evidence.transcript_corruption =
        web_session_store::corruption_warning(stored.corrupt_lines);
    state.stream_normalizer = StreamNormalizer::seeded_from(&state.log.events);

    state.prompts.prompt_ledger = ledger;
    state.prompts.ledger_unusable = None;
    state.prompts.active_prompt = Some(ActivePrompt::new(
        ADOPTED_PROMPT_REQUEST_ID,
        Some(adoptable.client_message_id.clone()),
    ));
    state.mark_stored_loaded();
    state.mark_agent_live();
    Ok(())
}

fn outlives_rollback(event: &SessionServerEvent) -> bool {
    match event {
        SessionServerEvent::Message { role, .. } => role == "user",
        SessionServerEvent::PromptAccepted { .. }
        | SessionServerEvent::PermissionResolved { .. }
        | SessionServerEvent::ElicitationResolved { .. } => true,
        _ => false,
    }
}

#[cfg(test)]
pub(crate) static REFUSED_ATTACH_FOR_TEST: std::sync::Mutex<Vec<String>> =
    std::sync::Mutex::new(Vec::new());

fn attach_stream(
    state_dir: &Path,
    handle: &str,
    shim_offset: u64,
) -> Result<UnixStream, SessionError> {
    #[cfg(test)]
    if REFUSED_ATTACH_FOR_TEST
        .lock()
        .expect("refusal list lock")
        .iter()
        .any(|refused| refused == handle)
    {
        return Err(SessionError::protocol(
            "session shim is unreachable: refused by test",
        ));
    }
    let mut stream = UnixStream::connect(shim_paths(state_dir, handle).socket)
        .map_err(|error| SessionError::protocol(format!("session shim is unreachable: {error}")))?;
    stream
        .write_all(format!("REPLAY {shim_offset}\n").as_bytes())
        .map_err(|error| SessionError::protocol(format!("session shim replay failed: {error}")))?;
    Ok(stream)
}

fn send_shutdown(state_dir: &Path, worktree: &Path) {
    let Some(handle) = worktree.to_str() else {
        return;
    };
    if let Ok(mut stream) = UnixStream::connect(shim_paths(state_dir, handle).socket) {
        let _ = stream.write_all(b"REPLAY 0\nSHUTDOWN\n");
    }
}

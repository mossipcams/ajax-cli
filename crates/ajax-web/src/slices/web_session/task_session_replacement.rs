use super::task_session::{agent_client_name, TaskSessionState};
use super::task_session_exit::{
    has_healthy_client, recover_prompt_ledger, try_dispatch_next_if_idle,
};
use super::transcript::{already_noted, context_reset_needed, context_reset_note};
use super::{SessionError, SessionServerEvent};
use crate::adapters::web_session_acp::{
    descriptors_from_neutral, persisted_model_id, SessionClient, SessionSpawnReport,
};
use crate::adapters::web_session_store;
use crate::adapters::web_session_store::prompt_ledger::PromptPhase;
use ajax_core::models::AgentClient;

pub(super) fn meta_model_for_persist(report: &SessionSpawnReport, operator_model: &str) -> String {
    meta_model_from_config_options(report.config_options.as_deref(), operator_model)
}

pub(super) fn meta_model_from_config_options(
    config_options: Option<&[crate::adapters::web_session_acp::NeutralConfigOption]>,
    operator_model: &str,
) -> String {
    if let Some(options) = config_options {
        if let Ok(pipe) = persisted_model_id(options) {
            return pipe;
        }
    }
    operator_model.trim().to_string()
}

fn apply_spawn_capabilities(state: &mut TaskSessionState, report: &SessionSpawnReport) {
    state.acp.clear_available_commands();
    state.acp.restore_advertised = report.restore_advertised;
    if let Some(options) = report.config_options.as_deref() {
        state.acp.session_config_options = Some(descriptors_from_neutral(options));
    }
    state.acp.session_prompt_capabilities = Some(report.prompt_capabilities.clone());
}

pub(super) fn discard_staged_client(mut client: SessionClient) {
    if !client.host_exited() {
        let _ = client.cancel();
    }
    let _ = client.shutdown();
}

fn discard_unsaved_client(state: &mut TaskSessionState) {
    if let Some(client) = state.acp.agent.take_client() {
        discard_staged_client(client);
    }
}

fn nothing_reached_agent(state: &TaskSessionState) -> bool {
    state.log.events.iter().all(|event| match event {
        SessionServerEvent::Error { .. } => true,
        SessionServerEvent::Message { role, item_id, .. } if role == "user" => {
            item_id.strip_prefix("u:").is_some_and(|id| {
                state
                    .prompts
                    .prompt_ledger
                    .entry(id)
                    .is_some_and(|entry| entry.phase == PromptPhase::Queued)
            })
        }
        _ => false,
    })
}

fn finalize_client_metadata(
    state: &mut TaskSessionState,
    session_id: &str,
    report: &SessionSpawnReport,
    model: &str,
    bump_generation: bool,
) -> Result<(), SessionError> {
    let defer_session_id = !report.resumed && state.agent == AgentClient::Claude;
    web_session_store::try_save_meta(
        &state.storage.registry_store(),
        &state.storage.state_dir,
        &state.qualified_handle,
        agent_client_name(state.agent),
        (!defer_session_id).then_some(session_id),
        &meta_model_for_persist(report, model),
    )
    .map_err(|error| SessionError::persist(format!("session id could not be saved: {error}")))?;
    state.acp.session_id_unsaved = defer_session_id;
    let note = context_reset_note();
    if context_reset_needed(report.resumed, &state.log)
        && !nothing_reached_agent(state)
        && !already_noted(&state.log, &note)
    {
        let _ = state.append_to_log(vec![note]);
    }
    state.acp.model = model.to_string();
    state.acp.applied_model = report.applied_model.clone();
    apply_spawn_capabilities(state, report);
    if let Some(error) = &report.model_apply_error {
        let _ = state.append_to_log(vec![SessionServerEvent::Error {
            message: error.clone(),
        }]);
    }
    if bump_generation {
        state.generation = state.generation.saturating_add(1);
    }
    state.acp.agent.mark_live();
    state.prompts.child_exit_reconciled = false;
    Ok(())
}

pub(super) fn install_replaced_client(
    state: &mut TaskSessionState,
    new_client: SessionClient,
    report: &SessionSpawnReport,
    model: &str,
) -> Result<(), SessionError> {
    state.acp.agent.install(new_client);
    if let Err(error) = state.record_child_identity() {
        if let Some(client) = state.acp.agent.take_client() {
            discard_staged_client(client);
        }
        return Err(error);
    }
    match recover_prompt_ledger(state) {
        Ok(()) => {
            let session_id = state
                .acp
                .agent
                .client()
                .expect("staged replacement client")
                .session_id()
                .to_string();
            if let Err(error) = finalize_client_metadata(state, &session_id, report, model, true) {
                discard_unsaved_client(state);
                return Err(error);
            }
            try_dispatch_next_if_idle(state);
            Ok(())
        }
        Err(error) => {
            if let Some(client) = state.acp.agent.take_client() {
                discard_staged_client(client);
            }
            Err(error)
        }
    }
}

pub(super) fn finish_first_acquire(
    state: &mut TaskSessionState,
    report: &SessionSpawnReport,
    model: &str,
) -> Result<(), SessionError> {
    let session_id = state
        .acp
        .agent
        .client()
        .expect("acquired client")
        .session_id()
        .to_string();
    if let Err(error) = finalize_client_metadata(state, &session_id, report, model, false) {
        discard_unsaved_client(state);
        return Err(error);
    }
    state.reset_holders_to_one();
    try_dispatch_next_if_idle(state);
    debug_assert!(has_healthy_client(state));
    Ok(())
}

use super::catalog::parse_session_new_catalog;
use super::config_options::{
    apply_steps_needing_send, build_set_config_request, config_value_text, is_unspecified_model,
    model_config_advertised, model_option, pin_satisfied, read_model_applied,
    replace_config_options, step_matches_current, sync_session_result_config_options,
    validate_config_change, ConfigApplyStep,
};

pub fn desired_pin_to_apply_steps(
    options: &[SessionConfigOption],
    desired: &str,
    model_pins_at_spawn: bool,
) -> Result<Vec<ConfigApplyStep>, String> {
    super::config_options::map_pin_to_apply_steps(options, desired, model_pins_at_spawn)
}
use agent_client_protocol::v1::schema::SessionConfigOptionValue;
use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigValueId, SetSessionConfigOptionResponse,
};
use agent_client_protocol::{v1::ConnectionTo, Agent};
use serde_json::Value;

use super::client::HANDSHAKE_TIMEOUT;

pub struct ApplyModelOutcome<O = SessionConfigOption> {
    pub applied_model: String,
    pub config_options: Option<Vec<O>>,
    pub error: Option<String>,
}

impl ApplyModelOutcome {
    pub fn into_neutral(self) -> ApplyModelOutcome<super::NeutralConfigOption> {
        ApplyModelOutcome {
            applied_model: self.applied_model,
            config_options: self.config_options.as_deref().map(super::neutral_options),
            error: self.error,
        }
    }
}

fn outcome(
    applied_model: String,
    config_options: Option<Vec<SessionConfigOption>>,
    error: Option<String>,
) -> ApplyModelOutcome {
    ApplyModelOutcome {
        applied_model,
        config_options,
        error,
    }
}

pub async fn apply_config_option(
    connection: &ConnectionTo<Agent>,
    session_id: &str,
    config_id: &str,
    value: SessionConfigOptionValue,
    config_options: Option<&[SessionConfigOption]>,
) -> ApplyModelOutcome {
    let mut stored = config_options.map(|options| options.to_vec());
    let applied = read_applied_model(&Value::Null, stored.as_deref());
    let step = ConfigApplyStep {
        config_id: config_id.to_string(),
        value,
    };
    let options = stored.as_deref().unwrap_or(&[]);
    if let Err(error) = validate_config_change(options, config_id, &step.value) {
        return outcome(applied, stored, Some(error));
    }
    if step_matches_current(options, &step) {
        return outcome(applied, stored, None);
    }
    let steps = std::slice::from_ref(&step);
    match apply_in_band(connection, session_id, steps, &mut stored).await {
        Ok(next) => outcome(next, stored, None),
        Err(error) => {
            let error = format!("config option {config_id} was refused — {error}");
            outcome(applied, stored, Some(error))
        }
    }
}

pub async fn apply_session_config_option(
    connection: &ConnectionTo<Agent>,
    session_id: &str,
    config_id: &str,
    value: SessionConfigOptionValue,
    config_options: Option<&[SessionConfigOption]>,
) -> ApplyModelOutcome {
    let step = ConfigApplyStep {
        config_id: config_id.to_string(),
        value: value.clone(),
    };
    let mut result =
        apply_config_option(connection, session_id, config_id, value, config_options).await;
    if result.error.is_none()
        && !apply_steps_needing_send(
            result.config_options.as_deref().unwrap_or(&[]),
            std::slice::from_ref(&step),
        )
        .is_empty()
    {
        result.error = Some(unconfirmed_change_error(
            config_id,
            &config_value_text(&step.value),
            &result.applied_model,
        ));
    }
    result
}

fn unconfirmed_change_error(config_id: &str, requested: &str, applied: &str) -> String {
    if config_id != "model" {
        return format!("config option {config_id} was not applied by the harness");
    }
    if applied.is_empty() {
        format!("session model {requested} could not be verified — harness did not report an applied model")
    } else {
        format!("session model {requested} was refused — harness is running {applied}")
    }
}

pub fn operator_pin_satisfied(
    operator_pin: &str,
    applied_model: &str,
    model_pins_at_spawn: bool,
) -> bool {
    if is_unspecified_model(Some(operator_pin)) {
        if !model_pins_at_spawn {
            return true;
        }
        return ajax_core::adapters::cursor_unspecified_spawn_satisfied(applied_model);
    }
    if let (Some(desired), Some(applied)) = (
        ajax_core::adapters::parse_cursor_model_intent(operator_pin),
        ajax_core::adapters::parse_cursor_model_intent(applied_model),
    ) {
        if model_pins_at_spawn {
            return ajax_core::adapters::cursor_model_intents_match(&desired, &applied);
        }
    }
    operator_pin.trim() == applied_model.trim()
}

pub fn read_applied_model(
    session_result: &Value,
    config_options: Option<&[SessionConfigOption]>,
) -> String {
    read_model_applied(config_options).unwrap_or_else(|| {
        parse_session_new_catalog(session_result)
            .default_model
            .unwrap_or_default()
    })
}

async fn set_config_option(
    connection: &ConnectionTo<Agent>,
    session_id: &str,
    step: &ConfigApplyStep,
) -> Result<SetSessionConfigOptionResponse, String> {
    let config_id = step.config_id.clone();
    let request = build_set_config_request(session_id, &config_id, step.value.clone());
    tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        connection.send_request(request).block_task(),
    )
    .await
    .map_err(|_| format!("session/set_config_option {config_id} timed out"))?
    .map_err(|error| format!("session/set_config_option {config_id} failed: {error}"))
}

async fn apply_in_band(
    connection: &ConnectionTo<Agent>,
    session_id: &str,
    steps: &[ConfigApplyStep],
    stored: &mut Option<Vec<SessionConfigOption>>,
) -> Result<String, String> {
    let mut latest = stored.clone().unwrap_or_default();
    const MAX_ROUNDS: usize = 8;
    for _ in 0..MAX_ROUNDS {
        let pending = apply_steps_needing_send(&latest, steps);
        if pending.is_empty() {
            break;
        }
        for step in &pending {
            let response = set_config_option(connection, session_id, step).await?;
            latest = response.config_options;
        }
    }
    let applied = read_model_applied(Some(&latest)).unwrap_or_default();
    replace_config_options(stored, latest);
    Ok(applied)
}

async fn unspecified_pin(
    connection: &ConnectionTo<Agent>,
    session_id: &str,
    mut stored: Option<Vec<SessionConfigOption>>,
    mut applied: String,
    model_pins_at_spawn: bool,
) -> ApplyModelOutcome {
    if !model_pins_at_spawn || pin_satisfied(stored.as_deref(), "", model_pins_at_spawn) {
        return outcome(applied, stored, None);
    }
    if model_config_advertised(stored.as_deref()) {
        let options = stored.as_deref().unwrap_or(&[]);
        let steps = match desired_pin_to_apply_steps(options, "", model_pins_at_spawn) {
            Ok(steps) => steps,
            Err(error) => return outcome(applied, stored, Some(error)),
        };
        if !apply_steps_needing_send(options, &steps).is_empty() {
            match apply_in_band(connection, session_id, &steps, &mut stored).await {
                Ok(next) => applied = next,
                Err(error) => {
                    let error = format!(
                        "session model defaulted to {applied} — could not clear Fast: {error}"
                    );
                    return outcome(applied, stored, Some(error));
                }
            }
        }
    }
    if pin_satisfied(stored.as_deref(), "", model_pins_at_spawn) {
        return outcome(applied, stored, None);
    }
    let error = format!("session model defaulted to {applied} — Ajax expects non-Fast default");
    outcome(applied, stored, Some(error))
}

pub async fn apply_model_pin(
    connection: &ConnectionTo<Agent>,
    session_id: &str,
    session_result: &Value,
    config_options: Option<&[SessionConfigOption]>,
    desired_model: Option<&str>,
    model_pins_at_spawn: bool,
) -> ApplyModelOutcome {
    let mut stored = config_options.map(|options| options.to_vec());
    let mut applied = read_applied_model(session_result, stored.as_deref());
    if is_unspecified_model(desired_model) {
        return unspecified_pin(connection, session_id, stored, applied, model_pins_at_spawn).await;
    }

    let raw = desired_model.unwrap_or_default().trim();
    if pin_satisfied(stored.as_deref(), raw, model_pins_at_spawn) {
        return outcome(applied, stored, None);
    }

    if !model_config_advertised(stored.as_deref()) {
        let error = format!(
            "session model {raw} could not be verified — harness did not advertise model controls"
        );
        return outcome(applied, stored, Some(error));
    }

    if !model_pins_at_spawn {
        if let (Some(selection), Some(model)) = (
            ajax_core::adapters::parse_model_selection(raw),
            model_option(stored.as_deref().unwrap_or(&[])),
        ) {
            if !selection.options.is_empty() && applied != selection.model {
                let result = apply_config_option(
                    connection,
                    session_id,
                    model.id.0.as_ref(),
                    SessionConfigOptionValue::value_id(selection.model.clone()),
                    stored.as_deref(),
                )
                .await;
                applied = result.applied_model;
                stored = result.config_options;
                if result.error.is_some() || applied != selection.model {
                    let error = result
                        .error
                        .unwrap_or_else(|| format!("harness is running {applied}"));
                    let error = format!("session model {raw} was refused — {error}");
                    return outcome(applied, stored, Some(error));
                }
            }
        }
    }

    let options = stored.as_deref().unwrap_or(&[]);
    let steps = match desired_pin_to_apply_steps(options, raw, model_pins_at_spawn) {
        Ok(steps) => steps,
        Err(error) if error.contains("invalid") => return outcome(applied, stored, Some(error)),
        Err(error) => {
            let error = format!("session model {raw} was refused — {error}");
            return outcome(applied, stored, Some(error));
        }
    };

    if apply_steps_needing_send(options, &steps).is_empty() {
        return outcome(applied, stored, None);
    }

    match apply_in_band(connection, session_id, &steps, &mut stored).await {
        Ok(next) => applied = next,
        Err(error) => {
            let error = format!("session model {raw} was refused — {error}");
            return outcome(applied, stored, Some(error));
        }
    }

    if pin_satisfied(stored.as_deref(), raw, model_pins_at_spawn) {
        return outcome(applied, stored, None);
    }
    let error = unconfirmed_change_error("model", raw, &applied);
    outcome(applied, stored, Some(error))
}

pub(super) fn sync_live_model_config(
    session_result: &mut Value,
    config_options: &mut [SessionConfigOption],
    applied_model: &str,
) {
    if applied_model.is_empty() {
        return;
    }
    if let Some(option) = config_options
        .iter_mut()
        .find(|option| model_option(std::slice::from_ref(option)).is_some())
    {
        if let SessionConfigKind::Select(select) = &mut option.kind {
            select.current_value = SessionConfigValueId::from(applied_model.to_string());
        }
    }
    sync_session_result_config_options(session_result, config_options);
}

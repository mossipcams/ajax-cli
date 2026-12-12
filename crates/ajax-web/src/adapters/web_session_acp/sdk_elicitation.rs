use super::client::AcpClientEvent;
use agent_client_protocol::v1::Responder;
use agent_client_protocol::{
    v1::schema::{
        CreateElicitationRequest, CreateElicitationResponse, ElicitationAcceptAction,
        ElicitationAction, ElicitationContentValue, ElicitationFormCapabilities,
        ElicitationFormMode, ElicitationMode, ElicitationPropertySchema, ElicitationSchema,
    },
    Error,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{mpsc::Sender, Arc, Mutex},
};

pub(super) struct PendingElicitation {
    responder: Responder<CreateElicitationResponse>,
}

pub(super) type PendingElicitations = Arc<Mutex<HashMap<String, PendingElicitation>>>;

pub(super) fn advertised_elicitation_capabilities(
) -> agent_client_protocol::v1::schema::ElicitationCapabilities {
    agent_client_protocol::v1::schema::ElicitationCapabilities::new()
        .form(ElicitationFormCapabilities::new())
}

pub(super) fn handle_create_elicitation(
    request: CreateElicitationRequest,
    responder: Responder<CreateElicitationResponse>,
    pending: &PendingElicitations,
    events: &Sender<AcpClientEvent>,
) -> Result<(), Error> {
    let request_id = responder.id().to_string();
    match request.mode.clone() {
        ElicitationMode::Form(form) => {
            let schema = form_schema_json(&form)?;
            let mut pending = pending.lock().unwrap();
            pending.insert(request_id.clone(), PendingElicitation { responder });
            let _ = events.send(AcpClientEvent::ElicitationRequest {
                request_id,
                message: request.message,
                schema,
            });
            Ok(())
        }
        ElicitationMode::Url(_) => {
            Err(Error::invalid_params().data("URL elicitation is not advertised"))
        }
        ElicitationMode::Other(other) => {
            Err(Error::invalid_params()
                .data(format!("unsupported elicitation mode: {}", other.mode)))
        }
        _ => Err(Error::invalid_params().data("unsupported elicitation mode")),
    }
}

fn form_schema_json(form: &ElicitationFormMode) -> Result<Value, Error> {
    if schema_collects_secrets(&form.requested_schema) {
        return Err(Error::invalid_params()
            .data("form elicitation must not collect secrets, passwords, or tokens"));
    }
    serde_json::to_value(&form.requested_schema)
        .map_err(|error| Error::internal_error().data(error.to_string()))
}

fn schema_collects_secrets(schema: &ElicitationSchema) -> bool {
    schema.properties.iter().any(|(name, property)| {
        forbidden_field_name(name)
            || match property {
                ElicitationPropertySchema::Other(other) => other.type_.contains("password"),
                ElicitationPropertySchema::String(_)
                | ElicitationPropertySchema::Number(_)
                | ElicitationPropertySchema::Integer(_)
                | ElicitationPropertySchema::Boolean(_)
                | ElicitationPropertySchema::Array(_) => false,
                _ => true,
            }
    })
}

fn forbidden_field_name(name: &str) -> bool {
    let normalized = name.trim().to_ascii_lowercase().replace(['-', '_'], "");
    ["password", "secret", "token", "apikey", "authcode", "otp"]
        .iter()
        .any(|needle| normalized.contains(needle))
}

pub(super) fn respond_elicitation(
    pending: &PendingElicitations,
    request_id: &str,
    action: ElicitationAction,
) -> Result<(), String> {
    let item = pending.lock().unwrap().remove(request_id);
    item.ok_or_else(|| "ACP elicitation request is no longer pending".to_string())?
        .responder
        .respond(CreateElicitationResponse::new(action))
        .map_err(|error| error.to_string())
}

pub(super) fn cancel_elicitations(pending: &PendingElicitations) -> Vec<String> {
    let drained: Vec<_> = pending.lock().unwrap().drain().collect();
    drained
        .into_iter()
        .map(|(request_id, item)| {
            let _ = item
                .responder
                .respond(CreateElicitationResponse::new(ElicitationAction::Cancel));
            request_id
        })
        .collect()
}

fn wire_content_from_json(
    content: &Value,
) -> Result<BTreeMap<String, ElicitationContentValue>, String> {
    content
        .as_object()
        .ok_or_else(|| "elicitation content must be an object".to_string())?
        .iter()
        .map(|(key, value)| Ok((key.clone(), json_to_content_value(value)?)))
        .collect()
}

pub(crate) fn action_from_wire(
    action: &str,
    content: Option<&serde_json::Value>,
) -> Result<ElicitationAction, String> {
    match action {
        "accept" => {
            let payload = content.ok_or_else(|| {
                "elicitation accept requires content matching the requested schema".to_string()
            })?;
            Ok(ElicitationAction::Accept(
                ElicitationAcceptAction::new().content(wire_content_from_json(payload)?),
            ))
        }
        "decline" => Ok(ElicitationAction::Decline),
        "cancel" => Ok(ElicitationAction::Cancel),
        other => Err(format!("unsupported elicitation action: {other}")),
    }
}

fn json_to_content_value(value: &Value) -> Result<ElicitationContentValue, String> {
    match value {
        Value::String(text) => Ok(ElicitationContentValue::String(text.clone())),
        Value::Bool(flag) => Ok(ElicitationContentValue::Boolean(*flag)),
        Value::Number(number) => number
            .as_i64()
            .map(ElicitationContentValue::Integer)
            .or_else(|| number.as_f64().map(ElicitationContentValue::Number))
            .ok_or_else(|| "unsupported numeric elicitation value".to_string()),
        Value::Array(items) => items
            .iter()
            .map(|item| item.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| "elicitation array values must be strings".to_string())
            .map(ElicitationContentValue::StringArray),
        _ => Err("unsupported elicitation content value".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::ElicitationSessionScope;

    #[test]
    fn rejects_secret_field_names_in_form_schema() {
        let schema = ElicitationSchema::new().string("api_token", true);
        assert!(schema_collects_secrets(&schema));
    }

    #[test]
    fn accepts_plain_form_schema() {
        let schema = ElicitationSchema::new()
            .string("name", true)
            .boolean("confirmed", false);
        assert!(!schema_collects_secrets(&schema));
    }

    #[test]
    fn url_mode_is_not_advertised_in_capabilities() {
        let caps = advertised_elicitation_capabilities();
        assert!(caps.form.is_some());
        assert!(caps.url.is_none());
    }

    #[test]
    fn wire_content_round_trips_json_object() {
        let content = serde_json::json!({
            "name": "Ada",
            "rating": 4.5,
            "confirmed": true,
            "tags": ["a", "b"]
        });
        let mapped = wire_content_from_json(&content).expect("content");
        assert_eq!(
            mapped.get("name"),
            Some(&ElicitationContentValue::String("Ada".into()))
        );
        assert!(matches!(
            mapped.get("rating"),
            Some(ElicitationContentValue::Number(_))
        ));
        assert_eq!(
            mapped.get("confirmed"),
            Some(&ElicitationContentValue::Boolean(true))
        );
        assert!(matches!(
            mapped.get("tags"),
            Some(ElicitationContentValue::StringArray(_))
        ));
    }

    #[test]
    fn form_mode_schema_serializes_for_browser_wire() {
        let form = ElicitationFormMode::new(
            ElicitationSessionScope::new("sess-1"),
            ElicitationSchema::new()
                .string("choice", true)
                .number("count", 1.0, 10.0, false),
        );
        let value = serde_json::to_value(&form.requested_schema).expect("schema");
        assert!(value.get("properties").is_some());
    }
}

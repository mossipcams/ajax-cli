use super::client::AcpStdioClient;
use ajax_core::models::AgentClient;
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentOptionGroup {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub current: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentModelCatalog {
    pub models: Vec<(String, String)>,
    pub default_model: Option<String>,
    pub reasoning: Option<AgentOptionGroup>,
}

impl AgentModelCatalog {
    fn empty() -> Self {
        Self {
            models: Vec::new(),
            default_model: None,
            reasoning: None,
        }
    }
}

type ModelOptions = Vec<(String, String)>;

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn option_pairs(entries: &[Value], id_key: &str) -> ModelOptions {
    entries
        .iter()
        .filter_map(|entry| {
            let id = str_field(entry, id_key)?;
            let label = str_field(entry, "name").unwrap_or(id);
            Some((id.to_string(), label.to_string()))
        })
        .collect()
}

fn option_group(option: &Value) -> Option<AgentOptionGroup> {
    let options = option_pairs(option.get("options").and_then(Value::as_array)?, "value");
    if options.is_empty() {
        return None;
    }
    Some(AgentOptionGroup {
        id: str_field(option, "id")?.to_string(),
        label: str_field(option, "name").unwrap_or("Reasoning").to_string(),
        options,
        current: str_field(option, "currentValue").map(str::to_string),
    })
}

fn config_option_in<'a>(result: &'a Value, category: &str) -> Option<&'a Value> {
    let options = result.get("configOptions").and_then(Value::as_array)?;
    let by = |key: &str| options.iter().find(|o| str_field(o, key) == Some(category));
    by("category").or_else(|| by("id"))
}

pub fn read_agent_model_catalog(agent: AgentClient, cwd: &Path) -> AgentModelCatalog {
    match super::session_client::transport_for(agent) {
        ajax_core::adapters::HarnessTransport::CursorSdk => AgentModelCatalog::empty(),
        ajax_core::adapters::HarnessTransport::ClaudeSdk => read_claude_sdk_catalog(cwd),
        ajax_core::adapters::HarnessTransport::PiRpc => read_pi_rpc_catalog(cwd),
        ajax_core::adapters::HarnessTransport::Acp => AcpStdioClient::spawn(agent, cwd, None, None)
            .map(|(client, _report)| parse_session_new_catalog(client.session_new_result()))
            .unwrap_or_else(|_| AgentModelCatalog::empty()),
    }
}

pub fn read_cursor_sdk_catalog(cwd: &Path) -> Vec<super::cursor_sdk_client::CursorCatalogModel> {
    let Ok((program, extra_args)) = super::cursor_sdk_spawn::cursor_launch(cwd) else {
        return Vec::new();
    };
    let Ok(client) = super::cursor_sdk_client::CursorSdkClient::spawn(
        &program,
        &extra_args,
        cwd,
        None,
        None,
        super::client::HANDSHAKE_TIMEOUT,
    ) else {
        return Vec::new();
    };
    let models = client.model_catalog();
    client.core().shutdown();
    models
}

pub fn read_cursor_catalog_if_sdk(
    cwd: &Path,
) -> Option<Vec<super::cursor_sdk_client::CursorCatalogModel>> {
    if super::session_client::transport_for(AgentClient::Cursor)
        != ajax_core::adapters::HarnessTransport::CursorSdk
    {
        return None;
    }
    let models = read_cursor_sdk_catalog(cwd);
    (!models.is_empty()).then_some(models)
}

pub fn read_pi_rpc_catalog(cwd: &Path) -> AgentModelCatalog {
    let Ok((program, extra_args)) = super::session_client::pi_program_and_args(cwd) else {
        return AgentModelCatalog::empty();
    };
    let Ok(client) = super::pi_rpc_client::PiRpcClient::spawn(
        &program,
        &extra_args,
        cwd,
        None,
        super::client::HANDSHAKE_TIMEOUT,
    ) else {
        return AgentModelCatalog::empty();
    };
    let options = client.config_options();
    client.core().shutdown();
    catalog_from_neutral(&options)
}

pub(super) fn catalog_from_neutral(options: &[super::NeutralConfigOption]) -> AgentModelCatalog {
    let reasoning = neutral_group(
        options,
        &super::NeutralConfigCategory::ThoughtLevel,
        "thought_level",
    );
    let model = neutral_group(options, &super::NeutralConfigCategory::Model, "model");
    let (models, default_model) =
        model.map_or((Vec::new(), None), |group| (group.options, group.current));
    AgentModelCatalog {
        models,
        default_model,
        reasoning,
    }
}

fn neutral_group(
    options: &[super::NeutralConfigOption],
    category: &super::NeutralConfigCategory,
    fallback_id: &str,
) -> Option<AgentOptionGroup> {
    let option = options
        .iter()
        .find(|option| option.category.as_ref() == Some(category))
        .or_else(|| options.iter().find(|option| option.id == fallback_id))?;
    let super::NeutralConfigKind::Select {
        current_value,
        choices,
    } = &option.kind
    else {
        return None;
    };
    if choices.is_empty() {
        return None;
    }
    Some(AgentOptionGroup {
        id: option.id.clone(),
        label: option.name.clone(),
        options: choices
            .iter()
            .map(|choice| (choice.value.clone(), choice.name.clone()))
            .collect(),
        current: Some(current_value.clone()),
    })
}

pub fn read_claude_sdk_catalog(cwd: &Path) -> AgentModelCatalog {
    let Ok((program, extra_args)) = super::claude_sdk_spawn::claude_launch(cwd) else {
        return AgentModelCatalog::empty();
    };
    let Ok(client) = super::claude_sdk_client::ClaudeSdkClient::spawn(
        &program,
        &extra_args,
        cwd,
        None,
        None,
        super::client::HANDSHAKE_TIMEOUT,
    ) else {
        return AgentModelCatalog::empty();
    };
    let options = client.config_options();
    client.core().shutdown();
    catalog_from_neutral(&options)
}

fn available_models(result: &Value) -> Option<(ModelOptions, Option<String>)> {
    let models = result.get("models")?;
    let entries = models.get("availableModels").and_then(Value::as_array)?;
    let available = option_pairs(entries, "modelId");
    if available.is_empty() {
        return None;
    }
    let default_model = str_field(models, "currentModelId").map(str::to_string);
    Some((available, default_model))
}

pub fn parse_session_new_catalog(result: &Value) -> AgentModelCatalog {
    let reasoning = config_option_in(result, "thought_level").and_then(option_group);
    let (models, default_model) = config_option_in(result, "model")
        .and_then(option_group)
        .map(|group| (group.options, group.current))
        .or_else(|| available_models(result))
        .unwrap_or_default();
    AgentModelCatalog {
        models,
        default_model,
        reasoning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_codex_available_models_shape() {
        let catalog = parse_session_new_catalog(&json!({
            "sessionId": "s1",
            "models": {
                "currentModelId": "gpt-5.6-sol[medium]",
                "availableModels": [
                    { "modelId": "gpt-5.6-sol[low]", "name": "GPT-5.6-Sol (low)" },
                    { "modelId": "gpt-5.6-sol[medium]", "name": "GPT-5.6-Sol (medium)" }
                ]
            }
        }));

        assert_eq!(
            catalog.models,
            vec![
                (
                    "gpt-5.6-sol[low]".to_string(),
                    "GPT-5.6-Sol (low)".to_string()
                ),
                (
                    "gpt-5.6-sol[medium]".to_string(),
                    "GPT-5.6-Sol (medium)".to_string()
                ),
            ]
        );
        assert_eq!(
            catalog.default_model.as_deref(),
            Some("gpt-5.6-sol[medium]")
        );
    }

    #[test]
    fn reads_config_options_shape_used_by_claude_and_pi() {
        let catalog = parse_session_new_catalog(&json!({
            "sessionId": "s1",
            "configOptions": [
                { "id": "mode", "options": [{ "value": "plan", "name": "Plan" }] },
                {
                    "id": "model",
                    "currentValue": "opencode-go/kimi-k3",
                    "options": [
                        { "value": "opencode-go/kimi-k3", "name": "Kimi K3" },
                        { "value": "opencode-go/glm-5.2", "name": "GLM-5.2" }
                    ]
                }
            ]
        }));

        assert_eq!(
            catalog.models,
            vec![
                ("opencode-go/kimi-k3".to_string(), "Kimi K3".to_string()),
                ("opencode-go/glm-5.2".to_string(), "GLM-5.2".to_string()),
            ]
        );
        assert_eq!(
            catalog.default_model.as_deref(),
            Some("opencode-go/kimi-k3")
        );
    }

    #[test]
    fn reads_the_reasoning_level_as_its_own_group() {
        let catalog = parse_session_new_catalog(&json!({
            "sessionId": "s1",
            "configOptions": [
                {
                    "id": "model",
                    "category": "model",
                    "currentValue": "opus",
                    "options": [
                        { "value": "opus", "name": "Opus" },
                        { "value": "haiku", "name": "Haiku" }
                    ]
                },
                {
                    "id": "effort",
                    "category": "thought_level",
                    "name": "Effort",
                    "currentValue": "high",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "high", "name": "High" }
                    ]
                }
            ]
        }));

        let reasoning = catalog.reasoning.expect("reasoning group");
        assert_eq!(reasoning.id, "effort");
        assert_eq!(reasoning.label, "Effort");
        assert_eq!(reasoning.current.as_deref(), Some("high"));
        assert_eq!(
            reasoning.options,
            vec![
                ("low".to_string(), "Low".to_string()),
                ("high".to_string(), "High".to_string()),
            ]
        );
        assert_eq!(catalog.default_model.as_deref(), Some("opus"));
    }

    #[test]
    fn a_harness_that_advertises_nothing_yields_an_empty_catalog() {
        let catalog = parse_session_new_catalog(&json!({ "sessionId": "s1" }));
        assert!(catalog.models.is_empty());
        assert!(catalog.default_model.is_none());
    }
}

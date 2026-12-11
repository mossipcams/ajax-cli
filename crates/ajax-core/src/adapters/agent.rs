use super::command::CommandSpec;
use crate::models::AgentClient;

pub const CURSOR_DEFAULT_MODEL: &str = "cursor-grok-4.6-high";

pub const CURSOR_DEFAULT_SPAWN_MODEL: &str = "grok-4.6";

pub const PI_DEFAULT_MODEL: &str = "local/swift-1.5-qwen-3.8-27b";

const CURSOR_EFFORT_SUFFIXES: [&str; 6] = ["xhigh", "high", "medium", "low", "none", "max"];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CursorModelIntent {
    pub base: String,
    pub effort: Option<String>,
    pub fast: Option<bool>,
    pub thinking: Option<bool>,
}

pub fn parse_cursor_model_intent(raw: &str) -> Option<CursorModelIntent> {
    let raw = raw.trim();
    if raw.is_empty() || raw == "auto" {
        return None;
    }
    if raw.contains('|') {
        let selection = parse_model_selection(raw)?;
        return Some(intent_from_options(selection.model, selection.options));
    }
    if let Some((base, bracket)) = raw.split_once('[') {
        let bracket = bracket.strip_suffix(']')?;
        let options = bracket
            .split(',')
            .map(|part| {
                let (key, value) = part.split_once('=')?;
                Some((key.trim().to_string(), value.trim().to_string()))
            })
            .collect::<Option<Vec<_>>>()?;
        return Some(intent_from_options(base.to_string(), options));
    }

    let fast = raw.ends_with("-fast");
    let stem = raw.strip_suffix("-fast").unwrap_or(raw);
    let mut options = vec![("fast".to_string(), fast.to_string())];
    if let Some(rest) = stem.strip_prefix("cursor-grok-") {
        for effort in CURSOR_EFFORT_SUFFIXES {
            if let Some(version) = rest.strip_suffix(&format!("-{effort}")) {
                options.push(("effort".to_string(), effort.to_string()));
                return Some(intent_from_options(format!("grok-{version}"), options));
            }
        }
    }
    for effort in CURSOR_EFFORT_SUFFIXES {
        if let Some(base) = stem.strip_suffix(&format!("-{effort}")) {
            options.push(("effort".to_string(), effort.to_string()));
            if base.ends_with("-thinking") {
                options.push(("thinking".to_string(), "true".to_string()));
            }
            return Some(intent_from_options(base.to_string(), options));
        }
    }

    Some(intent_from_options(stem.to_string(), options))
}

fn intent_from_options(base: String, options: Vec<(String, String)>) -> CursorModelIntent {
    let mut intent = CursorModelIntent {
        base,
        effort: None,
        fast: None,
        thinking: None,
    };
    for (key, value) in options {
        match key.as_str() {
            "effort" => intent.effort = Some(value),
            "fast" => intent.fast = Some(value == "true"),
            "thinking" => intent.thinking = Some(value == "true"),
            _ => {}
        }
    }
    intent
}

pub fn canonical_cursor_model_intent(intent: &CursorModelIntent) -> CursorModelIntent {
    match intent.base.strip_suffix("-thinking") {
        Some(base) => CursorModelIntent {
            base: base.to_string(),
            effort: intent.effort.clone(),
            fast: intent.fast,
            thinking: Some(true),
        },
        None => intent.clone(),
    }
}

pub fn cursor_bracket_token_from_intent(intent: &CursorModelIntent) -> String {
    let canonical = canonical_cursor_model_intent(intent);
    let mut options = Vec::new();
    if canonical.thinking == Some(true) {
        options.push("thinking=true".to_string());
    }
    if let Some(effort) = &canonical.effort {
        options.push(format!("effort={effort}"));
    }
    options.push(format!("fast={}", canonical.fast.unwrap_or(false)));
    format!("{}[{}]", canonical.base, options.join(","))
}

pub fn cursor_model_intents_match(
    desired: &CursorModelIntent,
    applied: &CursorModelIntent,
) -> bool {
    let desired = canonical_cursor_model_intent(desired);
    let applied = canonical_cursor_model_intent(applied);
    desired.base == applied.base
        && desired.effort == applied.effort
        && desired.thinking.unwrap_or(false) == applied.thinking.unwrap_or(false)
        && desired.fast.unwrap_or(false) == applied.fast.unwrap_or(false)
}

fn compose_cursor_catalog_id_from_intent(intent: &CursorModelIntent) -> String {
    let canonical = canonical_cursor_model_intent(intent);
    let mut id = if let Some(version) = canonical.base.strip_prefix("grok-") {
        format!("cursor-grok-{version}")
    } else {
        canonical.base.clone()
    };
    if canonical.thinking == Some(true) {
        id.push_str("-thinking");
    }
    if let Some(effort) = &canonical.effort {
        id.push_str(&format!("-{effort}"));
    }
    if canonical.fast.unwrap_or(false) {
        id.push_str("-fast");
    }
    id
}

pub fn cursor_catalog_to_acp_spawn_token(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed != CURSOR_DEFAULT_SPAWN_MODEL && (trimmed.contains('|') || trimmed.contains('[')) {
        return parse_cursor_model_intent(trimmed)
            .map(|intent| compose_cursor_catalog_id_from_intent(&intent))
            .unwrap_or_else(|| trimmed.to_string());
    }
    trimmed.to_string()
}

pub fn cursor_catalog_to_acp_in_band_token(catalog_id: &str) -> String {
    let Some(intent) = parse_cursor_model_intent(catalog_id) else {
        return catalog_id.to_string();
    };
    let uses_acp_brackets = intent.effort.is_some()
        || intent.thinking == Some(true)
        || catalog_id.starts_with("cursor-grok-")
        || catalog_id.starts_with("composer-")
        || catalog_id.contains("-thinking-")
        || catalog_id.contains('[');
    if !uses_acp_brackets {
        return catalog_id.to_string();
    }
    cursor_bracket_token_from_intent(&intent)
}

pub fn valid_cursor_model_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AcpModelSelection {
    SpawnArg,
    ConfigOption,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelSelection {
    pub model: String,
    pub options: Vec<(String, String)>,
}

impl ModelSelection {
    pub fn encode(&self) -> String {
        let mut out = self.model.clone();
        for (key, value) in &self.options {
            out.push_str(&format!("|{key}={value}"));
        }
        out
    }
}

pub fn parse_model_selection(raw: &str) -> Option<ModelSelection> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 256 {
        return None;
    }
    let mut parts = raw.split('|');
    let model = parts.next()?.trim();
    if !valid_cursor_model_id(model) {
        return None;
    }
    let mut options = Vec::new();
    for part in parts {
        let (key, value) = part.split_once('=')?;
        let (key, value) = (key.trim(), value.trim());
        if !valid_cursor_model_id(key) || !valid_cursor_model_id(value) {
            return None;
        }
        options.push((key.to_string(), value.to_string()));
    }
    Some(ModelSelection {
        model: model.to_string(),
        options,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HarnessTransport {
    Acp,
    PiRpc,
    ClaudeSdk,
    CursorSdk,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AcpLaunch {
    pub candidates: &'static [(&'static str, &'static [&'static str])],
    pub native_program: Option<&'static str>,
    pub model_selection: AcpModelSelection,
    pub default_model: Option<&'static str>,
    pub acp_package: Option<&'static str>,
    pub install_hint: &'static str,
    pub transport: HarnessTransport,
}

impl AcpLaunch {
    pub fn model_pins_at_spawn(&self) -> bool {
        matches!(self.model_selection, AcpModelSelection::SpawnArg)
    }
}

pub fn acp_launch_for_agent(client: AgentClient) -> Option<AcpLaunch> {
    match client {
        AgentClient::Cursor => Some(AcpLaunch {
            candidates: &[("node", &[])],
            native_program: None,
            model_selection: AcpModelSelection::ConfigOption,
            default_model: Some(CURSOR_DEFAULT_MODEL),
            acp_package: None,
            install_hint:
                "install Node.js 22.13 or newer, then run: npm install -g @cursor/sdk",
            transport: HarnessTransport::CursorSdk,
        }),
        AgentClient::Codex => Some(AcpLaunch {
            candidates: &[("codex-acp", &[])],
            native_program: Some("codex"),
            model_selection: AcpModelSelection::ConfigOption,
            default_model: None,
            acp_package: Some("@agentclientprotocol/codex-acp"),
            install_hint: "npm install -g @agentclientprotocol/codex-acp",
            transport: HarnessTransport::Acp,
        }),
        AgentClient::Claude => Some(AcpLaunch {
            candidates: &[("node", &[])],
            native_program: None,
            model_selection: AcpModelSelection::ConfigOption,
            default_model: None,
            acp_package: None,
            install_hint:
                "install Node.js 20 or newer, then run: npm install -g @anthropic-ai/claude-agent-sdk",
            transport: HarnessTransport::ClaudeSdk,
        }),
        AgentClient::Pi => Some(AcpLaunch {
            candidates: &[("pi", &[])],
            native_program: None,
            model_selection: AcpModelSelection::ConfigOption,
            default_model: Some(PI_DEFAULT_MODEL),
            acp_package: None,
            install_hint: "npm install -g @earendil-works/pi-coding-agent",
            transport: HarnessTransport::PiRpc,
        }),
        AgentClient::Other => None,
    }
}

fn matching_launches(
    pick: impl Fn(&AcpLaunch) -> Option<(&'static str, &'static str)>,
) -> Vec<(AgentClient, &'static str, &'static str)> {
    [
        AgentClient::Codex,
        AgentClient::Claude,
        AgentClient::Pi,
        AgentClient::Cursor,
    ]
    .into_iter()
    .filter_map(|client| {
        let (program, detail) = pick(&acp_launch_for_agent(client)?)?;
        Some((client, program, detail))
    })
    .collect()
}

pub fn acp_adapter_packages() -> Vec<(AgentClient, &'static str, &'static str)> {
    matching_launches(|launch| Some((launch.candidates[0].0, launch.acp_package?)))
}

fn programs_for_transport(
    transport: HarnessTransport,
) -> Vec<(AgentClient, &'static str, &'static str)> {
    matching_launches(|launch| {
        (launch.transport == transport).then_some((launch.candidates[0].0, launch.install_hint))
    })
}

pub fn rpc_harness_programs() -> Vec<(AgentClient, &'static str, &'static str)> {
    programs_for_transport(HarnessTransport::PiRpc)
}

pub fn sdk_harness_programs() -> Vec<(AgentClient, &'static str, &'static str)> {
    let mut programs = programs_for_transport(HarnessTransport::ClaudeSdk);
    programs.extend(programs_for_transport(HarnessTransport::CursorSdk));
    programs
}

pub fn is_unspecified_acp_model(raw: Option<&str>) -> bool {
    matches!(raw.map(str::trim), None | Some("") | Some("auto"))
}

pub fn acp_spawn_model_for_argv(launch: AcpLaunch, model: Option<&str>) -> Option<String> {
    if launch.model_pins_at_spawn() {
        let raw = if is_unspecified_acp_model(model) {
            CURSOR_DEFAULT_SPAWN_MODEL
        } else {
            model.map(str::trim)?
        };
        return Some(cursor_catalog_to_acp_spawn_token(raw));
    }
    if is_unspecified_acp_model(model) {
        return None;
    }
    parse_model_selection(model.map(str::trim)?).map(|selection| selection.model)
}

pub fn acp_args_for_candidate(
    launch: AcpLaunch,
    base_args: &[&str],
    model: Option<&str>,
) -> Vec<String> {
    let mut args: Vec<String> = base_args.iter().map(|arg| (*arg).to_string()).collect();
    if !launch.model_pins_at_spawn() {
        return args;
    }
    let Some(model) = acp_spawn_model_for_argv(launch, model) else {
        return args;
    };
    let insert_at = args.iter().position(|arg| arg == "acp");
    let insert_at = insert_at.unwrap_or(args.len());
    args.insert(insert_at, "--model".to_string());
    args.insert(insert_at + 1, model);
    args
}

pub fn cursor_unspecified_spawn_satisfied(applied_model: &str) -> bool {
    let Some(applied_intent) = parse_cursor_model_intent(applied_model) else {
        return false;
    };
    let unsupported_base =
        applied_intent.base.starts_with("composer-") || applied_intent.base.starts_with("grok-");
    if applied_intent.fast.unwrap_or(false) && unsupported_base {
        return false;
    }
    [CURSOR_DEFAULT_SPAWN_MODEL, CURSOR_DEFAULT_MODEL]
        .into_iter()
        .filter_map(parse_cursor_model_intent)
        .any(|intent| cursor_model_intents_match(&intent, &applied_intent))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentLaunch {
    pub worktree_path: String,
    pub prompt: String,
    pub model: Option<String>,
}

pub fn agent_launch_spec(
    program: impl Into<String>,
    client: AgentClient,
    launch: &AgentLaunch,
) -> CommandSpec {
    let program = program.into();
    let model = launch.model.as_deref().unwrap_or(CURSOR_DEFAULT_MODEL);
    let cursor_model = model.to_string();
    let mut args = match client {
        AgentClient::Codex => {
            vec!["--cd".to_string(), launch.worktree_path.clone()]
        }
        AgentClient::Claude => vec!["--dangerously-skip-permissions".to_string()],
        AgentClient::Cursor | AgentClient::Other if program == "cursor" => {
            vec!["agent".to_string(), "--model".to_string(), cursor_model]
        }
        AgentClient::Cursor | AgentClient::Pi | AgentClient::Other => Vec::new(),
    };
    if !launch.prompt.is_empty() {
        args.push(launch.prompt.clone());
    }
    CommandSpec {
        program,
        args,
        cwd: None,
        mode: super::command::CommandMode::Capture,
        timeout: None,
    }
}

use ajax_core::{models::AgentClient, registry::DelegateAccess};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeSet;

pub(crate) struct SpawnRequest {
    pub harness: AgentClient,
    pub model: String,
    pub prompt: String,
    pub scope: Vec<String>,
    pub routing: serde_json::Value,
    pub report_path: Option<String>,
    pub access: DelegateAccess,
    pub isolation: &'static str,
    pub budget_seconds: Option<u64>,
    pub resources: Vec<String>,
    pub verify: Option<String>,
    pub group_id: Option<String>,
    pub node_key: Option<String>,
    pub depends_on: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SpawnError {
    pub(crate) message: &'static str,
}

impl SpawnError {
    fn new(message: &'static str) -> Self {
        Self { message }
    }
}

#[derive(Default)]
struct Present(Option<serde_json::Value>);

impl Present {
    fn get(&self) -> Option<&serde_json::Value> {
        self.0.as_ref()
    }

    fn is_absent(&self) -> bool {
        self.0.is_none()
    }
}

impl<'de> Deserialize<'de> for Present {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Self(Some(serde_json::Value::deserialize(deserializer)?)))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpawnBody {
    #[serde(default)]
    harness: Present,
    #[serde(default)]
    model: Present,
    #[serde(default)]
    prompt: Present,
    #[serde(default)]
    scope: Present,
    #[serde(default)]
    routing: Present,
    #[serde(default)]
    report_path: Present,
    #[serde(default)]
    access: Present,
    #[serde(default)]
    budget_seconds: Present,
    #[serde(default)]
    resources: Present,
    #[serde(default)]
    verify: Present,
    #[serde(default)]
    group: Present,
    #[serde(default)]
    node: Present,
    #[serde(default)]
    after: Present,
    #[serde(default)]
    isolation: Present,
}

pub(crate) fn parse_spawn(body: &serde_json::Value) -> Result<SpawnRequest, SpawnError> {
    let body = SpawnBody::deserialize(body).map_err(|_| SpawnError::new("invalid spawn body"))?;
    let harness = match body.harness.get().and_then(serde_json::Value::as_str) {
        Some(name) => {
            let client = super::model_change::agent_client_from_name(name);
            if client == AgentClient::Other {
                return Err(SpawnError::new("invalid harness"));
            }
            client
        }
        None => return Err(SpawnError::new("invalid harness")),
    };
    let Some(prompt) = body.prompt.get().and_then(serde_json::Value::as_str) else {
        return Err(SpawnError::new("prompt required"));
    };
    let scope = match body.scope.get() {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    let routing = body
        .routing
        .get()
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let report_path = body
        .report_path
        .get()
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let access = if body.access.is_absent() {
        DelegateAccess::Write
    } else {
        match body.access.get().and_then(serde_json::Value::as_str) {
            Some("write") => DelegateAccess::Write,
            Some("read-only") => DelegateAccess::ReadOnly,
            _ => return Err(SpawnError::new("invalid access")),
        }
    };
    let isolation = if body.isolation.is_absent() {
        super::isolation::SHARED
    } else {
        match body
            .isolation
            .get()
            .and_then(serde_json::Value::as_str)
            .and_then(super::isolation::parse)
        {
            Some(isolation) => isolation,
            None => return Err(SpawnError::new("invalid isolation")),
        }
    };
    let budget_seconds = if body.budget_seconds.is_absent() {
        None
    } else {
        let seconds = body.budget_seconds.get().and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_i64().and_then(|raw| u64::try_from(raw).ok()))
        });
        match seconds {
            Some(seconds) if (1..=86_400).contains(&seconds) => Some(seconds),
            _ => return Err(SpawnError::new("invalid budget_seconds")),
        }
    };
    let resources = parse_spawn_resources(body.resources.get())
        .map_err(|()| SpawnError::new("invalid resources"))?;
    let verify = if body.verify.is_absent() {
        None
    } else {
        match body.verify.get().and_then(serde_json::Value::as_str) {
            Some(command)
                if !command.is_empty() && command.len() <= 2000 && !command.contains('\0') =>
            {
                Some(command.to_string())
            }
            _ => return Err(SpawnError::new("invalid verify")),
        }
    };
    let group = parse_spawn_group(&body)?;
    Ok(SpawnRequest {
        harness,
        model: body
            .model
            .get()
            .and_then(serde_json::Value::as_str)
            .unwrap_or("auto")
            .to_string(),
        prompt: prompt.to_string(),
        scope,
        routing,
        report_path,
        access,
        isolation,
        budget_seconds,
        resources,
        verify,
        group_id: group.group_id,
        node_key: group.node_key,
        depends_on: group.depends_on,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct SpawnGroup {
    group_id: Option<String>,
    node_key: Option<String>,
    depends_on: Vec<String>,
}

fn parse_spawn_resources(value: Option<&serde_json::Value>) -> Result<Vec<String>, ()> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err(());
    };
    if items.len() > 8 {
        return Err(());
    }
    let mut seen = BTreeSet::new();
    let mut resources = Vec::new();
    for item in items {
        let Some(name) = item.as_str() else {
            return Err(());
        };
        if name.is_empty() || name.len() > 32 {
            return Err(());
        }
        if !name
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        {
            return Err(());
        }
        if seen.insert(name.to_string()) {
            resources.push(name.to_string());
        }
    }
    Ok(resources)
}

fn parse_spawn_group(body: &SpawnBody) -> Result<SpawnGroup, SpawnError> {
    let group_id =
        parse_spawn_key(body.group.get()).map_err(|()| SpawnError::new("invalid group"))?;
    let node_key =
        parse_spawn_key(body.node.get()).map_err(|()| SpawnError::new("invalid node"))?;
    let depends_on =
        parse_spawn_after(body.after.get()).map_err(|()| SpawnError::new("invalid after"))?;
    if group_id.is_none() && (node_key.is_some() || !depends_on.is_empty()) {
        return Err(SpawnError::new("group required for node or after"));
    }
    if depends_on
        .iter()
        .any(|key| node_key.as_deref() == Some(key.as_str()))
    {
        return Err(SpawnError::new("node cannot depend on itself"));
    }
    Ok(SpawnGroup {
        group_id,
        node_key,
        depends_on,
    })
}

fn parse_spawn_key(value: Option<&serde_json::Value>) -> Result<Option<String>, ()> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Some(text) = value.as_str() else {
        return Err(());
    };
    if !valid_spawn_key(text) {
        return Err(());
    }
    Ok(Some(text.to_string()))
}

fn parse_spawn_after(value: Option<&serde_json::Value>) -> Result<Vec<String>, ()> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err(());
    };
    if items.len() > 16 {
        return Err(());
    }
    let mut seen = BTreeSet::new();
    let mut after = Vec::new();
    for item in items {
        let Some(text) = item.as_str() else {
            return Err(());
        };
        if !valid_spawn_key(text) {
            return Err(());
        }
        if seen.insert(text.to_string()) {
            after.push(text.to_string());
        }
    }
    Ok(after)
}

fn valid_spawn_key(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::{parse_spawn, SpawnError};
    use ajax_core::{models::AgentClient, registry::DelegateAccess};

    fn parsed(value: serde_json::Value) -> Result<super::SpawnRequest, SpawnError> {
        parse_spawn(&value)
    }

    fn rejected(value: serde_json::Value) -> SpawnError {
        parse_spawn(&value)
            .err()
            .expect("spawn body must be rejected")
    }

    fn group_of(value: serde_json::Value) -> (Option<String>, Option<String>, Vec<String>) {
        let request = parsed(value).expect("valid spawn body");
        (request.group_id, request.node_key, request.depends_on)
    }

    #[test]
    fn spawn_body_rejects_unknown_fields() {
        assert_eq!(
            rejected(serde_json::json!({ "harness": "cursor", "prompt": "ping", "extra": 1 })),
            SpawnError::new("invalid spawn body")
        );
    }

    #[test]
    fn spawn_defaults_model_scope_routing_and_access() {
        let request = parsed(serde_json::json!({ "harness": "cursor", "prompt": "ping" })).unwrap();
        assert_eq!(request.harness, AgentClient::Cursor);
        assert_eq!(request.model, "auto");
        assert_eq!(request.prompt, "ping");
        assert!(request.scope.is_empty());
        assert_eq!(request.routing, serde_json::json!({}));
        assert_eq!(request.report_path, None);
        assert_eq!(request.access, DelegateAccess::Write);
        assert_eq!(request.budget_seconds, None);
        assert!(request.resources.is_empty());
        assert_eq!(request.verify, None);
    }

    #[test]
    fn spawn_copies_scope_routing_report_path_and_verify() {
        let request = parsed(serde_json::json!({
            "harness": "cursor",
            "prompt": "ping",
            "scope": ["crates/ajax-web", 7],
            "routing": { "agent": "cursor" },
            "report_path": "out/report.md",
            "verify": "cargo test",
            "access": "read-only",
            "budget_seconds": 90,
            "resources": ["gpu", "gpu", "local-model"],
        }))
        .unwrap();
        assert_eq!(request.scope, vec!["crates/ajax-web".to_string()]);
        assert_eq!(request.routing, serde_json::json!({ "agent": "cursor" }));
        assert_eq!(request.report_path.as_deref(), Some("out/report.md"));
        assert_eq!(request.verify.as_deref(), Some("cargo test"));
        assert_eq!(request.access, DelegateAccess::ReadOnly);
        assert_eq!(request.budget_seconds, Some(90));
        assert_eq!(
            request.resources,
            vec!["gpu".to_string(), "local-model".to_string()]
        );
    }

    #[test]
    fn spawn_rejects_invalid_scalars() {
        for (body, expected) in [
            (serde_json::json!({ "prompt": "ping" }), "invalid harness"),
            (
                serde_json::json!({ "harness": "nope", "prompt": "ping" }),
                "invalid harness",
            ),
            (
                serde_json::json!({ "harness": "cursor" }),
                "prompt required",
            ),
            (
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "access": "rw" }),
                "invalid access",
            ),
            (
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "access": null }),
                "invalid access",
            ),
            (
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "budget_seconds": 0 }),
                "invalid budget_seconds",
            ),
            (
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "budget_seconds": null }),
                "invalid budget_seconds",
            ),
            (
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "budget_seconds": 86_401 }),
                "invalid budget_seconds",
            ),
            (
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "resources": ["GPU"] }),
                "invalid resources",
            ),
            (
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "resources": null }),
                "invalid resources",
            ),
            (
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "verify": "" }),
                "invalid verify",
            ),
            (
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "verify": null }),
                "invalid verify",
            ),
        ] {
            assert_eq!(rejected(body), SpawnError::new(expected));
        }
    }

    #[test]
    fn spawn_parses_isolation() {
        let body = serde_json::json!({ "harness": "cursor", "prompt": "ping" });
        assert_eq!(parse_spawn(&body).unwrap().isolation, "shared");
        let body =
            serde_json::json!({ "harness": "cursor", "prompt": "ping", "isolation": "shared" });
        assert_eq!(parse_spawn(&body).unwrap().isolation, "shared");
        let body =
            serde_json::json!({ "harness": "cursor", "prompt": "ping", "isolation": "worktree" });
        assert_eq!(parse_spawn(&body).unwrap().isolation, "worktree");
        let body =
            serde_json::json!({ "harness": "cursor", "prompt": "ping", "isolation": "isolated" });
        assert_eq!(rejected(body), SpawnError::new("invalid isolation"));
        let body = serde_json::json!({ "harness": "cursor", "prompt": "ping", "isolation": null });
        assert_eq!(rejected(body), SpawnError::new("invalid isolation"));
    }

    #[test]
    fn spawn_group_accepts_textual_node_and_deduped_after() {
        let (group_id, node_key, depends_on) = group_of(
            serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": "plan-1", "node": "b", "after": ["a", "a", "c"] }),
        );
        assert_eq!(group_id.as_deref(), Some("plan-1"));
        assert_eq!(node_key.as_deref(), Some("b"));
        assert_eq!(depends_on, vec!["a".to_string(), "c".to_string()]);
    }

    #[test]
    fn spawn_group_requires_group_for_node_and_after() {
        assert_eq!(
            rejected(serde_json::json!({ "harness": "cursor", "prompt": "ping", "node": "b" })),
            SpawnError::new("group required for node or after")
        );
        assert_eq!(
            rejected(serde_json::json!({ "harness": "cursor", "prompt": "ping", "after": ["a"] })),
            SpawnError::new("group required for node or after")
        );
    }

    #[test]
    fn spawn_group_rejects_self_dependency() {
        assert_eq!(
            rejected(
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": "g", "node": "a", "after": ["a"] })
            ),
            SpawnError::new("node cannot depend on itself")
        );
    }

    #[test]
    fn spawn_group_rejects_keys_outside_the_alphabet() {
        assert_eq!(
            rejected(
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": "bad group" })
            ),
            SpawnError::new("invalid group")
        );
        assert_eq!(
            rejected(
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": "g", "node": "" })
            ),
            SpawnError::new("invalid node")
        );
        assert_eq!(
            rejected(serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": null })),
            SpawnError::new("invalid group")
        );
        assert_eq!(
            rejected(
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": "g", "after": ["a b"] })
            ),
            SpawnError::new("invalid after")
        );
        assert_eq!(
            rejected(
                serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": "g", "after": null })
            ),
            SpawnError::new("invalid after")
        );
    }
}

use ajax_core::{
    adapters::agent::{is_unspecified_acp_model, PI_DEFAULT_MODEL},
    models::AgentClient,
    registry::DelegateAccess,
};
use serde::{Deserialize, Deserializer};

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
    pub group_id: Option<String>,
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
    group: Present,
    #[serde(default)]
    isolation: Present,
    #[serde(default)]
    kind: Present,
    #[serde(default)]
    review: Present,
}

pub(crate) fn parse_spawn(body: &serde_json::Value) -> Result<SpawnRequest, SpawnError> {
    let body = SpawnBody::deserialize(body).map_err(|_| SpawnError::new("invalid spawn body"))?;
    let kind = if body.kind.is_absent() {
        None
    } else {
        match body.kind.get().and_then(serde_json::Value::as_str) {
            Some(text) => Some(
                super::work_order::Kind::parse(text)
                    .ok_or_else(|| SpawnError::new("invalid kind"))?,
            ),
            None => return Err(SpawnError::new("invalid kind")),
        }
    };
    let review = if body.review.is_absent() {
        None
    } else if kind != Some(super::work_order::Kind::Review) {
        return Err(SpawnError::new("review needs --kind review"));
    } else {
        parse_spawn_key(body.review.get()).map_err(|()| SpawnError::new("invalid review"))?
    };
    let mut harness = match body.harness.get() {
        None | Some(serde_json::Value::Null) => AgentClient::Pi,
        Some(serde_json::Value::String(name)) => {
            let client = super::model_change::agent_client_from_name(name);
            if client == AgentClient::Other {
                return Err(SpawnError::new("invalid harness"));
            }
            client
        }
        Some(_) => return Err(SpawnError::new("invalid harness")),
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
    if let Some(kind) = kind {
        if kind.needs_scope() && scope.is_empty() {
            return Err(SpawnError::new("scope required"));
        }
    }
    let mut routing = body
        .routing
        .get()
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(object) = routing.as_object_mut() {
        object.remove("ajax");
    }
    let report_path = body
        .report_path
        .get()
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let access = if body.access.is_absent() {
        kind.map_or(DelegateAccess::Write, super::work_order::Kind::access)
    } else {
        match body.access.get().and_then(serde_json::Value::as_str) {
            Some("write") => DelegateAccess::Write,
            Some("read-only") => DelegateAccess::ReadOnly,
            _ => return Err(SpawnError::new("invalid access")),
        }
    };
    let isolation = if body.isolation.is_absent() {
        kind.map_or(super::isolation::SHARED, super::work_order::Kind::isolation)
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
    let mut budget_seconds = if body.budget_seconds.is_absent() {
        kind.map(|_| Some(super::work_order::DEFAULT_BUDGET_SECONDS))
            .unwrap_or(None)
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
    let group_id =
        parse_spawn_key(body.group.get()).map_err(|()| SpawnError::new("invalid group"))?;
    let raw_model = body.model.get().and_then(serde_json::Value::as_str);
    let harness_given = matches!(body.harness.get(), Some(serde_json::Value::String(_)));
    let model_given = !is_unspecified_acp_model(raw_model);
    let named_route = raw_model
        .and_then(super::routes::named)
        .filter(|route| !harness_given || super::routes::client(*route) == harness);
    let (model, auto, reason) = if model_given {
        match named_route {
            Some(route) => {
                harness = super::routes::client(route);
                (route.model.to_string(), false, "named by the caller")
            }
            None => {
                let model = if harness == AgentClient::Pi && is_unspecified_acp_model(raw_model) {
                    PI_DEFAULT_MODEL.to_string()
                } else {
                    raw_model.unwrap_or("auto").to_string()
                };
                (model, false, "named by the caller")
            }
        }
    } else if !harness_given {
        let route = super::routes::default_auto();
        harness = super::routes::client(route);
        (route.model.to_string(), true, "local first")
    } else {
        let model = if harness == AgentClient::Pi && is_unspecified_acp_model(raw_model) {
            PI_DEFAULT_MODEL.to_string()
        } else {
            raw_model.unwrap_or("auto").to_string()
        };
        (model, false, "named by the caller")
    };
    if (kind.is_some() || auto) && model.starts_with("local/") {
        if let Some(budget) = budget_seconds.as_mut() {
            *budget = (*budget).max(super::work_order::DEFAULT_BUDGET_SECONDS);
        }
    }
    if kind.is_some() || auto {
        let native = super::native::Native {
            kind: kind.map(|kind| kind.as_str().to_string()),
            auto,
            reason: reason.to_string(),
            review,
            ..Default::default()
        };
        if let Ok(stored) = serde_json::from_str(&native.store(&routing.to_string())) {
            routing = stored;
        }
    }
    Ok(SpawnRequest {
        harness,
        model,
        prompt: prompt.to_string(),
        scope,
        routing,
        report_path,
        access,
        isolation,
        budget_seconds,
        group_id,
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
        assert_eq!(request.group_id, None);
    }

    #[test]
    fn spawn_defaults_missing_or_null_harness_to_pi() {
        assert_eq!(
            parsed(serde_json::json!({ "prompt": "ping" }))
                .unwrap()
                .harness,
            AgentClient::Pi
        );
        assert_eq!(
            parsed(serde_json::json!({ "harness": null, "prompt": "ping" }))
                .unwrap()
                .harness,
            AgentClient::Pi
        );
    }

    #[test]
    fn spawn_copies_scope_routing_report_path_and_budget() {
        let request = parsed(serde_json::json!({
            "harness": "cursor",
            "prompt": "ping",
            "scope": ["crates/ajax-web", 7],
            "routing": { "agent": "cursor" },
            "report_path": "out/report.md",
            "access": "read-only",
            "budget_seconds": 90,
            "group": "plan-1",
        }))
        .unwrap();
        assert_eq!(request.scope, vec!["crates/ajax-web".to_string()]);
        assert_eq!(request.routing, serde_json::json!({ "agent": "cursor" }));
        assert_eq!(request.report_path.as_deref(), Some("out/report.md"));
        assert_eq!(request.access, DelegateAccess::ReadOnly);
        assert_eq!(request.budget_seconds, Some(90));
        assert_eq!(request.group_id.as_deref(), Some("plan-1"));
    }

    #[test]
    fn spawn_rejects_invalid_scalars() {
        for (body, expected) in [
            (
                serde_json::json!({ "harness": 5, "prompt": "ping" }),
                "invalid harness",
            ),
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
            serde_json::json!({ "harness": "cursor", "prompt": "ping", "isolation": "sandbox" });
        assert_eq!(parse_spawn(&body).unwrap().isolation, "sandbox");
        let body =
            serde_json::json!({ "harness": "cursor", "prompt": "ping", "isolation": "isolated" });
        assert_eq!(rejected(body), SpawnError::new("invalid isolation"));
        let body = serde_json::json!({ "harness": "cursor", "prompt": "ping", "isolation": null });
        assert_eq!(rejected(body), SpawnError::new("invalid isolation"));
    }

    #[test]
    fn spawn_group_accepts_textual_group_id() {
        let request = parsed(serde_json::json!({
            "harness": "cursor",
            "prompt": "ping",
            "group": "plan-1",
        }))
        .unwrap();
        assert_eq!(request.group_id.as_deref(), Some("plan-1"));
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
            rejected(serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": null })),
            SpawnError::new("invalid group")
        );
    }

    #[test]
    fn pi_without_a_model_uses_the_local_default() {
        for body in [
            serde_json::json!({ "harness": "pi", "prompt": "ping" }),
            serde_json::json!({ "harness": "pi", "prompt": "ping", "model": null }),
            serde_json::json!({ "harness": "pi", "prompt": "ping", "model": "auto" }),
            serde_json::json!({ "harness": "pi", "prompt": "ping", "model": "" }),
        ] {
            assert_eq!(
                parsed(body).unwrap().model,
                ajax_core::adapters::agent::PI_DEFAULT_MODEL
            );
        }
    }

    #[test]
    fn pi_keeps_an_explicit_model() {
        let request = parsed(serde_json::json!({
            "harness": "pi",
            "prompt": "ping",
            "model": "cursor-grok-4.6-high"
        }))
        .unwrap();
        assert_eq!(request.model, "cursor-grok-4.6-high");
    }
}

#[cfg(test)]
mod native_tests {
    use super::{parse_spawn, SpawnError};
    use ajax_core::{models::AgentClient, registry::DelegateAccess};

    fn parsed(value: serde_json::Value) -> super::SpawnRequest {
        parse_spawn(&value).unwrap()
    }

    fn rejected(value: serde_json::Value) -> SpawnError {
        parse_spawn(&value)
            .err()
            .expect("spawn body must be rejected")
    }

    #[test]
    fn kind_defaults_access_isolation_and_budget() {
        let request = parsed(serde_json::json!({
            "kind": "implement", "prompt": "ping", "scope": ["src/a.rs"], "harness": "cursor"
        }));
        assert_eq!(request.access, DelegateAccess::Write);
        assert_eq!(request.isolation, "worktree");
        assert_eq!(request.budget_seconds, Some(2700));
        assert_eq!(
            request.routing["ajax"]["kind"],
            serde_json::json!("implement")
        );
        let request = parsed(serde_json::json!({
            "kind": "investigate", "prompt": "ping", "harness": "cursor"
        }));
        assert_eq!(request.access, DelegateAccess::ReadOnly);
        assert_eq!(request.isolation, "shared");
        assert_eq!(request.budget_seconds, Some(2700));
    }

    #[test]
    fn explicit_access_isolation_and_budget_win_over_kind() {
        let request = parsed(serde_json::json!({
            "kind": "implement", "prompt": "ping", "scope": ["src/a.rs"],
            "access": "read-only", "isolation": "shared", "budget_seconds": 42
        }));
        assert_eq!(request.access, DelegateAccess::ReadOnly);
        assert_eq!(request.isolation, "shared");
        assert_eq!(request.budget_seconds, Some(2700));
    }

    #[test]
    fn implement_without_scope_rejected() {
        assert_eq!(
            rejected(serde_json::json!({ "kind": "implement", "prompt": "ping" })),
            SpawnError::new("scope required")
        );
        assert_eq!(
            rejected(serde_json::json!({ "kind": "test", "prompt": "ping", "scope": [] })),
            SpawnError::new("scope required")
        );
    }

    #[test]
    fn unknown_and_non_string_kinds_rejected() {
        assert_eq!(
            rejected(serde_json::json!({ "kind": "nope", "prompt": "ping" })),
            SpawnError::new("invalid kind")
        );
        assert_eq!(
            rejected(serde_json::json!({ "kind": 5, "prompt": "ping" })),
            SpawnError::new("invalid kind")
        );
    }

    #[test]
    fn review_rules() {
        let request = parsed(serde_json::json!({
            "kind": "review", "prompt": "ping", "review": "run-1"
        }));
        assert_eq!(
            request.routing["ajax"]["review"],
            serde_json::json!("run-1")
        );
        assert_eq!(
            rejected(
                serde_json::json!({ "kind": "implement", "prompt": "ping", "scope": ["a"], "review": "run-1" })
            ),
            SpawnError::new("review needs --kind review")
        );
        assert_eq!(
            rejected(
                serde_json::json!({ "kind": "review", "prompt": "ping", "review": "bad review" })
            ),
            SpawnError::new("invalid review")
        );
        assert_eq!(
            rejected(serde_json::json!({ "prompt": "ping", "review": "run-1" })),
            SpawnError::new("review needs --kind review")
        );
    }

    #[test]
    fn no_harness_no_model_is_auto_local() {
        let request = parsed(serde_json::json!({ "prompt": "ping" }));
        assert_eq!(request.harness, AgentClient::Pi);
        assert_eq!(request.model, ajax_core::adapters::agent::PI_DEFAULT_MODEL);
        assert_eq!(request.routing["ajax"]["auto"], serde_json::json!(true));
        assert_eq!(
            request.routing["ajax"]["reason"],
            serde_json::json!("local first")
        );
        assert_eq!(request.routing["ajax"]["kind"], serde_json::json!(null));
    }

    #[test]
    fn named_model_cursor_is_pinned() {
        let request = parsed(serde_json::json!({ "model": "cursor", "prompt": "ping" }));
        assert_eq!(request.harness, AgentClient::Cursor);
        assert_eq!(request.model, "composer-2.5");
        assert_eq!(request.routing, serde_json::json!({}));
    }

    #[test]
    fn harness_alone_is_not_auto() {
        let request = parsed(serde_json::json!({ "harness": "pi", "prompt": "ping" }));
        assert_eq!(request.harness, AgentClient::Pi);
        assert_eq!(request.model, ajax_core::adapters::agent::PI_DEFAULT_MODEL);
        assert_eq!(request.routing, serde_json::json!({}));
    }

    #[test]
    fn client_ajax_key_dropped_when_kind_or_auto() {
        let request = parsed(serde_json::json!({
            "kind": "investigate", "prompt": "ping", "routing": { "agent": "x", "ajax": { "kind": "old" } }
        }));
        assert_eq!(request.routing["agent"], serde_json::json!("x"));
        assert_eq!(
            request.routing["ajax"]["kind"],
            serde_json::json!("investigate")
        );
        let request = parsed(serde_json::json!({
            "prompt": "ping", "routing": { "ajax": { "kind": "old" } }
        }));
        assert_eq!(request.routing["ajax"]["auto"], serde_json::json!(true));
    }

    #[test]
    fn pinned_route_without_kind_keeps_client_routing() {
        let request = parsed(serde_json::json!({
            "harness": "cursor", "prompt": "ping", "routing": { "agent": "cursor" }
        }));
        assert_eq!(request.routing, serde_json::json!({ "agent": "cursor" }));
    }
    #[test]
    fn local_budget_floor_for_kind_and_auto() {
        let request = parsed(serde_json::json!({
            "kind": "implement", "prompt": "ping", "scope": ["src/a.rs"],
            "model": "local/current", "budget_seconds": 90
        }));
        assert_eq!(request.model, "local/current");
        assert_eq!(request.budget_seconds, Some(2700));
        let request = parsed(serde_json::json!({
            "prompt": "ping", "budget_seconds": 90
        }));
        assert_eq!(request.model, "local/current");
        assert_eq!(request.budget_seconds, Some(2700));
    }

    #[test]
    fn named_non_local_budget_is_kept() {
        let request = parsed(serde_json::json!({
            "kind": "implement", "prompt": "ping", "scope": ["src/a.rs"],
            "model": "cursor", "budget_seconds": 90
        }));
        assert_eq!(request.model, "composer-2.5");
        assert_eq!(request.budget_seconds, Some(90));
    }

    #[test]
    fn harness_without_kind_keeps_given_budget() {
        let request = parsed(serde_json::json!({
            "harness": "pi", "prompt": "ping", "budget_seconds": 90
        }));
        assert_eq!(request.model, "local/current");
        assert_eq!(request.budget_seconds, Some(90));
    }
}

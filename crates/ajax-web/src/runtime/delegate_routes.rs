use ajax_core::adapters::CommandRunner;
use ajax_core::models::{AgentClient, LifecycleStatus, Task};
use ajax_core::registry::{DelegateAccess, DelegateRun, DelegateRunState, Registry};
use axum::{
    body::Bytes,
    extract::{Path, State},
    response::Response as AxumResponse,
};
use std::collections::BTreeSet;
use std::time::Duration;

use super::state::WebAppState;
use super::RuntimeBridge;

pub(crate) fn delegate_router<C, B>(state: WebAppState<C, B>) -> axum::Router
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    axum::Router::new()
        .route(
            "/api/delegate/{verb}",
            axum::routing::post(axum_delegate::<C, B>),
        )
        .with_state(state)
}

async fn axum_delegate<C, B>(
    State(state): State<WebAppState<C, B>>,
    Path(verb): Path<String>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let token = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_string);
    let Some(handle) = token
        .as_deref()
        .and_then(crate::adapters::delegate_channel::verify_configured)
    else {
        return crate::adapters::http::json_value_response(
            401,
            serde_json::json!({ "ok": false, "error": "delegate token required" }),
        );
    };
    let payload: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => {
            return crate::adapters::http::json_value_response(
                400,
                serde_json::json!({ "ok": false, "error": "invalid JSON body" }),
            );
        }
    };
    let parent = {
        let guard = state.shared();
        guard
            .context
            .registry
            .list_tasks()
            .into_iter()
            .find(|task| {
                task.qualified_handle() == handle
                    && task.lifecycle_status != LifecycleStatus::Removed
            })
            .map(|task| crate::slices::web_session::ParentTask {
                handle: handle.clone(),
                worktree_path: task.worktree_path.clone(),
            })
    };
    let Some(parent) = parent else {
        return crate::adapters::http::json_value_response(
            404,
            serde_json::json!({ "ok": false, "error": "task not found" }),
        );
    };
    let directory = &state.task_session_directory;
    match verb.as_str() {
        "spawn" => {
            let harness = match payload.get("harness").and_then(serde_json::Value::as_str) {
                Some(name) => {
                    let client =
                        crate::slices::web_session::model_change::agent_client_from_name(name);
                    if client == AgentClient::Other {
                        return crate::adapters::http::json_value_response(
                            400,
                            serde_json::json!({ "ok": false, "error": "invalid harness" }),
                        );
                    }
                    client
                }
                None => {
                    return crate::adapters::http::json_value_response(
                        400,
                        serde_json::json!({ "ok": false, "error": "invalid harness" }),
                    );
                }
            };
            let Some(prompt) = payload.get("prompt").and_then(serde_json::Value::as_str) else {
                return crate::adapters::http::json_value_response(
                    400,
                    serde_json::json!({ "ok": false, "error": "prompt required" }),
                );
            };
            let scope = match payload.get("scope") {
                Some(serde_json::Value::Array(items)) => items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect(),
                _ => Vec::new(),
            };
            let routing = payload
                .get("routing")
                .filter(|value| value.is_object())
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let report_path = payload
                .get("report_path")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let access = match payload.get("access") {
                None => DelegateAccess::Write,
                Some(value) => match value.as_str() {
                    Some("write") => DelegateAccess::Write,
                    Some("read-only") => DelegateAccess::ReadOnly,
                    _ => {
                        return crate::adapters::http::json_value_response(
                            400,
                            serde_json::json!({ "ok": false, "error": "invalid access" }),
                        );
                    }
                },
            };
            let budget_seconds = match payload.get("budget_seconds") {
                None => None,
                Some(value) => {
                    let seconds = value
                        .as_u64()
                        .or_else(|| value.as_i64().and_then(|raw| u64::try_from(raw).ok()));
                    match seconds {
                        Some(seconds) if (1..=86_400).contains(&seconds) => Some(seconds),
                        _ => {
                            return crate::adapters::http::json_value_response(
                                400,
                                serde_json::json!({ "ok": false, "error": "invalid budget_seconds" }),
                            );
                        }
                    }
                }
            };
            let resources = match parse_spawn_resources(payload.get("resources")) {
                Ok(resources) => resources,
                Err(()) => {
                    return crate::adapters::http::json_value_response(
                        400,
                        serde_json::json!({ "ok": false, "error": "invalid resources" }),
                    );
                }
            };
            let verify = match payload.get("verify") {
                None => None,
                Some(value) => match value.as_str() {
                    Some(command)
                        if !command.is_empty()
                            && command.len() <= 2000
                            && !command.contains('\0') =>
                    {
                        Some(command.to_string())
                    }
                    _ => {
                        return crate::adapters::http::json_value_response(
                            400,
                            serde_json::json!({ "ok": false, "error": "invalid verify" }),
                        );
                    }
                },
            };
            let group = match parse_spawn_group(&payload) {
                Ok(group) => group,
                Err(error) => {
                    return crate::adapters::http::json_value_response(
                        400,
                        serde_json::json!({ "ok": false, "error": error }),
                    );
                }
            };
            let request = crate::slices::web_session::SpawnRequest {
                harness,
                model: payload
                    .get("model")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("auto")
                    .to_string(),
                prompt: prompt.to_string(),
                scope,
                routing,
                report_path,
                access,
                budget_seconds,
                resources,
                verify,
                group_id: group.group_id,
                node_key: group.node_key,
                depends_on: group.depends_on,
            };
            match crate::slices::web_session::spawn_delegate_run(directory, &parent, request).await
            {
                Ok(run) => crate::adapters::http::json_value_response(
                    200,
                    serde_json::json!({ "ok": true, "run": run_json(&run) }),
                ),
                Err(error) => crate::adapters::http::json_value_response(
                    409,
                    serde_json::json!({ "ok": false, "error": error }),
                ),
            }
        }
        "status" => {
            let Some(run_id) = payload.get("run_id").and_then(serde_json::Value::as_str) else {
                return crate::adapters::http::json_value_response(
                    400,
                    serde_json::json!({ "ok": false, "error": "run_id required" }),
                );
            };
            match crate::slices::web_session::delegate_run_status(directory, &parent.handle, run_id)
            {
                Ok(Some(run)) => crate::adapters::http::json_value_response(
                    200,
                    serde_json::json!({ "ok": true, "run": run_json(&run) }),
                ),
                Ok(None) => crate::adapters::http::json_value_response(
                    404,
                    serde_json::json!({ "ok": false, "error": "run not found" }),
                ),
                Err(error) => crate::adapters::http::json_value_response(
                    409,
                    serde_json::json!({ "ok": false, "error": error }),
                ),
            }
        }
        "wait" => {
            let Some(run_id) = payload.get("run_id").and_then(serde_json::Value::as_str) else {
                return crate::adapters::http::json_value_response(
                    400,
                    serde_json::json!({ "ok": false, "error": "run_id required" }),
                );
            };
            let timeout_seconds = payload
                .get("timeout_seconds")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(25)
                .clamp(1, 30) as u64;
            match crate::slices::web_session::wait_delegate_run(
                directory,
                &parent.handle,
                run_id,
                Duration::from_secs(timeout_seconds),
            )
            .await
            {
                Ok(Some(run)) => crate::adapters::http::json_value_response(
                    200,
                    serde_json::json!({ "ok": true, "run": run_json(&run) }),
                ),
                Ok(None) => crate::adapters::http::json_value_response(
                    404,
                    serde_json::json!({ "ok": false, "error": "run not found" }),
                ),
                Err(error) => crate::adapters::http::json_value_response(
                    409,
                    serde_json::json!({ "ok": false, "error": error }),
                ),
            }
        }
        "send" => {
            let Some(run_id) = payload.get("run_id").and_then(serde_json::Value::as_str) else {
                return crate::adapters::http::json_value_response(
                    400,
                    serde_json::json!({ "ok": false, "error": "run_id required" }),
                );
            };
            let Some(text) = payload.get("text").and_then(serde_json::Value::as_str) else {
                return crate::adapters::http::json_value_response(
                    400,
                    serde_json::json!({ "ok": false, "error": "text required" }),
                );
            };
            match crate::slices::web_session::send_delegate_run(
                directory,
                &parent.handle,
                run_id,
                text.to_string(),
            )
            .await
            {
                Ok(()) => crate::adapters::http::json_value_response(
                    200,
                    serde_json::json!({ "ok": true }),
                ),
                Err(error) => crate::adapters::http::json_value_response(
                    409,
                    serde_json::json!({ "ok": false, "error": error }),
                ),
            }
        }
        "cancel" => {
            let Some(run_id) = payload.get("run_id").and_then(serde_json::Value::as_str) else {
                return crate::adapters::http::json_value_response(
                    400,
                    serde_json::json!({ "ok": false, "error": "run_id required" }),
                );
            };
            match crate::slices::web_session::cancel_delegate_run(directory, &parent.handle, run_id)
                .await
            {
                Ok(Some(run)) => crate::adapters::http::json_value_response(
                    200,
                    serde_json::json!({ "ok": true, "run": run_json(&run) }),
                ),
                Ok(None) => crate::adapters::http::json_value_response(
                    404,
                    serde_json::json!({ "ok": false, "error": "run not found" }),
                ),
                Err(error) => crate::adapters::http::json_value_response(
                    409,
                    serde_json::json!({ "ok": false, "error": error }),
                ),
            }
        }
        "list" => match crate::slices::web_session::list_delegate_runs(directory, &parent.handle) {
            Ok(runs) => crate::adapters::http::json_value_response(
                200,
                serde_json::json!({ "ok": true, "runs": runs.iter().map(run_json).collect::<Vec<_>>() }),
            ),
            Err(error) => crate::adapters::http::json_value_response(
                409,
                serde_json::json!({ "ok": false, "error": error }),
            ),
        },
        _ => crate::adapters::http::json_value_response(
            404,
            serde_json::json!({ "ok": false, "error": "unknown delegate verb" }),
        ),
    }
}

pub(crate) fn resolve_child<C, B>(
    state: &WebAppState<C, B>,
    handle: &str,
) -> Option<(Task, DelegateRun)>
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let parent_handle = crate::adapters::delegate_channel::parent_handle(handle)?;
    let parent = {
        let guard = state.shared();
        guard
            .context
            .registry
            .list_tasks()
            .into_iter()
            .find(|task| {
                task.qualified_handle() == parent_handle
                    && task.lifecycle_status != LifecycleStatus::Removed
            })
            .cloned()
    }?;
    let run_id = handle.split_once('~')?.1;
    let run = crate::slices::web_session::delegate_run_status(
        &state.task_session_directory,
        parent_handle,
        run_id,
    )
    .ok()??;
    (run.session_handle == handle).then_some((parent, run))
}

pub(crate) fn child_attach_plan<C, B>(
    state: &WebAppState<C, B>,
    handle: &str,
) -> Option<crate::slices::web_session::SessionAttachPlan>
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let (parent, run) = resolve_child(state, handle)?;
    let agent = match crate::slices::web_session::model_change::agent_client_from_name(&run.harness)
    {
        AgentClient::Other => return None,
        client => client,
    };
    Some(crate::slices::web_session::SessionAttachPlan {
        qualified_handle: handle.to_string(),
        worktree_path: parent.worktree_path.clone(),
        model: run.model.clone(),
        agent,
    })
}

fn delegate_run_title(run: &DelegateRun) -> String {
    let prompt = serde_json::from_str::<serde_json::Value>(&run.artifacts_json)
        .ok()
        .and_then(|value| {
            value
                .get("prompt")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        });
    let Some(prompt) = prompt else {
        return "Delegated run".to_string();
    };
    let first_line = prompt.lines().next().unwrap_or(&prompt);
    if first_line.chars().count() > 60 {
        first_line.chars().take(60).collect()
    } else {
        first_line.to_string()
    }
}

fn delegate_run_task_status(state: DelegateRunState) -> &'static str {
    match state {
        DelegateRunState::Queued | DelegateRunState::Running => "running",
        DelegateRunState::Completed => "idle",
        DelegateRunState::Failed | DelegateRunState::Cancelled => "error",
    }
}

pub(crate) fn child_task_detail<C, B>(
    state: &WebAppState<C, B>,
    handle: &str,
) -> Option<serde_json::Value>
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let (parent, run) = resolve_child(state, handle)?;
    let mut value = {
        let guard = state.shared();
        let overlaid = state.task_session_directory.live_overlay(&guard.context);
        let context = overlaid.as_ref().unwrap_or(&guard.context);
        let detail =
            crate::slices::cockpit::browser_task_detail_view(context, &parent.qualified_handle())?;
        serde_json::to_value(detail).ok()?
    };
    let agent = match crate::slices::web_session::model_change::agent_client_from_name(&run.harness)
    {
        AgentClient::Other => return None,
        client => client,
    };
    if let serde_json::Value::Object(ref mut map) = value {
        map.insert("qualified_handle".to_string(), serde_json::json!(handle));
        map.insert(
            "title".to_string(),
            serde_json::json!(delegate_run_title(&run)),
        );
        map.insert(
            "agent".to_string(),
            serde_json::json!(format!("{:?}", agent)),
        );
        map.insert(
            "status".to_string(),
            serde_json::json!(delegate_run_task_status(run.state)),
        );
        map.insert("status_explanation".to_string(), serde_json::Value::Null);
        map.insert("actions".to_string(), serde_json::json!([]));
        map.insert("session_capable".to_string(), serde_json::json!(true));
        map.insert("tmux_session".to_string(), serde_json::json!(""));
        map.insert(
            "parent_handle".to_string(),
            serde_json::json!(parent.qualified_handle()),
        );
        map.insert("run".to_string(), run_json(&run));
    }
    Some(value)
}

pub(crate) async fn axum_task_runs<C, B>(
    state: WebAppState<C, B>,
    task_handle: String,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let found = {
        let guard = state.shared();
        guard.context.registry.list_tasks().into_iter().any(|task| {
            task.qualified_handle() == task_handle
                && task.lifecycle_status != LifecycleStatus::Removed
        })
    };
    if !found {
        return crate::adapters::http::json_value_response(
            404,
            serde_json::json!({ "ok": false, "error": "task not found" }),
        );
    }
    match crate::slices::web_session::list_delegate_runs(
        &state.task_session_directory,
        &task_handle,
    ) {
        Ok(runs) => crate::adapters::http::json_value_response(
            200,
            serde_json::json!({ "ok": true, "runs": runs.iter().map(run_json).collect::<Vec<_>>() }),
        ),
        Err(error) => crate::adapters::http::json_value_response(
            409,
            serde_json::json!({ "ok": false, "error": error }),
        ),
    }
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

#[derive(Debug, PartialEq, Eq)]
struct SpawnGroup {
    group_id: Option<String>,
    node_key: Option<String>,
    depends_on: Vec<String>,
}

fn parse_spawn_group(payload: &serde_json::Value) -> Result<SpawnGroup, &'static str> {
    let group_id = match parse_spawn_key(payload.get("group")) {
        Ok(value) => value,
        Err(()) => return Err("invalid group"),
    };
    let node_key = match parse_spawn_key(payload.get("node")) {
        Ok(value) => value,
        Err(()) => return Err("invalid node"),
    };
    let depends_on = match parse_spawn_after(payload.get("after")) {
        Ok(value) => value,
        Err(()) => return Err("invalid after"),
    };
    if group_id.is_none() && (node_key.is_some() || !depends_on.is_empty()) {
        return Err("group required for node or after");
    }
    if depends_on
        .iter()
        .any(|key| node_key.as_deref() == Some(key.as_str()))
    {
        return Err("node cannot depend on itself");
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

fn run_json(run: &DelegateRun) -> serde_json::Value {
    serde_json::json!({
        "run_id": run.run_id,
        "task_handle": run.task_handle,
        "session_handle": run.session_handle,
        "harness": run.harness,
        "model": run.model,
        "state": run.state.as_str(),
        "access": run.access.as_str(),
        "resources": run.resources,
        "group_id": run.group_id,
        "node_key": run.node_key,
        "depends_on": run.depends_on,
        "isolation": run.isolation,
        "deadline_unix_ms": run.deadline_unix_ms,
        "report_path": run.report_path,
        "scope": serde_json::from_str::<serde_json::Value>(&run.scope_json).unwrap_or(serde_json::json!([])),
        "artifacts": serde_json::from_str::<serde_json::Value>(&run.artifacts_json).unwrap_or(serde_json::json!([])),
        "created_unix_ms": run.created_unix_ms,
        "updated_unix_ms": run.updated_unix_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::{parse_spawn_group, SpawnGroup};

    fn parsed(value: serde_json::Value) -> Result<SpawnGroup, &'static str> {
        parse_spawn_group(&value)
    }

    #[test]
    fn spawn_group_accepts_textual_node_and_deduped_after() {
        let payload =
            serde_json::json!({ "group": "plan-1", "node": "b", "after": ["a", "a", "c"] });
        let parsed = parsed(payload).unwrap();
        assert_eq!(parsed.group_id.as_deref(), Some("plan-1"));
        assert_eq!(parsed.node_key.as_deref(), Some("b"));
        assert_eq!(parsed.depends_on, vec!["a".to_string(), "c".to_string()]);
    }

    #[test]
    fn spawn_group_requires_group_for_node_and_after() {
        assert_eq!(
            parsed(serde_json::json!({ "node": "b" })),
            Err("group required for node or after")
        );
        assert_eq!(
            parsed(serde_json::json!({ "after": ["a"] })),
            Err("group required for node or after")
        );
    }

    #[test]
    fn spawn_group_rejects_self_dependency() {
        assert_eq!(
            parsed(serde_json::json!({ "group": "g", "node": "a", "after": ["a"] })),
            Err("node cannot depend on itself")
        );
    }

    #[test]
    fn spawn_group_rejects_keys_outside_the_alphabet() {
        assert_eq!(
            parsed(serde_json::json!({ "group": "bad group" })),
            Err("invalid group")
        );
        assert_eq!(
            parsed(serde_json::json!({ "group": "g", "node": "" })),
            Err("invalid node")
        );
        assert_eq!(
            parsed(serde_json::json!({ "group": "g", "after": ["a b"] })),
            Err("invalid after")
        );
    }
}

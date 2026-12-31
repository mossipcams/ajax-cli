use ajax_core::adapters::CommandRunner;
use ajax_core::models::{AgentClient, LifecycleStatus, Task};
use ajax_core::registry::{DelegateGroup, DelegateRun, DelegateRunState, Registry};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::HeaderMap,
    response::Response as AxumResponse,
};
use std::collections::HashMap;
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
        .route(
            "/api/delegate/group/{verb}",
            axum::routing::post(axum_delegate_group::<C, B>),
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
    delegate_request(state, verb, headers, body).await
}

async fn axum_delegate_group<C, B>(
    State(state): State<WebAppState<C, B>>,
    Path(verb): Path<String>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    delegate_request(state, format!("group/{verb}"), headers, body).await
}

fn lookup_parent<C, B>(
    state: &WebAppState<C, B>,
    handle: &str,
) -> Option<crate::slices::web_session::ParentTask>
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let guard = state.shared();
    guard
        .context
        .registry
        .list_tasks()
        .into_iter()
        .find(|task| {
            task.qualified_handle() == handle && task.lifecycle_status != LifecycleStatus::Removed
        })
        .map(|task| crate::slices::web_session::ParentTask {
            handle: handle.to_string(),
            worktree_path: task.worktree_path.clone(),
        })
}

async fn apply_cancel_run(
    directory: &std::sync::Arc<crate::slices::web_session::TaskSessionDirectory>,
    parent: &crate::slices::web_session::ParentTask,
    verb: &str,
    run_id: &str,
    allow_out_of_scope: bool,
) -> AxumResponse {
    match verb {
        "apply" => {
            let applied = crate::slices::web_session::apply_delegate_run_checked(
                directory,
                parent,
                run_id,
                allow_out_of_scope,
            )
            .await;
            match applied {
                Ok(run) => crate::adapters::http::json_value_response(
                    200,
                    serde_json::json!({ "ok": true, "run": run_json(&run) }),
                ),
                Err(error) => crate::adapters::http::json_value_response(
                    400,
                    serde_json::json!({ "ok": false, "error": error }),
                ),
            }
        }
        "cancel" => {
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
        _ => crate::adapters::http::json_value_response(
            404,
            serde_json::json!({ "ok": false, "error": "unknown delegate verb" }),
        ),
    }
}

pub(crate) async fn axum_task_run_action<C, B>(
    state: WebAppState<C, B>,
    task_handle: String,
    run_id: String,
    verb: String,
    headers: HeaderMap,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if let Some(response) = super::task_routes::task_run_origin_guard(&headers) {
        return response;
    }
    let Some(parent) = lookup_parent(&state, &task_handle) else {
        return crate::adapters::http::json_value_response(
            404,
            serde_json::json!({ "ok": false, "error": "task not found" }),
        );
    };
    apply_cancel_run(
        &state.task_session_directory,
        &parent,
        &verb,
        &run_id,
        false,
    )
    .await
}

async fn delegate_request<C, B>(
    state: WebAppState<C, B>,
    verb: String,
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
    let parent = lookup_parent(&state, &handle);
    let Some(parent) = parent else {
        return crate::adapters::http::json_value_response(
            404,
            serde_json::json!({ "ok": false, "error": "task not found" }),
        );
    };
    let directory = &state.task_session_directory;
    match verb.as_str() {
        "spawn" => {
            let request = match crate::slices::web_session::parse_spawn(&payload) {
                Ok(request) => request,
                Err(error) => {
                    return crate::adapters::http::json_value_response(
                        400,
                        serde_json::json!({ "ok": false, "error": error.message }),
                    );
                }
            };
            if let Some(group_id) = request.group_id.as_deref() {
                if let Err((status, error)) = directory.group_spawn_gate(&parent.handle, group_id) {
                    return delegate_error(status, &error);
                }
            }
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
        "apply" => {
            let Some(run_id) = payload.get("run_id").and_then(serde_json::Value::as_str) else {
                return crate::adapters::http::json_value_response(
                    400,
                    serde_json::json!({ "ok": false, "error": "run_id required" }),
                );
            };
            let allow_out_of_scope = payload
                .get("allow_out_of_scope")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            apply_cancel_run(directory, &parent, "apply", run_id, allow_out_of_scope).await
        }
        "retry" => {
            let Some(run_id) = payload.get("run_id").and_then(serde_json::Value::as_str) else {
                return delegate_error(400, "run_id required");
            };
            let Some(findings) = payload.get("prompt").and_then(serde_json::Value::as_str) else {
                return delegate_error(400, "prompt required");
            };
            let model = payload.get("model").and_then(serde_json::Value::as_str);
            match crate::slices::web_session::retry_delegate_run(
                directory, &parent, run_id, findings, model,
            )
            .await
            {
                Ok(run) => crate::adapters::http::json_value_response(
                    200,
                    serde_json::json!({ "ok": true, "run": run_json(&run) }),
                ),
                Err(error) => delegate_error(400, &error),
            }
        }
        "discard" => {
            let Some(run_id) = payload.get("run_id").and_then(serde_json::Value::as_str) else {
                return delegate_error(400, "run_id required");
            };
            match crate::slices::web_session::discard_delegate_run(directory, &parent, run_id).await
            {
                Ok(run) => crate::adapters::http::json_value_response(
                    200,
                    serde_json::json!({ "ok": true, "run": run_json(&run) }),
                ),
                Err(error) => delegate_error(400, &error),
            }
        }
        "routes" => {
            let mut body = crate::slices::web_session::delegate_routes(directory, &parent).await;
            if let serde_json::Value::Object(ref mut map) = body {
                map.insert("ok".to_string(), serde_json::json!(true));
            }
            crate::adapters::http::json_value_response(200, body)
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
            apply_cancel_run(directory, &parent, "cancel", run_id, false).await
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
        "group/open" => {
            let group_id = payload.get("group_id").and_then(serde_json::Value::as_str);
            let title = payload.get("title").and_then(serde_json::Value::as_str);
            match directory.group_open(&parent.handle, group_id, title) {
                Ok(group) => group_ok(200, &group, &[]),
                Err((status, error)) => delegate_error(status, &error),
            }
        }
        "group/status" | "group/cancel" | "group/close" => {
            let Some(group_id) = payload.get("group_id").and_then(serde_json::Value::as_str) else {
                return delegate_error(400, "group_id required");
            };
            let handle = &parent.handle;
            let result = match verb.as_str() {
                "group/status" => directory.group_status(handle, group_id),
                "group/close" => directory.group_close(handle, group_id),
                _ => directory.group_cancel(handle, group_id).await,
            };
            match result {
                Ok((group, runs)) => group_ok(200, &group, &runs),
                Err((status, error)) => delegate_error(status, &error),
            }
        }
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
    query: Option<String>,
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
        Ok(runs) => {
            let runs = crate::slices::web_session::runs_for_details(runs, query.as_deref());
            let titles = state.task_session_directory.group_titles(&task_handle);
            crate::adapters::http::json_value_response(
                200,
                serde_json::json!({
                    "ok": true,
                    "runs": runs
                        .iter()
                        .map(|run| run_json_with_group_title(run, &titles))
                        .collect::<Vec<_>>(),
                }),
            )
        }
        Err(error) => crate::adapters::http::json_value_response(
            409,
            serde_json::json!({ "ok": false, "error": error }),
        ),
    }
}

fn run_json_with_group_title(
    run: &DelegateRun,
    titles: &HashMap<String, String>,
) -> serde_json::Value {
    let title = run
        .group_id
        .as_deref()
        .and_then(|group_id| titles.get(group_id))
        .cloned();
    let mut value = run_json(run);
    if let serde_json::Value::Object(ref mut map) = value {
        map.insert("group_title".to_string(), serde_json::json!(title));
    }
    value
}

fn run_json(run: &DelegateRun) -> serde_json::Value {
    let mut value = serde_json::json!({
        "run_id": run.run_id,
        "task_handle": run.task_handle,
        "session_handle": run.session_handle,
        "harness": run.harness,
        "model": run.model,
        "state": run.state.as_str(),
        "access": run.access.as_str(),
        "group_id": run.group_id,
        "isolation": run.isolation,
        "base_commit": run.base_commit,
        "worktree_path": run.worktree_path,
        "apply_state": run.apply_state,
        "deadline_unix_ms": run.deadline_unix_ms,
        "report_path": run.report_path,
        "scope": serde_json::from_str::<serde_json::Value>(&run.scope_json).unwrap_or(serde_json::json!([])),
        "artifacts": serde_json::from_str::<serde_json::Value>(&run.artifacts_json).unwrap_or(serde_json::json!([])),
        "created_unix_ms": run.created_unix_ms,
        "updated_unix_ms": run.updated_unix_ms,
    });
    if let serde_json::Value::Object(ref mut map) = value {
        map.extend(crate::slices::web_session::native_api_fields(run));
    }
    value
}

fn group_body(group: &DelegateGroup, runs: &[DelegateRun]) -> serde_json::Value {
    let count = |state: DelegateRunState| runs.iter().filter(|run| run.state == state).count();
    let queued = count(DelegateRunState::Queued);
    let running = count(DelegateRunState::Running);
    serde_json::json!({
        "ok": true,
        "group": group_json(group),
        "runs": runs.iter().map(run_json).collect::<Vec<_>>(),
        "counts": {
            "queued": queued,
            "running": running,
            "completed": count(DelegateRunState::Completed),
            "failed": count(DelegateRunState::Failed),
            "cancelled": count(DelegateRunState::Cancelled),
            "active": queued + running,
        },
    })
}

fn group_json(group: &DelegateGroup) -> serde_json::Value {
    serde_json::json!({
        "group_id": group.group_id,
        "task_handle": group.task_handle,
        "title": group.title,
        "state": group.state.as_str(),
        "created_unix_ms": group.created_unix_ms,
        "updated_unix_ms": group.updated_unix_ms,
    })
}

fn group_ok(status: u16, group: &DelegateGroup, runs: &[DelegateRun]) -> AxumResponse {
    crate::adapters::http::json_value_response(status, group_body(group, runs))
}

fn delegate_error(status: u16, error: &str) -> AxumResponse {
    crate::adapters::http::json_value_response(
        status,
        serde_json::json!({ "ok": false, "error": error }),
    )
}

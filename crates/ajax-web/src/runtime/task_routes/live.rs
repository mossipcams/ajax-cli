use crate::runtime::bridge::{
    handle_action_request, operation_error_response, operation_success_response, ActionFailure,
    MobileActionRequest, RuntimeBridge,
};
use crate::runtime::operator_input_sink;
use crate::runtime::state::{GateRejection, WebAppState};
use crate::slices::operate::{format_operate_error, operate_error_code};
use crate::slices::web_session::{deliver_remediation, PersistSessionModel, TaskSessionDirectory};
use crate::{
    adapters::{
        http::{
            json_value_response, operation_response_with_request_id, response_from_web_error,
            text_axum_response,
        },
        skills::resolve_skill_path,
    },
    WebError,
};
use ajax_core::{
    adapters::CommandRunner,
    commands::CommandContext,
    models::{AgentClient, TaskId},
    registry::{InMemoryRegistry, Registry as _},
    remediation,
};
use axum::{
    body::Bytes,
    extract::{
        ws::WebSocketUpgrade, FromRequestParts, Path as AxumPath, Request as AxumRequest, State,
    },
    http::{header, HeaderMap},
    response::Response as AxumResponse,
    Json,
};
use std::sync::Arc;

use super::sandbox::axum_task_sandbox_post;

fn websocket_upgrade_guard(req: &AxumRequest) -> Option<AxumResponse> {
    if !req
        .headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    {
        return Some(text_axum_response(400, "websocket upgrade required"));
    }
    if !websocket_origin_allowed(req.headers()) {
        return Some(text_axum_response(403, "websocket origin forbidden"));
    }
    None
}

pub(crate) async fn axum_task_terminal<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if let Some(response) = websocket_upgrade_guard(&req) {
        return response;
    }
    state.mark_browser_cockpit_seen();

    let plan = {
        let guard = state.shared();
        match crate::slices::terminal::prepare_task_terminal(&guard.context, &handle) {
            Ok(plan) => plan,
            Err(crate::slices::terminal::TerminalRouteError::TaskNotFound) => {
                return json_value_response(
                    404,
                    serde_json::json!({ "ok": false, "error": "task not found" }),
                );
            }
            Err(crate::slices::terminal::TerminalRouteError::SessionMissing) => {
                return json_value_response(
                    409,
                    serde_json::json!({ "ok": false, "error": "tmux session missing" }),
                );
            }
        }
    };

    let seed_history = crate::adapters::terminal_pty::seed_history_from_query(req.uri().query());
    let client_id = crate::adapters::terminal_pty::client_id_from_query(req.uri().query());
    let on_operator_input = operator_input_sink(&state, plan.qualified_handle.clone());
    let (mut parts, body) = req.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(upgrade) => upgrade,
        Err(_) => return text_axum_response(400, "websocket upgrade required"),
    };
    let _ = body;
    upgrade.on_upgrade(move |socket| async move {
        crate::adapters::terminal_pty::bridge_task_terminal_socket(
            socket,
            plan,
            seed_history,
            client_id,
            on_operator_input,
        )
        .await;
    })
}

pub(crate) async fn axum_task_stt<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if let Some(response) = websocket_upgrade_guard(&req) {
        return response;
    }

    let task_found = {
        let guard = state.shared();
        guard
            .context
            .registry
            .list_tasks()
            .into_iter()
            .any(|task| task.qualified_handle() == handle)
    };
    if !task_found {
        return json_value_response(
            404,
            serde_json::json!({ "ok": false, "error": "task not found" }),
        );
    }

    let provider = Arc::clone(&state.stt_provider);
    let finalization_timeout_ms = state.stt_finalization_timeout_ms;
    let phrase_end_silence_ms = state.stt_phrase_end_silence_ms;
    let pause_grace_period_ms = state.stt_pause_grace_period_ms;
    let language = state.stt_language.clone();
    let (mut parts, body) = req.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(upgrade) => upgrade,
        Err(_) => return text_axum_response(400, "websocket upgrade required"),
    };
    let _ = body;
    upgrade.on_upgrade(move |socket| async move {
        crate::adapters::stt_provider::bridge_task_stt_socket(
            socket,
            provider,
            finalization_timeout_ms,
            phrase_end_silence_ms,
            pause_grace_period_ms,
            language,
        )
        .await;
    })
}

pub(crate) async fn axum_task_session<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if let Some(response) = websocket_upgrade_guard(&req) {
        return response;
    }
    state.mark_browser_cockpit_seen();

    let model_raw = req
        .uri()
        .query()
        .and_then(|query| {
            query.split('&').find_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                (key == "model").then_some(value)
            })
        })
        .map(percent_decode_model)
        .unwrap_or_else(|| "auto".to_string());

    let client_cursor = req
        .uri()
        .query()
        .and_then(|query| crate::slices::web_session::parse_client_cursor(Some(query)));

    let tail_snapshot = crate::slices::web_session::parse_tail_snapshot_flag(req.uri().query());

    let prepare_result = match super::super::delegate_routes::child_attach_plan(&state, &handle) {
        Some(plan) => Ok(plan),
        None => {
            let state_for_prepare = state.clone();
            let handle_for_prepare = handle.clone();
            tokio::task::spawn_blocking(move || {
                state_for_prepare.prepare_task_session_attach(&handle_for_prepare, &model_raw)
            })
            .await
            .unwrap_or(Err(
                crate::slices::web_session::SessionRouteError::NotOrchestrationChat,
            ))
        }
    };

    let plan = match prepare_result {
        Ok(plan) => plan,
        Err(crate::slices::web_session::SessionRouteError::TaskNotFound) => {
            return json_value_response(
                404,
                serde_json::json!({ "ok": false, "error": "task not found" }),
            );
        }
        Err(crate::slices::web_session::SessionRouteError::WorktreeMissing) => {
            return json_value_response(
                409,
                serde_json::json!({ "ok": false, "error": "worktree missing" }),
            );
        }
        Err(crate::slices::web_session::SessionRouteError::NotOrchestrationChat) => {
            return json_value_response(
                409,
                serde_json::json!({ "ok": false, "error": "session chat requires a provisioned ACP task" }),
            );
        }
        Err(crate::slices::web_session::SessionRouteError::PromotionNotSaved) => {
            return json_value_response(
                500,
                serde_json::json!({ "ok": false, "error": "ACP Chat promotion could not be saved" }),
            );
        }
    };

    let directory = Arc::clone(&state.task_session_directory);
    let state_for_persist = state.clone();
    let handle_for_persist = plan.qualified_handle.clone();
    let persist_session_model: PersistSessionModel = Arc::new(move |model: &str| {
        state_for_persist.persist_task_session_model(&handle_for_persist, model)
    });
    let (mut parts, body) = req.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(upgrade) => upgrade,
        Err(_) => return text_axum_response(400, "websocket upgrade required"),
    };
    let _ = body;
    upgrade.on_upgrade(move |socket| async move {
        crate::slices::web_session::bridge_task_session_socket(
            socket,
            directory,
            plan,
            client_cursor,
            tail_snapshot,
            Some(persist_session_model),
        )
        .await;
    })
}

pub(crate) fn origin_host_matches(headers: &HeaderMap, origin: &str) -> bool {
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    origin_authority(origin).is_some_and(|authority| authority.eq_ignore_ascii_case(host))
}

pub(crate) fn websocket_origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    origin_host_matches(headers, origin)
}

pub(crate) fn origin_authority(origin: &str) -> Option<&str> {
    let (scheme, rest) = origin.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let authority = rest.split('/').next()?;
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return None;
    }
    Some(authority)
}

fn percent_decode_model(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2])) {
                out.push(char::from(hi * 16 + lo));
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            out.push(' ');
        } else {
            out.push(char::from(bytes[i]));
        }
        i += 1;
    }
    out
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) async fn axum_task_post<C, B>(
    State(state): State<WebAppState<C, B>>,
    AxumPath(handle): AxumPath<String>,
    body: Bytes,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if let Some(task_handle) = handle.strip_suffix("/sandbox") {
        return axum_task_sandbox_post(State(state), percent_decode_model(task_handle), body).await;
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct SwapAgentRequest {
        agent: String,
        #[serde(default)]
        model: Option<serde_json::Value>,
    }

    let Ok(request) = serde_json::from_slice::<SwapAgentRequest>(&body) else {
        return json_value_response(
            404,
            serde_json::json!({ "ok": false, "error": "not found" }),
        );
    };
    if request.model.is_some() {
        return json_value_response(
            400,
            serde_json::json!({
                "ok": false,
                "error": "Harness Switch does not accept a model; change it after connecting",
                "code": "unsupported_capability",
            }),
        );
    }
    let handle = percent_decode_model(&handle);
    let directory = Arc::clone(&state.task_session_directory);
    let handle_for_apply = handle.clone();
    let reset_harness = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reset_flag = std::sync::Arc::clone(&reset_harness);
    let worktree_for_apply = std::sync::Arc::new(std::sync::Mutex::new(None::<std::path::PathBuf>));
    let worktree_slot = std::sync::Arc::clone(&worktree_for_apply);
    let agent_for_reset = request.agent.clone();
    let previous_harness =
        std::sync::Arc::new(std::sync::Mutex::new(None::<(AgentClient, Option<String>)>));
    let previous_slot = std::sync::Arc::clone(&previous_harness);
    let rollback_state = state.clone();
    let same_harness = {
        let guard = state.shared();
        guard
            .context
            .registry
            .list_tasks()
            .into_iter()
            .find(|task| task.qualified_handle() == handle)
            .map(|task| {
                *worktree_slot.lock().unwrap() = Some(task.worktree_path.clone());
                !crate::slices::web_session::model_change::swap_resets_harness_context(
                    task.selected_agent,
                    &request.agent,
                )
            })
            .unwrap_or(false)
    };

    if same_harness {
        return json_value_response(
            400,
            serde_json::json!({
                "ok": false,
                "error": "same-harness model changes use in-session config chips, not Switch",
                "code": "unsupported_capability",
            }),
        );
    }

    let response = tokio::task::spawn_blocking(move || {
        let _flight = state.refresh_flight.blocking_lock();
        let _lane = state.control_lane.blocking_lock();
        state.run_optimistic(
            None,
            "cockpit state changed while the harness swap was running",
            |context, _runner, bridge| {
                let before_swap = context.clone();
                *previous_slot.lock().unwrap() = before_swap
                    .registry
                    .get_task(&TaskId::new(handle.clone()))
                    .map(|task| {
                        (
                            task.selected_agent,
                            task.session_model().map(str::to_string),
                        )
                    });
                let result =
                    crate::slices::operate::swap_task_agent(context, &handle, &request.agent, None);
                match result {
                    Ok(outcome) => {
                        if let Err(error) = bridge.persist_registry_snapshot(context) {
                            *context = before_swap;
                            return (response_from_web_error(error, None), false);
                        }
                        reset_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        let response = match operation_success_response(outcome, context) {
                            Ok(response) => response,
                            Err(error) => response_from_web_error(error, None),
                        };
                        (response, true)
                    }
                    Err(error) => {
                        let status = match error {
                            crate::slices::operate::OperateError::Command(
                                ajax_core::commands::CommandError::TaskNotFound(_),
                                _,
                            ) => 404,
                            crate::slices::operate::OperateError::UnsupportedCapability(_) => 400,
                            _ => 409,
                        };
                        let body = serde_json::json!({
                            "ok": false,
                            "error": crate::slices::operate::format_operate_error(&error),
                            "code": crate::slices::operate::operate_error_code(&error),
                        });
                        (
                            match crate::runtime::json_response(status, body) {
                                Ok(response) => response,
                                Err(error) => response_from_web_error(error, None),
                            },
                            false,
                        )
                    }
                }
            },
        )
    })
    .await
    .unwrap_or_else(|error| {
        response_from_web_error(
            WebError::CommandFailed(format!("harness swap worker failed: {error}")),
            None,
        )
    });
    let worktree_path = worktree_for_apply.lock().unwrap().clone();
    if reset_harness.load(std::sync::atomic::Ordering::SeqCst) {
        if let Some(worktree) = worktree_path {
            if let Err(error) = crate::slices::web_session::model_change::apply_cross_harness_reset(
                &directory,
                &handle_for_apply,
                &worktree,
                crate::slices::web_session::model_change::agent_client_from_name(&agent_for_reset),
                None,
            )
            .await
            {
                let previous = previous_harness.lock().unwrap().take();
                let error = match previous {
                    Some(previous) => {
                        let target =
                            crate::slices::web_session::model_change::agent_client_from_name(
                                &agent_for_reset,
                            );
                        match rollback_harness_swap(
                            rollback_state,
                            handle_for_apply,
                            target,
                            previous,
                        )
                        .await
                        {
                            Ok(()) => error,
                            Err(rollback_error) => {
                                format!(
                                    "{error}; registry rollback was not saved: {rollback_error}"
                                )
                            }
                        }
                    }
                    None => error,
                };
                return match crate::runtime::json_response(
                    409,
                    serde_json::json!({
                        "ok": false,
                        "error": error,
                        "code": "command_failed",
                    }),
                ) {
                    Ok(response) => response.into_axum_response(),
                    Err(error) => response_from_web_error(error, None).into_axum_response(),
                };
            }
        }
    }
    response.into_axum_response()
}

pub(crate) async fn rollback_harness_swap<C, B>(
    state: WebAppState<C, B>,
    handle: String,
    target: AgentClient,
    previous: (AgentClient, Option<String>),
) -> Result<(), WebError>
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    tokio::task::spawn_blocking(move || {
        let _flight = state.refresh_flight.blocking_lock();
        let _lane = state.control_lane.blocking_lock();
        let (mut context, mut bridge, base_revision) = {
            let guard = state.shared();
            (guard.context.clone(), guard.bridge.clone(), guard.revision)
        };
        let Some(task) = context.registry.get_task_mut(&TaskId::new(handle)) else {
            return Ok(());
        };
        if task.selected_agent != target {
            return Ok(());
        }
        task.selected_agent = previous.0;
        task.set_session_model(previous.1.as_deref());
        let persisted = bridge.persist_registry_snapshot(&mut context);
        state
            .adopt_after_durable_persist(base_revision, "harness rollback conflicted", |guard| {
                guard.context = context;
                guard.bridge = bridge;
            })
            .map_err(WebError::CommandFailed)?;
        persisted
    })
    .await
    .unwrap_or_else(|error| {
        Err(WebError::CommandFailed(format!(
            "harness swap rollback worker failed: {error}"
        )))
    })
}

#[derive(serde::Deserialize)]
pub(in crate::runtime) struct StartTaskBody {
    #[serde(flatten)]
    request: crate::slices::operate::StartTaskRequest,
    #[serde(default)]
    prompt: Option<String>,
}

pub(crate) async fn axum_start_task<C, B>(
    State(state): State<WebAppState<C, B>>,
    Json(StartTaskBody { request, prompt }): Json<StartTaskBody>,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let request_id = request.request_id.trim().to_string();
    if request_id.is_empty() {
        return json_value_response(
            400,
            serde_json::json!({ "ok": false, "error": "request_id is required" }),
        );
    }
    if !crate::slices::operate::supported_start_agent(&request.agent) {
        return json_value_response(
            400,
            serde_json::json!({
                "ok": false,
                "request_id": request_id,
                "error": format!("unsupported agent: {}", request.agent),
            }),
        );
    }
    if request.orchestration_chat && !crate::slices::operate::supports_acp_session(&request.agent) {
        return json_value_response(
            400,
            serde_json::json!({
                "ok": false,
                "request_id": request_id,
                "error": "orchestration chat requires an agent Ajax can start over ACP",
            }),
        );
    }
    let prompt = prompt
        .as_deref()
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .map(str::to_string);
    if prompt.is_some() && !request.orchestration_chat {
        return json_value_response(
            400,
            serde_json::json!({
                "ok": false,
                "request_id": request_id,
                "error": "prompt requires orchestration_chat",
            }),
        );
    }
    let task_key = ajax_core::commands::start_task_identity(&request.repo, &request.title)
        .as_str()
        .to_string();
    if let Err(rejection) = state.operations().try_begin(Some(&request_id), &task_key) {
        return gate_rejection_response(rejection, Some(&request_id), &task_key, "task start");
    }
    let warm_chat = request.orchestration_chat;
    let state_for_finish = state.clone();
    let error_request_id = request_id.clone();
    let task_key_for_finish = task_key.clone();
    let warm_request_id = request_id.clone();
    let started = std::time::Instant::now();
    let response = tokio::task::spawn_blocking(move || {
        let response = state.run_task_start(request, &request_id);
        state.finish_operation(Some(&request_id), &task_key, &response);
        response
    })
    .await
    .unwrap_or_else(|error| {
        let response = response_from_web_error(
            WebError::CommandFailed(format!("task start worker failed: {error}")),
            Some(&error_request_id),
        );
        state_for_finish.finish_operation(Some(&error_request_id), &task_key_for_finish, &response);
        response
    });
    crate::adapters::health::record_stage(
        crate::adapters::health::Stage::Create,
        Some(&task_key_for_finish),
        started.elapsed(),
        response.status_code == 200,
    );
    if warm_chat && response.status_code == 200 {
        warm_task_session(
            state_for_finish,
            task_key_for_finish,
            prompt,
            warm_request_id,
        );
    }
    response.into_axum_response()
}

fn warm_task_session<C, B>(
    state: WebAppState<C, B>,
    handle: String,
    prompt: Option<String>,
    request_id: String,
) where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let directory = Arc::clone(&state.task_session_directory);
    tokio::spawn(async move {
        let started = std::time::Instant::now();
        let prepare_handle = handle.clone();
        let plan = tokio::task::spawn_blocking(move || {
            state.prepare_task_session_attach(&prepare_handle, "auto")
        })
        .await;
        let Ok(Ok(plan)) = plan else {
            tracing::debug!(target: "ajax_web", %handle, "warm start: no session plan");
            return;
        };
        let result = directory
            .acquire(
                &plan.qualified_handle,
                &plan.worktree_path,
                &plan.model,
                plan.agent,
            )
            .await;
        crate::adapters::health::record_stage(
            crate::adapters::health::Stage::AgentStart,
            Some(&handle),
            started.elapsed(),
            result.is_ok(),
        );
        match result {
            Ok(()) => {
                if let Some(prompt) = prompt {
                    if let Err(error) = directory
                        .submit_prompt_with_id(
                            &plan.qualified_handle,
                            request_id,
                            prompt,
                            Vec::new(),
                        )
                        .await
                    {
                        tracing::warn!(
                            target: "ajax_web",
                            %handle,
                            %error,
                            "warm start prompt submit failed"
                        );
                    }
                }
                directory.release(&plan.qualified_handle).await
            }
            Err(error) => {
                tracing::warn!(target: "ajax_web", %handle, %error, "warm start failed")
            }
        }
    });
}

fn gate_rejection_response(
    rejection: GateRejection,
    request_id: Option<&str>,
    task: &str,
    noun: &str,
) -> AxumResponse {
    match rejection {
        GateRejection::Replay(response) => {
            tracing::warn!(
                target: "ajax_web",
                request_id = ?request_id,
                task = %task,
                outcome = "replay",
                "operate gate"
            );
            response.into_axum_response()
        }
        GateRejection::Conflict => {
            tracing::warn!(
                target: "ajax_web",
                request_id = ?request_id,
                task = %task,
                outcome = "conflict",
                "operate gate"
            );
            json_value_response(
                409,
                serde_json::json!({
                    "ok": false,
                    "request_id": request_id,
                    "error": format!("{noun} already in progress"),
                }),
            )
        }
    }
}

fn is_chat_remediation(
    context: &CommandContext<InMemoryRegistry>,
    task_handle: &str,
    action: &str,
) -> bool {
    remediation::is_remediation_action(action)
        && context
            .registry
            .list_tasks()
            .into_iter()
            .any(|task| task.qualified_handle() == task_handle && task.skip_interactive_agent())
}

/// Copies the registry for a chat remediation under a brief shared-state lock, so
/// delivery runs without the control lane or `refresh_flight`.
fn chat_remediation_snapshot<C, B>(
    state: &WebAppState<C, B>,
    request: &MobileActionRequest,
) -> Option<CommandContext<InMemoryRegistry>> {
    let guard = state.shared();
    is_chat_remediation(&guard.context, &request.task_handle, &request.action)
        .then(|| guard.context.clone())
}

async fn chat_remediation_response(
    directory: &Arc<TaskSessionDirectory>,
    context: &CommandContext<InMemoryRegistry>,
    task_handle: &str,
    remediation_id: &str,
) -> Result<crate::adapters::http::Response, WebError> {
    let outcome = deliver_remediation(
        directory,
        context,
        task_handle,
        remediation_id,
        |skill_name| resolve_skill_path(skill_name).map(|path| path.display().to_string()),
    )
    .await;
    match outcome {
        Ok(outcome) => operation_success_response(outcome, context),
        Err(error) => operation_error_response(
            ActionFailure {
                message: format_operate_error(&error),
                code: operate_error_code(&error).to_string(),
                state_changed: false,
            },
            context,
        ),
    }
}

pub(crate) async fn axum_action<C, B>(
    State(state): State<WebAppState<C, B>>,
    body: Bytes,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let request: MobileActionRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(error) => {
            return json_value_response(
                400,
                serde_json::json!({
                    "ok": false,
                    "error": format!("json parse failed: {error}"),
                }),
            );
        }
    };
    state.mark_browser_cockpit_seen();
    let request_id = request.request_id.clone();
    let task_key = request.task_handle.clone();
    let action = request.action.clone();
    if let Err(rejection) = state
        .operations()
        .try_begin(request_id.as_deref(), &task_key)
    {
        return gate_rejection_response(rejection, request_id.as_deref(), &task_key, "operation");
    }

    tracing::info!(
        target: "ajax_web",
        request_id = ?request_id,
        task = %task_key,
        action = %action,
        "operate begin"
    );

    let log_request_id = request_id.clone();
    let log_task_key = task_key.clone();
    let log_action = action.clone();
    let state_for_finish = state.clone();
    let error_request_id = request_id.clone();
    let task_key_for_finish = task_key.clone();
    let cleanup_after_drop = action == "drop";
    let directory = Arc::clone(&state.task_session_directory);
    let handle_for_cleanup = task_key.clone();
    let response = if let Some(context) = chat_remediation_snapshot(&state, &request) {
        let delivery_state = state.clone();
        let delivery_directory = Arc::clone(&directory);
        let delivery = tokio::spawn(async move {
            let response = match chat_remediation_response(
                &delivery_directory,
                &context,
                &request.task_handle,
                &request.action,
            )
            .await
            {
                Ok(response) => operation_response_with_request_id(response, request_id.as_deref()),
                Err(error) => response_from_web_error(error, request_id.as_deref()),
            };
            delivery_state.finish_operation(request_id.as_deref(), &task_key, &response);
            response
        });
        delivery.await.unwrap_or_else(|error| {
            let response = response_from_web_error(
                WebError::CommandFailed(format!("operation worker failed: {error}")),
                error_request_id.as_deref(),
            );
            state_for_finish.finish_operation(
                error_request_id.as_deref(),
                &task_key_for_finish,
                &response,
            );
            response
        })
    } else {
        let skip_refresh_flight = action == "resume";
        tokio::task::spawn_blocking(move || {
            let _flight = (!skip_refresh_flight).then(|| state.refresh_flight.blocking_lock());
            let _lane = state.control_lane.blocking_lock();
            let response = state.run_optimistic(
                request_id.as_deref(),
                "cockpit state changed while operation was running",
                |context, runner, bridge| match handle_action_request(
                    request, context, runner, bridge,
                ) {
                    Ok((response, durable)) => (
                        operation_response_with_request_id(response, request_id.as_deref()),
                        durable,
                    ),
                    Err(error) => (response_from_web_error(error, request_id.as_deref()), false),
                },
            );
            state.finish_operation(request_id.as_deref(), &task_key, &response);
            response
        })
        .await
        .unwrap_or_else(|error| {
            let response = response_from_web_error(
                WebError::CommandFailed(format!("operation worker failed: {error}")),
                error_request_id.as_deref(),
            );
            state_for_finish.finish_operation(
                error_request_id.as_deref(),
                &task_key_for_finish,
                &response,
            );
            response
        })
    };

    if response.status_code >= 400 {
        tracing::warn!(
            target: "ajax_web",
            request_id = ?log_request_id,
            task = %log_task_key,
            action = %log_action,
            status = response.status_code,
            outcome = "err",
            "operate end"
        );
    } else {
        tracing::info!(
            target: "ajax_web",
            request_id = ?log_request_id,
            task = %log_task_key,
            action = %log_action,
            status = response.status_code,
            outcome = "ok",
            "operate end"
        );
    }

    if cleanup_after_drop && response.status_code < 400 {
        directory.cleanup_session(&handle_for_cleanup).await;
    }

    response.into_axum_response()
}

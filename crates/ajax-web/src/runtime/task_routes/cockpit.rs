use crate::adapters::http::Response;
use crate::runtime::bridge::RuntimeBridge;
use crate::runtime::state::{CockpitCacheEntry, WebAppState, WebSharedState};
use crate::{
    adapters::http::{
        json_response, json_value_response, response_from_web_error, web_error_response,
    },
    slices::{
        cockpit,
        diff_review::{list_task_pull_requests, task_diff_projection, DiffReviewRouteError},
        web_session::owned_session_handles,
    },
    WebError,
};
use ajax_core::{
    adapters::CommandRunner,
    agent_notification::{
        pending_for_task, record_delivery, AgentNotificationDelivery,
        AgentNotificationDeliveryStatus,
    },
    commands::CommandContext,
    registry::{InMemoryRegistry, Registry},
    runtime_refresh::RefreshTier,
};
use axum::{
    extract::{rejection::JsonRejection, Json, Path as AxumPath, Request as AxumRequest, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response as AxumResponse},
};
use std::{sync::Arc, time::Instant};

use super::live::{axum_task_session, axum_task_stt, axum_task_terminal, origin_host_matches};
use super::sandbox::axum_task_sandbox_get;

pub(crate) const AJAX_FOREGROUND_HEADER: &str = "x-ajax-foreground";

fn request_marks_foreground_presence(headers: &HeaderMap) -> bool {
    headers
        .get(AJAX_FOREGROUND_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim() == "1" || value.trim().eq_ignore_ascii_case("true"))
}

fn error_response(status: u16, error: impl Into<String>) -> AxumResponse {
    let body = serde_json::json!({ "ok": false, "error": error.into() });
    json_value_response(status, body)
}

async fn blocking_worker<T, F>(label: &str, work: F) -> Result<T, WebError>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        let message = format!("{label} worker failed: {error}");
        WebError::CommandFailed(message)
    })
}

fn applied_state<C, B>(
    guard: &WebSharedState<C, B>,
) -> (CommandContext<InMemoryRegistry>, C, B, u64)
where
    C: Clone,
    B: Clone,
{
    (
        guard.context.clone(),
        guard.runner.clone(),
        guard.bridge.clone(),
        guard.revision,
    )
}

#[derive(serde::Deserialize)]
pub(crate) struct PresenceRequest {
    visible: bool,
}

pub(crate) async fn axum_presence<C, B>(
    State(state): State<WebAppState<C, B>>,
    body: Result<Json<PresenceRequest>, JsonRejection>,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let Json(request) = match body.map_err(|error| error_response(400, error.body_text())) {
        Ok(request) => request,
        Err(response) => return response,
    };
    if request.visible {
        state.mark_browser_cockpit_seen();
    } else {
        state.clear_browser_cockpit_seen();
    }
    json_value_response(200, serde_json::json!({ "ok": true }))
}

pub(crate) async fn axum_cockpit<C, B>(
    State(state): State<WebAppState<C, B>>,
    headers: HeaderMap,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    if request_marks_foreground_presence(&headers) {
        state.mark_browser_cockpit_seen();
    }
    current_projection_response(&state)
}

/// The current shared projection, served without running or applying a refresh.
fn current_projection_response<C, B>(state: &WebAppState<C, B>) -> AxumResponse {
    let context = {
        let guard = state.shared();
        match state.task_session_directory.live_overlay(&guard.context) {
            Some(overlaid) => overlaid,
            None => guard.context.clone(),
        }
    };
    cockpit_response(&state.state_dir, &context)
        .map_or_else(web_error_response, Response::into_axum_response)
}

pub(crate) async fn refresh_cockpit_and_cache<C, B>(
    state: &WebAppState<C, B>,
    tier: RefreshTier,
    deliver_notifications: bool,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let state = state.clone();
    blocking_worker("cockpit refresh", move || {
        let _flight = state.refresh_flight.blocking_lock();
        refresh_cockpit_and_cache_locked(&state, tier, deliver_notifications)
    })
    .await
    .unwrap_or_else(web_error_response)
}

/// Runs one refresh. The caller holds `refresh_flight`. The probe runs on a
/// clone without `control_lane`; the apply (revision check, persist, swap, cache
/// fill) takes `control_lane` with a blocking lock and releases it. Deliveries
/// then run without the lane and are recorded under it by `deliver_and_record`.
/// Operations hold `refresh_flight` before the lane, so no operation can hold
/// the lane while this refresh is in flight; only brief session writes can, and
/// a probe whose base revision moved because of one is discarded and redone by
/// the next tick.
fn refresh_cockpit_and_cache_locked<C, B>(
    state: &WebAppState<C, B>,
    tier: RefreshTier,
    deliver_notifications: bool,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    if let Some(response) = state.cached_cockpit_response() {
        return response.into_axum_response();
    }

    let (mut context, mut runner, mut bridge, base_revision) = applied_state(&state.shared());
    let probe = bridge.refresh_cockpit(&mut context, &mut runner, tier, deliver_notifications);

    let lane = state.control_lane.blocking_lock();
    if state.shared().revision != base_revision {
        drop(lane);
        return current_projection_response(state);
    }
    let served = match probe {
        Ok(true) => bridge.persist_registry_snapshot(&mut context),
        Ok(false) => Ok(()),
        Err(error) => Err(error),
    }
    .and_then(|()| cockpit_response(&state.state_dir, &context))
    .and_then(|raw| served_response(state, &context, &raw).map(|served| (raw, served)));
    let (response, served) = match served {
        Ok(served) => served,
        Err(error) => {
            drop(lane);
            return web_error_response(error);
        }
    };
    {
        let mut guard = state.shared();
        if guard.revision == base_revision {
            let owned_task_removed = !owned_session_handles(&context)
                .is_superset(&owned_session_handles(&guard.context));
            guard.context = context;
            guard.bridge = bridge;
            if owned_task_removed {
                state.cleanup_unowned_sessions();
            }
            guard.cockpit_cache = Some(CockpitCacheEntry {
                response,
                cached_at: Instant::now(),
                revision: guard.revision,
            });
        }
    }
    drop(lane);
    deliver_and_record(state, deliver_notifications).unwrap_or_else(|| served.into_axum_response())
}

fn cockpit_response(
    state_dir: &std::path::Path,
    context: &ajax_core::commands::CommandContext<InMemoryRegistry>,
) -> Result<Response, WebError> {
    let mut value = serde_json::to_value(cockpit::browser_cockpit_view(context))
        .map_err(|error| WebError::JsonSerialization(error.to_string()))?;
    let storage = crate::slices::web_session::SessionStorage::under(state_dir.to_path_buf());
    crate::slices::web_session::attach_delegates_to_cockpit(&storage, &mut value);
    crate::slices::web_session::attach_last_replies_to_cockpit(&storage, &mut value);
    json_response(200, value)
}

fn served_response<C, B>(
    state: &WebAppState<C, B>,
    context: &ajax_core::commands::CommandContext<InMemoryRegistry>,
    raw: &Response,
) -> Result<Response, WebError> {
    match state.task_session_directory.live_overlay(context) {
        Some(overlaid) => cockpit_response(&state.state_dir, &overlaid),
        None => Ok(raw.clone()),
    }
}

/// Delivers pending agent notifications and, when `deliver_notifications`, web
/// pushes, on a snapshot of the applied state. The caller holds `refresh_flight`
/// but not the control lane, and nothing is persisted here. Any change is then
/// recorded under the lane: swapped in and the revision bumped when the shared
/// revision is unchanged, otherwise merge-persisted so the next probe reloads
/// the delivered marks. Returns the response when deliveries changed state.
fn deliver_and_record<C, B>(
    state: &WebAppState<C, B>,
    deliver_notifications: bool,
) -> Option<AxumResponse>
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let guard = state.shared();
    let pending = guard
        .context
        .registry
        .list_tasks()
        .into_iter()
        .any(|task| pending_for_task(task).is_some());
    if !pending && !deliver_notifications {
        return None;
    }
    let (mut context, mut runner, mut bridge, base_revision) = applied_state(&guard);
    drop(guard);
    let notified = deliver_agent_notifications(state, &mut context, &mut runner, &mut bridge);
    let pushed = deliver_notifications
        && crate::slices::push::deliver_attention_pushes(&mut context, &state.push);
    if !notified && !pushed {
        return None;
    }

    let lane = state.control_lane.blocking_lock();
    if let Err(error) = bridge.persist_registry_snapshot(&mut context) {
        tracing::error!(
            target: "ajax_web",
            %error,
            "delivered agent notifications are recorded in memory but not on disk; they may be redelivered after restart"
        );
    }
    let (cockpit_context, swapped, revision_after) = {
        let mut guard = state.shared();
        let swapped = guard.revision == base_revision;
        if swapped {
            guard.context = context;
            guard.runner = runner;
            guard.bridge = bridge;
            guard.revision = guard.revision.saturating_add(1);
            guard.cockpit_cache = None;
        }
        (guard.context.clone(), swapped, guard.revision)
    };
    let response = cockpit_response(&state.state_dir, &cockpit_context);
    if swapped {
        let mut guard = state.shared();
        if guard.revision == revision_after {
            guard.cockpit_cache = response.as_ref().ok().map(|raw| CockpitCacheEntry {
                response: raw.clone(),
                cached_at: Instant::now(),
                revision: revision_after,
            });
        }
    }
    let response = response.and_then(|raw| served_response(state, &cockpit_context, &raw));
    drop(lane);
    Some(response.map_or_else(web_error_response, Response::into_axum_response))
}

fn deliver_agent_notifications<C, B>(
    state: &WebAppState<C, B>,
    context: &mut ajax_core::commands::CommandContext<ajax_core::registry::InMemoryRegistry>,
    runner: &mut C,
    bridge: &mut B,
) -> bool
where
    C: CommandRunner,
    B: RuntimeBridge<C>,
{
    let pending = context
        .registry
        .list_tasks()
        .into_iter()
        .filter_map(|task| pending_for_task(task).map(|notification| (task.clone(), notification)))
        .collect::<Vec<_>>();
    let mut changed = false;
    for (task, notification) in pending {
        let outcome = if task.skip_interactive_agent() {
            let delivery = crate::slices::web_session::deliver_agent_notification(
                &state.task_session_directory,
                &task,
                &notification,
            );
            tokio::runtime::Handle::current().block_on(delivery)
        } else {
            bridge.deliver_agent_notification(context, runner, &task, &notification)
        };
        let (status, detail) = match outcome {
            Ok(status) => (status, None),
            Err(error) => (AgentNotificationDeliveryStatus::Error, Some(error)),
        };
        let delivery = AgentNotificationDelivery {
            notification_id: notification.id().to_string(),
            status,
            detail,
        };
        if let Some(task) = context.registry.get_task_mut(notification.task_id()) {
            changed |= record_delivery(task, delivery);
        }
    }
    changed
}

async fn axum_task_detail<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let detail = {
        let guard = state.shared();
        let overlaid = state.task_session_directory.live_overlay(&guard.context);
        let context = overlaid.as_ref().unwrap_or(&guard.context);
        cockpit::browser_task_detail_view(context, &handle)
    };
    match detail {
        Some(detail) => json_value_response(200, serde_json::to_value(detail).unwrap_or_default()),
        None => match crate::runtime::delegate_routes::child_task_detail(&state, &handle) {
            Some(detail) => json_value_response(200, detail),
            None => error_response(404, "task not found"),
        },
    }
}

pub(crate) async fn axum_task_get<C, B>(
    State(state): State<WebAppState<C, B>>,
    AxumPath(handle): AxumPath<String>,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let path = req.uri().path();
    let sub_route = ["/terminal", "/stt", "/sandbox", "/session/transcript"]
        .into_iter()
        .find(|suffix| path.ends_with(suffix));
    if let Some(suffix) = sub_route {
        let Some(task_handle) = handle.strip_suffix(suffix) else {
            return error_response(404, "not found");
        };
        return match suffix {
            "/terminal" => axum_task_terminal(State(state), task_handle.to_string(), req).await,
            "/stt" => axum_task_stt(State(state), task_handle.to_string(), req).await,
            "/sandbox" => axum_task_sandbox_get(State(state), task_handle.to_string()).await,
            _ => axum_task_session_transcript(State(state), task_handle.to_string(), req).await,
        };
    }
    if path.contains("/session/images/") {
        let split = handle
            .rsplit_once("/session/images/")
            .filter(|(_, file_name)| !file_name.is_empty());
        let Some((task_handle, file_name)) = split else {
            return error_response(404, "not found");
        };
        return axum_task_session_image(
            State(state),
            task_handle.to_string(),
            file_name.to_string(),
            req,
        )
        .await;
    }
    if path.ends_with("/session") {
        let Some(task_handle) = handle.strip_suffix("/session") else {
            return error_response(404, "not found");
        };
        return axum_task_session(State(state), task_handle.to_string(), req).await;
    }
    if handle.ends_with("/snapshot") {
        return error_response(404, "not found");
    }
    if let Some(task_handle) = handle.strip_suffix("/pull-requests") {
        return axum_task_pull_requests(State(state), task_handle.to_string()).await;
    }
    if let Some(task_handle) = handle.strip_suffix("/diff") {
        return axum_task_diff(State(state), task_handle.to_string(), req).await;
    }
    if let Some(task_handle) = handle.strip_suffix("/runs") {
        return crate::runtime::delegate_routes::axum_task_runs(
            state,
            task_handle.to_string(),
            req.uri().query().map(str::to_string),
        )
        .await;
    }
    axum_task_detail::<C, B>(State(state), handle).await
}

fn transcript_origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    origin
        .to_str()
        .is_ok_and(|origin| origin_host_matches(headers, origin))
}

fn transcript_route_guard<C, B>(
    state: &WebAppState<C, B>,
    headers: &HeaderMap,
    handle: &str,
) -> Option<AxumResponse>
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if !transcript_origin_allowed(headers) {
        return Some(error_response(403, "origin forbidden"));
    }
    let task_found = state
        .shared()
        .context
        .registry
        .list_tasks()
        .into_iter()
        .any(|task| task.qualified_handle() == handle);
    (!task_found && crate::runtime::delegate_routes::resolve_child(state, handle).is_none())
        .then(|| error_response(404, "task not found"))
}

pub(crate) fn task_run_origin_guard(headers: &HeaderMap) -> Option<AxumResponse> {
    (!transcript_origin_allowed(headers)).then(|| error_response(403, "origin forbidden"))
}

fn diff_review_route_error(error: DiffReviewRouteError) -> (Result<Response, WebError>, bool) {
    let (status, message) = match error {
        DiffReviewRouteError::TaskNotFound => (404, "task not found".to_string()),
        DiffReviewRouteError::Unobservable(reason) => (502, reason),
        DiffReviewRouteError::PrNotFound(number) => (404, format!("PR #{number} not found")),
    };
    (
        json_response(status, serde_json::json!({ "ok": false, "error": message })),
        false,
    )
}

async fn diff_review_response<C, B>(
    state: WebAppState<C, B>,
    project: impl FnOnce(
            &mut CommandContext<InMemoryRegistry>,
            &mut C,
        ) -> Result<(serde_json::Value, bool), DiffReviewRouteError>
        + Send
        + 'static,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let worker = blocking_worker("diff review", move || {
        state.run_read(move |context, runner, _bridge| {
            let (response, metadata_changed) = match project(context, runner) {
                Ok((body, metadata_changed)) => (json_response(200, body), metadata_changed),
                Err(error) => diff_review_route_error(error),
            };
            (
                response.unwrap_or_else(|error| response_from_web_error(error, None)),
                metadata_changed,
            )
        })
    })
    .await;
    match worker {
        Ok(response) => response.into_axum_response(),
        Err(error) => web_error_response(error),
    }
}

async fn axum_task_session_transcript<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if let Some(response) = transcript_route_guard(&state, req.headers(), &handle) {
        return response;
    }

    let query = req.uri().query().unwrap_or("");
    let before = match usize_param(query, "before") {
        Ok(before) => before,
        Err(key) => return error_response(400, format!("invalid {key} parameter")),
    };
    let limit = match usize_param(query, "limit") {
        Ok(limit) => limit.map(|limit| limit.clamp(1, 1000)),
        Err(key) => return error_response(400, format!("invalid {key} parameter")),
    };

    let directory = Arc::clone(&state.task_session_directory);
    let page = match blocking_worker("transcript page", move || {
        directory.retained_transcript_page(&handle, before, limit)
    })
    .await
    {
        Ok(page) => page,
        Err(error) => return web_error_response(error),
    };

    json_value_response(
        200,
        serde_json::json!({
            "protocolVersion": 2,
            "events": page.events,
            "from": page.from,
            "floor": page.floor,
        }),
    )
}

async fn axum_task_session_image<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
    file_name: String,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if let Some(response) = transcript_route_guard(&state, req.headers(), &handle) {
        return response;
    }

    let state_dir = (*state.state_dir).clone();
    let loaded = match blocking_worker("session image read", move || {
        crate::slices::web_session::SessionStorage::under(state_dir).tool_image(&handle, &file_name)
    })
    .await
    {
        Ok(loaded) => loaded,
        Err(error) => return web_error_response(error),
    };
    let Some((bytes, content_type)) = loaded else {
        return error_response(404, "not found");
    };

    let mut response = (StatusCode::OK, bytes).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    response
}

fn usize_param(query: &str, key: &'static str) -> Result<Option<usize>, &'static str> {
    let Some(raw) = query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == key).then_some(value)
    }) else {
        return Ok(None);
    };
    raw.parse::<usize>().map(Some).map_err(|_| key)
}

async fn axum_task_pull_requests<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    diff_review_response(state, move |context, runner| {
        let projection = list_task_pull_requests(context, runner, &handle)?;
        Ok((
            serde_json::json!({ "pull_requests": projection.pull_requests }),
            projection.metadata_changed,
        ))
    })
    .await
}

async fn axum_task_diff<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let query = req.uri().query().unwrap_or("");
    let force_local = query
        .split('&')
        .any(|part| part == "local=1" || part == "local=true");
    let pr_number = query
        .split('&')
        .find_map(|part| part.strip_prefix("pr=")?.parse::<u64>().ok());

    diff_review_response(state, move |context, runner| {
        let projection = task_diff_projection(context, runner, &handle, pr_number, force_local)?;
        Ok((
            serde_json::to_value(projection.diff).unwrap_or_default(),
            projection.metadata_changed,
        ))
    })
    .await
}

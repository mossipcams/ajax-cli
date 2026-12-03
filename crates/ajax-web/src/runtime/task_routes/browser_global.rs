use ajax_browser::{BrowserHub, BrowserMode, BrowserSettings, Viewport};
use ajax_core::models::AgentClient;
use axum::{
    extract::{
        rejection::JsonRejection, ws::WebSocketUpgrade, FromRequestParts, Path as AxumPath,
        Request as AxumRequest, State,
    },
    http::{header, HeaderMap},
    response::Response as AxumResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

use crate::adapters::http::{json_value_response, text_axum_response};
use crate::runtime::bridge::RuntimeBridge;
use crate::runtime::browser::{
    browser_chat_dir, browser_hub, set_last_browser_chat_handle, GLOBAL_BROWSER_HANDLE,
};
use crate::runtime::state::WebAppState;
use crate::slices::web_session::{
    bridge_task_session_socket, model_change::agent_client_from_name, SessionAttachPlan,
};
use ajax_core::adapters::CommandRunner;

use super::browser::bridge_browser_socket;
use super::cockpit::transcript_origin_allowed;
use super::live::{percent_decode_model, websocket_origin_allowed};

#[derive(Deserialize)]
pub(crate) struct SettingsPatch {
    mode: Option<BrowserMode>,
    viewport: Option<Viewport>,
}

fn hub_unavailable() -> AxumResponse {
    json_value_response(503, json!({ "ok": false, "error": "browser unavailable" }))
}

fn hub_required() -> Option<BrowserHub> {
    browser_hub()
}

fn settings_body(settings: BrowserSettings) -> Value {
    serde_json::to_value(settings).unwrap_or_else(|_| {
        json!({
            "mode": "headless",
            "viewport": "mobile",
        })
    })
}

pub(crate) async fn axum_browser_settings_get<C, B>(
    State(_state): State<WebAppState<C, B>>,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let Some(hub) = hub_required() else {
        return hub_unavailable();
    };
    json_value_response(200, settings_body(hub.settings()))
}

pub(crate) async fn axum_browser_settings_post<C, B>(
    State(_state): State<WebAppState<C, B>>,
    headers: HeaderMap,
    body: Result<Json<SettingsPatch>, JsonRejection>,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if !transcript_origin_allowed(&headers) {
        return json_value_response(403, json!({ "ok": false, "error": "origin forbidden" }));
    }
    let Json(patch) = match body {
        Ok(patch) => patch,
        Err(error) => {
            return json_value_response(400, json!({ "ok": false, "error": error.body_text() }));
        }
    };
    let Some(hub) = hub_required() else {
        return hub_unavailable();
    };
    let mut next = hub.settings();
    if let Some(mode) = patch.mode {
        next.mode = mode;
    }
    if let Some(viewport) = patch.viewport {
        next.viewport = viewport;
    }
    match hub.set_settings(next).await {
        Ok(()) => json_value_response(200, settings_body(hub.settings())),
        Err(error) => json_value_response(500, json!({ "ok": false, "error": error.to_string() })),
    }
}

pub(crate) async fn axum_browser_restart<C, B>(
    State(state): State<WebAppState<C, B>>,
    headers: HeaderMap,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    state.mark_browser_cockpit_seen();
    if !transcript_origin_allowed(&headers) {
        return json_value_response(403, json!({ "ok": false, "error": "origin forbidden" }));
    }
    let Some(hub) = hub_required() else {
        return hub_unavailable();
    };
    match hub.restart().await {
        Ok(()) => json_value_response(200, json!({ "ok": true })),
        Err(error) => json_value_response(500, json!({ "ok": false, "error": error.to_string() })),
    }
}

pub(crate) async fn axum_browser_reset_profile<C, B>(
    State(state): State<WebAppState<C, B>>,
    headers: HeaderMap,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    state.mark_browser_cockpit_seen();
    if !transcript_origin_allowed(&headers) {
        return json_value_response(403, json!({ "ok": false, "error": "origin forbidden" }));
    }
    let Some(hub) = hub_required() else {
        return hub_unavailable();
    };
    match hub.reset_profile().await {
        Ok(()) => json_value_response(200, json!({ "ok": true })),
        Err(error) => json_value_response(500, json!({ "ok": false, "error": error.to_string() })),
    }
}

fn browser_chat_agent(agent: &str) -> Option<AgentClient> {
    match agent_client_from_name(agent) {
        AgentClient::Other => None,
        client => Some(client),
    }
}

pub(crate) async fn axum_browser_chat<C, B>(
    State(state): State<WebAppState<C, B>>,
    AxumPath(agent): AxumPath<String>,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let agent_name = agent.trim().to_ascii_lowercase();
    let Some(agent) = browser_chat_agent(&agent_name) else {
        return json_value_response(404, json!({ "ok": false, "error": "unknown agent" }));
    };
    if !req
        .headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    {
        return text_axum_response(400, "websocket upgrade required");
    }
    if !websocket_origin_allowed(req.headers()) {
        return text_axum_response(403, "websocket origin forbidden");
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

    let chat_dir = browser_chat_dir(state.state_dir.as_ref());
    if let Err(error) = tokio::fs::create_dir_all(&chat_dir).await {
        return json_value_response(500, json!({ "ok": false, "error": error.to_string() }));
    }

    let qualified_handle = format!("@browser:{agent_name}");
    let plan = SessionAttachPlan {
        qualified_handle: qualified_handle.clone(),
        worktree_path: chat_dir,
        model: model_raw,
        agent,
    };

    set_last_browser_chat_handle(&qualified_handle);
    let directory = Arc::clone(&state.task_session_directory);
    let (mut parts, body) = req.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(upgrade) => upgrade,
        Err(_) => return text_axum_response(400, "websocket upgrade required"),
    };
    let _ = body;
    upgrade.on_upgrade(move |socket| async move {
        bridge_task_session_socket(socket, directory, plan, client_cursor, tail_snapshot, None)
            .await;
    })
}

pub(crate) async fn axum_global_browser<C, B>(
    State(state): State<WebAppState<C, B>>,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if !req
        .headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    {
        return text_axum_response(400, "websocket upgrade required");
    }
    if !websocket_origin_allowed(req.headers()) {
        return text_axum_response(403, "websocket origin forbidden");
    }
    state.mark_browser_cockpit_seen();
    let Some(hub) = hub_required() else {
        return text_axum_response(503, "browser unavailable");
    };
    let (mut parts, body) = req.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(upgrade) => upgrade,
        Err(_) => return text_axum_response(400, "websocket upgrade required"),
    };
    let _ = body;
    let handle = GLOBAL_BROWSER_HANDLE.to_string();
    upgrade.on_upgrade(move |socket| async move {
        bridge_browser_socket(socket, hub, handle, true).await;
    })
}

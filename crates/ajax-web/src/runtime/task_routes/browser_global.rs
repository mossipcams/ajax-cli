use ajax_browser::{BrowserHub, BrowserMode, BrowserSettings, Viewport};
use axum::{
    extract::{
        rejection::JsonRejection, ws::WebSocketUpgrade, FromRequestParts, Request as AxumRequest,
        State,
    },
    http::{header, HeaderMap},
    response::Response as AxumResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::adapters::http::{json_value_response, text_axum_response};
use crate::runtime::bridge::RuntimeBridge;
use crate::runtime::browser::{browser_hub, GLOBAL_BROWSER_HANDLE};
use crate::runtime::state::WebAppState;
use ajax_core::adapters::CommandRunner;

use super::browser::bridge_browser_socket;
use super::cockpit::transcript_origin_allowed;
use super::live::websocket_origin_allowed;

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

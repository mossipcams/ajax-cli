use ajax_browser::{
    ActionKind, BrowserHub, BrowserMode, BrowserSettings, FieldRect, HistoryAction, HubEvent,
    LiveEvent, LockHolder, Rect, TabInfo, TouchPhase, Viewport,
};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        FromRequestParts, Request as AxumRequest, State,
    },
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response as AxumResponse},
};
use serde_json::{json, Value};
use std::time::Duration;

use crate::adapters::http::{json_value_response, text_axum_response};
use crate::runtime::bridge::RuntimeBridge;
use crate::runtime::browser::{browser_hub, user_released};
use crate::runtime::state::WebAppState;
use ajax_core::{adapters::CommandRunner, registry::Registry};

use super::cockpit::transcript_origin_allowed;
use super::live::websocket_origin_allowed;

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const DIM_MIN: u32 = 64;
const DIM_MAX: u32 = 2048;

#[derive(Debug, Clone, Copy, PartialEq)]
struct HelloDims {
    css_width: u32,
    css_height: u32,
    dpr: f64,
    device_width: u32,
    device_height: u32,
}

fn clamp_dim(value: f64) -> u32 {
    if !value.is_finite() || value <= 0.0 {
        return DIM_MIN;
    }
    (value.round() as u32).clamp(DIM_MIN, DIM_MAX)
}

fn parse_hello(text: &str) -> Option<HelloDims> {
    let value: Value = serde_json::from_str(text).ok()?;
    if value.get("type")?.as_str()? != "hello" {
        return None;
    }
    let width = value.get("width")?.as_f64()?;
    let height = value.get("height")?.as_f64()?;
    let dpr = value.get("dpr")?.as_f64()?;
    if !width.is_finite()
        || !height.is_finite()
        || !dpr.is_finite()
        || width <= 0.0
        || height <= 0.0
        || dpr <= 0.0
    {
        return None;
    }
    Some(HelloDims {
        css_width: width.round() as u32,
        css_height: height.round() as u32,
        dpr,
        device_width: clamp_dim(width * dpr),
        device_height: clamp_dim(height * dpr),
    })
}

fn parse_ack(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| {
            value
                .get("type")
                .and_then(Value::as_str)
                .map(|t| t == "ack")
        })
        .unwrap_or(false)
}

#[derive(Debug, PartialEq)]
enum ClientInput {
    Take,
    Release,
    Tap { x: f64, y: f64 },
    Scroll { x: f64, y: f64, dx: f64, dy: f64 },
    Touch { phase: TouchPhase, x: f64, y: f64 },
    Text { text: String },
    Key { key: String },
    Tab { id: String },
    Navigate { url: String },
    History(HistoryAction),
}

fn finite_f64(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite())
}

fn finite_coord_pair(value: &Value, x_key: &str, y_key: &str) -> Option<(f64, f64)> {
    Some((
        finite_f64(value.get(x_key)?)?,
        finite_f64(value.get(y_key)?)?,
    ))
}

fn parse_client_message(text: &str) -> Option<ClientInput> {
    let value: Value = serde_json::from_str(text).ok()?;
    match value.get("type")?.as_str()? {
        "take" => Some(ClientInput::Take),
        "release" => Some(ClientInput::Release),
        "tap" => {
            let (x, y) = finite_coord_pair(&value, "x", "y")?;
            Some(ClientInput::Tap { x, y })
        }
        "scroll" => {
            let x = finite_f64(value.get("x")?)?;
            let y = finite_f64(value.get("y")?)?;
            let dx = finite_f64(value.get("dx")?)?;
            let dy = finite_f64(value.get("dy")?)?;
            Some(ClientInput::Scroll { x, y, dx, dy })
        }
        "touch" => {
            let (x, y) = finite_coord_pair(&value, "x", "y")?;
            let phase = match value.get("phase")?.as_str()? {
                "start" => TouchPhase::Start,
                "move" => TouchPhase::Move,
                "end" => TouchPhase::End,
                "cancel" => TouchPhase::Cancel,
                _ => return None,
            };
            Some(ClientInput::Touch { phase, x, y })
        }
        "text" => {
            let text = value.get("text")?.as_str()?.to_string();
            Some(ClientInput::Text { text })
        }
        "key" => {
            let key = value.get("key")?.as_str()?.to_string();
            Some(ClientInput::Key { key })
        }
        "tab" => {
            let id = value
                .get("id")
                .or_else(|| value.get("tab"))
                .and_then(Value::as_str)?
                .to_string();
            Some(ClientInput::Tab { id })
        }
        "navigate" => {
            let url = value.get("url")?.as_str()?;
            if url.is_empty() {
                return None;
            }
            Some(ClientInput::Navigate {
                url: url.to_string(),
            })
        }
        "history" => match value.get("action")?.as_str()? {
            "back" => Some(ClientInput::History(HistoryAction::Back)),
            "forward" => Some(ClientInput::History(HistoryAction::Forward)),
            "reload" => Some(ClientInput::History(HistoryAction::Reload)),
            _ => None,
        },
        _ => None,
    }
}

async fn handle_client_input(
    hub: &BrowserHub,
    handle: &str,
    input: ClientInput,
    global: bool,
) -> Option<String> {
    match input {
        ClientInput::Take => {
            hub.take(handle).await;
            None
        }
        ClientInput::Release => {
            if hub.release(handle).await {
                user_released(handle).await;
            }
            None
        }
        ClientInput::Tap { x, y } => {
            if let Err(error) = hub.user_tap(handle, x, y).await {
                tracing::debug!(handle = %handle, error = %error, "browser tap rejected");
            }
            None
        }
        ClientInput::Scroll { x, y, dx, dy } => {
            if let Err(error) = hub.user_scroll(handle, x, y, dx, dy).await {
                tracing::debug!(handle = %handle, error = %error, "browser scroll rejected");
            }
            None
        }
        ClientInput::Touch { phase, x, y } => {
            if let Err(error) = hub.user_touch(handle, phase, x, y).await {
                tracing::debug!(handle = %handle, error = %error, "browser touch rejected");
            }
            None
        }
        ClientInput::Text { text } => {
            if let Err(error) = hub.user_text(handle, &text).await {
                tracing::debug!(handle = %handle, error = %error, "browser text rejected");
            }
            None
        }
        ClientInput::Key { key } => {
            if let Err(error) = hub.user_key(handle, &key).await {
                tracing::debug!(handle = %handle, error = %error, "browser key rejected");
            }
            None
        }
        ClientInput::Tab { id } => {
            if let Err(error) = hub.user_switch_tab(handle, &id).await {
                tracing::warn!(handle = %handle, error = %error, "browser tab switch rejected");
                Some(error.to_string())
            } else {
                None
            }
        }
        ClientInput::Navigate { url } if global => {
            if let Err(error) = hub.user_navigate(handle, &url).await {
                tracing::debug!(handle = %handle, error = %error, "browser navigate rejected");
                Some(error.to_string())
            } else {
                None
            }
        }
        ClientInput::Navigate { .. } => None,
        ClientInput::History(action) => {
            if let Err(error) = hub.user_history(handle, action).await {
                tracing::debug!(handle = %handle, error = %error, "browser history rejected");
                Some(error.to_string())
            } else {
                None
            }
        }
    }
}

fn fields_message(rects: &[FieldRect]) -> String {
    event_text(
        json!({ "type": "fields", "rects": rects }),
        r#"{"type":"fields","rects":[]}"#,
    )
}

async fn client_holds_lock(hub: &BrowserHub, handle: &str) -> bool {
    matches!(hub.lock().await, LockHolder::User(ref h) if h == handle)
}

async fn send_fields_message(
    socket: &mut WebSocket,
    hub: &BrowserHub,
    handle: &str,
    last_fields_json: &mut Option<String>,
    force: bool,
) -> bool {
    if !client_holds_lock(hub, handle).await {
        return true;
    }
    let rects = match hub.user_fields(handle).await {
        Ok(rects) => rects,
        Err(_) => return true,
    };
    let text = fields_message(&rects);
    if !force && last_fields_json.as_deref() == Some(text.as_str()) {
        return true;
    }
    *last_fields_json = Some(text.clone());
    socket.send(Message::Text(text.into())).await.is_ok()
}

async fn send_empty_fields_message(
    socket: &mut WebSocket,
    last_fields_json: &mut Option<String>,
) -> bool {
    let text = fields_message(&[]);
    if last_fields_json.as_deref() == Some(text.as_str()) {
        return true;
    }
    *last_fields_json = Some(text.clone());
    socket.send(Message::Text(text.into())).await.is_ok()
}

fn input_triggers_fields(input: &ClientInput, global: bool) -> bool {
    match input {
        ClientInput::Take
        | ClientInput::Tap { .. }
        | ClientInput::Scroll { .. }
        | ClientInput::Text { .. }
        | ClientInput::Key { .. }
        | ClientInput::Tab { .. }
        | ClientInput::History(_) => true,
        ClientInput::Navigate { .. } => global,
        ClientInput::Release => false,
        ClientInput::Touch { phase, .. } => {
            matches!(*phase, TouchPhase::End | TouchPhase::Cancel)
        }
    }
}

fn error_message(message: &str) -> String {
    event_text(
        json!({ "type": "error", "message": message }),
        r#"{"type":"error","message":"unknown"}"#,
    )
}

fn event_text(value: Value, fallback: &str) -> String {
    serde_json::to_string(&value).unwrap_or_else(|_| fallback.to_string())
}

fn tabs_message(tabs: &[TabInfo]) -> String {
    event_text(
        json!({ "type": "tabs", "tabs": tabs }),
        r#"{"type":"tabs","tabs":[]}"#,
    )
}

fn viewport_message(width: u32, height: u32) -> String {
    event_text(
        json!({ "type": "viewport", "width": width, "height": height }),
        r#"{"type":"viewport","width":0,"height":0}"#,
    )
}

fn action_message(kind: ActionKind, rect: Option<Rect>) -> String {
    let kind = match kind {
        ActionKind::Navigate => "navigate",
        ActionKind::Click => "click",
        ActionKind::Fill => "fill",
        ActionKind::Press => "press",
        ActionKind::Scroll => "scroll",
    };
    let rect = match rect {
        Some(r) => json!({ "x": r.x, "y": r.y, "width": r.width, "height": r.height }),
        None => Value::Null,
    };
    event_text(
        json!({ "type": "action", "kind": kind, "rect": rect }),
        r#"{"type":"action","kind":"navigate","rect":null}"#,
    )
}

fn lock_message(holder: &LockHolder) -> String {
    let value = match holder {
        LockHolder::Agent => json!({ "type": "lock", "holder": "agent" }),
        LockHolder::User(handle) => json!({ "type": "lock", "holder": "user", "handle": handle }),
    };
    event_text(value, r#"{"type":"lock","holder":"agent"}"#)
}

fn mode_wire(mode: BrowserMode) -> &'static str {
    match mode {
        BrowserMode::Headless => "headless",
        BrowserMode::Headed => "headed",
    }
}

fn viewport_wire(viewport: Viewport) -> &'static str {
    match viewport {
        Viewport::Mobile => "mobile",
        Viewport::Desktop => "desktop",
    }
}

fn mode_message(settings: &BrowserSettings) -> String {
    event_text(
        json!({
            "type": "mode",
            "mode": mode_wire(settings.mode),
            "viewport": viewport_wire(settings.viewport),
        }),
        r#"{"type":"mode","mode":"headless","viewport":"mobile"}"#,
    )
}

fn all_tabs_message(tabs: &[(String, TabInfo)]) -> String {
    let entries: Vec<Value> = tabs
        .iter()
        .map(|(owner, tab)| {
            json!({
                "id": tab.id.0,
                "url": tab.url,
                "title": tab.title,
                "active": tab.active,
                "owner": owner,
            })
        })
        .collect();
    event_text(
        json!({ "type": "all_tabs", "tabs": entries }),
        r#"{"type":"all_tabs","tabs":[]}"#,
    )
}

fn task_registered<C, B>(state: &WebAppState<C, B>, handle: &str) -> bool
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
        .any(|task| task.qualified_handle() == handle)
}

fn not_found_json() -> AxumResponse {
    json_value_response(404, json!({ "ok": false, "error": "not found" }))
}

pub(crate) async fn axum_task_browser<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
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
    if !task_registered(&state, &handle) {
        return json_value_response(404, json!({ "ok": false, "error": "task not found" }));
    }
    let Some(hub) = browser_hub() else {
        return text_axum_response(503, "browser unavailable");
    };
    let (mut parts, body) = req.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(upgrade) => upgrade,
        Err(_) => return text_axum_response(400, "websocket upgrade required"),
    };
    let _ = body;
    upgrade.on_upgrade(move |socket| async move {
        bridge_browser_socket(socket, hub, handle, false).await;
    })
}

pub(crate) async fn axum_task_browser_frame<C, B>(
    State(state): State<WebAppState<C, B>>,
    handle: String,
    frame_id: String,
    req: AxumRequest,
) -> AxumResponse
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    if !transcript_origin_allowed(req.headers()) {
        return json_value_response(403, json!({ "ok": false, "error": "origin forbidden" }));
    }
    if !task_registered(&state, &handle) {
        return json_value_response(404, json!({ "ok": false, "error": "task not found" }));
    }
    let parsed = if frame_id == "latest" {
        None
    } else {
        match frame_id.parse::<u64>() {
            Ok(id) => Some(id),
            Err(_) => {
                return json_value_response(
                    400,
                    json!({ "ok": false, "error": "invalid frame id" }),
                );
            }
        }
    };
    let Some(hub) = browser_hub() else {
        return not_found_json();
    };
    let (bytes, cache_control) = match parsed {
        None => match hub.latest_frame(&handle).await {
            Some((_, jpeg)) => (jpeg, "no-store"),
            None => return not_found_json(),
        },
        Some(id) => match hub.frame(&handle, id).await {
            Some(jpeg) => (jpeg, "private, max-age=31536000, immutable"),
            None => return not_found_json(),
        },
    };
    let mut response = (StatusCode::OK, bytes).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    response.headers_mut().insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(value) = HeaderValue::from_str(cache_control) {
        response.headers_mut().insert(header::CACHE_CONTROL, value);
    }
    response
}

async fn recv_hello(socket: &mut WebSocket) -> Option<HelloDims> {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Text(text))) => {
                return parse_hello(&text);
            }
            Some(Ok(Message::Close(_))) | None => return None,
            Some(Ok(Message::Ping(payload))) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    return None;
                }
            }
            Some(Ok(Message::Pong(_))) | Some(Ok(Message::Binary(_))) => {}
            Some(Err(_)) => return None,
        }
    }
}

async fn send_all_tabs(socket: &mut WebSocket, hub: &BrowserHub) -> bool {
    let tabs = hub.all_tabs().await;
    let text = all_tabs_message(&tabs);
    socket.send(Message::Text(text.into())).await.is_ok()
}

pub(super) async fn bridge_browser_socket(
    mut socket: WebSocket,
    hub: BrowserHub,
    handle: String,
    global: bool,
) {
    let first = match tokio::time::timeout(HELLO_TIMEOUT, recv_hello(&mut socket)).await {
        Ok(Some(dims)) => dims,
        _ => {
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    let _ = hub
        .set_view_size(first.css_width, first.css_height, first.dpr)
        .await;
    let mut live = match hub
        .live(&handle, first.device_width, first.device_height)
        .await
        .ok()
    {
        Some(view) => view,
        None => {
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    let mut hub_events = if global { Some(hub.subscribe()) } else { None };
    if global && !send_all_tabs(&mut socket, &hub).await {
        let _ = socket.send(Message::Close(None)).await;
        return;
    }
    let mut last_viewport: Option<(u32, u32)> = None;
    let mut last_fields_json: Option<String> = None;
    let mut fields_interval = tokio::time::interval(Duration::from_millis(700));
    fields_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(dims) = parse_hello(&text) {
                            let _ = hub
                                .set_view_size(dims.css_width, dims.css_height, dims.dpr)
                                .await;
                            live = match hub
                                .live(&handle, dims.device_width, dims.device_height)
                                .await
                                .ok()
                            {
                                Some(view) => view,
                                None => break,
                            };
                            last_viewport = None;
                        } else if parse_ack(&text) {
                            live.ack().await;
                        } else if let Some(input) = parse_client_message(&text) {
                            let release = matches!(input, ClientInput::Release);
                            let refresh_fields = input_triggers_fields(&input, global);
                            if let Some(err) =
                                handle_client_input(&hub, &handle, input, global).await
                            {
                                let msg = error_message(&err);
                                if socket.send(Message::Text(msg.into())).await.is_err() {
                                    break;
                                }
                            }
                            if release {
                                if !send_empty_fields_message(&mut socket, &mut last_fields_json)
                                    .await
                                {
                                    break;
                                }
                            } else if refresh_fields
                                && !send_fields_message(
                                    &mut socket,
                                    &hub,
                                    &handle,
                                    &mut last_fields_json,
                                    true,
                                )
                                .await
                            {
                                break;
                            }
                        } else {
                            tracing::debug!(handle = %handle, message = %text, "browser socket ignored message");
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) | Some(Ok(Message::Binary(_))) => {}
                    Some(Err(_)) => break,
                }
            }
            ev = live.next() => {
                match ev {
                    Some(LiveEvent::Frame { jpeg, width, height }) => {
                        if last_viewport != Some((width, height)) {
                            let text = viewport_message(width, height);
                            if socket.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                            last_viewport = Some((width, height));
                        }
                        if socket.send(Message::Binary(jpeg.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(LiveEvent::Tabs(tabs)) => {
                        let text = tabs_message(&tabs);
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(LiveEvent::Action { kind, rect }) => {
                        let text = action_message(kind, rect);
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(LiveEvent::Lock(holder)) => {
                        let text = lock_message(&holder);
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                        if !matches!(holder, LockHolder::User(ref h) if h == &handle)
                            && !send_empty_fields_message(&mut socket, &mut last_fields_json).await
                        {
                            break;
                        }
                    }
                    Some(LiveEvent::Mode(settings)) => {
                        let text = mode_message(&settings);
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            hub_ev = async {
                match hub_events.as_mut() {
                    Some(rx) => rx.recv().await.ok(),
                    None => std::future::pending().await,
                }
            }, if global => {
                if let Some(HubEvent::Tabs { .. }) = hub_ev {
                    if !send_all_tabs(&mut socket, &hub).await {
                        break;
                    }
                }
            }
            _ = fields_interval.tick() => {
                if !send_fields_message(
                    &mut socket,
                    &hub,
                    &handle,
                    &mut last_fields_json,
                    false,
                )
                .await
                {
                    break;
                }
            }
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use ajax_browser::{ActionKind, Rect, TabId};

    #[test]
    fn hello_parsing_includes_clamp_and_rejects() {
        let dims = parse_hello(r#"{"type":"hello","width":400,"height":300,"dpr":2}"#).unwrap();
        assert_eq!(dims.css_width, 400);
        assert_eq!(dims.css_height, 300);
        assert_eq!(dims.dpr, 2.0);
        assert_eq!((dims.device_width, dims.device_height), (800, 600));
        let dims = parse_hello(r#"{"type":"hello","width":2000,"height":2000,"dpr":2}"#).unwrap();
        assert_eq!(dims.css_width, 2000);
        assert_eq!(dims.css_height, 2000);
        assert_eq!((dims.device_width, dims.device_height), (DIM_MAX, DIM_MAX));
        let dims = parse_hello(r#"{"type":"hello","width":1,"height":1,"dpr":1}"#).unwrap();
        assert_eq!(dims.css_width, 1);
        assert_eq!((dims.device_width, dims.device_height), (DIM_MIN, DIM_MIN));
        assert!(parse_hello(r#"{"type":"ack"}"#).is_none());
        assert!(parse_hello("not json").is_none());
        assert!(parse_hello(r#"{"type":"hello","width":1}"#).is_none());
    }

    #[test]
    fn error_message_shape() {
        let parsed: Value =
            serde_json::from_str(&error_message("tab does not belong to this task")).unwrap();
        assert_eq!(parsed["type"], "error");
        assert_eq!(parsed["message"], "tab does not belong to this task");
    }

    #[test]
    fn ack_parsing() {
        assert!(parse_ack(r#"{"type":"ack"}"#));
        assert!(!parse_ack(
            r#"{"type":"hello","width":1,"height":1,"dpr":1}"#
        ));
        assert!(!parse_ack("garbage"));
    }

    #[test]
    fn wire_json_shapes() {
        let viewport: Value = serde_json::from_str(&viewport_message(390, 844)).unwrap();
        assert_eq!(viewport["type"], "viewport");
        let tabs = vec![TabInfo {
            id: TabId("t1".to_string()),
            url: "https://example.com".to_string(),
            title: "Example".to_string(),
            active: true,
        }];
        let tabs_json: Value = serde_json::from_str(&tabs_message(&tabs)).unwrap();
        assert_eq!(tabs_json["tabs"][0]["id"], "t1");
        let action: Value = serde_json::from_str(&action_message(
            ActionKind::Click,
            Some(Rect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            }),
        ))
        .unwrap();
        assert_eq!(action["kind"], "click");
        let navigate: Value =
            serde_json::from_str(&action_message(ActionKind::Navigate, None)).unwrap();
        assert!(navigate["rect"].is_null());
    }

    #[test]
    fn client_input_parsing() {
        assert_eq!(
            parse_client_message(r#"{"type":"take"}"#),
            Some(ClientInput::Take)
        );
        assert_eq!(
            parse_client_message(r#"{"type":"release"}"#),
            Some(ClientInput::Release)
        );
        assert_eq!(
            parse_client_message(r#"{"type":"tap","x":10.5,"y":20.25}"#),
            Some(ClientInput::Tap { x: 10.5, y: 20.25 })
        );
        assert_eq!(
            parse_client_message(r#"{"type":"scroll","x":1.0,"y":2.0,"dx":0.0,"dy":-3.5}"#),
            Some(ClientInput::Scroll {
                x: 1.0,
                y: 2.0,
                dx: 0.0,
                dy: -3.5
            })
        );
        assert_eq!(
            parse_client_message(r#"{"type":"touch","phase":"start","x":10.5,"y":20.25}"#),
            Some(ClientInput::Touch {
                phase: TouchPhase::Start,
                x: 10.5,
                y: 20.25
            })
        );
        assert_eq!(
            parse_client_message(r#"{"type":"touch","phase":"move","x":10.5,"y":20.25}"#),
            Some(ClientInput::Touch {
                phase: TouchPhase::Move,
                x: 10.5,
                y: 20.25
            })
        );
        assert_eq!(
            parse_client_message(r#"{"type":"touch","phase":"end","x":10.5,"y":20.25}"#),
            Some(ClientInput::Touch {
                phase: TouchPhase::End,
                x: 10.5,
                y: 20.25
            })
        );
        assert_eq!(
            parse_client_message(r#"{"type":"touch","phase":"cancel","x":10.5,"y":20.25}"#),
            Some(ClientInput::Touch {
                phase: TouchPhase::Cancel,
                x: 10.5,
                y: 20.25
            })
        );
        assert_eq!(
            parse_client_message(r#"{"type":"text","text":"hello"}"#),
            Some(ClientInput::Text {
                text: "hello".to_string()
            })
        );
        assert_eq!(
            parse_client_message(r#"{"type":"key","key":"Enter"}"#),
            Some(ClientInput::Key {
                key: "Enter".to_string()
            })
        );
        assert_eq!(
            parse_client_message(r#"{"type":"tab","id":"tab-1"}"#),
            Some(ClientInput::Tab {
                id: "tab-1".to_string()
            })
        );
        assert_eq!(
            parse_client_message(r#"{"type":"tab","tab":"tab-2"}"#),
            Some(ClientInput::Tab {
                id: "tab-2".to_string()
            })
        );
        assert!(parse_client_message(r#"{"type":"tap","x":1.0}"#).is_none());
        assert!(parse_client_message(r#"{"type":"scroll","x":1.0,"y":2.0,"dx":0.0}"#).is_none());
        assert!(parse_client_message(r#"{"type":"text"}"#).is_none());
        assert!(parse_client_message(r#"{"type":"key"}"#).is_none());
        assert!(parse_client_message(r#"{"type":"tab"}"#).is_none());
        assert!(parse_client_message(r#"{"type":"tap","x":"bad","y":1.0}"#).is_none());
        assert!(parse_client_message(r#"{"type":"tap","x":null,"y":1.0}"#).is_none());
        assert!(
            parse_client_message(r#"{"type":"touch","phase":"hover","x":1.0,"y":1.0}"#).is_none()
        );
        assert!(
            parse_client_message(r#"{"type":"touch","phase":"start","x":null,"y":1.0}"#).is_none()
        );
        assert_eq!(
            parse_client_message(r#"{"type":"navigate","url":"https://example.com"}"#),
            Some(ClientInput::Navigate {
                url: "https://example.com".to_string()
            })
        );
        assert!(parse_client_message(r#"{"type":"navigate","url":""}"#).is_none());
        assert!(parse_client_message(r#"{"type":"navigate"}"#).is_none());
        assert!(parse_client_message(r#"{"type":"nope"}"#).is_none());
        assert!(parse_client_message("not json").is_none());
        assert_eq!(
            parse_client_message(r#"{"type":"history","action":"back"}"#),
            Some(ClientInput::History(HistoryAction::Back))
        );
        assert_eq!(
            parse_client_message(r#"{"type":"history","action":"forward"}"#),
            Some(ClientInput::History(HistoryAction::Forward))
        );
        assert_eq!(
            parse_client_message(r#"{"type":"history","action":"reload"}"#),
            Some(ClientInput::History(HistoryAction::Reload))
        );
        assert!(parse_client_message(r#"{"type":"history","action":"stop"}"#).is_none());
        for (phase, expected) in [
            (TouchPhase::Start, false),
            (TouchPhase::Move, false),
            (TouchPhase::End, true),
            (TouchPhase::Cancel, true),
        ] {
            let input = ClientInput::Touch {
                phase,
                x: 0.0,
                y: 0.0,
            };
            assert_eq!(input_triggers_fields(&input, false), expected);
        }
        assert!(parse_client_message(r#"{"type":"history"}"#).is_none());
    }

    #[test]
    fn fields_message_shape() {
        let parsed: Value = serde_json::from_str(&fields_message(&[FieldRect {
            x: 1.0,
            y: 2.0,
            width: 100.0,
            height: 24.0,
        }]))
        .unwrap();
        assert_eq!(parsed["type"], "fields");
        assert_eq!(parsed["rects"][0]["x"], 1.0);
        assert_eq!(parsed["rects"][0]["width"], 100.0);
        let empty: Value = serde_json::from_str(&fields_message(&[])).unwrap();
        assert_eq!(empty["type"], "fields");
        assert!(empty["rects"].as_array().unwrap().is_empty());
    }

    #[test]
    fn all_tabs_message_shape() {
        let tabs = vec![
            (
                "@global".to_string(),
                TabInfo {
                    id: TabId("t1".to_string()),
                    url: "https://a.test".to_string(),
                    title: "A".to_string(),
                    active: true,
                },
            ),
            (
                "web/task".to_string(),
                TabInfo {
                    id: TabId("t2".to_string()),
                    url: "https://b.test".to_string(),
                    title: "B".to_string(),
                    active: false,
                },
            ),
        ];
        let parsed: Value = serde_json::from_str(&all_tabs_message(&tabs)).unwrap();
        assert_eq!(parsed["type"], "all_tabs");
        assert_eq!(parsed["tabs"][0]["owner"], "@global");
        assert_eq!(parsed["tabs"][1]["id"], "t2");
    }

    #[test]
    fn lock_message_shapes() {
        let agent: Value = serde_json::from_str(&lock_message(&LockHolder::Agent)).unwrap();
        assert_eq!(agent["type"], "lock");
        assert_eq!(agent["holder"], "agent");
        assert!(agent.get("handle").is_none());

        let user: Value =
            serde_json::from_str(&lock_message(&LockHolder::User("task-1".to_string()))).unwrap();
        assert_eq!(user["type"], "lock");
        assert_eq!(user["holder"], "user");
        assert_eq!(user["handle"], "task-1");
    }

    #[test]
    fn mode_message_shapes() {
        let headless: Value =
            serde_json::from_str(&mode_message(&BrowserSettings::default())).unwrap();
        assert_eq!(headless["type"], "mode");
        assert_eq!(headless["mode"], "headless");
        assert_eq!(headless["viewport"], "mobile");

        let headed = BrowserSettings {
            mode: BrowserMode::Headed,
            viewport: Viewport::Desktop,
        };
        let headed_json: Value = serde_json::from_str(&mode_message(&headed)).unwrap();
        assert_eq!(headed_json["type"], "mode");
        assert_eq!(headed_json["mode"], "headed");
        assert_eq!(headed_json["viewport"], "desktop");
    }
}

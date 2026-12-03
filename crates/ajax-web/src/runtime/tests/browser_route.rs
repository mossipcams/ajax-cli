use super::{
    app_with, context_with_task, get, get_public, json_of, post_json, websocket_get, TestBridge,
};
use axum::{
    body::{to_bytes, Body},
    http::{Request as AxumRequest, StatusCode},
};
use tower::ServiceExt;

const HANDLE_PATH: &str = "web%2Ffix-login";

async fn frame_request(
    app: &axum::Router,
    cookie: Option<&str>,
    suffix: &str,
    host: Option<&str>,
    origin: Option<&str>,
) -> axum::response::Response {
    let path = format!("/api/tasks/{HANDLE_PATH}/browser/frames/{suffix}");
    let mut builder = AxumRequest::builder().uri(path);
    if let Some(cookie) = cookie {
        builder = builder.header("cookie", cookie);
    }
    if let Some(host) = host {
        builder = builder.header("host", host);
    }
    if let Some(origin) = origin {
        builder = builder.header("origin", origin);
    }
    app.clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn browser_ws_rejects_non_upgrade_requests() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-upgrade",
    );

    let response = get(&app, &cookie, &format!("/api/tasks/{HANDLE_PATH}/browser")).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        std::str::from_utf8(&body).unwrap(),
        "websocket upgrade required"
    );
}

#[tokio::test]
async fn browser_ws_rejects_cross_site_origin() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-cross-origin",
    );

    let response = websocket_get(
        &app,
        &cookie,
        &format!("/api/tasks/{HANDLE_PATH}/browser"),
        Some("https://evil.example"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        std::str::from_utf8(&body).unwrap(),
        "websocket origin forbidden"
    );
}

#[tokio::test]
async fn browser_ws_unknown_task_is_404() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-unknown-task",
    );

    let response = websocket_get(
        &app,
        &cookie,
        "/api/tasks/web%2Fdoes-not-exist/browser",
        Some("https://localhost"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn browser_frames_latest_without_hub_is_404() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-frame-no-hub",
    );

    let response = frame_request(
        &app,
        Some(&cookie),
        "latest",
        Some("localhost"),
        Some("http://localhost"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn browser_frames_invalid_id_is_400() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-frame-bad-id",
    );

    let response = frame_request(&app, Some(&cookie), "abc", Some("localhost"), None).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn browser_routes_require_browser_session_cookie() {
    let state = super::WebAppState::new(
        context_with_task(),
        super::OkRunner,
        TestBridge::default(),
        super::scratch_dir("browser-auth"),
    );
    let app = super::axum_app(state);

    assert_eq!(
        get_public(&app, &format!("/api/tasks/{HANDLE_PATH}/browser"))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get_public(
            &app,
            &format!("/api/tasks/{HANDLE_PATH}/browser/frames/latest")
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    for path in ["/api/browser/settings", "/api/browser"] {
        assert_eq!(
            get_public(&app, path).await.status(),
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
    for path in [
        "/api/browser/settings",
        "/api/browser/restart",
        "/api/browser/reset-profile",
    ] {
        let response = post_json(&app, "", path, "{}").await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
}

#[tokio::test]
async fn browser_settings_without_hub_returns_503() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-settings-no-hub",
    );

    let response = get(&app, &cookie, "/api/browser/settings").await;

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = super::json_of(response).await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"], "browser unavailable");
}

async fn post_json_with_origin(
    app: &axum::Router,
    cookie: &str,
    path: &str,
    body: &str,
    host: Option<&str>,
    origin: Option<&str>,
) -> axum::response::Response {
    use axum::{body::Body, http::Request as AxumRequest};
    use tower::ServiceExt;

    let mut builder = AxumRequest::builder()
        .uri(path)
        .method("POST")
        .header("cookie", cookie)
        .header("content-type", "application/json");
    if let Some(host) = host {
        builder = builder.header("host", host);
    }
    if let Some(origin) = origin {
        builder = builder.header("origin", origin);
    }
    app.clone()
        .oneshot(builder.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn browser_settings_post_rejects_cross_site_origin() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-settings-cross-origin",
    );

    let response = post_json_with_origin(
        &app,
        &cookie,
        "/api/browser/settings",
        r#"{"mode":"headed"}"#,
        Some("localhost"),
        Some("http://evil.example"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = super::json_of(response).await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"], "origin forbidden");
}

#[tokio::test]
async fn global_browser_ws_rejects_non_upgrade_requests() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "global-browser-upgrade",
    );

    let response = get(&app, &cookie, "/api/browser").await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        std::str::from_utf8(&body).unwrap(),
        "websocket upgrade required"
    );
}

#[tokio::test]
async fn global_browser_ws_rejects_cross_site_origin() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "global-browser-cross-origin",
    );

    let response = websocket_get(&app, &cookie, "/api/browser", Some("https://evil.example")).await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        std::str::from_utf8(&body).unwrap(),
        "websocket origin forbidden"
    );
}
#[tokio::test]
async fn browser_chat_unknown_agent_returns_404() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-chat-unknown-agent",
    );

    let response = get(&app, &cookie, "/api/browser/chat/unknown").await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = json_of(response).await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"], "unknown agent");
}

#[tokio::test]
async fn browser_chat_rejects_non_upgrade_requests() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-chat-upgrade",
    );

    let response = get(&app, &cookie, "/api/browser/chat/cursor").await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        std::str::from_utf8(&body).unwrap(),
        "websocket upgrade required"
    );
}

#[tokio::test]
async fn browser_chat_valid_agent_accepts_websocket_upgrade() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-chat-valid-agent",
    );

    let response = websocket_get(
        &app,
        &cookie,
        "/api/browser/chat/cursor",
        Some("https://localhost"),
    )
    .await;

    assert_ne!(response.status(), StatusCode::NOT_FOUND);
    assert_ne!(response.status(), StatusCode::FORBIDDEN);
}

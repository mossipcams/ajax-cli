use super::{app_with, context_with_task, get, get_public, websocket_get, TestBridge};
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
}

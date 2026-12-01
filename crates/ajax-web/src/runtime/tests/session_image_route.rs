use super::{app_with, context_with_task, get_public, TestBridge};
use crate::adapters::web_session_store;
use axum::{
    body::{to_bytes, Body},
    http::{Request as AxumRequest, StatusCode},
};
use base64::Engine;
use tower::ServiceExt;

const HANDLE: &str = "web/fix-login";

async fn send_image_request(
    app: &axum::Router,
    cookie: Option<&str>,
    path: &str,
    host: Option<&str>,
    origin: Option<&str>,
) -> axum::response::Response {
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

fn store_png(state_dir: &std::path::Path, handle: &str) -> (Vec<u8>, String) {
    let bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let file_name =
        web_session_store::try_store_inline_image(state_dir, handle, "image/png", &b64).unwrap();
    (bytes, file_name)
}

#[tokio::test]
async fn session_image_serves_stored_png_with_cache_and_nosniff() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "session-image-ok",
    );
    let (bytes, file_name) = store_png(&state.state_dir, HANDLE);
    let path = format!("/api/tasks/{HANDLE}/session/images/{file_name}");

    let response = send_image_request(
        &app,
        Some(&cookie),
        &path,
        Some("localhost"),
        Some("http://localhost"),
    )
    .await;

    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "image/png"
    );
    assert_eq!(
        response
            .headers()
            .get("x-content-type-options")
            .unwrap()
            .to_str()
            .unwrap(),
        "nosniff"
    );
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap(),
        "private, max-age=31536000, immutable"
    );
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(body.as_ref(), bytes.as_slice());
}

#[tokio::test]
async fn session_image_rejects_invalid_file_names() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "session-image-bad-name",
    );
    let (_, file_name) = store_png(&state.state_dir, HANDLE);
    let valid_prefix = format!("/api/tasks/{HANDLE}/session/images/");
    for bad_name in ["..%2Fx.png", "ABCDEF0123456789ABCDEF0123456789.png", ""] {
        let path = format!("{valid_prefix}{bad_name}");
        let response =
            send_image_request(&app, Some(&cookie), &path, Some("localhost"), None).await;
        assert_eq!(response.status(), 404, "expected 404 for {bad_name:?}");
    }
    let uppercase = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() {
                c.to_ascii_uppercase()
            } else {
                c
            }
        })
        .collect::<String>();
    let response = send_image_request(
        &app,
        Some(&cookie),
        &format!("{valid_prefix}{uppercase}"),
        Some("localhost"),
        None,
    )
    .await;
    assert_eq!(response.status(), 404);
}

#[tokio::test]
async fn session_image_missing_file_is_404() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "session-image-missing",
    );
    let response = send_image_request(
        &app,
        Some(&cookie),
        "/api/tasks/web/fix-login/session/images/0123456789abcdef0123456789abcdef.png",
        Some("localhost"),
        None,
    )
    .await;
    assert_eq!(response.status(), 404);
}

#[tokio::test]
async fn session_image_unknown_task_is_404() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "session-image-unknown-task",
    );
    let (_, file_name) = store_png(&state.state_dir, HANDLE);
    let response = send_image_request(
        &app,
        Some(&cookie),
        &format!("/api/tasks/web/does-not-exist/session/images/{file_name}"),
        Some("localhost"),
        None,
    )
    .await;
    assert_eq!(response.status(), 404);
}

#[tokio::test]
async fn session_image_cross_origin_is_forbidden() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "session-image-origin",
    );
    let (_, file_name) = store_png(&state.state_dir, HANDLE);
    let response = send_image_request(
        &app,
        Some(&cookie),
        &format!("/api/tasks/{HANDLE}/session/images/{file_name}"),
        Some("localhost"),
        Some("http://evil.example"),
    )
    .await;
    assert_eq!(response.status(), 403);
}

#[tokio::test]
async fn session_image_requires_browser_session_cookie() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "session-image-no-cookie",
    );
    let (_, file_name) = store_png(&state.state_dir, HANDLE);
    let path = format!("/api/tasks/{HANDLE}/session/images/{file_name}");
    let authed = send_image_request(&app, Some(&cookie), &path, None, None).await;
    assert_eq!(authed.status(), 200);
    let response = get_public(&app, &path).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

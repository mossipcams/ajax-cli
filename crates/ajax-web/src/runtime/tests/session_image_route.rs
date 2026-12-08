use super::{app_with, context_with_task, get_public, TestBridge};
use crate::adapters::web_session_store;
use axum::{
    body::{to_bytes, Body},
    http::{Request as AxumRequest, StatusCode},
    response::Response,
    Router,
};
use base64::Engine;
use tower::ServiceExt;

const HANDLE: &str = "web/fix-login";

const PNG: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

fn task_app(tag: &str) -> (std::sync::Arc<std::path::PathBuf>, String, Router) {
    let (state, cookie, app) = app_with(context_with_task(), TestBridge::default(), tag);
    (state.state_dir, cookie, app)
}

fn image_path(file_name: &str) -> String {
    format!("/api/tasks/{HANDLE}/session/images/{file_name}")
}

fn header<'a>(response: &'a Response, name: &str) -> &'a str {
    response.headers().get(name).unwrap().to_str().unwrap()
}

async fn send_image_request(app: &Router, path: &str, headers: &[(&str, &str)]) -> Response {
    let mut builder = AxumRequest::builder().uri(path);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    app.clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn get_image(app: &Router, cookie: &str, path: &str) -> Response {
    send_image_request(app, path, &[("cookie", cookie), ("host", "localhost")]).await
}

fn store_png(state_dir: &std::path::Path, handle: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(PNG);
    web_session_store::try_store_inline_image(state_dir, handle, "image/png", &b64).unwrap()
}

#[tokio::test]
async fn session_image_serves_stored_png_with_cache_and_nosniff() {
    let (dir, cookie, app) = task_app("session-image-ok");
    let path = image_path(&store_png(&dir, HANDLE));
    let headers = [
        ("cookie", cookie.as_str()),
        ("host", "localhost"),
        ("origin", "http://localhost"),
    ];
    let response = send_image_request(&app, &path, &headers).await;

    assert_eq!(response.status(), 200);
    assert_eq!(header(&response, "content-type"), "image/png");
    assert_eq!(header(&response, "x-content-type-options"), "nosniff");
    assert_eq!(
        header(&response, "cache-control"),
        "private, max-age=31536000, immutable"
    );
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(body.as_ref(), PNG);
}

#[tokio::test]
async fn session_image_rejects_invalid_uppercase_and_missing_file_names() {
    let (dir, cookie, app) = task_app("session-image-bad-name");
    let file_name = store_png(&dir, HANDLE);
    let paths = [
        image_path("..%2Fx.png"),
        image_path("ABCDEF0123456789ABCDEF0123456789.png"),
        image_path(""),
        image_path("0123456789abcdef0123456789abcdef.png"),
        image_path(&file_name.to_ascii_uppercase()),
    ];
    for path in paths {
        let response = get_image(&app, &cookie, &path).await;
        assert_eq!(response.status(), 404, "expected 404 for {path:?}");
    }
}

#[tokio::test]
async fn session_image_unknown_task_is_404() {
    let (dir, cookie, app) = task_app("session-image-unknown-task");
    let file_name = store_png(&dir, HANDLE);
    let path = format!("/api/tasks/web/does-not-exist/session/images/{file_name}");
    let response = get_image(&app, &cookie, &path).await;
    assert_eq!(response.status(), 404);
}

#[tokio::test]
async fn session_image_cross_origin_is_forbidden() {
    let (dir, cookie, app) = task_app("session-image-origin");
    let path = image_path(&store_png(&dir, HANDLE));
    let headers = [
        ("cookie", cookie.as_str()),
        ("host", "localhost"),
        ("origin", "http://evil.example"),
    ];
    let response = send_image_request(&app, &path, &headers).await;
    assert_eq!(response.status(), 403);
}

#[tokio::test]
async fn session_image_requires_browser_session_cookie() {
    let (dir, cookie, app) = task_app("session-image-no-cookie");
    let path = image_path(&store_png(&dir, HANDLE));
    let authed = send_image_request(&app, &path, &[("cookie", cookie.as_str())]).await;
    assert_eq!(authed.status(), 200);
    let response = get_public(&app, &path).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

use super::{app_with, context_with_task, TestBridge};
use axum::{
    body::Body,
    http::{Request as AxumRequest, StatusCode},
};
use tower::ServiceExt;

#[tokio::test]
async fn delegate_route_without_bearer_token_is_unauthorized() {
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-no-token",
    );
    let delegate_app = super::super::delegate_routes::delegate_router(state.clone());
    let response = delegate_app
        .oneshot(
            AxumRequest::builder()
                .uri("/api/delegate/list")
                .method("POST")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn delegate_route_with_token_for_unknown_task_is_not_found() {
    crate::adapters::delegate_channel::configure("https://127.0.0.1:1".to_string(), b"test-secret");
    let token =
        crate::adapters::delegate_channel::mint(b"test-secret", "web/no-such-task").unwrap();
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-unknown-task",
    );
    let delegate_app = super::super::delegate_routes::delegate_router(state.clone());
    let response = delegate_app
        .oneshot(
            AxumRequest::builder()
                .uri("/api/delegate/list")
                .method("POST")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn main_app_does_not_route_delegate_api() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-main-app",
    );
    let response = app
        .oneshot(
            AxumRequest::builder()
                .uri("/api/delegate/list")
                .method("POST")
                .header("cookie", cookie)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

use super::{app_with, context_with_task, ApiAccess, TestBridge};
use axum::{
    body::Body,
    http::{Request as AxumRequest, StatusCode},
};
use tower::ServiceExt;

#[test]
fn delegate_post_policy_is_delegate_token() {
    assert_eq!(
        super::api_access_policy("POST", "/api/delegate/spawn"),
        ApiAccess::DelegateToken
    );
    assert_eq!(
        super::api_access_policy("GET", "/api/delegate/spawn"),
        ApiAccess::BrowserSessionRequired
    );
}

#[tokio::test]
async fn delegate_route_without_bearer_token_is_unauthorized() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-no-token",
    );
    let response = app
        .clone()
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
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn delegate_route_with_token_for_unknown_task_is_not_found() {
    crate::adapters::delegate_channel::configure("https://127.0.0.1:1".to_string(), b"test-secret");
    let token =
        crate::adapters::delegate_channel::mint(b"test-secret", "web/no-such-task").unwrap();
    let (_state, _cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-unknown-task",
    );
    let response = app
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

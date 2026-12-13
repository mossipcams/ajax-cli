use super::{app_with, context_with_task, get, json_of, TestBridge};
use ajax_core::{
    models::AgentClient,
    registry::{DelegateAccess, DelegateRun, DelegateRunState, Registry},
};
use axum::{
    body::Body,
    http::{Request as AxumRequest, StatusCode},
};
use std::time::{SystemTime, UNIX_EPOCH};
use tower::ServiceExt;

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn insert_delegate_run(
    state: &super::super::WebAppState<super::OkRunner, TestBridge>,
    task_handle: &str,
    session_handle: &str,
    run_id: &str,
    prompt: &str,
) {
    let now = unix_ms();
    let row = DelegateRun {
        run_id: run_id.to_string(),
        task_handle: task_handle.to_string(),
        parent_run_id: None,
        session_handle: session_handle.to_string(),
        harness: "cursor".to_string(),
        model: "auto".to_string(),
        scope_json: serde_json::to_string(&["crates/ajax-web".to_string()]).unwrap(),
        routing_json: serde_json::json!({ "agent": "cursor" }).to_string(),
        isolation: "shared".to_string(),
        access: DelegateAccess::Write,
        resources: vec![],
        group_id: None,
        node_key: None,
        depends_on: vec![],
        state: DelegateRunState::Running,
        report_path: None,
        artifacts_json: serde_json::json!({ "prompt": prompt }).to_string(),
        deadline_unix_ms: None,
        budget_seconds: None,
        created_unix_ms: now,
        updated_unix_ms: now,
    };
    crate::slices::web_session::SessionStorage::under((*state.state_dir).clone())
        .registry_store()
        .create_delegate_run(&row)
        .unwrap();
}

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

#[tokio::test]
async fn get_task_runs_lists_delegate_children() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-task-runs",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let child_handle = format!("{task_handle}~ab12cd34");
    insert_delegate_run(
        &state,
        &task_handle,
        &child_handle,
        "ab12cd34",
        "Fix the flaky test\nmore",
    );
    let path = format!("/api/tasks/{}/runs", task_handle.replace('/', "%2F"));
    let response = get(&app, &cookie, &path).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["runs"][0]["run_id"], "ab12cd34");
}

#[tokio::test]
async fn get_child_task_detail_returns_delegate_view() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-child-detail",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let child_handle = format!("{task_handle}~ab12cd34");
    insert_delegate_run(
        &state,
        &task_handle,
        &child_handle,
        "ab12cd34",
        "Fix the flaky test\nmore",
    );
    let path = format!("/api/tasks/{}", child_handle.replace('/', "%2F"));
    let response = get(&app, &cookie, &path).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["qualified_handle"], child_handle);
    assert_eq!(body["title"], "Fix the flaky test");
    assert_eq!(body["parent_handle"], task_handle);
    assert_eq!(body["session_capable"], true);
    assert_eq!(body["actions"], serde_json::json!([]));
    assert_eq!(body["status_explanation"], serde_json::Value::Null);
}

#[tokio::test]
async fn get_missing_child_task_detail_is_not_found() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-child-missing",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let path = format!("/api/tasks/{}~zzzz9999", task_handle.replace('/', "%2F"));
    let response = get(&app, &cookie, &path).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[test]
fn child_attach_plan_uses_parent_worktree_and_delegate_agent() {
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-child-attach-plan",
    );
    let parent = state.shared().context.registry.list_tasks()[0].clone();
    let task_handle = parent.qualified_handle();
    let child_handle = format!("{task_handle}~ab12cd34");
    insert_delegate_run(
        &state,
        &task_handle,
        &child_handle,
        "ab12cd34",
        "Fix the flaky test\nmore",
    );
    let plan = super::super::delegate_routes::child_attach_plan(&state, &child_handle)
        .expect("child attach plan");
    assert_eq!(plan.agent, AgentClient::Cursor);
    assert_eq!(plan.worktree_path, parent.worktree_path);
    assert_eq!(plan.qualified_handle, child_handle);
}

#[tokio::test]
async fn delegate_spawn_with_invalid_verify_is_bad_request() {
    crate::adapters::delegate_channel::configure("https://127.0.0.1:1".to_string(), b"test-secret");
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-invalid-verify",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = crate::adapters::delegate_channel::mint(b"test-secret", &task_handle).unwrap();
    let delegate_app = super::super::delegate_routes::delegate_router(state.clone());
    let response = delegate_app
        .oneshot(
            AxumRequest::builder()
                .uri("/api/delegate/spawn")
                .method("POST")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(
                    serde_json::json!({ "harness": "cursor", "prompt": "ping", "verify": "" })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

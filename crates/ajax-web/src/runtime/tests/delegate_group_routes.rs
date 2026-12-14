use super::delegate_routes::unix_ms;
use super::{app_with, context_with_task, context_with_two_tasks, json_of, TestBridge};
use ajax_core::registry::{DelegateRun, DelegateRunState, Registry};
use axum::{
    body::Body,
    http::{Request as AxumRequest, StatusCode},
};
use tower::ServiceExt;

fn insert_group_run(
    state: &super::super::WebAppState<super::OkRunner, TestBridge>,
    task_handle: &str,
    run_id: &str,
    group_id: &str,
    run_state: DelegateRunState,
) {
    let now = unix_ms();
    let row = DelegateRun {
        group_id: Some(group_id.to_string()),
        created_unix_ms: now,
        updated_unix_ms: now,
        ..crate::slices::web_session::delegate_run_fixtures::delegate_run(
            task_handle,
            run_id,
            run_state,
        )
    };
    crate::slices::web_session::SessionStorage::under((*state.state_dir).clone())
        .registry_store()
        .create_delegate_run(&row)
        .unwrap();
}

async fn post_delegate(
    state: &super::super::WebAppState<super::OkRunner, TestBridge>,
    token: &str,
    verb: &str,
    body: serde_json::Value,
) -> axum::response::Response {
    super::super::delegate_routes::delegate_router(state.clone())
        .oneshot(
            AxumRequest::builder()
                .uri(format!("/api/delegate/{verb}"))
                .method("POST")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

fn delegate_token(task_handle: &str) -> String {
    crate::adapters::delegate_channel::configure("https://127.0.0.1:1".to_string(), b"test-secret");
    crate::adapters::delegate_channel::mint(b"test-secret", task_handle).unwrap()
}

#[tokio::test]
async fn delegate_group_open_and_status_report_group_and_runs() {
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-group-open",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = delegate_token(&task_handle);
    let response = post_delegate(
        &state,
        &token,
        "group/open",
        serde_json::json!({ "group_id": "g1", "title": "swarm plan" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["group"]["group_id"], "g1");
    assert_eq!(body["group"]["title"], "swarm plan");
    assert_eq!(body["group"]["state"], "open");
    insert_group_run(&state, &task_handle, "r1", "g1", DelegateRunState::Queued);
    let response = post_delegate(
        &state,
        &token,
        "group/status",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["runs"][0]["run_id"], "r1");
    assert_eq!(body["counts"]["queued"], 1);
    assert_eq!(body["counts"]["active"], 1);
}

#[tokio::test]
async fn delegate_group_open_without_id_generates_one() {
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-group-generated-id",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = delegate_token(&task_handle);
    let response = post_delegate(&state, &token, "group/open", serde_json::json!({})).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let group_id = body["group"]["group_id"].as_str().unwrap();
    assert!(group_id.starts_with("grp-"));
    assert_eq!(body["group"]["state"], "open");
}

#[tokio::test]
async fn delegate_group_cancel_cancels_active_runs() {
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-group-cancel",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = delegate_token(&task_handle);
    post_delegate(
        &state,
        &token,
        "group/open",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    insert_group_run(&state, &task_handle, "r1", "g1", DelegateRunState::Queued);
    insert_group_run(
        &state,
        &task_handle,
        "r2",
        "g1",
        DelegateRunState::Completed,
    );
    let response = post_delegate(
        &state,
        &token,
        "group/cancel",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["group"]["state"], "cancelled");
    assert_eq!(body["runs"][0]["state"], "cancelled");
    assert_eq!(body["runs"][1]["state"], "completed");
    assert_eq!(body["counts"]["cancelled"], 1);
}

#[tokio::test]
async fn delegate_group_close_refuses_active_runs_then_marks_done() {
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-group-close",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = delegate_token(&task_handle);
    post_delegate(
        &state,
        &token,
        "group/open",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    insert_group_run(&state, &task_handle, "r1", "g1", DelegateRunState::Running);
    let response = post_delegate(
        &state,
        &token,
        "group/close",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    post_delegate(
        &state,
        &token,
        "group/open",
        serde_json::json!({ "group_id": "g2" }),
    )
    .await;
    let response = post_delegate(
        &state,
        &token,
        "group/close",
        serde_json::json!({ "group_id": "g2" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await["group"]["state"], "done");
}

#[tokio::test]
async fn delegate_group_verbs_are_scoped_to_the_token_task() {
    let (state, _cookie, _app) = app_with(
        context_with_two_tasks(),
        TestBridge::default(),
        "delegate-group-scope",
    );
    let handles: Vec<String> = state
        .shared()
        .context
        .registry
        .list_tasks()
        .into_iter()
        .map(|task| task.qualified_handle())
        .collect();
    let owner = handles[0].clone();
    let other = handles[1].clone();
    let owner_token = delegate_token(&owner);
    let other_token = delegate_token(&other);
    let response = post_delegate(
        &state,
        &owner_token,
        "group/open",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    insert_group_run(&state, &owner, "r1", "g1", DelegateRunState::Queued);
    for verb in ["group/status", "group/cancel", "group/close"] {
        let response = post_delegate(
            &state,
            &other_token,
            verb,
            serde_json::json!({ "group_id": "g1" }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{verb}");
    }
    let response = post_delegate(
        &state,
        &owner_token,
        "group/status",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    let body = json_of(response).await;
    assert_eq!(body["group"]["state"], "open");
    assert_eq!(body["runs"][0]["state"], "queued");
}

#[tokio::test]
async fn delegate_spawn_into_another_tasks_group_is_not_found() {
    let (state, _cookie, _app) = app_with(
        context_with_two_tasks(),
        TestBridge::default(),
        "delegate-spawn-group-scope",
    );
    let handles: Vec<String> = state
        .shared()
        .context
        .registry
        .list_tasks()
        .into_iter()
        .map(|task| task.qualified_handle())
        .collect();
    let owner_token = delegate_token(&handles[0]);
    let other_token = delegate_token(&handles[1]);
    let response = post_delegate(
        &state,
        &owner_token,
        "group/open",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = post_delegate(
        &state,
        &other_token,
        "spawn",
        serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": "g1" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = json_of(response).await;
    assert_eq!(body["error"], "group not found");
}

#[tokio::test]
async fn delegate_spawn_into_cancelled_group_is_bad_request() {
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-spawn-cancelled-group",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = delegate_token(&task_handle);
    post_delegate(
        &state,
        &token,
        "group/open",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    post_delegate(
        &state,
        &token,
        "group/cancel",
        serde_json::json!({ "group_id": "g1" }),
    )
    .await;
    let response = post_delegate(
        &state,
        &token,
        "spawn",
        serde_json::json!({ "harness": "cursor", "prompt": "ping", "group": "g1" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert_eq!(body["error"], "group closed");
}

use super::delegate_routes::unix_ms;
use super::{app_with, context_with_two_tasks, json_of, TestBridge};
use ajax_core::registry::{DelegateRun, DelegateRunState, Registry};
use axum::{
    body::Body,
    http::{Request as AxumRequest, StatusCode},
};
use tower::ServiceExt;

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

fn insert_completed_run(
    state: &super::super::WebAppState<super::OkRunner, TestBridge>,
    task_handle: &str,
    run_id: &str,
) {
    let now = unix_ms();
    let row = DelegateRun {
        state: DelegateRunState::Completed,
        artifacts_json: serde_json::json!({ "prompt": "do work" }).to_string(),
        routing_json: serde_json::json!({
            "ajax": { "auto": true, "reason": "local first" }
        })
        .to_string(),
        created_unix_ms: now,
        updated_unix_ms: now,
        ..crate::slices::web_session::delegate_run_fixtures::delegate_run(
            task_handle,
            run_id,
            DelegateRunState::Completed,
        )
    };
    crate::slices::web_session::SessionStorage::under((*state.state_dir).clone())
        .registry_store()
        .create_delegate_run(&row)
        .unwrap();
}

#[tokio::test]
async fn delegate_routes_lists_entries_for_the_task() {
    let (state, _cookie, _app) = app_with(
        super::context_with_task(),
        TestBridge::default(),
        "delegate-routes-verb",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = delegate_token(&task_handle);
    let response = post_delegate(&state, &token, "routes", serde_json::json!({})).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["ok"], true);
    assert!(body["routes"].as_array().is_some());
    assert!(body["local"]["limit"].is_number());
}

#[tokio::test]
async fn delegate_retry_requires_prompt() {
    let (state, _cookie, _app) = app_with(
        super::context_with_task(),
        TestBridge::default(),
        "delegate-retry-prompt",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = delegate_token(&task_handle);
    insert_completed_run(&state, &task_handle, "retry-me");
    let response = post_delegate(
        &state,
        &token,
        "retry",
        serde_json::json!({ "run_id": "retry-me" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn delegate_discard_refuses_a_run_without_a_base() {
    let (state, _cookie, _app) = app_with(
        super::context_with_task(),
        TestBridge::default(),
        "delegate-discard-verb",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = delegate_token(&task_handle);
    insert_completed_run(&state, &task_handle, "discard-me");
    let response = post_delegate(
        &state,
        &token,
        "discard",
        serde_json::json!({ "run_id": "discard-me" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert!(body["error"].as_str().unwrap().contains("recorded base"));
}

#[tokio::test]
async fn delegate_discard_marks_a_worktree_run_discarded() {
    use ajax_core::commands::child_worktree::{base_commit, create, save_result};
    use std::process::Command;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.email=delegate@example.invalid",
                "-c",
                "user.name=delegate discard",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let root = super::scratch_dir("delegate-discard-worktree");
    let worktree = root.join("parent");
    std::fs::create_dir_all(&worktree).unwrap();
    git(&worktree, &["init", "-q"]);
    std::fs::write(worktree.join("tracked.txt"), "alpha\n").unwrap();
    git(&worktree, &["add", "--all"]);
    git(&worktree, &["commit", "-q", "-m", "init"]);
    let base = base_commit(&worktree).unwrap();
    let base_ref = base.as_str();
    let child = root.join("child");
    create(&worktree, &child, "ajax/discard-http", base_ref).unwrap();
    save_result(&child, base_ref, "discard-wt").unwrap();

    let mut task = crate::test_support::fix_login_task();
    task.worktree_path = worktree.clone();
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let (state, _cookie, _app) =
        app_with(context, TestBridge::default(), "delegate-discard-worktree");
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let token = delegate_token(&task_handle);
    let now = unix_ms();
    let row = DelegateRun {
        state: DelegateRunState::Completed,
        isolation: "worktree".to_string(),
        base_commit: Some(base_ref.to_string()),
        worktree_path: Some(child.display().to_string()),
        artifacts_json: serde_json::json!({ "prompt": "do work" }).to_string(),
        routing_json: serde_json::json!({}).to_string(),
        created_unix_ms: now,
        updated_unix_ms: now,
        ..crate::slices::web_session::delegate_run_fixtures::delegate_run(
            &task_handle,
            "discard-wt",
            DelegateRunState::Completed,
        )
    };
    crate::slices::web_session::SessionStorage::under((*state.state_dir).clone())
        .registry_store()
        .create_delegate_run(&row)
        .unwrap();

    let response = post_delegate(
        &state,
        &token,
        "discard",
        serde_json::json!({ "run_id": "discard-wt" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["run"]["apply_state"], "discarded");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn delegate_followup_verbs_reject_a_foreign_task_run() {
    let (state, _cookie, _app) = app_with(
        context_with_two_tasks(),
        TestBridge::default(),
        "delegate-followup-scope",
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
    insert_completed_run(&state, &owner, "owned-run");
    let other_token = delegate_token(&other);
    for (verb, body) in [
        (
            "retry",
            serde_json::json!({ "run_id": "owned-run", "prompt": "fix" }),
        ),
        ("discard", serde_json::json!({ "run_id": "owned-run" })),
        ("status", serde_json::json!({ "run_id": "owned-run" })),
    ] {
        let response = post_delegate(&state, &other_token, verb, body).await;
        assert!(
            matches!(
                response.status(),
                StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST
            ),
            "{verb}"
        );
    }
}

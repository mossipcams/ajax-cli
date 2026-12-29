use super::{app_with, context_with_task, get, json_of, TestBridge};
use ajax_core::{
    models::AgentClient,
    registry::{DelegateRun, DelegateRunState, Registry},
};
use axum::{
    body::Body,
    http::{Request as AxumRequest, StatusCode},
};
use std::time::{SystemTime, UNIX_EPOCH};
use tower::ServiceExt;

pub(super) fn unix_ms() -> i64 {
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
        session_handle: session_handle.to_string(),
        scope_json: serde_json::to_string(&["crates/ajax-web".to_string()]).unwrap(),
        routing_json: serde_json::json!({ "agent": "cursor" }).to_string(),
        artifacts_json: serde_json::json!({ "prompt": prompt }).to_string(),
        created_unix_ms: now,
        updated_unix_ms: now,
        ..crate::slices::web_session::delegate_run_fixtures::delegate_run(
            task_handle,
            run_id,
            DelegateRunState::Running,
        )
    };
    crate::slices::web_session::SessionStorage::under((*state.state_dir).clone())
        .registry_store()
        .create_delegate_run(&row)
        .unwrap();
}

fn store(
    state: &super::super::WebAppState<super::OkRunner, TestBridge>,
) -> ajax_core::registry::SqliteRegistryStore {
    crate::slices::web_session::SessionStorage::under((*state.state_dir).clone()).registry_store()
}

fn insert_grouped_run(
    state: &super::super::WebAppState<super::OkRunner, TestBridge>,
    task_handle: &str,
    run_id: &str,
    group_id: &str,
) {
    let now = unix_ms();
    let row = DelegateRun {
        group_id: Some(group_id.to_string()),
        created_unix_ms: now,
        updated_unix_ms: now,
        ..crate::slices::web_session::delegate_run_fixtures::delegate_run(
            task_handle,
            run_id,
            DelegateRunState::Running,
        )
    };
    store(state).create_delegate_run(&row).unwrap();
}

fn delegate_row(
    task_handle: &str,
    session_handle: &str,
    run_id: &str,
    state: DelegateRunState,
) -> DelegateRun {
    let now = unix_ms();
    DelegateRun {
        session_handle: session_handle.to_string(),
        scope_json: serde_json::to_string(&["crates/ajax-web".to_string()]).unwrap(),
        routing_json: serde_json::json!({ "agent": "cursor" }).to_string(),
        artifacts_json: serde_json::json!({ "prompt": "ping" }).to_string(),
        state,
        created_unix_ms: now,
        updated_unix_ms: now,
        ..crate::slices::web_session::delegate_run_fixtures::delegate_run(
            task_handle,
            run_id,
            state,
        )
    }
}

async fn post_apply(
    state: &super::super::WebAppState<super::OkRunner, TestBridge>,
    token: &str,
    run_id: &str,
) -> (StatusCode, serde_json::Value) {
    let delegate_app = super::super::delegate_routes::delegate_router(state.clone());
    let response = delegate_app
        .oneshot(
            AxumRequest::builder()
                .uri("/api/delegate/apply")
                .method("POST")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(
                    serde_json::json!({ "run_id": run_id }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn run_git(dir: &std::path::Path, args: &[&str]) -> String {
    let mut command = std::process::Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.email=delegate@example.invalid",
            "-c",
            "user.name=delegate",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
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
async fn get_task_runs_reports_group_titles() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-task-runs-group-title",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    state
        .task_session_directory
        .group_open(&task_handle, Some("review"), Some("Review swarm"))
        .expect("open group");
    insert_grouped_run(&state, &task_handle, "aa11bb22", "review");
    insert_delegate_run(
        &state,
        &task_handle,
        &format!("{task_handle}~cc33dd44"),
        "cc33dd44",
        "Solo run",
    );
    let path = format!("/api/tasks/{}/runs", task_handle.replace('/', "%2F"));
    let response = get(&app, &cookie, &path).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let runs = body["runs"].as_array().expect("runs array");
    let grouped = runs
        .iter()
        .find(|run| run["run_id"] == "aa11bb22")
        .expect("grouped run");
    let ungrouped = runs
        .iter()
        .find(|run| run["run_id"] == "cc33dd44")
        .expect("ungrouped run");
    assert_eq!(grouped["group_title"], "Review swarm");
    assert_eq!(ungrouped["group_title"], serde_json::Value::Null);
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
async fn delegate_spawn_rejects_unknown_spawn_fields() {
    crate::adapters::delegate_channel::configure("https://127.0.0.1:1".to_string(), b"test-secret");
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-invalid-spawn-field",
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

#[tokio::test]
async fn delegate_apply_rejects_a_shared_run() {
    crate::adapters::delegate_channel::configure("https://127.0.0.1:1".to_string(), b"test-secret");
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-apply-shared",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let run_id = "ab12cd34";
    let row = delegate_row(
        &task_handle,
        &format!("{task_handle}~{run_id}"),
        run_id,
        DelegateRunState::Completed,
    );
    store(&state).create_delegate_run(&row).unwrap();
    let token = crate::adapters::delegate_channel::mint(b"test-secret", &task_handle).unwrap();

    let body = post_apply(&state, &token, run_id).await;

    assert_eq!(body.0, StatusCode::BAD_REQUEST);
    assert_eq!(body.1["ok"], false);
    assert!(body.1["error"]
        .as_str()
        .unwrap()
        .contains("needs a worktree run"));
}

#[tokio::test]
async fn delegate_apply_ignores_runs_of_another_task() {
    crate::adapters::delegate_channel::configure("https://127.0.0.1:1".to_string(), b"test-secret");
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "delegate-apply-other-task",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let run_id = "ab12cd34";
    let mut row = delegate_row(
        "other/task",
        &format!("other/task~{run_id}"),
        run_id,
        DelegateRunState::Completed,
    );
    row.isolation = "worktree".to_string();
    store(&state).create_delegate_run(&row).unwrap();
    let token = crate::adapters::delegate_channel::mint(b"test-secret", &task_handle).unwrap();

    let body = post_apply(&state, &token, run_id).await;

    assert_eq!(body.0, StatusCode::BAD_REQUEST);
    assert!(body.1["error"]
        .as_str()
        .unwrap()
        .contains("delegate run not found"));
}

#[tokio::test]
async fn delegate_apply_lands_the_child_patch_in_the_parent_worktree() {
    crate::adapters::delegate_channel::configure("https://127.0.0.1:1".to_string(), b"test-secret");
    let root = std::env::temp_dir().join(format!(
        "ajax-delegate-apply-route-{}-{}",
        std::process::id(),
        unix_ms()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let parent_worktree = root.join("parent");
    std::fs::create_dir_all(&parent_worktree).unwrap();
    run_git(&parent_worktree, &["init", "-q"]);
    std::fs::write(parent_worktree.join("tracked.txt"), "alpha\nbeta\n").unwrap();
    run_git(&parent_worktree, &["add", "--all"]);
    run_git(&parent_worktree, &["commit", "-q", "-m", "init"]);
    let base = ajax_core::commands::child_worktree::base_commit(&parent_worktree)
        .unwrap()
        .as_str()
        .to_string();
    let child = root.join("child");
    ajax_core::commands::child_worktree::create(&parent_worktree, &child, "ajax/child", &base)
        .unwrap();
    std::fs::write(child.join("tracked.txt"), "alpha\nCHILD\n").unwrap();

    let task = ajax_core::models::Task::new(
        ajax_core::models::TaskId::new("web/fix-login".to_string()),
        "web",
        "fix-login",
        "Fix login",
        "ajax/fix-login",
        "main",
        parent_worktree.clone(),
        "ajax-web-fix-login",
        "task",
        AgentClient::Codex,
    );
    let (state, _cookie, _app) = app_with(
        crate::test_support::context_with_tasks(&["web"], vec![task]),
        TestBridge::default(),
        "delegate-apply-applied",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let run_id = "ab12cd34";
    let mut row = delegate_row(
        &task_handle,
        &format!("{task_handle}~{run_id}"),
        run_id,
        DelegateRunState::Completed,
    );
    row.isolation = "worktree".to_string();
    row.base_commit = Some(base);
    row.worktree_path = Some(child.display().to_string());
    store(&state).create_delegate_run(&row).unwrap();
    let token = crate::adapters::delegate_channel::mint(b"test-secret", &task_handle).unwrap();

    let (status, body) = post_apply(&state, &token, run_id).await;
    let parent_tracked = std::fs::read_to_string(parent_worktree.join("tracked.txt")).unwrap();
    let parent_index = run_git(&parent_worktree, &["diff", "--cached", "--name-only"]);
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(status, StatusCode::OK);
    assert_eq!(parent_tracked, "alpha\nCHILD\n");
    assert_eq!(parent_index, "");
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true);
    assert_eq!(body["run"]["apply_state"], "applied");
    assert_eq!(
        body["run"]["artifacts"]["apply"]["files"],
        serde_json::json!(["tracked.txt"])
    );
}

async fn post_task_run(
    app: &axum::Router,
    cookie: Option<&str>,
    task_handle: &str,
    run_id: &str,
    verb: &str,
    origin: Option<&str>,
) -> axum::response::Response {
    let path = format!(
        "/api/tasks/{}/runs/{}/{}",
        task_handle.replace('/', "%2F"),
        run_id,
        verb
    );
    let mut request = AxumRequest::builder()
        .uri(path)
        .method("POST")
        .header("host", "localhost")
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .unwrap();
    if let Some(cookie) = cookie {
        request
            .headers_mut()
            .insert("cookie", axum::http::HeaderValue::from_str(cookie).unwrap());
    }
    if let Some(origin) = origin {
        request
            .headers_mut()
            .insert("origin", axum::http::HeaderValue::from_str(origin).unwrap());
    }
    app.clone().oneshot(request).await.unwrap()
}

#[tokio::test]
async fn browser_task_run_cancel_succeeds() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-task-run-cancel",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let run_id = "ab12cd34";
    insert_delegate_run(
        &state,
        &task_handle,
        &format!("{task_handle}~{run_id}"),
        run_id,
        "ping",
    );
    let response = post_task_run(&app, Some(&cookie), &task_handle, run_id, "cancel", None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["run"]["run_id"], run_id);
    assert_eq!(body["run"]["state"], "cancelled");
}

#[tokio::test]
async fn browser_task_run_apply_unknown_run_is_client_error() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-task-run-apply-unknown",
    );
    let task_handle = _state.shared().context.registry.list_tasks()[0].qualified_handle();
    let response =
        post_task_run(&app, Some(&cookie), &task_handle, "zzzz9999", "apply", None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert_eq!(body["ok"], false);
}

#[tokio::test]
async fn browser_task_run_cancel_of_another_tasks_run_is_not_found() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-task-run-other-task",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let run_id = "ab12cd34";
    let row = delegate_row(
        "other/task",
        &format!("other/task~{run_id}"),
        run_id,
        DelegateRunState::Running,
    );
    store(&state).create_delegate_run(&row).unwrap();
    let response = post_task_run(&app, Some(&cookie), &task_handle, run_id, "cancel", None).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = json_of(response).await;
    assert_eq!(body["ok"], false);
}

#[tokio::test]
async fn browser_task_run_foreign_origin_is_forbidden() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-task-run-foreign-origin",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let response = post_task_run(
        &app,
        Some(&cookie),
        &task_handle,
        "ab12cd34",
        "cancel",
        Some("https://evil.example"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn browser_task_run_without_cookie_is_unauthorized() {
    let (state, _cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-task-run-no-cookie",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let response = post_task_run(&app, None, &task_handle, "ab12cd34", "cancel", None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn browser_task_run_unknown_verb_is_not_found() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "browser-task-run-unknown-verb",
    );
    let task_handle = state.shared().context.registry.list_tasks()[0].qualified_handle();
    let response = post_task_run(
        &app,
        Some(&cookie),
        &task_handle,
        "ab12cd34",
        "explode",
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

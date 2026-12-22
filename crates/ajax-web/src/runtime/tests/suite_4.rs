use super::*;

#[tokio::test]
async fn action_endpoint_executes_bridge_action_and_returns_cockpit() {
    let context = CommandContext::new(Config::default(), InMemoryRegistry::default());
    let (state, cookie, app) = app_with(context, TestBridge::default(), "action");

    let response = post_json(
        &app,
        &cookie,
        "/api/actions",
        r#"{"task_handle":"web/fix-login","action":"review"}"#,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["state_changed"], true);
    assert!(body["cockpit"].is_object());
    assert_eq!(
        state.shared().bridge.operate,
        Some(OperateRequest {
            task_handle: "web/fix-login".to_string(),
            action: "review".to_string(),
            confirmed: false,
        })
    );
}

#[tokio::test]
async fn get_task_detail_returns_json_for_existing_handle() {
    let (_state, cookie, app) = app_with(context_with_task(), TestBridge::default(), "detail");

    let response = get(&app, &cookie, "/api/tasks/web/fix-login").await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"],
        "application/json; charset=utf-8"
    );
    let body = json_of(response).await;
    assert_eq!(body["qualified_handle"], "web/fix-login");
    assert_eq!(body["title"], "Fix login");
    assert_eq!(body["branch"], "ajax/fix-login");
}

#[tokio::test]
async fn get_task_detail_allows_encoded_handle_named_terminal() {
    let task = crate::test_support::task_in("ajax-cli", "terminal", "Terminal");
    let context = crate::test_support::context_with_tasks(&["ajax-cli"], vec![task]);
    let (_state, cookie, app) = app_with(context, TestBridge::default(), "detail-terminal-handle");

    let response = get(&app, &cookie, "/api/tasks/ajax-cli%2Fterminal").await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"],
        "application/json; charset=utf-8"
    );
    let body = json_of(response).await;
    assert_eq!(body["qualified_handle"], "ajax-cli/terminal");
    assert_eq!(body["title"], "Terminal");
    assert_eq!(body["branch"], "ajax/terminal");
}

#[tokio::test]
async fn axum_task_session_requires_browser_session_cookie() {
    let state = super::WebAppState::new(
        context_with_task(),
        OkRunner,
        TestBridge::default(),
        scratch_dir("session-auth"),
    );
    let app = super::axum_app(state);

    let response = get_public(&app, "/api/tasks/web%2Ffix-login/session").await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn axum_task_terminal_requires_browser_session_cookie() {
    let state = super::WebAppState::new(
        context_with_task(),
        OkRunner,
        TestBridge::default(),
        scratch_dir("terminal-auth"),
    );
    let app = super::axum_app(state);

    let response = get_public(&app, "/api/tasks/web%2Ffix-login/terminal").await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn axum_task_terminal_rejects_non_upgrade_requests() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "terminal-upgrade",
    );

    let response = get(&app, &cookie, "/api/tasks/web%2Ffix-login/terminal").await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        std::str::from_utf8(&body).unwrap(),
        "websocket upgrade required"
    );
}

#[tokio::test]
async fn axum_task_terminal_rejects_cross_site_websocket_origin() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "terminal-cross-origin",
    );

    let response = websocket_get(
        &app,
        &cookie,
        "/api/tasks/web%2Ffix-login/terminal",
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
async fn axum_task_terminal_marks_browser_connected_after_origin_ok() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "terminal-same-origin-browser-connected",
    );

    assert!(!state.browser_connected());

    let response = websocket_get(
        &app,
        &cookie,
        "/api/tasks/web%2Ffix-login/terminal",
        Some("https://localhost"),
    )
    .await;

    assert_ne!(response.status(), StatusCode::FORBIDDEN);

    assert!(state.browser_connected());
}

#[tokio::test]
async fn axum_task_stt_requires_browser_session_cookie() {
    let state = super::WebAppState::new(
        context_with_task(),
        OkRunner,
        TestBridge::default(),
        scratch_dir("stt-auth"),
    );
    let app = super::axum_app(state);

    let response = get_public(&app, "/api/tasks/web%2Ffix-login/stt").await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn axum_task_stt_rejects_non_upgrade_requests() {
    let (_state, cookie, app) = app_with(context_with_task(), TestBridge::default(), "stt-upgrade");

    let response = get(&app, &cookie, "/api/tasks/web%2Ffix-login/stt").await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        std::str::from_utf8(&body).unwrap(),
        "websocket upgrade required"
    );
}

#[tokio::test]
async fn axum_task_stt_rejects_cross_site_websocket_origin() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "stt-cross-origin",
    );

    let response = websocket_get(
        &app,
        &cookie,
        "/api/tasks/web%2Ffix-login/stt",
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

#[test]
fn websocket_origin_policy_accepts_same_origin_host() {
    let request = AxumRequest::builder()
        .header("host", "localhost")
        .header("origin", "https://localhost")
        .body(Body::empty())
        .unwrap();

    assert!(super::websocket_origin_allowed(request.headers()));
}

#[tokio::test]
async fn axum_task_keys_route_is_not_supported() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "terminal-keys-removed",
    );
    let response = post_json(&app, &cookie, "/api/tasks/web%2Ffix-login/keys", "{}").await;

    assert_json_not_found(response, "not found").await;
}

#[tokio::test]
async fn post_task_swaps_a_provisioned_task_to_another_harness() {
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    task.set_session_model(Some("gpt-5.6-sol[high]"));
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let (state, cookie, app) = app_with(context, TestBridge::default(), "swap-agent");

    let response = post_json(
        &app,
        &cookie,
        "/api/tasks/web%2Ffix-login",
        r#"{"agent":"claude"}"#,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    use ajax_core::registry::Registry as _;
    let task = state
        .shared()
        .context
        .registry
        .get_task(&ajax_core::models::TaskId::new("web/fix-login"))
        .expect("task")
        .clone();
    assert_eq!(task.selected_agent, ajax_core::models::AgentClient::Claude);
    assert_eq!(task.session_model(), None);
}

#[tokio::test]
async fn post_task_rejects_a_model_field() {
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let (_state, cookie, app) = app_with(context, TestBridge::default(), "swap-agent-model-field");

    let response = post_json(
        &app,
        &cookie,
        "/api/tasks/web%2Ffix-login",
        r#"{"agent":"claude","model":"claude-opus-5"}"#,
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn post_task_refuses_to_swap_an_interactive_task() {
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "swap-agent-interactive",
    );

    let response = post_json(
        &app,
        &cookie,
        "/api/tasks/web%2Ffix-login",
        r#"{"agent":"claude"}"#,
    )
    .await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    use ajax_core::registry::Registry as _;
    assert_eq!(
        state
            .shared()
            .context
            .registry
            .get_task(&ajax_core::models::TaskId::new("web/fix-login"))
            .expect("task")
            .selected_agent,
        ajax_core::models::AgentClient::Codex
    );
}

#[tokio::test]
async fn post_task_without_an_agent_body_is_still_not_found() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "swap-agent-unknown-body",
    );

    let response = post_json(&app, &cookie, "/api/tasks/web%2Ffix-login", "{}").await;

    assert_json_not_found(response, "not found").await;
}

#[tokio::test]
async fn post_task_rejects_an_idle_same_harness_switch() {
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    task.selected_agent = ajax_core::models::AgentClient::Cursor;
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let (_state, cookie, app) = app_with(context, TestBridge::default(), "same-harness-idle");

    let response = post_json(
        &app,
        &cookie,
        "/api/tasks/web%2Ffix-login",
        r#"{"agent":"cursor"}"#,
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn post_task_same_harness_swap_keeps_live_child() {
    use crate::adapters::web_session_acp::with_test_acp_program;
    use ajax_core::models::AgentClient;
    use std::sync::Arc;

    let worktree = scratch_dir("same-harness-swap-worktree");
    std::fs::create_dir_all(&worktree).unwrap();
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    task.selected_agent = AgentClient::Cursor;
    task.set_session_model(Some("cursor-grok-4.6-high"));
    task.worktree_path = worktree.clone();
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let script =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_acp.js");
    let (state, cookie, app) = app_with(context, TestBridge::default(), "same-harness-swap");
    let directory = Arc::clone(&state.task_session_directory);
    let handle = "web/fix-login";
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("test runtime");

    with_test_acp_program(&script, || {
        rt.block_on(async {
            directory
                .acquire(handle, &worktree, "auto", AgentClient::Cursor)
                .await
                .expect("acquire");
            let child_before = directory.child_id(handle).await;
            assert!(directory.has_live_entry(handle));

            let response = post_json(
                &app,
                &cookie,
                "/api/tasks/web%2Ffix-login",
                r#"{"agent":"cursor"}"#,
            )
            .await;

            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body = json_of(response).await;
            assert_eq!(body["ok"], false);
            assert_eq!(body["code"], "unsupported_capability");
            assert!(directory.has_live_entry(handle));
            assert_eq!(directory.child_id(handle).await, child_before);
        });
    });
}

#[test]
fn post_task_cross_harness_swap_resets_context_keeps_live_slot() {
    use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
    use crate::adapters::web_session_store;
    use ajax_core::models::AgentClient;
    use std::sync::Arc;

    let worktree = scratch_dir("cross-harness-swap-worktree");
    std::fs::create_dir_all(&worktree).unwrap();
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    task.selected_agent = AgentClient::Cursor;
    task.set_session_model(Some("cursor-grok-4.6-high"));
    task.worktree_path = worktree.clone();
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let script =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_acp.js");
    let (state, cookie, app) = app_with(context, TestBridge::default(), "cross-harness-swap-reset");
    let directory = Arc::clone(&state.task_session_directory);
    let handle = "web/fix-login";
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("test runtime");

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--resume"], || {
            rt.block_on(async {
                directory
                    .acquire(handle, &worktree, "auto", AgentClient::Cursor)
                    .await
                    .expect("acquire");
                directory
                    .record(
                        handle,
                        crate::slices::web_session::SessionServerEvent::Message {
                            role: "user".to_string(),
                            text: "prior turn".to_string(),
                            content_blocks: Vec::new(),
                            item_id: "prior-user".to_string(),
                            message_id: None,
                            at_ms: None,
                        },
                    )
                    .await;
                let child_before = directory.child_id(handle).await;
                web_session_store::save_meta(
                    &state.state_dir,
                    handle,
                    Some("old-resume-id"),
                    "auto",
                );
                assert!(directory.has_live_entry(handle));

                let response = post_json(
                    &app,
                    &cookie,
                    "/api/tasks/web%2Ffix-login",
                    r#"{"agent":"claude"}"#,
                )
                .await;

                assert_eq!(response.status(), StatusCode::OK);
                assert!(directory.has_live_entry(handle));
                use ajax_core::registry::Registry as _;
                assert_eq!(
                    state
                        .shared()
                        .context
                        .registry
                        .get_task(&ajax_core::models::TaskId::new(handle))
                        .expect("task")
                        .session_model(),
                    None
                );
                let child_after = directory.child_id(handle).await;
                assert_ne!(child_after, child_before);
                directory.pump(handle).await;
                let (events, _) = directory.read_from(handle, 0).await;
                assert!(events.iter().any(|event| matches!(
                    event,
                    crate::slices::web_session::SessionServerEvent::Message { text, .. }
                        if text == "prior turn"
                )));
                assert!(events.iter().any(|event| matches!(
                    event,
                    crate::slices::web_session::SessionServerEvent::Message { role, text, .. }
                        if role == "note" && text == "Client switched harness. Context reset."
                )));
                assert!(!events.iter().any(|event| matches!(
                    event,
                    crate::slices::web_session::SessionServerEvent::Message { text, .. }
                        if text == "replayed"
                )));
                directory
                    .submit_prompt(handle, "after switch".to_string())
                    .await
                    .expect("submit prompt");
                let session_after = web_session_store::load::<
                    crate::slices::web_session::SessionServerEvent,
                >(&state.state_dir, handle)
                .acp_session_id;
                assert_eq!(session_after.as_deref(), Some("fake-sess-1"));
            });
        });
    });
}

#[test]
fn post_task_same_harness_swap_surfaces_apply_failure_with_live_slot() {
    use crate::adapters::web_session_acp::{
        set_test_acp_command, with_test_acp_extra_args, with_test_acp_program,
    };
    use ajax_core::models::AgentClient;
    use std::sync::Arc;

    let worktree = scratch_dir("swap-apply-fail-worktree");
    std::fs::create_dir_all(&worktree).unwrap();
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    task.selected_agent = AgentClient::Cursor;
    task.worktree_path = worktree.clone();
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let script =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_acp.js");
    let (state, cookie, app) = app_with(context, TestBridge::default(), "swap-apply-fail");
    let directory = Arc::clone(&state.task_session_directory);
    let handle = "web/fix-login";
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("test runtime");

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--model-refuse"], || {
            rt.block_on(async {
                directory
                    .acquire(handle, &worktree, "auto", AgentClient::Cursor)
                    .await
                    .expect("acquire");
                assert!(directory.has_live_entry(handle));
                set_test_acp_command(Some((
                    std::path::Path::new("/no/such/acp-program"),
                    &[] as &[&str],
                )));

                let response = post_json(
                    &app,
                    &cookie,
                    "/api/tasks/web%2Ffix-login",
                    r#"{"agent":"cursor","model":"composer-2.5"}"#,
                )
                .await;

                set_test_acp_command(None);
                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                let body = json_of(response).await;
                assert_eq!(body["ok"], false);
                assert_eq!(body["code"], "unsupported_capability");
            });
        });
    });
}

#[tokio::test]
async fn axum_task_snapshot_route_is_not_supported() {
    let (_state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "terminal-snapshot-removed",
    );
    let response = get(&app, &cookie, "/api/tasks/web%2Ffix-login/snapshot").await;

    assert_json_not_found(response, "not found").await;
}

#[tokio::test]
async fn get_task_detail_returns_text_404_for_unknown_handle() {
    let context = CommandContext::new(Config::default(), InMemoryRegistry::default());
    let (_state, cookie, app) = app_with(context, TestBridge::default(), "detail-missing");

    let response = get(&app, &cookie, "/api/tasks/web/missing").await;

    assert_json_not_found(response, "task not found").await;
}

#[tokio::test]
async fn unknown_in_memory_api_path_stays_generic_404() {
    let context = CommandContext::new(Config::default(), InMemoryRegistry::default());
    let (_state, cookie, app) = app_with(context, TestBridge::default(), "missing-api");

    let response = get(&app, &cookie, "/api/missing").await;

    assert_json_not_found(response, "not found").await;
}

#[test]
fn operation_helpers_accept_typed_requests_without_json_roundtrip() {
    let production_source = include_str!("../mod.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap_or_default();

    assert!(
        !production_source.contains("serde_json::to_string(&request).unwrap_or_default()"),
        "operation routes should not serialize typed requests back to JSON for internal helpers"
    );
    assert!(
        !production_source.contains("fn handle_action_request<C: CommandRunner>(\n    body: &str,"),
        "handle_action_request should accept MobileActionRequest directly"
    );
    assert!(
        !production_source
            .contains("fn handle_start_task_request<C: CommandRunner>(\n    body: &str,"),
        "handle_start_task_request should accept StartTaskRequest directly"
    );
    assert!(
        !production_source
            .contains("let request: MobileActionRequest = serde_json::from_str(body)"),
        "action helper should not reparse MobileActionRequest from JSON"
    );
    assert!(
        !production_source.contains(
            "let request: crate::slices::operate::StartTaskRequest = serde_json::from_str(body)"
        ),
        "start helper should not reparse StartTaskRequest from JSON"
    );
}

#[tokio::test]
async fn post_tasks_endpoint_delegates_to_start_bridge_method() {
    let context = CommandContext::new(Config::default(), InMemoryRegistry::default());
    let (state, cookie, app) = app_with(context, TestBridge::default(), "start");

    let response = post_json(
        &app,
        &cookie,
        "/api/tasks",
        r#"{"repo":"web","title":"Fix login","agent":"codex","request_id":"req-1"}"#,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["ok"], true);
    assert!(body["cockpit"].is_object());
    assert_eq!(
        state.shared().bridge.start,
        Some(crate::slices::operate::StartTaskRequest {
            repo: "web".to_string(),
            title: "Fix login".to_string(),
            agent: "codex".to_string(),
            request_id: "req-1".to_string(),
            orchestration_chat: false,
            model: None,
        })
    );
}

#[tokio::test]
async fn post_tasks_rejects_prompt_without_orchestration_chat() {
    let context = CommandContext::new(Config::default(), InMemoryRegistry::default());
    let (state, cookie, app) = app_with(context, TestBridge::default(), "start-prompt-rejected");

    let response = post_json(
        &app,
        &cookie,
        "/api/tasks",
        r#"{"repo":"web","title":"Fix login","agent":"codex","request_id":"req-prompt","prompt":"handoff"}"#,
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["request_id"], "req-prompt");
    assert_eq!(body["error"], "prompt requires orchestration_chat");
    assert_eq!(state.shared().bridge.start, None);
}

#[tokio::test]
async fn action_endpoint_keeps_start_out_of_bridge() {
    let context = CommandContext::new(Config::default(), InMemoryRegistry::default());
    let (state, cookie, app) = app_with(context, TestBridge::default(), "native-action");

    let response = post_json(
        &app,
        &cookie,
        "/api/actions",
        r#"{"task_handle":"web/fix-login","action":"start"}"#,
    )
    .await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(state.shared().bridge.operate, None);
}

#[tokio::test]
async fn push_subscribe_and_unsubscribe_round_trip() {
    let context = CommandContext::new(Config::default(), InMemoryRegistry::default());
    let (_state, cookie, app) = app_with(context, TestBridge::default(), "push-subscribe");

    let config = get(&app, &cookie, "/api/push/config").await;
    assert_eq!(config.status(), StatusCode::NOT_FOUND);

    let vapid = get(&app, &cookie, "/api/push/vapid").await;
    assert_eq!(vapid.status(), StatusCode::OK);

    let subscribe = app
        .clone()
        .oneshot(
            AxumRequest::builder()
                .method("POST")
                .uri("/api/push/subscribe")
                .header("cookie", cookie.as_str())
                .header("content-type", "application/json")
                .header("host", "cockpit.example")
                .body(Body::from(
                    r#"{"endpoint":"https://web.push.apple.com/x","keys":{"p256dh":"BLn9b-VR0ca83knDNZ32dCHGyjJp-1riX9ZTN40MqV8K_LpQmLqxC_DoHvqvFXO_nGdAB4W9dogZb_sM-uV4JbY","auth":"_ordMnz7uTCmrpBTeUV4Bw"}}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(subscribe.status(), StatusCode::OK);

    let unsubscribe = app
        .clone()
        .oneshot(
            AxumRequest::builder()
                .method("DELETE")
                .uri("/api/push/subscribe")
                .header("cookie", cookie.as_str())
                .header("content-type", "application/json")
                .body(Body::from(r#"{"all":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unsubscribe.status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_health_remains_responsive_after_terminal_disconnect_cleanup() {
    let state = super::WebAppState::new(
        CommandContext::new(Config::default(), InMemoryRegistry::default()),
        OkRunner,
        TestBridge::default(),
        scratch_dir("terminal-cleanup-health"),
    );
    let app = super::axum_app(state);

    let cleanup = tokio::spawn(async move {
        crate::adapters::terminal_pty::simulate_terminal_disconnect_cleanup_for_tests(
            Duration::from_millis(50),
        )
        .await;
    });

    tokio::time::sleep(Duration::from_millis(10)).await;

    let health_started = std::time::Instant::now();
    let health = app
        .oneshot(
            AxumRequest::builder()
                .uri("/api/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("health request should complete");
    let health_elapsed = health_started.elapsed();

    assert_eq!(health.status(), StatusCode::OK);
    assert!(
        health_elapsed < Duration::from_millis(150),
        "health took {health_elapsed:?} while terminal cleanup was in flight"
    );

    cleanup.await.expect("terminal cleanup should finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn axum_cockpit_returns_current_projection_while_control_lane_is_busy() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge {
            refresh_entered: Some(Arc::clone(&entered)),
            refresh_release: Some(Arc::clone(&release)),
            ..TestBridge::default()
        },
        "axum-cockpit-busy-lane",
    );

    let refresh_state = state.clone();
    let first_cockpit = tokio::spawn(async move {
        refresh_cockpit_and_cache(&refresh_state, RefreshTier::Full, false).await
    });

    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("cockpit refresh never entered the bridge");

    let concurrent_app = app.clone();
    let concurrent_cookie = cookie.clone();
    let second_cockpit =
        tokio::spawn(async move { get(&concurrent_app, &concurrent_cookie, "/api/cockpit").await });

    let second_result = tokio::time::timeout(Duration::from_millis(150), second_cockpit).await;

    release_gate(&release);

    let second = second_result
        .expect("second cockpit GET should complete promptly while refresh holds the lane")
        .unwrap();

    assert_eq!(second.status(), StatusCode::OK);
    let body = json_of(second).await;
    assert!(
        body["cards"]
            .as_array()
            .expect("cockpit body should include cards")
            .iter()
            .any(|card| card["qualified_handle"] == "web/fix-login"),
        "fallback cockpit read should include the existing web/fix-login card"
    );
    assert_eq!(
        state.shared().bridge.refresh_calls.load(Ordering::SeqCst),
        1,
        "busy-lane cockpit read must not start another refresh"
    );

    let first = tokio::time::timeout(Duration::from_secs(5), first_cockpit)
        .await
        .expect("first cockpit refresh response timed out")
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);

    tokio::time::sleep(super::COCKPIT_REFRESH_CACHE_TTL + Duration::from_millis(50)).await;

    assert_eq!(
        refresh_cockpit_and_cache(&state, RefreshTier::Full, false)
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        state.shared().bridge.refresh_count,
        2,
        "later polls should still use the normal refresh path after TTL expires"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn axum_operation_waits_for_slow_cockpit_refresh_and_preserves_refresh_state() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge {
            refresh_entered: Some(Arc::clone(&entered)),
            refresh_release: Some(Arc::clone(&release)),
            ..TestBridge::default()
        },
        "axum-op-waits-refresh",
    );

    let refresh_state = state.clone();
    let cockpit = tokio::spawn(async move {
        refresh_cockpit_and_cache(&refresh_state, RefreshTier::Full, false).await
    });

    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("cockpit refresh never entered the bridge");

    let mutate_app = app.clone();
    let mutate_cookie = cookie.clone();
    let mutation = tokio::spawn(async move {
        post_json(
            &mutate_app,
            &mutate_cookie,
            "/api/operations",
            r#"{"request_id":"op-wait-1","task_handle":"web/fix-login","action":"review"}"#,
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(200)).await;
    let operate_calls_during_refresh = state.shared().bridge.operate_calls.load(Ordering::SeqCst);

    release_gate(&release);

    let cockpit = tokio::time::timeout(Duration::from_secs(5), cockpit)
        .await
        .expect("cockpit refresh response timed out")
        .unwrap();
    let mutation = tokio::time::timeout(Duration::from_secs(5), mutation)
        .await
        .expect("operation response timed out")
        .unwrap();

    assert_eq!(cockpit.status(), StatusCode::OK);
    assert_eq!(mutation.status(), StatusCode::OK);
    assert_eq!(
        operate_calls_during_refresh, 0,
        "operation must wait for the in-flight cockpit refresh (control lane)"
    );
    assert_eq!(
        state.shared().bridge.refresh_count,
        1,
        "refresh state must be committed, not discarded by the racing mutation"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn axum_task_start_waits_for_slow_cockpit_refresh_and_preserves_refresh_state() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let (state, cookie, app) = app_with(
        context_with_web_repo(),
        TestBridge {
            refresh_entered: Some(Arc::clone(&entered)),
            refresh_release: Some(Arc::clone(&release)),
            ..TestBridge::default()
        },
        "axum-start-waits-refresh",
    );

    let refresh_state = state.clone();
    let cockpit = tokio::spawn(async move {
        refresh_cockpit_and_cache(&refresh_state, RefreshTier::Full, false).await
    });

    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("cockpit refresh never entered the bridge");

    let mutate_app = app.clone();
    let mutate_cookie = cookie.clone();
    let mutation = tokio::spawn(async move {
        post_json(
            &mutate_app,
            &mutate_cookie,
            "/api/tasks",
            r#"{"request_id":"start-wait-1","repo":"web","title":"Fix login","agent":"codex"}"#,
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(200)).await;
    let start_calls_during_refresh = state.shared().bridge.start_calls.load(Ordering::SeqCst);

    release_gate(&release);

    let cockpit = tokio::time::timeout(Duration::from_secs(5), cockpit)
        .await
        .expect("cockpit refresh response timed out")
        .unwrap();
    let mutation = tokio::time::timeout(Duration::from_secs(5), mutation)
        .await
        .expect("start task response timed out")
        .unwrap();

    assert_eq!(cockpit.status(), StatusCode::OK);
    assert_eq!(mutation.status(), StatusCode::OK);
    assert_eq!(
        start_calls_during_refresh, 0,
        "task start must wait for the in-flight cockpit refresh (control lane)"
    );
    assert_eq!(
        state.shared().bridge.refresh_count,
        1,
        "refresh state must be committed, not discarded by the racing mutation"
    );
}

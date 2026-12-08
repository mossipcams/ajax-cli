use super::tests::{
    app_with, blocking_notification_bridge, blocking_refresh_bridge, browser_session_cookie,
    context_with_task, json_of, post_json, release_gate, scratch_dir, unsaved_notification_bridge,
    OkRunner, TestBridge,
};
use crate::adapters::web_session_acp::{set_test_acp_command, with_test_handshake_timeout};
use crate::runtime::ActionFailure;
use crate::runtime::{RuntimeBridge, WebAppState};
use crate::slices::operate::{OperateOutcome, OperateRequest, StartTaskRequest};
use crate::WebError;
use ajax_core::{
    adapters::{CommandOutput, CommandRunError, CommandRunner, CommandSpec},
    commands::{CommandContext, CommandError},
    models::{LifecycleStatus, TaskId},
    registry::{InMemoryRegistry, Registry as _, RegistryEventKind},
    runtime_refresh::RefreshTier,
};
use axum::http::StatusCode;
use std::{
    sync::atomic::Ordering,
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};
use tokio::sync::Notify;

type ProbeGate = (Arc<Notify>, Arc<(Mutex<bool>, Condvar)>);

fn probe_gate() -> ProbeGate {
    (
        Arc::new(Notify::new()),
        Arc::new((Mutex::new(false), Condvar::new())),
    )
}

/// Starts a background-tick refresh whose probe blocks in the bridge, and waits
/// until it has entered. The probe holds `refresh_flight` but must not hold the
/// control lane.
async fn start_blocked_refresh<C, B>(
    state: &WebAppState<C, B>,
    entered: &Notify,
) -> tokio::task::JoinHandle<axum::response::Response>
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let refresh_state = state.clone();
    let refresh = tokio::spawn(async move {
        super::refresh_cockpit_and_cache(&refresh_state, RefreshTier::Full, false).await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("cockpit refresh never entered the bridge");
    refresh
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cockpit_probe_runs_without_holding_control_lane() {
    let (entered, release) = probe_gate();
    let (state, _cookie, _app) = app_with(
        context_with_task(),
        blocking_refresh_bridge(Arc::clone(&entered), Arc::clone(&release)),
        "refresh-lane-a",
    );
    let refresh = start_blocked_refresh(&state, &entered).await;

    let lane_free = state.control_lane.try_lock().is_ok();
    release_gate(&release);
    let response = tokio::time::timeout(Duration::from_secs(5), refresh)
        .await
        .expect("cockpit refresh response timed out")
        .unwrap();

    assert!(lane_free, "control lane must be free while the probe runs");
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn background_loops_start_push_tick_once() {
    let (state, _cookie, _app) =
        app_with(context_with_task(), TestBridge::default(), "push-tick-once");
    let metrics = tokio::runtime::Handle::current().metrics();
    let alive_before = metrics.num_alive_tasks();

    super::spawn_background_loops(&state);

    let started = metrics.num_alive_tasks() - alive_before;
    assert_eq!(
        started, 3,
        "expected push flusher, one push tick, and heartbeat loops; a second push tick loop would add a fourth"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_activity_report_succeeds_while_probe_runs() {
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let (entered, release) = probe_gate();
    let (state, _cookie, _app) = app_with(
        context,
        blocking_refresh_bridge(Arc::clone(&entered), Arc::clone(&release)),
        "refresh-lane-b",
    );
    let refresh = start_blocked_refresh(&state, &entered).await;

    let report_state = state.clone();
    let report = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::spawn(async move {
            report_state.report_task_session_activity(
                "web/fix-login",
                crate::slices::web_session::SessionActivity::TurnStarted,
            )
        }),
    )
    .await;
    release_gate(&release);
    let response = tokio::time::timeout(Duration::from_secs(5), refresh)
        .await
        .expect("cockpit refresh response timed out")
        .unwrap();

    let report = report
        .expect("session activity report must not wait behind the probe")
        .expect("report worker should not panic");
    assert_eq!(report, Ok(()), "activity report must not hit a busy lane");
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_model_persist_completes_while_probe_runs() {
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let (entered, release) = probe_gate();
    let (state, _cookie, _app) = app_with(
        context,
        blocking_refresh_bridge(Arc::clone(&entered), Arc::clone(&release)),
        "refresh-lane-c",
    );
    let refresh = start_blocked_refresh(&state, &entered).await;

    let persist_state = state.clone();
    let persist = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::spawn(async move {
            persist_state.persist_task_session_model("web/fix-login", "composer-2.5")
        }),
    )
    .await;
    release_gate(&release);
    let response = tokio::time::timeout(Duration::from_secs(5), refresh)
        .await
        .expect("cockpit refresh response timed out")
        .unwrap();

    let persist = persist
        .expect("session model persist must not wait behind the probe")
        .expect("persist worker should not panic");
    assert_eq!(persist, Ok(()));
    assert_eq!(response.status(), StatusCode::OK);
}

/// A non-skip-interactive task whose CI monitor reports a failed episode with no
/// delivery recorded, so `pending_for_task` yields an agent notification.
fn task_with_pending_ci_failure() -> ajax_core::models::Task {
    let mut task = crate::test_support::fix_login_task();
    task.metadata.insert(
        ajax_core::agent_notification::CI_MONITOR_STATE_KEY.to_string(),
        serde_json::json!({
            "status": "failed",
            "pr_number": 7,
            "head_sha": "abc123",
            "episode_id": "ci-failed:web/fix-login:7:abc123:1",
            "failed_checks": [{ "name": "CI", "link": null, "identity": "run:1" }],
        })
        .to_string(),
    );
    task
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn agent_notification_delivery_runs_without_control_lane() {
    let (entered, release) = probe_gate();
    let context =
        crate::test_support::context_with_tasks(&["web"], vec![task_with_pending_ci_failure()]);
    let (state, _cookie, _app) = app_with(
        context,
        blocking_notification_bridge(Arc::clone(&entered), Arc::clone(&release)),
        "notification-lane-a",
    );
    let refresh_state = state.clone();
    let refresh = tokio::spawn(async move {
        super::refresh_cockpit_and_cache(&refresh_state, RefreshTier::Full, false).await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("agent notification delivery never started");

    let lane_free = state.control_lane.try_lock().is_ok();
    release_gate(&release);
    let response = tokio::time::timeout(Duration::from_secs(5), refresh)
        .await
        .expect("cockpit refresh response timed out")
        .unwrap();

    assert!(
        lane_free,
        "control lane must be free while a notification is delivered"
    );
    assert_eq!(response.status(), StatusCode::OK);
    let guard = state.shared();
    let task = guard
        .context
        .registry
        .list_tasks()
        .into_iter()
        .next()
        .expect("task");
    assert_eq!(
        ajax_core::agent_notification::pending_for_task(task),
        None,
        "delivered notification must no longer be pending"
    );
    assert_eq!(guard.bridge.notification_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delivered_agent_notification_is_not_redelivered_after_cache_expiry() {
    let (entered, release) = probe_gate();
    release_gate(&release);
    let context =
        crate::test_support::context_with_tasks(&["web"], vec![task_with_pending_ci_failure()]);
    let (state, _cookie, _app) = app_with(
        context,
        blocking_notification_bridge(entered, release),
        "notification-lane-b",
    );

    let first = super::refresh_cockpit_and_cache(&state, RefreshTier::Full, false).await;
    assert_eq!(first.status(), StatusCode::OK);
    state.shared().cockpit_cache = None;
    let second = super::refresh_cockpit_and_cache(&state, RefreshTier::Full, false).await;

    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(
        state
            .shared()
            .bridge
            .notification_calls
            .load(Ordering::SeqCst),
        1,
        "a delivered notification must not be sent again on a later refresh"
    );
}

/// Delivery that succeeds in memory but whose registry persist fails must still
/// swap the delivered marks in, so a later refresh does not redeliver.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unsaved_notification_delivery_is_not_redelivered_on_next_refresh() {
    let (entered, release) = probe_gate();
    release_gate(&release);
    let context =
        crate::test_support::context_with_tasks(&["web"], vec![task_with_pending_ci_failure()]);
    let (state, _cookie, _app) = app_with(
        context,
        unsaved_notification_bridge(entered, release),
        "notification-lane-unsaved",
    );

    let first = super::refresh_cockpit_and_cache(&state, RefreshTier::Full, false).await;
    assert_eq!(first.status(), StatusCode::OK);
    state.shared().cockpit_cache = None;
    let second = super::refresh_cockpit_and_cache(&state, RefreshTier::Full, false).await;

    assert_eq!(second.status(), StatusCode::OK);
    let guard = state.shared();
    assert_eq!(
        guard.bridge.notification_calls.load(Ordering::SeqCst),
        1,
        "a failed persist must not cause the notification to be delivered again"
    );
    let task = guard
        .context
        .registry
        .list_tasks()
        .into_iter()
        .next()
        .expect("task");
    assert_eq!(
        ajax_core::agent_notification::pending_for_task(task),
        None,
        "delivered notification must stay delivered in shared state after a failed persist"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chat_remediation_delivery_runs_without_control_lane() {
    let skill_root = scratch_dir("chat-remediation-skills");
    let skill_dir = skill_root.join("gh-fix-ci");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(skill_dir.join("SKILL.md"), "# skill").unwrap();
    std::env::set_var("AJAX_SKILL_ROOT", &skill_root);
    let worktree = scratch_dir("chat-remediation-worktree");
    std::fs::create_dir_all(&worktree).unwrap();
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    task.worktree_path = worktree;
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let (state, cookie, app) = app_with(context, TestBridge::default(), "chat-remediation-lane");
    let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fake_acp.js")
        .to_string_lossy()
        .into_owned();
    set_test_acp_command(Some((std::path::Path::new("node"), &[script.as_str()])));

    let lane = state.control_lane.lock().await;
    let response = tokio::time::timeout(
        Duration::from_secs(5),
        post_json(
            &app,
            &cookie,
            "/api/actions",
            r#"{"request_id":"chat-remediation-lane-a","task_handle":"web/fix-login","action":"fix-ci"}"#,
        ),
    )
    .await;
    drop(lane);
    set_test_acp_command(None);

    let response = response.expect("chat remediation waited on the held control lane");
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["request_id"], "chat-remediation-lane-a");
    assert_eq!(body["output"], "fix-ci: skill brief sent to chat task");
}

async fn wait_until(mut ready: impl FnMut() -> bool, failure: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect(failure);
}

#[test]
fn chat_remediation_releases_operation_gate_when_client_disconnects() {
    let skill_root = scratch_dir("chat-remediation-disconnect-skills");
    let skill_dir = skill_root.join("gh-fix-ci");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(skill_dir.join("SKILL.md"), "# skill").unwrap();
    std::env::set_var("AJAX_SKILL_ROOT", &skill_root);
    let worktree = scratch_dir("chat-remediation-disconnect-worktree");
    std::fs::create_dir_all(&worktree).unwrap();
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    task.worktree_path = worktree;
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    set_test_acp_command(Some((std::path::Path::new("sleep"), &["60"])));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    with_test_handshake_timeout(200, || {
        runtime.block_on(async {
            let (state, cookie, app) =
                app_with(context, TestBridge::default(), "chat-remediation-disconnect");
            let remediate = |request_id: &str| {
                format!(
                    r#"{{"request_id":"{request_id}","task_handle":"web/fix-login","action":"fix-ci"}}"#
                )
            };
            let request = tokio::spawn({
                let app = app.clone();
                let cookie = cookie.clone();
                let body = remediate("chat-remediation-disconnect-a");
                async move { post_json(&app, &cookie, "/api/actions", &body).await }
            });
            wait_until(
                || state.operations().has_in_flight_mutation(),
                "chat remediation never claimed the operation gate",
            )
            .await;

            request.abort();
            wait_until(
                || !state.operations().has_in_flight_mutation(),
                "dropped chat remediation left the operation gate held",
            )
            .await;

            let response = post_json(
                &app,
                &cookie,
                "/api/actions",
                &remediate("chat-remediation-disconnect-b"),
            )
            .await;
            let body = json_of(response).await;
            assert_ne!(
                body["error"], "operation already in progress",
                "a following action was rejected by a leaked operation gate"
            );
        })
    });
    set_test_acp_command(None);
}

type RaceSharedState =
    Arc<std::sync::OnceLock<Arc<Mutex<super::state::WebSharedState<RacingRunner, TestBridge>>>>>;

#[derive(Clone)]
struct RacingRunner {
    races: Arc<std::sync::atomic::AtomicUsize>,
    shared: RaceSharedState,
}

impl CommandRunner for RacingRunner {
    fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        let raced = self
            .races
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if raced {
            if let Some(shared) = self.shared.get() {
                let mut guard = shared.lock().unwrap_or_else(|poison| poison.into_inner());
                guard.revision = guard.revision.saturating_add(1);
            }
        }
        Ok(CommandOutput {
            status_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

/// Builds an attach-ready Codex task whose pane probe bumps the registry revision
/// once per call while `races` is positive, emulating an unrelated registry change
/// that lands between attach's snapshot and its commit.
fn attach_race_state(
    tag: &str,
    races: usize,
) -> (
    super::state::WebAppState<RacingRunner, TestBridge>,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    let mut task = crate::test_support::fix_login_task();
    task.worktree_path = scratch_dir(&format!("{tag}-worktree"));
    std::fs::create_dir_all(&task.worktree_path).expect("worktree");
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let races = Arc::new(std::sync::atomic::AtomicUsize::new(races));
    let slot: RaceSharedState = Arc::new(std::sync::OnceLock::new());
    let runner = RacingRunner {
        races: Arc::clone(&races),
        shared: Arc::clone(&slot),
    };
    let state =
        super::state::WebAppState::new(context, runner, TestBridge::default(), scratch_dir(tag));
    assert!(slot.set(Arc::clone(&state.shared)).is_ok());
    (state, races)
}

#[test]
fn chat_attach_retries_once_after_a_revision_race() {
    let (state, races) = attach_race_state("attach-one-race", 1);
    let revision = state.shared().revision;

    state
        .prepare_task_session_attach("web/fix-login", "auto")
        .expect("one revision race must be retried transparently");

    assert_eq!(races.load(Ordering::SeqCst), 0, "the race must have fired");
    assert_eq!(
        state.shared().revision,
        revision + 2,
        "the injected change and the retried attach must each bump the revision once"
    );
}

#[test]
fn chat_attach_fails_after_two_consecutive_revision_races() {
    let (state, races) = attach_race_state("attach-two-races", 2);
    let revision = state.shared().revision;

    let error = state
        .prepare_task_session_attach("web/fix-login", "auto")
        .expect_err("two consecutive revision races must fail the attach");

    assert_eq!(
        error,
        crate::slices::web_session::SessionRouteError::NotOrchestrationChat
    );
    assert_eq!(
        races.load(Ordering::SeqCst),
        0,
        "both races must have fired"
    );
    assert_eq!(state.shared().revision, revision + 2);
}

fn creating_start_app(
    tag: &str,
    context: CommandContext<InMemoryRegistry>,
    entered: &Arc<Notify>,
    release: &Arc<(Mutex<bool>, Condvar)>,
    disk: Arc<Mutex<Option<CommandContext<InMemoryRegistry>>>>,
    start_failure: bool,
) -> (
    super::state::WebAppState<OkRunner, CreatingStartBridge>,
    String,
    axum::Router,
) {
    let bridge = CreatingStartBridge {
        entered: Arc::clone(entered),
        release: Arc::clone(release),
        disk,
        start_failure,
    };
    let state = super::state::WebAppState::new(context, OkRunner, bridge, scratch_dir(tag));
    let cookie = browser_session_cookie(&state);
    let app = super::axum_app(state.clone());
    (state, cookie, app)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn task_start_external_effects_run_without_control_lane() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let mut chat = crate::test_support::task_in("web", "chat", "Chat");
    chat.set_skip_interactive_agent(true);
    let context = crate::test_support::context_with_tasks(&["web"], vec![chat]);
    let (state, cookie, app) = creating_start_app(
        "task-start-lane",
        context,
        &entered,
        &release,
        Arc::new(Mutex::new(None)),
        false,
    );

    let start_app = app.clone();
    let start_cookie = cookie.clone();
    let start = tokio::spawn(async move {
        post_json(
            &start_app,
            &start_cookie,
            "/api/tasks",
            r#"{"request_id":"start-lane-a","repo":"web","title":"Fix login","agent":"codex"}"#,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("task start never entered the bridge");

    let lane_free = state.control_lane.try_lock().is_ok();
    let persist_state = state.clone();
    let persist = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::spawn(async move {
            persist_state.persist_task_session_model("web/chat", "composer-2.5")
        }),
    )
    .await;
    release_gate(&release);
    let start = tokio::time::timeout(Duration::from_secs(5), start)
        .await
        .expect("task start response timed out")
        .unwrap();

    assert!(
        lane_free,
        "control lane must be free while task start runs external effects"
    );
    let persist = persist
        .expect("session model save must not wait behind task start")
        .expect("persist worker should not panic");
    assert_eq!(persist, Ok(()));
    assert_eq!(start.status(), StatusCode::OK);
}

#[derive(Clone)]
struct CreatingStartBridge {
    entered: Arc<Notify>,
    release: Arc<(Mutex<bool>, Condvar)>,
    disk: Arc<Mutex<Option<CommandContext<InMemoryRegistry>>>>,
    start_failure: bool,
}

impl RuntimeBridge<OkRunner> for CreatingStartBridge {
    fn refresh_cockpit(
        &mut self,
        _context: &mut CommandContext<InMemoryRegistry>,
        _runner: &mut OkRunner,
        _tier: ajax_core::runtime_refresh::RefreshTier,
        _deliver_notifications: bool,
    ) -> Result<bool, WebError> {
        Ok(false)
    }

    fn execute_operate(
        &mut self,
        _request: OperateRequest,
        _context: &mut CommandContext<InMemoryRegistry>,
        _runner: &mut OkRunner,
    ) -> Result<OperateOutcome, ActionFailure> {
        unreachable!("not exercised")
    }

    fn execute_start_task(
        &mut self,
        _request: StartTaskRequest,
        _context: &mut CommandContext<InMemoryRegistry>,
        _runner: &mut OkRunner,
    ) -> Result<OperateOutcome, ActionFailure> {
        unreachable!("not exercised")
    }

    fn execute_start_task_with_checkpoint(
        &mut self,
        _request: StartTaskRequest,
        context: &mut CommandContext<InMemoryRegistry>,
        _runner: &mut OkRunner,
        checkpoint: &mut dyn FnMut(&CommandContext<InMemoryRegistry>) -> Result<(), CommandError>,
    ) -> Result<OperateOutcome, ActionFailure> {
        let task_id = TaskId::new("web/fix-login");
        context
            .registry
            .create_task(crate::test_support::fix_login_task())
            .expect("create started task");
        checkpoint(context).expect("checkpoint after task creation");

        self.entered.notify_one();
        let (lock, cvar) = &*self.release;
        let mut released = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*released {
            released = cvar
                .wait(released)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(released);

        if self.start_failure {
            return Err(ActionFailure {
                message: "agent launch failed".to_string(),
                code: "start_failed".to_string(),
                state_changed: true,
            });
        }
        context
            .registry
            .get_task_mut(&task_id)
            .expect("started task")
            .lifecycle_status = LifecycleStatus::Active;
        context
            .registry
            .record_event(
                task_id,
                RegistryEventKind::LifecycleChanged,
                "lifecycle changed to Active",
            )
            .expect("record start event");
        checkpoint(context).expect("checkpoint after provisioning");
        Ok(OperateOutcome {
            state_changed: true,
            output: "started task: Fix login".to_string(),
        })
    }

    fn persist_registry_snapshot(
        &mut self,
        context: &mut CommandContext<InMemoryRegistry>,
    ) -> Result<(), WebError> {
        *self
            .disk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(context.clone());
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unrelated_change_during_task_start_is_preserved_and_start_succeeds() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let disk = Arc::new(Mutex::new(None));
    let mut chat = crate::test_support::task_in("web", "chat", "Chat");
    chat.set_skip_interactive_agent(true);
    let context = crate::test_support::context_with_tasks(&["web"], vec![chat]);
    let (state, cookie, app) = creating_start_app(
        "task-start-preserves-concurrent",
        context,
        &entered,
        &release,
        Arc::clone(&disk),
        false,
    );

    let start_app = app.clone();
    let start_cookie = cookie.clone();
    let start = tokio::spawn(async move {
        post_json(
            &start_app,
            &start_cookie,
            "/api/tasks",
            r#"{"request_id":"start-concurrent-a","repo":"web","title":"Fix login","agent":"codex"}"#,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("task start never reached its first checkpoint");

    let persist_state = state.clone();
    let persist = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::spawn(async move {
            persist_state.persist_task_session_model("web/chat", "composer-2.5")
        }),
    )
    .await;
    release_gate(&release);
    let start = tokio::time::timeout(Duration::from_secs(5), start)
        .await
        .expect("task start response timed out")
        .unwrap();

    assert_eq!(start.status(), StatusCode::OK);
    let persist = persist
        .expect("unrelated session model save must not wait behind task start")
        .expect("persist worker should not panic");
    assert_eq!(persist, Ok(()));

    let guard = state.shared();
    let chat = guard
        .context
        .registry
        .get_task(&TaskId::new("web/chat"))
        .expect("chat task in memory");
    assert_eq!(chat.session_model(), Some("composer-2.5"));
    assert!(guard
        .context
        .registry
        .get_task(&TaskId::new("web/fix-login"))
        .is_some());
    drop(guard);

    let saved = disk
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .expect("registry persisted");
    assert_eq!(
        saved
            .registry
            .get_task(&TaskId::new("web/chat"))
            .and_then(|task| task.session_model()),
        Some("composer-2.5"),
        "the unrelated change must reach disk"
    );
    assert!(saved
        .registry
        .get_task(&TaskId::new("web/fix-login"))
        .is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refresh_rewrite_of_provisioning_row_does_not_fail_task_start() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let mut chat = crate::test_support::task_in("web", "chat", "Chat");
    chat.set_skip_interactive_agent(true);
    let context = crate::test_support::context_with_tasks(&["web"], vec![chat]);
    let (state, cookie, app) = creating_start_app(
        "task-start-refresh-rewrite",
        context,
        &entered,
        &release,
        Arc::new(Mutex::new(None)),
        false,
    );

    let start_app = app.clone();
    let start_cookie = cookie.clone();
    let start = tokio::spawn(async move {
        post_json(
            &start_app,
            &start_cookie,
            "/api/tasks",
            r#"{"request_id":"start-refresh-a","repo":"web","title":"Fix login","agent":"codex"}"#,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("task start never reached its first checkpoint");

    {
        let mut guard = state.shared();
        guard
            .context
            .registry
            .get_task_mut(&TaskId::new("web/fix-login"))
            .expect("provisioning row")
            .apply_tmux_status(None);
    }
    release_gate(&release);
    let start = tokio::time::timeout(Duration::from_secs(5), start)
        .await
        .expect("task start response timed out")
        .unwrap();

    assert_eq!(start.status(), StatusCode::OK);
    let guard = state.shared();
    let task = guard
        .context
        .registry
        .get_task(&TaskId::new("web/fix-login"))
        .expect("started task in memory");
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn task_start_failure_is_reported_when_final_commit_also_fails() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let mut chat = crate::test_support::task_in("web", "chat", "Chat");
    chat.set_skip_interactive_agent(true);
    let context = crate::test_support::context_with_tasks(&["web"], vec![chat]);
    let (state, cookie, app) = creating_start_app(
        "task-start-failure-and-commit",
        context,
        &entered,
        &release,
        Arc::new(Mutex::new(None)),
        true,
    );

    let start_app = app.clone();
    let start_cookie = cookie.clone();
    let start = tokio::spawn(async move {
        post_json(
            &start_app,
            &start_cookie,
            "/api/tasks",
            r#"{"request_id":"start-failure-a","repo":"web","title":"Fix login","agent":"codex"}"#,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("task start never reached its first checkpoint");

    {
        let mut guard = state.shared();
        guard
            .context
            .registry
            .get_task_mut(&TaskId::new("web/fix-login"))
            .expect("provisioning row")
            .lifecycle_status = LifecycleStatus::Removed;
    }
    release_gate(&release);
    let start = tokio::time::timeout(Duration::from_secs(5), start)
        .await
        .expect("task start response timed out")
        .unwrap();

    let body = json_of(start).await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"], "agent launch failed");
}

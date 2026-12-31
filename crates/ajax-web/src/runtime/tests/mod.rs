pub(super) use super::{
    api_access_policy, axum_app, browser_session_json_response, log_web_listening,
    operation_success_response, operator_input_sink, refresh_cockpit_and_cache,
    websocket_origin_allowed, ActionFailure, ApiAccess, CockpitCacheEntry, GateRejection,
    OperationCoordinator, RefreshTier, Response, RuntimeBridge, TlsListener, WebAppState,
    BROWSER_CONNECTED_TTL, COCKPIT_REFRESH_CACHE_TTL,
};

use crate::slices::operate::{operate, OperateError, OperateOutcome, OperateRequest};
use ajax_core::{
    adapters::{
        CommandOutput, CommandRunError, CommandRunner, CommandSpec, RecordingCommandRunner,
    },
    commands::CommandContext,
    config::Config,
    registry::InMemoryRegistry,
};
use axum::{
    body::{to_bytes, Body},
    http::{Request as AxumRequest, StatusCode},
};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    sync::atomic::{AtomicUsize, Ordering},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Notify;
use tower::ServiceExt;

#[derive(Clone)]
pub(super) struct TestBridge {
    refreshed: bool,
    refresh_tier: Option<RefreshTier>,
    deliver_notifications_flags: Vec<bool>,
    refresh_count: usize,
    operate: Option<OperateRequest>,
    operate_count: usize,
    operate_delay: Duration,
    start_delay: Duration,
    refresh_delay: Duration,
    operate_result: Result<OperateOutcome, ActionFailure>,
    start: Option<crate::slices::operate::StartTaskRequest>,
    start_count: usize,
    start_result: Result<OperateOutcome, ActionFailure>,
    operate_calls: Arc<AtomicUsize>,
    operate_entered: Option<Arc<Notify>>,
    operate_release: Option<Arc<(Mutex<bool>, Condvar)>>,
    start_calls: Arc<AtomicUsize>,
    start_panic: bool,
    start_entered: Option<Arc<Notify>>,
    start_release: Option<Arc<(Mutex<bool>, Condvar)>>,
    refresh_calls: Arc<AtomicUsize>,
    refresh_entered: Option<Arc<Notify>>,
    refresh_release: Option<Arc<(Mutex<bool>, Condvar)>>,
    acknowledge_calls: Arc<AtomicUsize>,
    acknowledge_result: Result<bool, crate::WebError>,
    pub(super) disk_context: Arc<Mutex<Option<CommandContext<InMemoryRegistry>>>>,
    pub(super) reload_calls: Arc<AtomicUsize>,
    pub(super) reload_fails: bool,
    pub(super) record_activity_failures: usize,
    clear_registry_on_operate: bool,
    persist_result: Result<(), crate::WebError>,
    persisted_snapshot: Arc<Mutex<Option<CommandContext<InMemoryRegistry>>>>,
    acknowledge_probe: AcknowledgeProbe,
    persist_probe: AcknowledgeProbe,
    drop_task_on_refresh: Option<String>,
    pub(super) notification_calls: Arc<AtomicUsize>,
    notification_entered: Option<Arc<Notify>>,
    notification_release: Option<Arc<(Mutex<bool>, Condvar)>>,
}

type AcknowledgeProbe = Arc<Mutex<Option<Box<dyn Fn() + Send>>>>;

impl Default for TestBridge {
    fn default() -> Self {
        Self {
            refreshed: false,
            refresh_tier: None,
            deliver_notifications_flags: Vec::new(),
            refresh_count: 0,
            operate: None,
            operate_count: 0,
            operate_delay: Duration::ZERO,
            start_delay: Duration::ZERO,
            refresh_delay: Duration::ZERO,
            operate_result: Ok(OperateOutcome {
                state_changed: true,
                output: String::new(),
            }),
            start: None,
            start_count: 0,
            start_result: Ok(OperateOutcome {
                state_changed: true,
                output: String::new(),
            }),
            operate_calls: Arc::new(AtomicUsize::new(0)),
            operate_entered: None,
            operate_release: None,
            start_calls: Arc::new(AtomicUsize::new(0)),
            start_panic: false,
            start_entered: None,
            start_release: None,
            refresh_calls: Arc::new(AtomicUsize::new(0)),
            refresh_entered: None,
            refresh_release: None,
            acknowledge_calls: Arc::new(AtomicUsize::new(0)),
            acknowledge_result: Ok(false),
            disk_context: Arc::new(Mutex::new(None)),
            reload_calls: Arc::new(AtomicUsize::new(0)),
            reload_fails: false,
            record_activity_failures: 0,
            clear_registry_on_operate: false,
            persist_result: Ok(()),
            persisted_snapshot: Arc::new(Mutex::new(None)),
            acknowledge_probe: Arc::new(Mutex::new(None)),
            persist_probe: Arc::new(Mutex::new(None)),
            drop_task_on_refresh: None,
            notification_calls: Arc::new(AtomicUsize::new(0)),
            notification_entered: None,
            notification_release: None,
        }
    }
}

fn wait_for_release(release: &Option<Arc<(Mutex<bool>, Condvar)>>, call_index: usize) {
    if call_index != 0 {
        return;
    }
    if let Some(release) = release.as_ref() {
        let (lock, cvar) = &**release;
        let mut released = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*released {
            released = cvar
                .wait(released)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

pub(super) fn release_gate(release: &Arc<(Mutex<bool>, Condvar)>) {
    let (lock, cvar) = &**release;
    let mut released = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *released = true;
    cvar.notify_all();
}

/// A bridge whose first cockpit refresh probe signals `entered` and then blocks
/// until `release` is opened.
pub(super) fn blocking_refresh_bridge(
    entered: Arc<Notify>,
    release: Arc<(Mutex<bool>, Condvar)>,
) -> TestBridge {
    TestBridge {
        refresh_entered: Some(entered),
        refresh_release: Some(release),
        ..TestBridge::default()
    }
}

/// A bridge whose agent-notification delivery signals `entered` and then blocks
/// until `release` is opened.
pub(super) fn blocking_notification_bridge(
    entered: Arc<Notify>,
    release: Arc<(Mutex<bool>, Condvar)>,
) -> TestBridge {
    TestBridge {
        notification_entered: Some(entered),
        notification_release: Some(release),
        ..TestBridge::default()
    }
}

/// A notification-delivery bridge whose registry snapshot persist fails with
/// "disk full". Delivery itself succeeds through the already-open `release` gate.
pub(super) fn unsaved_notification_bridge(
    entered: Arc<Notify>,
    release: Arc<(Mutex<bool>, Condvar)>,
) -> TestBridge {
    TestBridge {
        persist_result: Err(crate::WebError::CommandFailed("disk full".to_string())),
        ..blocking_notification_bridge(entered, release)
    }
}

impl<R: CommandRunner> RuntimeBridge<R> for TestBridge {
    fn refresh_cockpit(
        &mut self,
        context: &mut CommandContext<InMemoryRegistry>,
        _runner: &mut R,
        tier: RefreshTier,
        deliver_notifications: bool,
    ) -> Result<bool, crate::WebError> {
        if self.refresh_delay > Duration::ZERO {
            std::thread::sleep(self.refresh_delay);
        }
        let call_index = self.refresh_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(entered) = self.refresh_entered.as_ref() {
            entered.notify_one();
        }
        wait_for_release(&self.refresh_release, call_index);
        self.refreshed = true;
        self.refresh_tier = Some(tier);
        self.deliver_notifications_flags.push(deliver_notifications);
        self.refresh_count += 1;
        let Some(handle) = self.drop_task_on_refresh.as_ref() else {
            return Ok(false);
        };
        use ajax_core::registry::Registry as _;
        context
            .registry
            .delete_task(&ajax_core::models::TaskId::new(handle))
            .expect("drop task on refresh");
        Ok(true)
    }

    fn deliver_agent_notification(
        &mut self,
        _context: &CommandContext<InMemoryRegistry>,
        _runner: &mut R,
        _task: &ajax_core::models::Task,
        _notification: &ajax_core::agent_notification::AgentNotification,
    ) -> Result<ajax_core::agent_notification::AgentNotificationDeliveryStatus, String> {
        if self.notification_entered.is_none() && self.notification_release.is_none() {
            return Err("native agent notification delivery unavailable".to_string());
        }
        let call_index = self.notification_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(entered) = self.notification_entered.as_ref() {
            entered.notify_one();
        }
        wait_for_release(&self.notification_release, call_index);
        Ok(ajax_core::agent_notification::AgentNotificationDeliveryStatus::Accepted)
    }

    fn execute_operate(
        &mut self,
        request: OperateRequest,
        _context: &mut CommandContext<InMemoryRegistry>,
        _runner: &mut R,
    ) -> Result<OperateOutcome, ActionFailure> {
        self.operate_count += 1;
        let call_index = self.operate_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(entered) = self.operate_entered.as_ref() {
            entered.notify_one();
        }
        wait_for_release(&self.operate_release, call_index);
        std::thread::sleep(self.operate_delay);
        self.operate = Some(request);
        let result = self.operate_result.clone();
        if let Ok(outcome) = &result {
            if outcome.state_changed {
                if self.clear_registry_on_operate {
                    _context.registry = InMemoryRegistry::default();
                } else if let Ok(mut disk) = self.disk_context.lock() {
                    *disk = Some(_context.clone());
                }
            }
        }
        result
    }

    fn execute_start_task(
        &mut self,
        request: crate::slices::operate::StartTaskRequest,
        _context: &mut CommandContext<InMemoryRegistry>,
        _runner: &mut R,
    ) -> Result<OperateOutcome, ActionFailure> {
        self.start_count += 1;
        let call_index = self.start_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(entered) = self.start_entered.as_ref() {
            entered.notify_one();
        }
        wait_for_release(&self.start_release, call_index);
        std::thread::sleep(self.start_delay);
        if self.start_panic && call_index == 0 {
            panic!("start bridge panic");
        }
        self.start = Some(request);
        let result = self.start_result.clone();
        if let Ok(outcome) = &result {
            if outcome.state_changed {
                if let Ok(mut disk) = self.disk_context.lock() {
                    *disk = Some(_context.clone());
                }
            }
        }
        result
    }

    fn reload_registry_from_disk(
        &mut self,
        context: &mut CommandContext<InMemoryRegistry>,
    ) -> Result<bool, crate::WebError> {
        self.reload_calls.fetch_add(1, Ordering::SeqCst);
        if self.reload_fails {
            return Err(crate::WebError::CommandFailed(
                "disk reload failed".to_string(),
            ));
        }
        if let Ok(disk) = self.disk_context.lock() {
            if let Some(snapshot) = disk.as_ref() {
                *context = snapshot.clone();
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn acknowledge_operator_input(
        &mut self,
        _context: &mut CommandContext<InMemoryRegistry>,
        _task_handle: &str,
    ) -> Result<bool, crate::WebError> {
        self.acknowledge_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(probe) = self.acknowledge_probe.lock().unwrap().as_ref() {
            probe();
        }
        self.acknowledge_result.clone()
    }

    fn record_task_activity(
        &mut self,
        context: &mut CommandContext<InMemoryRegistry>,
        task_id: &ajax_core::models::TaskId,
        _previous: &ajax_core::models::Task,
    ) -> Result<(), crate::WebError> {
        if self.record_activity_failures > 0 {
            self.record_activity_failures -= 1;
            return Err(crate::WebError::CommandFailed(format!(
                "registry task activity changed on disk: {}",
                task_id.as_str()
            )));
        }
        <Self as RuntimeBridge<R>>::persist_registry_snapshot(self, context)
    }

    fn persist_registry_snapshot(
        &mut self,
        context: &mut CommandContext<InMemoryRegistry>,
    ) -> Result<(), crate::WebError> {
        if let Some(probe) = self.persist_probe.lock().unwrap().as_ref() {
            probe();
        }
        self.persist_result.clone()?;
        *self
            .persisted_snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(context.clone());
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct OkRunner;

impl CommandRunner for OkRunner {
    fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        Ok(CommandOutput {
            status_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

#[derive(Clone)]
struct SlowDiffRunner {
    delay: Duration,
    entered: Option<Arc<Notify>>,
}

impl CommandRunner for SlowDiffRunner {
    fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        if let Some(entered) = self.entered.as_ref() {
            entered.notify_one();
        }
        std::thread::sleep(self.delay);
        Ok(CommandOutput {
            status_code: 0,
            stdout: "[]".to_string(),
            stderr: String::new(),
        })
    }
}

#[derive(Clone, Copy)]
struct PanickingDiffRunner;

impl CommandRunner for PanickingDiffRunner {
    fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        panic!("diff runner panic")
    }
}

pub(super) fn context_with_task() -> CommandContext<InMemoryRegistry> {
    crate::test_support::context_with_fix_login_task()
}

fn context_with_web_repo() -> CommandContext<InMemoryRegistry> {
    crate::test_support::context_with_tasks(&["web"], vec![])
}

fn context_with_two_tasks() -> CommandContext<InMemoryRegistry> {
    crate::test_support::context_with_tasks(
        &["web", "api"],
        vec![
            crate::test_support::fix_login_task(),
            crate::test_support::task_in("api", "fix-auth", "Fix auth"),
        ],
    )
}

pub(super) fn scratch_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "ajax-web-runtime-{tag}-{}-{nanos}",
        std::process::id()
    ))
}

const TEST_CF_ACCESS_ISSUER: &str = "https://test.cloudflareaccess.com";
const TEST_CF_ACCESS_AUD: &str = "test-audience";
const TEST_CF_ACCESS_SECRET: &[u8] = b"ajax-test-cloudflare-access-secret";

fn cloudflare_access_config_for_test(
    allowed_emails: Option<&[&str]>,
) -> super::CloudflareAccessConfig {
    let allowed_emails = allowed_emails.map(|emails| {
        emails
            .iter()
            .map(|email| email.to_ascii_lowercase())
            .collect::<BTreeSet<_>>()
    });
    super::CloudflareAccessConfig::hmac_for_test(
        TEST_CF_ACCESS_ISSUER,
        TEST_CF_ACCESS_AUD,
        TEST_CF_ACCESS_SECRET,
        allowed_emails,
    )
}

#[derive(serde::Serialize)]
struct TestCloudflareAccessClaims {
    aud: Vec<String>,
    iss: String,
    exp: u64,
    nbf: u64,
    iat: u64,
    email: String,
    #[serde(rename = "type")]
    token_type: String,
}

fn cloudflare_access_token_for_test(email: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let claims = TestCloudflareAccessClaims {
        aud: vec![TEST_CF_ACCESS_AUD.to_string()],
        iss: TEST_CF_ACCESS_ISSUER.to_string(),
        exp: now + 300,
        nbf: now.saturating_sub(60),
        iat: now,
        email: email.to_string(),
        token_type: "app".to_string(),
    };
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    header.kid = Some("test-key".to_string());
    jsonwebtoken::encode(
        &header,
        &claims,
        &jsonwebtoken::EncodingKey::from_secret(TEST_CF_ACCESS_SECRET).unwrap(),
    )
    .unwrap()
}

pub(super) fn browser_session_cookie<C, B>(state: &super::WebAppState<C, B>) -> String {
    state.browser_session.cookie_pair()
}

fn authenticated_request(cookie: &str, uri: &str) -> axum::http::request::Builder {
    AxumRequest::builder().uri(uri).header("cookie", cookie)
}

pub(super) fn app_with(
    context: CommandContext<InMemoryRegistry>,
    bridge: TestBridge,
    tag: &str,
) -> (
    super::WebAppState<OkRunner, TestBridge>,
    String,
    axum::Router,
) {
    let state = super::WebAppState::new(context, OkRunner, bridge, scratch_dir(tag));
    let cookie = browser_session_cookie(&state);
    let app = super::axum_app(state.clone());
    (state, cookie, app)
}

async fn get_public(app: &axum::Router, path: &str) -> axum::response::Response {
    app.clone()
        .oneshot(
            AxumRequest::builder()
                .uri(path)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

fn set_cookie_pair(response: &axum::response::Response) -> String {
    response
        .headers()
        .get("set-cookie")
        .expect("response should set browser session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

pub(super) async fn get(app: &axum::Router, cookie: &str, path: &str) -> axum::response::Response {
    app.clone()
        .oneshot(
            authenticated_request(cookie, path)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn get_foreground(app: &axum::Router, cookie: &str, path: &str) -> axum::response::Response {
    app.clone()
        .oneshot(
            authenticated_request(cookie, path)
                .header(super::task_routes::AJAX_FOREGROUND_HEADER, "1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn get_with_access(
    app: &axum::Router,
    cookie: &str,
    path: &str,
    token: &str,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            authenticated_request(cookie, path)
                .header("cf-access-jwt-assertion", token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn websocket_get(
    app: &axum::Router,
    cookie: &str,
    path: &str,
    origin: Option<&str>,
) -> axum::response::Response {
    let mut request = authenticated_request(cookie, path)
        .header("host", "localhost")
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    app.clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

pub(super) async fn post_json(
    app: &axum::Router,
    cookie: &str,
    path: &str,
    body: &str,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            authenticated_request(cookie, path)
                .method("POST")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

pub(super) async fn json_of(response: axum::response::Response) -> serde_json::Value {
    serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
}

async fn assert_json_not_found(response: axum::response::Response, error: &str) {
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response.headers()["content-type"],
        "application/json; charset=utf-8"
    );
    let body = json_of(response).await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"], error);
}

fn state_with_bridge_and_task(bridge: TestBridge) -> WebAppState<OkRunner, TestBridge> {
    WebAppState::new(
        context_with_task(),
        OkRunner,
        bridge,
        scratch_dir("operator-input-sink"),
    )
}

mod cockpit_delegates;
mod delegate_group_routes;
mod delegate_native_routes;
mod delegate_routes;
mod heartbeat_loop;
mod session_image_route;
mod session_transcript_route;
mod suite_1;
mod suite_2;
mod suite_3;
mod suite_4;
mod suite_5;
mod suite_6;
#[cfg(test)]
mod unowned_cleanup;

use crate::{
    adapters::{
        browser_session::BrowserSession, cloudflare_access::CloudflareAccessError, server, tls,
    },
    slices::{dev_deploy, install, push, training},
    WebError,
};
use ajax_core::adapters::{docker_sandbox, CommandRunner};
use ajax_core::registry::{Registry, SqliteRegistryStore};
pub(crate) use ajax_core::runtime_refresh::RefreshTier;
use axum::{
    body::Bytes,
    extract::{rejection::JsonRejection, Request as AxumRequest, State},
    http::{HeaderMap, StatusCode, Uri},
    middleware::{from_fn_with_state, Next},
    response::{IntoResponse, Response as AxumResponse},
    routing::{delete, get, post},
    serve::Listener,
    Json, Router,
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    net::{SocketAddr, ToSocketAddrs},
    path::Path,
    sync::Arc,
    thread,
    time::Duration,
};
use tower_http::compression::CompressionLayer;

pub use crate::adapters::http::Response;

use crate::adapters::http::{
    html_response, immutable_asset_response, json_response, json_value_response,
    matches_if_none_match, not_modified_response, response_from_web_error,
    revalidating_asset_response, text_axum_response, weak_etag,
};

mod bridge;
mod delegate_routes;
mod headless;
mod operation_outcomes;
mod operator_input;
mod shutdown;
mod state;
mod state_query;
mod task_activity_write;
mod task_routes;
mod turn_git_check;
use task_routes::{
    axum_action, axum_cockpit, axum_presence, axum_start_task, axum_task_get, axum_task_post,
    refresh_cockpit_and_cache,
};

pub use bridge::{ActionFailure, RuntimeBridge};
pub use operator_input::operator_input_sink;
pub use state::WebAppState;
use state::TLS_HANDSHAKE_TIMEOUT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiAccess {
    Public,
    BrowserSessionRequired,
}

pub(crate) fn api_access_policy(method: &str, path: &str) -> ApiAccess {
    if !path.starts_with("/api/") {
        return ApiAccess::Public;
    }
    match (method, path) {
        ("GET", "/api/health") | ("POST", "/api/session") => ApiAccess::Public,
        _ => ApiAccess::BrowserSessionRequired,
    }
}

type TrainingVerb = fn(&dyn training::TrainingCommandRunner, &[u8]) -> Response;

pub fn axum_app<C, B>(state: WebAppState<C, B>) -> Router
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let session_state = state.clone();
    let mut app = Router::new()
        .route("/", get(axum_browser_shell::<C, B>))
        .route("/index.html", get(axum_browser_shell::<C, B>))
        .route("/app.css", get(axum_static_asset))
        .route("/app.js", get(axum_static_asset))
        .route("/terminal.js", get(axum_static_asset))
        .route("/v/{version}/{file}", get(axum_versioned_asset))
        .route("/manifest.webmanifest", get(axum_manifest))
        .route("/icons/apple-touch-icon.png", get(axum_apple_touch_icon))
        .route("/api/health", get(axum_health))
        .route("/api/health/status", get(axum_health_status))
        .route("/api/session", post(axum_browser_session::<C, B>))
        .route("/api/session/models", get(axum_session_models))
        .route(
            "/api/cursor/auth",
            get(crate::slices::cursor_auth::axum_cursor_auth_status),
        )
        .route(
            "/api/cursor/auth/login",
            get(crate::slices::cursor_auth::axum_cursor_login_phase)
                .post(crate::slices::cursor_auth::axum_cursor_login_start),
        )
        .route(
            "/api/cursor/auth/login/cancel",
            post(crate::slices::cursor_auth::axum_cursor_login_cancel),
        )
        .route(
            "/api/claude/auth/login",
            get(crate::slices::claude_auth::axum_claude_login_phase)
                .post(crate::slices::claude_auth::axum_claude_login_start),
        )
        .route(
            "/api/claude/auth/login/code",
            post(crate::slices::claude_auth::axum_claude_login_code),
        )
        .route(
            "/api/claude/auth/login/cancel",
            post(crate::slices::claude_auth::axum_claude_login_cancel),
        )
        .route(
            "/api/agent-auth",
            get(crate::slices::agent_auth::axum_agent_auth_status),
        )
        .route("/api/push/vapid", get(axum_push_vapid::<C, B>))
        .route("/api/push/subscribe", post(axum_push_subscribe::<C, B>))
        .route("/api/push/subscribe", delete(axum_push_unsubscribe::<C, B>))
        .route("/api/push/test", post(axum_push_test::<C, B>))
        .route("/api/version", get(axum_version))
        .route("/api/server/restart", post(axum_server_restart))
        .route(
            "/api/update",
            get(crate::slices::self_update::axum_update_overview)
                .post(crate::slices::self_update::axum_start_update),
        )
        .route(
            "/api/dev-deploy",
            get(axum_dev_deploy_status::<C, B>).post(axum_dev_deploy_start::<C, B>),
        )
        .route("/api/cockpit", get(axum_cockpit::<C, B>))
        .route(
            "/api/state/query",
            post(state_query::axum_state_query::<C, B>),
        )
        .route("/api/presence", post(axum_presence::<C, B>))
        .route("/api/tasks", post(axum_start_task::<C, B>))
        .route(
            "/api/tasks/{*handle}",
            get(axum_task_get::<C, B>).post(axum_task_post::<C, B>),
        )
        .route("/api/actions", post(axum_action::<C, B>))
        .route("/api/operations", post(axum_action::<C, B>));
    let training_get: [(&str, TrainingVerb); 4] = [
        ("/api/training/status", |r, _| training::status_response(r)),
        ("/api/training/models", |r, _| training::models_response(r)),
        ("/api/training/datasets", |r, _| {
            training::datasets_response(r)
        }),
        ("/api/training/evals", |r, _| training::evals_response(r)),
    ];
    let training_post: [(&str, TrainingVerb); 5] = [
        ("/api/training/start", training::start_response),
        ("/api/training/stop", training::stop_response),
        ("/api/training/serve", training::serve_response),
        ("/api/training/models/switch", training::switch_response),
        (
            "/api/training/datasets/select",
            training::select_dataset_response,
        ),
    ];
    for (path, verb) in training_get {
        app = app.route(
            path,
            get(move |State(state): State<WebAppState<C, B>>| async move {
                axum_training_verb(&state, Bytes::new(), verb).await
            }),
        );
    }
    for (path, verb) in training_post {
        app = app.route(
            path,
            post(
                move |State(state): State<WebAppState<C, B>>, body: Bytes| async move {
                    axum_training_verb(&state, body, verb).await
                },
            ),
        );
    }
    app.fallback(axum_fallback)
        .layer(from_fn_with_state(
            session_state,
            require_browser_session::<C, B>,
        ))
        .layer(axum::middleware::from_fn(
            crate::adapters::health::record_api_latency,
        ))
        .layer(CompressionLayer::new())
        .with_state(state)
}

pub(crate) fn log_web_listening(host: &str, port: u16) {
    tracing::info!(target: "ajax_web", host = %host, port, "listening");
}

pub fn serve_axum_web<C, B>(host: &str, port: u16, state: WebAppState<C, B>) -> Result<(), WebError>
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let identity = tls::load_or_create_identity(&state.state_dir)?;
    let address = resolve_bind_address(host, port)?;
    log_web_listening(host, port);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| WebError::CommandFailed(format!("web runtime failed: {error}")))?;

    crate::adapters::terminal_pty::reap_orphan_terminal_sessions();
    spawn_sandbox_volume_sweep(&state.state_dir);

    let result = runtime.block_on(async move {
        let delegate_listener = crate::adapters::delegate_channel::bind_loopback(&state.state_dir)
            .map_err(|error| WebError::CommandFailed(format!("delegate bind failed: {error}")))?;
        crate::adapters::delegate_channel::configure(
            format!(
                "http://127.0.0.1:{}",
                delegate_listener
                    .local_addr()
                    .map_err(|error| {
                        WebError::CommandFailed(format!("delegate bind failed: {error}"))
                    })?
                    .port()
            ),
            &crate::adapters::browser_session::load_or_create_delegate_signing_key(&state.state_dir)?,
        );
        let delegate_app = delegate_routes::delegate_router(state.clone());
        tokio::spawn(async move {
            if let Err(error) = axum::serve(delegate_listener, delegate_app).await {
                tracing::warn!(target: "ajax_web", %error, "delegate listener stopped");
            }
        });
        let mut terminate = shutdown::terminate_signal();
        spawn_background_loops(&state);
        headless::spawn_startup_dispatch(&state);
        crate::adapters::sandbox_image::ensure_image_then(
            crate::slices::session_models::prewarm_catalogs,
        );
        let tls_config = tls::tls_server_config(&identity)?;
        let tcp_listener = tokio::net::TcpListener::bind(address)
            .await
            .map_err(|error| WebError::CommandFailed(format!("web bind failed: {error}")))?;
        let (accepted_tls_tx, accepted_tls_rx) = tokio::sync::mpsc::channel(1024);
        let tls_listener = TlsListener {
            listener: tcp_listener,
            acceptor: tokio_rustls::TlsAcceptor::from(tls_config),
            accepted_tls_tx,
            accepted_tls_rx,
        };
        let directory = Arc::clone(&state.task_session_directory);
        tokio::select! {
            served = std::future::IntoFuture::into_future(axum::serve(tls_listener, axum_app(state))) => {
                served.map_err(|error| WebError::CommandFailed(format!("web server failed: {error}")))
            }
            () = shutdown::stop_and_flush(&mut terminate, &directory) => {
                std::process::exit(0);
            }
        }
    });
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

fn spawn_sandbox_volume_sweep(state_dir: &Path) {
    if !crate::adapters::program::sandbox_on() {
        return;
    }
    let state_dir = state_dir.to_path_buf();
    let server = docker_sandbox::server_id(&state_dir);
    thread::spawn(move || {
        let Ok(docker) = docker_sandbox::resolve_docker() else {
            return;
        };
        let store = SqliteRegistryStore::new(state_dir.join("ajax.db"));
        let active_keys = match crate::slices::web_session::active_worktree_keys(&store) {
            Ok(keys) => keys,
            Err(error) => {
                tracing::warn!(
                    target: "ajax_web",
                    error = %error,
                    "failed to read active delegate worktree keys for sandbox volume sweep"
                );
                return;
            }
        };
        let Ok(registry) = store.load_tasks_only() else {
            return;
        };
        let mut live_keys: HashSet<String> = registry
            .list_tasks()
            .into_iter()
            .map(|task| docker_sandbox::task_key(&task.worktree_path))
            .collect();
        live_keys.extend(active_keys);
        docker_sandbox::sweep_orphan_task_volumes(&docker, &server, &live_keys);
    });
}

fn spawn_background_loops<C, B>(state: &WebAppState<C, B>)
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    push::spawn_push_flusher(Arc::clone(&state.push));
    spawn_push_tick(state);

    let directory = Arc::clone(&state.task_session_directory);
    spawn_heartbeat_loop(crate::slices::web_session::HEARTBEAT_EVERY, move || {
        directory.heartbeat_execution_ownership();
    });

    if server::resolved_web_profile_from_env().as_deref()
        == Some(crate::slices::self_update::TARGET_PROFILE)
    {
        spawn_heartbeat_loop(
            crate::slices::self_update::AUTO_UPDATE_EVERY,
            crate::slices::self_update::auto_update_tick,
        );
        spawn_heartbeat_loop(
            Duration::from_secs(3600),
            crate::adapters::sandbox_image::ensure_image_in_background,
        );
    }
}

fn spawn_heartbeat_loop<H>(period: Duration, heartbeat: H)
where
    H: Fn() + Send + Sync + 'static,
{
    let heartbeat = Arc::new(heartbeat);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(period);
        interval.tick().await;
        loop {
            interval.tick().await;
            let heartbeat = Arc::clone(&heartbeat);
            if let Err(error) = tokio::task::spawn_blocking(move || heartbeat()).await {
                if error.is_panic() {
                    std::panic::resume_unwind(error.into_panic());
                }
            }
        }
    });
}

fn spawn_push_tick<C, B>(state: &WebAppState<C, B>)
where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let period = Duration::from_secs(push::DEFAULT_PUSH_POLL_SECONDS);
    let tick_state = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(period);
        loop {
            interval.tick().await;
            let browser_connected = tick_state.browser_connected();
            let has_subscriptions = tick_state.push.has_subscriptions();
            let deliver_push = !browser_connected && has_subscriptions;
            let _ = refresh_cockpit_and_cache(&tick_state, RefreshTier::Full, deliver_push).await;
        }
    });
}

type AcceptedTls = (
    tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
    SocketAddr,
);

pub(crate) struct TlsListener {
    listener: tokio::net::TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    accepted_tls_tx: tokio::sync::mpsc::Sender<AcceptedTls>,
    accepted_tls_rx: tokio::sync::mpsc::Receiver<AcceptedTls>,
}

impl Listener for TlsListener {
    type Io = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                accepted = self.accepted_tls_rx.recv() => {
                    if let Some((stream, address)) = accepted {
                        return (stream, address);
                    }
                }
                accepted = self.listener.accept() => {
                    let (stream, address) = match accepted {
                        Ok(accepted) => accepted,
                        Err(error) => {
                            eprintln!("Ajax web accept error: {error}");
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            continue;
                        }
                    };
                    let acceptor = self.acceptor.clone();
                    let accepted_tls_tx = self.accepted_tls_tx.clone();
                    tokio::spawn(async move {
                        match tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                            Ok(Ok(stream)) => {
                                let _ = accepted_tls_tx.send((stream, address)).await;
                            }
                            Ok(Err(error)) => {
                                eprintln!("Ajax web TLS handshake error from {address}: {error}");
                            }
                            Err(_) => {
                                eprintln!("Ajax web TLS handshake timeout from {address}");
                            }
                        }
                    });
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

fn resolve_bind_address(host: &str, port: u16) -> Result<SocketAddr, WebError> {
    (host, port)
        .to_socket_addrs()
        .map_err(|error| WebError::CommandFailed(format!("web bind address failed: {error}")))?
        .next()
        .ok_or_else(|| {
            WebError::CommandFailed(format!("web bind address unresolved: {host}:{port}"))
        })
}

async fn axum_browser_shell<C, B>(State(state): State<WebAppState<C, B>>) -> AxumResponse {
    let mut response = html_response(install::browser_shell().into_bytes());
    state
        .browser_session
        .apply_set_cookie(response.headers_mut());
    response
}

async fn axum_browser_session<C, B>(State(state): State<WebAppState<C, B>>) -> AxumResponse {
    browser_session_json_response(&state.browser_session)
}

pub(crate) fn browser_session_json_response(session: &BrowserSession) -> AxumResponse {
    let mut response = json_value_response(200, serde_json::json!({ "ok": true }));
    session.apply_set_cookie(response.headers_mut());
    response
}

async fn require_browser_session<C, B>(
    State(state): State<WebAppState<C, B>>,
    request: AxumRequest,
    next: Next,
) -> AxumResponse {
    let path = request.uri().path();
    if api_access_policy(request.method().as_str(), path) == ApiAccess::Public {
        return next.run(request).await;
    }
    if let Some(config) = state.cloudflare_access.as_ref() {
        if let Err(error) = config.verify_headers(request.headers()) {
            return cloudflare_access_error_response(error);
        }
    }
    if state.browser_session.is_present(request.headers()) {
        return next.run(request).await;
    }
    json_value_response(
        401,
        serde_json::json!({ "ok": false, "error": "browser session required", "code": "stale_session" }),
    )
}

fn cloudflare_access_error_response(error: CloudflareAccessError) -> AxumResponse {
    json_value_response(
        error.status_code(),
        serde_json::json!({ "ok": false, "error": error.client_message() }),
    )
}

async fn axum_static_asset(uri: Uri, headers: HeaderMap) -> AxumResponse {
    static_asset_response(uri.path(), &headers)
}

async fn axum_versioned_asset(
    axum::extract::Path((version, file)): axum::extract::Path<(String, String)>,
) -> AxumResponse {
    match install::versioned_static_asset(&version, &file) {
        Some(asset) => immutable_asset_response(asset.content_type, asset.body.to_vec()),
        None => text_axum_response(404, "not found"),
    }
}

async fn axum_manifest(headers: HeaderMap) -> AxumResponse {
    static_asset_response("/manifest.webmanifest", &headers)
}

async fn axum_apple_touch_icon(headers: HeaderMap) -> AxumResponse {
    static_asset_response("/icons/apple-touch-icon.png", &headers)
}

async fn axum_health() -> AxumResponse {
    json_value_response(200, serde_json::json!({ "ok": true }))
}

async fn axum_health_status() -> AxumResponse {
    json_value_response(200, crate::adapters::health::report())
}

async fn axum_session_models(uri: axum::http::Uri) -> AxumResponse {
    let agent = uri
        .query()
        .and_then(|query| {
            query.split('&').find_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                (key == "agent").then_some(value)
            })
        })
        .unwrap_or("cursor")
        .to_string();
    match tokio::task::spawn_blocking(move || {
        crate::slices::session_models::list_session_models(&agent)
    })
    .await
    {
        Ok(response) => Json(response).into_response(),
        Err(_) => json_value_response(
            500,
            serde_json::json!({ "ok": false, "error": "model catalog worker failed" }),
        ),
    }
}

async fn axum_version() -> AxumResponse {
    json_value_response(
        200,
        serde_json::json!({
            "version": install::app_version(),
            "commit": crate::slices::self_update::BUILD_COMMIT,
            "channel": crate::slices::self_update::BUILD_CHANNEL,
            "profile": server::resolved_web_profile_from_env(),
        }),
    )
}

fn rejected_json_body(error: JsonRejection) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "ok": false, "error": error.body_text() })),
    )
}

fn push_error_body(error: String, client_error: bool) -> (StatusCode, Json<serde_json::Value>) {
    let status = if client_error {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    let body = Json(serde_json::json!({ "ok": false, "error": error }));
    (status, body)
}

async fn axum_push_vapid<C, B>(State(state): State<WebAppState<C, B>>) -> AxumResponse {
    match state.push.vapid_public_key_base64() {
        Ok(public_key) => Json(serde_json::json!({ "public_key": public_key })).into_response(),
        Err(error) => push_error_body(error, false).into_response(),
    }
}

async fn axum_push_subscribe<C, B>(
    State(state): State<WebAppState<C, B>>,
    headers: HeaderMap,
    body: Result<Json<push::PushSubscription>, JsonRejection>,
) -> AxumResponse {
    let subscription = match body {
        Ok(Json(subscription)) => subscription,
        Err(error) => return rejected_json_body(error).into_response(),
    };
    let navigate = match push::navigation_url(&headers) {
        Ok(navigate) => navigate,
        Err(error) => return push_error_body(error, true).into_response(),
    };
    match state.push.upsert_subscription(subscription, &navigate) {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(error) => {
            let client_error = ["subscription", "endpoint", "Origin", "Host", "navigate"]
                .iter()
                .any(|marker| error.contains(marker));
            push_error_body(error, client_error).into_response()
        }
    }
}

async fn axum_push_unsubscribe<C, B>(
    State(state): State<WebAppState<C, B>>,
    body: Result<Json<push::UnsubscribeRequest>, JsonRejection>,
) -> AxumResponse {
    let request = match body {
        Ok(Json(request)) => request,
        Err(error) => return rejected_json_body(error).into_response(),
    };
    match state.push.apply_unsubscribe(&request) {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(error) => push_error_body(error, false).into_response(),
    }
}

async fn axum_push_test<C, B>(
    State(state): State<WebAppState<C, B>>,
    headers: HeaderMap,
    body: Result<Json<push::PushTestRequest>, JsonRejection>,
) -> AxumResponse {
    let request = match body {
        Ok(Json(request)) => request,
        Err(error) => return rejected_json_body(error).into_response(),
    };
    match push::schedule_test_push(&state.push, &headers, request) {
        Ok(()) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({ "ok": true, "scheduled": true })),
        )
            .into_response(),
        Err(error) => {
            let client_error = error.contains("subscription") || error.contains("endpoint");
            push_error_body(error, client_error).into_response()
        }
    }
}

async fn axum_server_restart() -> AxumResponse {
    server::schedule_process_restart();
    json_value_response(200, serde_json::json!({ "ok": true, "restarting": true }))
}

async fn axum_training_verb<C, B>(
    state: &WebAppState<C, B>,
    body: Bytes,
    verb: TrainingVerb,
) -> AxumResponse {
    let runner = Arc::clone(&state.training_runner);
    match tokio::task::spawn_blocking(move || verb(runner.as_ref(), &body)).await {
        Ok(response) => response.into_axum_response(),
        Err(_) => json_value_response(
            502,
            serde_json::json!({ "ok": false, "error": "training host command failed" }),
        ),
    }
}

#[derive(Deserialize)]
struct DevDeployRequest {
    task_handle: String,
}

async fn axum_dev_deploy_status<C, B>(State(state): State<WebAppState<C, B>>) -> AxumResponse {
    let status = dev_deploy::lock_slot(&state.dev_deploy).status();
    json_value_response(200, serde_json::json!({ "ok": true, "deploy": status }))
}

async fn axum_dev_deploy_start<C, B>(
    State(state): State<WebAppState<C, B>>,
    body: Bytes,
) -> AxumResponse {
    handle_dev_deploy_start(&state, &body).into_axum_response()
}

fn json_response_or_error(status_code: u16, value: serde_json::Value) -> Response {
    json_response(status_code, value).unwrap_or_else(|error| response_from_web_error(error, None))
}

fn handle_dev_deploy_start<C, B>(state: &WebAppState<C, B>, body: &[u8]) -> Response {
    let Ok(request) = serde_json::from_slice::<DevDeployRequest>(body) else {
        return json_response_or_error(
            400,
            serde_json::json!({ "ok": false, "error": "invalid JSON body" }),
        );
    };

    let source = {
        let guard = state.shared();
        match dev_deploy::resolve_ajax_dev_deploy_source(&guard.context, &request.task_handle) {
            Ok(source) => source,
            Err(error) => {
                let status = match &error {
                    dev_deploy::DevDeployError::Busy => 409,
                    dev_deploy::DevDeployError::TaskNotFound(_) => 404,
                    _ => 400,
                };
                return json_response_or_error(
                    status,
                    serde_json::json!({ "ok": false, "error": error.to_string() }),
                );
            }
        }
    };

    let script = if source.sandbox.is_some() {
        None
    } else {
        Some(
            match dev_deploy::resolve_restart_script(&source.worktree_path) {
                Ok(script) => script,
                Err(error) => {
                    return json_response_or_error(
                        500,
                        serde_json::json!({ "ok": false, "error": error.to_string() }),
                    );
                }
            },
        )
    };

    {
        let mut slot = dev_deploy::lock_slot(&state.dev_deploy);
        if let Err(error) = slot.begin(&source) {
            let status = if matches!(error, dev_deploy::DevDeployError::Busy) {
                409
            } else {
                400
            };
            return json_response_or_error(
                status,
                serde_json::json!({ "ok": false, "error": error.to_string() }),
            );
        }
    }

    let slot = Arc::clone(&state.dev_deploy);
    if let Some(script) = script {
        let worktree = source.worktree_path.clone();
        thread::spawn(move || dev_deploy::run_test_in_dev_job(slot, script, source, worktree));
    } else {
        thread::spawn(move || dev_deploy::sandbox::run_sandbox_dev_job(slot, source));
    }

    let status = dev_deploy::lock_slot(&state.dev_deploy).status();
    json_response_or_error(
        202,
        serde_json::json!({
            "ok": true,
            "deploy": status,
            "message": "Test in Dev started for the shared Ajax Dev slot"
        }),
    )
}

async fn axum_fallback(uri: Uri) -> AxumResponse {
    if uri.path().starts_with("/api/") {
        return json_value_response(
            404,
            serde_json::json!({ "ok": false, "error": "not found" }),
        );
    }
    text_axum_response(404, "not found")
}

fn static_asset_response(path: &str, headers: &HeaderMap) -> AxumResponse {
    let Some(asset) = install::static_asset(path) else {
        return text_axum_response(404, "not found");
    };
    let etag = weak_etag(install::app_version());
    if matches_if_none_match(headers, &etag) {
        return not_modified_response(&etag);
    }
    revalidating_asset_response(asset.content_type, asset.body.to_vec(), &etag)
}

#[cfg(test)]
pub(crate) use crate::adapters::cloudflare_access::CloudflareAccessConfig;
#[cfg(test)]
pub(crate) use bridge::operation_success_response;
#[cfg(test)]
pub(crate) use state::{
    CockpitCacheEntry, GateRejection, OperationCoordinator, BROWSER_CONNECTED_TTL,
    COCKPIT_REFRESH_CACHE_TTL,
};
#[cfg(test)]
pub(crate) use task_routes::websocket_origin_allowed;

#[cfg(test)]
mod cursor_auth_access_tests {
    use super::*;

    #[test]
    fn cursor_auth_routes_require_browser_session() {
        let cases = [
            ("GET", "/api/cursor/auth"),
            ("GET", "/api/cursor/auth/login"),
            ("POST", "/api/cursor/auth/login"),
            ("POST", "/api/cursor/auth/login/cancel"),
            ("GET", "/api/agent-auth"),
        ];
        for (method, path) in cases {
            assert_eq!(
                api_access_policy(method, path),
                ApiAccess::BrowserSessionRequired
            );
        }
    }

    #[test]
    fn claude_login_routes_require_browser_session() {
        let cases = [
            ("GET", "/api/claude/auth/login"),
            ("POST", "/api/claude/auth/login"),
            ("POST", "/api/claude/auth/login/code"),
            ("POST", "/api/claude/auth/login/cancel"),
        ];
        for (method, path) in cases {
            assert_eq!(
                api_access_policy(method, path),
                ApiAccess::BrowserSessionRequired
            );
        }
    }
}
#[cfg(test)]
mod activity_report_tests;
#[cfg(test)]
mod presence_tests;
#[cfg(test)]
mod refresh_lane_tests;
#[cfg(test)]
mod tests;

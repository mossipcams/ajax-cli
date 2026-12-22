use super::acp_adopted::session_update_event;
use super::apply_model::{
    apply_model_pin, apply_session_config_option, sync_live_model_config, ApplyModelOutcome,
};
use super::client::{
    AcpClientEvent, AcpSpawnError, RestoreFailure, RestoreMethod, HANDSHAKE_TIMEOUT,
};
use super::config_options::{
    mode_option, replace_config_options, select_value_advertised,
    sync_session_result_config_options,
};
use super::launch_policy::{
    acp_tool_allowed, permission_outcome, preferred_read_only_permission_config,
    ACP_READ_ONLY_MODE_VALUE, READ_ONLY_MODE_UNAVAILABLE,
};
use super::sdk_elicitation::{
    advertised_elicitation_capabilities, cancel_elicitations, handle_create_elicitation,
    respond_elicitation, PendingElicitations,
};
use agent_client_protocol::v1::{ConnectionTo, Responder};
use agent_client_protocol::{
    on_receive_notification, on_receive_request,
    schema::ProtocolVersion,
    v1::schema::{
        BooleanConfigOptionCapabilities, CancelNotification, ClientCapabilities,
        ClientSessionCapabilities, CloseSessionRequest, ContentBlock, CreateElicitationRequest,
        Implementation, InitializeRequest, LoadSessionRequest, NewSessionRequest, PermissionOption,
        PromptRequest, RequestPermissionOutcome, RequestPermissionRequest,
        RequestPermissionResponse, ResumeSessionRequest, SessionConfigKind, SessionConfigOption,
        SessionConfigOptionsCapabilities, SessionNotification, SessionUpdate,
        SetSessionConfigOptionRequest,
    },
    Agent, Client, JsonRpcRequest, Lines, UntypedMessage,
};
use ajax_core::{adapters::acp_launch_for_agent, models::AgentClient};
use blocking::Unblock;
use futures::{AsyncBufReadExt, AsyncWriteExt, StreamExt};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
        Arc, Mutex,
    },
};
use tokio::sync::mpsc::UnboundedReceiver;

pub(super) struct ConnectionReady {
    pub session_id: String,
    pub session_new_result: Value,
    pub config_options: Option<Vec<SessionConfigOption>>,
    pub prompt_capabilities: super::PromptCapabilityDescriptor,
    pub close_advertised: bool,
    pub load_session_advertised: bool,
    pub restore_advertised: bool,
    pub resumed: bool,
    pub applied_model: String,
    pub model_apply_error: Option<String>,
}

pub(crate) struct CancelOutcome {
    pub permissions: Vec<String>,
    pub elicitations: Vec<String>,
}

pub(super) enum ClientCommand {
    Prompt {
        id: u64,
        blocks: Vec<ContentBlock>,
        result: Sender<Result<(), String>>,
    },
    Cancel {
        result: Sender<Result<CancelOutcome, String>>,
    },
    RespondPermission {
        request_id: String,
        approved: bool,
        result: Sender<Result<(), String>>,
    },
    RespondElicitation {
        request_id: String,
        action: agent_client_protocol::v1::schema::ElicitationAction,
        result: Sender<Result<(), String>>,
    },
    ApplyModelPin {
        desired_model: String,
        result: Sender<Result<ApplyModelOutcome, String>>,
    },
    ApplyConfigOption {
        config_id: String,
        value: agent_client_protocol::v1::schema::SessionConfigOptionValue,
        result: Sender<Result<ApplyModelOutcome, String>>,
    },
    CloseSession {
        result: Sender<Result<(), String>>,
    },
    InstallLiveSession,
    Shutdown,
}

#[derive(Clone)]
struct LiveSession {
    session_id: String,
    session_result: Value,
    config_options: Option<Vec<SessionConfigOption>>,
    agent: AgentClient,
}

fn live_snapshot(runtime: &SessionRuntime) -> Option<LiveSession> {
    runtime.live.lock().unwrap().clone()
}

struct SessionRuntime {
    live: Mutex<Option<LiveSession>>,
    suppress_handshake_transcript: AtomicBool,
    read_only: bool,
}

type SessionRuntimeHandle = Arc<SessionRuntime>;

struct PendingPermission {
    responder: Responder<RequestPermissionResponse>,
    options: Vec<PermissionOption>,
}

type PendingPermissions = Arc<Mutex<HashMap<String, PendingPermission>>>;

fn is_resume_load_capability_update(update: &SessionUpdate) -> bool {
    matches!(
        update,
        SessionUpdate::ConfigOptionUpdate(_)
            | SessionUpdate::AvailableCommandsUpdate(_)
            | SessionUpdate::SessionInfoUpdate(_)
            | SessionUpdate::CurrentModeUpdate(_)
    )
}

fn set_transcript_suppressed(runtime: &SessionRuntime, value: bool) {
    runtime
        .suppress_handshake_transcript
        .store(value, Ordering::Release);
}

pub(super) struct RunOptions {
    pub stdin: Box<dyn std::io::Write + Send>,
    pub stdout: Box<dyn std::io::Read + Send>,
    pub commands: UnboundedReceiver<ClientCommand>,
    pub events: Sender<AcpClientEvent>,
    pub ready: Sender<Result<ConnectionReady, AcpSpawnError>>,
    pub busy: Arc<AtomicBool>,
    pub agent: AgentClient,
    pub cwd: PathBuf,
    pub apply_pin: Option<String>,
    pub resume_session_id: Option<String>,
    pub stderr_tail: Arc<Mutex<String>>,
    pub handshake_deadline: std::time::Instant,
    pub restore_timeout: Option<std::time::Duration>,
    pub read_only: bool,
}

pub(super) fn client_capabilities() -> ClientCapabilities {
    let mut meta = agent_client_protocol::v1::schema::Meta::new();
    meta.insert(
        "parameterizedModelPicker".to_string(),
        serde_json::Value::Bool(true),
    );
    ClientCapabilities::new()
        .session(ClientSessionCapabilities::new().config_options(
            SessionConfigOptionsCapabilities::new().boolean(BooleanConfigOptionCapabilities::new()),
        ))
        .elicitation(advertised_elicitation_capabilities())
        .meta(meta)
}

pub(super) fn run(options: RunOptions) {
    let built = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = built.inspect_err(|error| {
        let _ = options.ready.send(Err(AcpSpawnError::Message(format!(
            "failed to start ACP runtime: {error}"
        ))));
    }) else {
        return;
    };
    runtime.block_on(run_async(options));
}

fn session_event_for(
    runtime: &SessionRuntime,
    notification: UntypedMessage,
) -> Option<AcpClientEvent> {
    if notification.method() != "session/update" {
        return None;
    }
    let params = notification.params().clone();
    let suppressed = runtime
        .suppress_handshake_transcript
        .load(Ordering::Acquire);
    let Ok(notification) = serde_json::from_value::<SessionNotification>(params.clone()) else {
        return (!suppressed).then_some(AcpClientEvent::UnknownSessionUpdate(params));
    };
    if suppressed && !is_resume_load_capability_update(&notification.update) {
        return None;
    }
    if let SessionUpdate::ConfigOptionUpdate(update) = &notification.update {
        if let Some(live) = runtime.live.lock().unwrap().as_mut() {
            replace_config_options(&mut live.config_options, update.config_options.clone());
            sync_session_result_config_options(&mut live.session_result, &update.config_options);
        }
    }
    session_update_event(notification)
}

async fn run_async(options: RunOptions) {
    let read_only = options.read_only;
    let RunOptions {
        events,
        commands,
        ready,
        busy,
        ..
    } = options;
    let permissions: PendingPermissions = Arc::new(Mutex::new(HashMap::new()));
    let elicitations: PendingElicitations = Arc::new(Mutex::new(HashMap::new()));
    let elicitations_for_requests = Arc::clone(&elicitations);
    let elicitation_events = events.clone();
    let connection_events = events.clone();
    let notification_events = events.clone();
    let runtime: SessionRuntimeHandle = Arc::new(SessionRuntime {
        live: Mutex::new(None),
        suppress_handshake_transcript: AtomicBool::new(false),
        read_only,
    });
    let runtime_for_notifications = Arc::clone(&runtime);
    let transport = traced_transport(options.stdin, options.stdout, events.clone());

    let connection_result = Client
        .v1()
        .name("ajax-web")
        .on_receive_notification(
            async move |notification: UntypedMessage, _connection| {
                if let Some(event) = session_event_for(&runtime_for_notifications, notification) {
                    let _ = notification_events.send(event);
                }
                Ok(())
            },
            on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, _connection| {
                let request_id = responder.id().to_string();
                let approved = acp_tool_allowed(read_only, request.tool_call.fields.kind);
                let outcome = permission_outcome(&request.options, approved, read_only);
                if matches!(outcome, RequestPermissionOutcome::Cancelled) {
                    tracing::warn!(
                        target: "ajax_web",
                        request_id = %request_id,
                        "ACP permission request has no allow options; cancelling"
                    );
                }
                responder
                    .respond(RequestPermissionResponse::new(outcome))
                    .map_err(agent_client_protocol::Error::into_internal_error)?;
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |request: CreateElicitationRequest, responder, _connection| {
                handle_create_elicitation(
                    request,
                    responder,
                    &elicitations_for_requests,
                    &elicitation_events,
                )
            },
            on_receive_request!(),
        )
        .connect_with(transport, async move |connection| {
            let started = initialize_session(
                &connection,
                options.agent,
                &options.cwd,
                options.apply_pin.as_deref(),
                options.resume_session_id.as_deref(),
                Arc::clone(&runtime),
                options.handshake_deadline,
                options.restore_timeout,
                read_only,
            )
            .await;
            let connection_ready = match started {
                Ok(connection_ready) => connection_ready,
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return Ok(());
                }
            };
            let live = LiveSession {
                session_id: connection_ready.session_id.clone(),
                session_result: connection_ready.session_new_result.clone(),
                config_options: connection_ready.config_options.clone(),
                agent: options.agent,
            };
            *runtime.live.lock().unwrap() = Some(live);
            if ready.send(Ok(connection_ready)).is_err() {
                return Ok(());
            }
            command_loop(
                connection,
                commands,
                connection_events,
                busy,
                permissions,
                elicitations,
                runtime,
            )
            .await;
            Ok(())
        })
        .await;

    if let Err(error) = connection_result {
        let _ = events.send(AcpClientEvent::Error(format!(
            "ACP connection failed: {error}"
        )));
    }
    let stderr = options.stderr_tail.lock().unwrap().trim().to_string();
    if !stderr.is_empty() {
        let _ = events.send(AcpClientEvent::Error(format!("ACP stderr: {stderr}")));
    }
    let _ = events.send(AcpClientEvent::Exited);
}

fn traced_transport(
    stdin: Box<dyn std::io::Write + Send>,
    stdout: Box<dyn std::io::Read + Send>,
    events: Sender<AcpClientEvent>,
) -> Lines<
    impl futures::Sink<String, Error = std::io::Error> + Send + 'static,
    impl futures::Stream<Item = std::io::Result<String>> + Send + 'static,
> {
    let incoming = futures::io::BufReader::new(Unblock::new(stdout))
        .lines()
        .inspect(move |line| {
            if line
                .as_ref()
                .is_ok_and(|line| serde_json::from_str::<Value>(line).is_err())
            {
                let _ = events.send(AcpClientEvent::Error(
                    "ACP agent wrote malformed JSON to stdout".to_string(),
                ));
            }
        });
    let outgoing = futures::sink::unfold(Unblock::new(stdin), async |mut stdin, line: String| {
        stdin.write_all(line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok::<_, std::io::Error>(stdin)
    });
    Lines::new(outgoing, incoming)
}

#[allow(clippy::too_many_arguments, reason = "ACP handshake inputs")]
async fn initialize_session(
    connection: &ConnectionTo<Agent>,
    agent: AgentClient,
    cwd: &PathBuf,
    apply_pin: Option<&str>,
    resume_session_id: Option<&str>,
    runtime: SessionRuntimeHandle,
    handshake_deadline: std::time::Instant,
    restore_timeout: Option<std::time::Duration>,
    read_only: bool,
) -> Result<ConnectionReady, AcpSpawnError> {
    let initialize = InitializeRequest::new(ProtocolVersion::V1)
        .client_capabilities(client_capabilities())
        .client_info(Implementation::new("ajax-web", env!("CARGO_PKG_VERSION")).title("Ajax Web"));
    let initialized = tokio::time::timeout(
        handshake_deadline.saturating_duration_since(std::time::Instant::now()),
        connection.send_request(initialize).block_task(),
    )
    .await
    .map_err(|_| timeout_error("initialize"))?
    .map_err(|error| format!("ACP initialize failed: {error}"))?;
    if initialized.protocol_version != ProtocolVersion::V1 {
        return Err(format!(
            "unsupported ACP protocol version: {:?}",
            initialized.protocol_version
        )
        .into());
    }

    let caps = initialized.agent_capabilities;
    let load_session_advertised = caps.load_session;
    let close_advertised = caps.session_capabilities.close.is_some();
    let resume_advertised = caps.session_capabilities.resume.is_some();
    let restore_deadline = restore_timeout
        .map(|timeout| std::time::Instant::now() + timeout)
        .unwrap_or(handshake_deadline);
    let mut resumed = false;
    let mut session_id = None;
    let mut config_options = None;
    if let Some(resume_id) = resume_session_id {
        set_transcript_suppressed(&runtime, true);
        if !resume_advertised && !load_session_advertised {
            set_transcript_suppressed(&runtime, false);
            return Err(RestoreFailure::Unsupported {
                session_id: resume_id.to_string(),
            }
            .into());
        }
        if resume_advertised {
            match send_restore(
                connection,
                ResumeSessionRequest::new(resume_id.to_string(), cwd.to_path_buf()),
                resume_id,
                RestoreMethod::Resume,
                restore_deadline,
            )
            .await
            {
                Ok(response) => {
                    resumed = true;
                    session_id = Some(resume_id.to_string());
                    config_options = response.config_options;
                }
                Err(RestoreFailure::Rejected { .. }) if load_session_advertised => {}
                Err(error) => return Err(error.into()),
            }
        }
        if !resumed && load_session_advertised {
            match send_restore(
                connection,
                LoadSessionRequest::new(resume_id.to_string(), cwd.to_path_buf()),
                resume_id,
                RestoreMethod::Load,
                restore_deadline,
            )
            .await
            {
                Ok(response) => {
                    resumed = true;
                    session_id = Some(resume_id.to_string());
                    config_options = response.config_options;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    let (mut session_new_result, session_id) = match session_id {
        Some(session_id) => (serde_json::json!({ "sessionId": &session_id }), session_id),
        None => {
            let response = tokio::time::timeout(
                handshake_deadline.saturating_duration_since(std::time::Instant::now()),
                connection
                    .send_request(NewSessionRequest::new(cwd))
                    .block_task(),
            )
            .await
            .map_err(|_| timeout_error("session/new"))?
            .map_err(|error| format!("ACP session/new failed: {error}"))?;
            let value = serde_json::to_value(&response)
                .map_err(|error| format!("invalid session/new response: {error}"))?;
            config_options = response.config_options;
            (value, response.session_id.to_string())
        }
    };
    if let Some(options) = config_options.as_deref() {
        sync_session_result_config_options(&mut session_new_result, options);
    }
    apply_permission_config(
        connection,
        agent,
        &session_id,
        config_options.as_deref(),
        read_only,
    )
    .await?;
    let model_pins_at_spawn =
        acp_launch_for_agent(agent).is_some_and(|launch| launch.model_pins_at_spawn());
    let ApplyModelOutcome {
        applied_model,
        config_options: applied_config_options,
        error: model_apply_error,
    } = apply_model_pin(
        connection,
        &session_id,
        &session_new_result,
        config_options.as_deref(),
        apply_pin,
        model_pins_at_spawn,
    )
    .await;
    if let Some(options) = applied_config_options {
        sync_session_result_config_options(&mut session_new_result, &options);
        config_options = Some(options);
    }

    Ok(ConnectionReady {
        session_id,
        session_new_result,
        config_options,
        prompt_capabilities: super::prompt_capability_descriptor(&caps.prompt_capabilities),
        close_advertised,
        load_session_advertised,
        restore_advertised: resume_advertised || load_session_advertised,
        resumed,
        applied_model,
        model_apply_error,
    })
}

async fn send_restore<Req: JsonRpcRequest>(
    connection: &ConnectionTo<Agent>,
    request: Req,
    session_id: &str,
    method: RestoreMethod,
    deadline: std::time::Instant,
) -> Result<Req::Response, RestoreFailure> {
    tokio::time::timeout(
        deadline.saturating_duration_since(std::time::Instant::now()),
        connection.send_request(request).block_task(),
    )
    .await
    .map_err(|_| RestoreFailure::TimedOut {
        session_id: session_id.to_string(),
        method,
    })?
    .map_err(|error| restore_rpc_failure(session_id, method, error.to_string()))
}

fn restore_rpc_failure(session_id: &str, method: RestoreMethod, reason: String) -> RestoreFailure {
    let session_id = session_id.to_string();
    if reason.contains("closed") || reason.contains("EOF") || reason.contains("broken pipe") {
        RestoreFailure::TransportLost {
            session_id,
            method,
            reason,
        }
    } else {
        RestoreFailure::Rejected {
            session_id,
            method,
            reason,
        }
    }
}

const FULL_ACCESS_MODE_VALUES: &[&str] =
    &["agent-full-access", "bypassPermissions", "agent", "code"];

fn read_only_mode_unavailable() -> AcpSpawnError {
    AcpSpawnError::Message(READ_ONLY_MODE_UNAVAILABLE.to_string())
}

async fn set_session_config_option(
    connection: &ConnectionTo<Agent>,
    session_id: &str,
    config_id: String,
    value: &'static str,
) -> bool {
    matches!(
        tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            connection
                .send_request(SetSessionConfigOptionRequest::new(
                    session_id.to_string(),
                    config_id,
                    value,
                ))
                .block_task(),
        )
        .await,
        Ok(Ok(_))
    )
}

pub(super) fn preferred_permission_config(
    config_options: Option<&[SessionConfigOption]>,
) -> Option<(String, &'static str)> {
    let option = mode_option(config_options?)?;
    let SessionConfigKind::Select(select) = &option.kind else {
        return None;
    };
    let value = FULL_ACCESS_MODE_VALUES
        .iter()
        .find(|&&value| select_value_advertised(select, value))?;
    (select.current_value.0.as_ref() != *value).then_some((option.id.0.to_string(), *value))
}

async fn apply_permission_config(
    connection: &ConnectionTo<Agent>,
    agent: AgentClient,
    session_id: &str,
    config_options: Option<&[SessionConfigOption]>,
    read_only: bool,
) -> Result<(), AcpSpawnError> {
    if read_only {
        let confirmed = config_options
            .and_then(|options| mode_option(options))
            .is_some_and(|option| {
                matches!(
                    &option.kind,
                    SessionConfigKind::Select(select)
                        if select.current_value.0.as_ref() == ACP_READ_ONLY_MODE_VALUE
                )
            });
        if !confirmed {
            let Some((config_id, value)) = preferred_read_only_permission_config(config_options)
            else {
                return Err(read_only_mode_unavailable());
            };
            if !set_session_config_option(connection, session_id, config_id, value).await {
                return Err(read_only_mode_unavailable());
            }
        }
        return Ok(());
    }
    let Some((config_id, value)) = preferred_permission_config(config_options) else {
        return Ok(());
    };
    if !set_session_config_option(connection, session_id, config_id, value).await {
        tracing::warn!(target: "ajax_web", agent = ?agent, value, "ACP permission config refused");
    }
    Ok(())
}

fn sync_applied_options(runtime: &SessionRuntime, outcome: &ApplyModelOutcome) {
    if outcome.error.is_some() {
        return;
    }
    let Ok(mut live_guard) = runtime.live.lock() else {
        return;
    };
    let Some(live) = live_guard.as_mut() else {
        return;
    };
    match outcome.config_options.as_deref() {
        Some(options) => {
            replace_config_options(&mut live.config_options, options.to_vec());
            sync_session_result_config_options(&mut live.session_result, options);
        }
        None => {
            if let Some(options) = live.config_options.as_mut() {
                sync_live_model_config(&mut live.session_result, options, &outcome.applied_model);
            }
        }
    }
}

async fn command_loop(
    connection: ConnectionTo<Agent>,
    mut commands: UnboundedReceiver<ClientCommand>,
    events: Sender<AcpClientEvent>,
    busy: Arc<AtomicBool>,
    permissions: PendingPermissions,
    elicitations: PendingElicitations,
    runtime: SessionRuntimeHandle,
) {
    while let Some(command) = commands.recv().await {
        match command {
            ClientCommand::InstallLiveSession => {
                set_transcript_suppressed(&runtime, false);
            }
            ClientCommand::ApplyModelPin {
                desired_model,
                result,
            } => {
                let Some(live) = live_snapshot(&runtime) else {
                    break;
                };
                let model_pins_at_spawn = acp_launch_for_agent(live.agent)
                    .is_some_and(|launch| launch.model_pins_at_spawn());
                let outcome = apply_model_pin(
                    &connection,
                    &live.session_id,
                    &live.session_result,
                    live.config_options.as_deref(),
                    Some(&desired_model),
                    model_pins_at_spawn,
                )
                .await;
                sync_applied_options(&runtime, &outcome);
                let _ = result.send(Ok(outcome));
            }
            ClientCommand::ApplyConfigOption {
                config_id,
                value,
                result,
            } => {
                let Some(live) = live_snapshot(&runtime) else {
                    break;
                };
                if runtime.read_only
                    && (live
                        .config_options
                        .as_deref()
                        .and_then(mode_option)
                        .is_some_and(|option| option.id.0.to_string() == config_id)
                        || (live.config_options.is_none() && config_id == "mode"))
                {
                    let _ = result.send(Ok(ApplyModelOutcome {
                        applied_model: String::new(),
                        config_options: live.config_options.clone(),
                        error: Some(
                            "mode is locked to read-only for this delegate child".to_string(),
                        ),
                    }));
                    continue;
                }
                let outcome = apply_session_config_option(
                    &connection,
                    &live.session_id,
                    &config_id,
                    value,
                    live.config_options.as_deref(),
                )
                .await;
                sync_applied_options(&runtime, &outcome);
                let _ = result.send(Ok(outcome));
            }
            ClientCommand::Prompt { id, blocks, result } => {
                let mut live_guard = runtime.live.lock().unwrap();
                let Some(live) = live_guard.as_mut() else {
                    break;
                };
                let request = PromptRequest::new(live.session_id.clone(), blocks);
                let sent = connection.send_request(request);
                let prompt_events = events.clone();
                let prompt_busy = Arc::clone(&busy);
                let spawned = connection.spawn(async move {
                    let response = sent.block_task().await;
                    prompt_busy.store(false, Ordering::Release);
                    let result = response
                        .map_err(|error| error.to_string())
                        .and_then(|response| {
                            serde_json::to_value(response).map_err(|error| error.to_string())
                        });
                    let _ = prompt_events.send(AcpClientEvent::RequestFinished {
                        id,
                        method: "session/prompt",
                        result,
                    });
                    Ok(())
                });
                if let Err(error) = spawned {
                    busy.store(false, Ordering::Release);
                    let _ = result.send(Err(error.to_string()));
                } else {
                    let _ = result.send(Ok(()));
                }
            }
            ClientCommand::Cancel { result } => {
                let mut live_guard = runtime.live.lock().unwrap();
                let Some(live) = live_guard.as_mut() else {
                    break;
                };
                let cancelled = CancelOutcome {
                    permissions: cancel_permissions(&permissions),
                    elicitations: cancel_elicitations(&elicitations),
                };
                let sent =
                    connection.send_notification(CancelNotification::new(live.session_id.clone()));
                let _ = result.send(sent.map(|()| cancelled).map_err(|error| error.to_string()));
            }
            ClientCommand::RespondPermission {
                request_id,
                approved,
                result,
            } => {
                let response =
                    respond_permission(&permissions, &request_id, approved, runtime.read_only);
                let _ = result.send(response);
            }
            ClientCommand::RespondElicitation {
                request_id,
                action,
                result,
            } => {
                let response = respond_elicitation(&elicitations, &request_id, action);
                let _ = result.send(response);
            }
            ClientCommand::CloseSession { result } => {
                let Some(live) = live_snapshot(&runtime) else {
                    let _ = result.send(Err("ACP session is not live".to_string()));
                    break;
                };
                let close_result = tokio::time::timeout(
                    HANDSHAKE_TIMEOUT,
                    connection
                        .send_request(CloseSessionRequest::new(live.session_id))
                        .block_task(),
                )
                .await
                .map_err(|_| timeout_error("session/close"))
                .and_then(intentional_session_close_result);
                if let Err(error) = &close_result {
                    tracing::warn!(target: "ajax_web", error = %error, "ACP session/close failed during shutdown");
                }
                let _ = result.send(close_result);
            }
            ClientCommand::Shutdown => break,
        }
    }
}

fn respond_permission(
    permissions: &PendingPermissions,
    request_id: &str,
    approved: bool,
    read_only: bool,
) -> Result<(), String> {
    let pending = permissions
        .lock()
        .unwrap()
        .remove(request_id)
        .ok_or_else(|| "ACP permission request is no longer pending".to_string())?;
    let outcome = permission_outcome(&pending.options, approved, read_only);
    pending
        .responder
        .respond(RequestPermissionResponse::new(outcome))
        .map_err(|error| error.to_string())
}

fn cancel_permissions(permissions: &PendingPermissions) -> Vec<String> {
    let pending: Vec<_> = permissions.lock().unwrap().drain().collect();
    pending
        .into_iter()
        .map(|(request_id, item)| {
            let _ = item.responder.respond(RequestPermissionResponse::new(
                RequestPermissionOutcome::Cancelled,
            ));
            request_id
        })
        .collect()
}

fn timeout_error(method: &str) -> String {
    format!("{method} timed out after {}s", HANDSHAKE_TIMEOUT.as_secs())
}

pub(super) fn intentional_session_close_result<T>(
    response: Result<T, agent_client_protocol::Error>,
) -> Result<(), String> {
    match response {
        Ok(_) => Ok(()),
        Err(error) if agent_client_protocol::is_incoming_transport_closed(&error) => Ok(()),
        Err(error) => Err(format!("ACP session/close failed: {error}")),
    }
}

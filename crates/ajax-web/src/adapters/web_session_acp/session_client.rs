use std::collections::HashSet;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_client_protocol::v1::schema::ContentBlock;
#[cfg(test)]
use agent_client_protocol::v1::schema::{ResourceLink, TextContent};

use super::acp_adopted::AcpAdoptedClient;
use super::agent_event::{AgentEvent, NativeCommand, NativeImage};
use super::available_command_descriptors::AvailableCommandDescriptor;
use super::claude_sdk_client::ClaudeSdkClient;
use super::claude_sdk_spawn::{apply_pin_to_claude, spawn_claude_sdk};
use super::jsonl_process::JsonlProcess;

use super::client::{
    AcpSpawnError, AcpStdioClient, RestoreFailure, RestoreMethod, SpawnReport, HANDSHAKE_TIMEOUT,
};
use super::cursor_sdk_client::CursorSdkClient;
use super::cursor_sdk_spawn::{apply_pin_to_cursor, spawn_cursor_sdk};
use super::pi_rpc_client::PiRpcClient;
use super::rpc_client::RpcClientCore;
use super::{
    ApplyModelOutcome, CancelOutcome, NeutralConfigOption, PromptCapabilityDescriptor,
    SessionConfigValue,
};

use ajax_core::models::AgentClient;

use crate::adapters::program::sandbox_enabled_for;

pub type SessionSpawnReport = SpawnReport<NeutralConfigOption>;

pub type SessionConfigOutcome = ApplyModelOutcome<NeutralConfigOption>;

pub const ADOPTED_PROMPT_REQUEST_ID: u64 = 0;

pub enum SessionClient {
    Acp(AcpStdioClient),
    AcpAdopted(AcpAdoptedClient),
    Pi(PiSession),
    Claude(ClaudeSession),
    Cursor(CursorSession),
}

pub struct PiSession {
    client: PiRpcClient,
    session_id: String,
    session_new_result: serde_json::Value,
    adopted: bool,
}

pub struct ClaudeSession {
    client: ClaudeSdkClient,
    session_id: String,
    session_new_result: serde_json::Value,
    adopted: bool,
}

pub struct CursorSession {
    client: CursorSdkClient,
    session_id: String,
    session_new_result: serde_json::Value,
    adopted: bool,
}

pub trait AcpEventSource {
    fn session_new_result(&self) -> &serde_json::Value;
    fn poll_event(&self) -> Option<AgentEvent>;

    fn take_available_commands(&self) -> Vec<AvailableCommandDescriptor> {
        Vec::new()
    }
}

impl AcpEventSource for AcpStdioClient {
    fn session_new_result(&self) -> &serde_json::Value {
        self.session_new_result()
    }

    fn poll_event(&self) -> Option<AgentEvent> {
        self.poll_event().map(AgentEvent::Acp)
    }
}

fn native_command_descriptors(commands: &[NativeCommand]) -> Vec<AvailableCommandDescriptor> {
    commands
        .iter()
        .map(|command| AvailableCommandDescriptor {
            name: command.name.clone(),
            description: command.description.clone(),
            input_hint: command.input_hint.clone(),
        })
        .collect()
}
impl AcpEventSource for SessionClient {
    fn session_new_result(&self) -> &serde_json::Value {
        SessionClient::session_new_result(self)
    }

    fn poll_event(&self) -> Option<AgentEvent> {
        SessionClient::poll_event(self)
    }

    fn take_available_commands(&self) -> Vec<AvailableCommandDescriptor> {
        match self.transport() {
            Transport::Acp(_) | Transport::Adopted(_) => Vec::new(),
            Transport::Native(core) => native_command_descriptors(&core.take_available_commands()),
        }
    }
}

enum Transport<'a> {
    Acp(&'a AcpStdioClient),
    Adopted(&'a AcpAdoptedClient),
    Native(&'a RpcClientCore),
}

enum TransportMut<'a> {
    Acp(&'a mut AcpStdioClient),
    Adopted(&'a mut AcpAdoptedClient),
    Native(&'a RpcClientCore),
}

impl SessionClient {
    fn transport(&self) -> Transport<'_> {
        match self {
            SessionClient::Acp(client) => Transport::Acp(client),
            SessionClient::AcpAdopted(client) => Transport::Adopted(client),
            SessionClient::Pi(session) => Transport::Native(session.client.core()),
            SessionClient::Claude(session) => Transport::Native(session.client.core()),
            SessionClient::Cursor(session) => Transport::Native(session.client.core()),
        }
    }

    fn transport_mut(&mut self) -> TransportMut<'_> {
        match self {
            SessionClient::Acp(client) => TransportMut::Acp(client),
            SessionClient::AcpAdopted(client) => TransportMut::Adopted(client),
            SessionClient::Pi(session) => TransportMut::Native(session.client.core()),
            SessionClient::Claude(session) => TransportMut::Native(session.client.core()),
            SessionClient::Cursor(session) => TransportMut::Native(session.client.core()),
        }
    }

    pub fn from_acp(client: AcpStdioClient) -> Self {
        SessionClient::Acp(client)
    }

    pub fn from_pi(client: PiRpcClient) -> Self {
        Self::pi(client, false)
    }

    pub fn from_claude(client: ClaudeSdkClient) -> Self {
        Self::claude(client, false)
    }

    pub fn from_cursor(client: CursorSdkClient) -> Self {
        Self::cursor(client, false)
    }

    fn pi(client: PiRpcClient, adopted: bool) -> Self {
        let session_id = client.core().session_id();
        let session_new_result = serde_json::json!({ "sessionId": session_id });
        SessionClient::Pi(PiSession {
            client,
            session_id,
            session_new_result,
            adopted,
        })
    }

    fn claude(client: ClaudeSdkClient, adopted: bool) -> Self {
        let session_id = client.core().session_id();
        let session_new_result = serde_json::json!({ "sessionId": session_id });
        SessionClient::Claude(ClaudeSession {
            client,
            session_id,
            session_new_result,
            adopted,
        })
    }

    fn cursor(client: CursorSdkClient, adopted: bool) -> Self {
        let session_id = client.core().session_id();
        let session_new_result = serde_json::json!({ "sessionId": session_id });
        SessionClient::Cursor(CursorSession {
            client,
            session_id,
            session_new_result,
            adopted,
        })
    }

    pub fn adopt(
        agent: AgentClient,
        stream: UnixStream,
        shim_pid: u32,
        session_id: String,
        answered: HashSet<String>,
    ) -> Result<SessionClient, String> {
        let reader = stream
            .try_clone()
            .map_err(|error| format!("clone session shim stream: {error}"))?;
        match transport_for(agent) {
            ajax_core::adapters::HarnessTransport::Acp => {
                Ok(SessionClient::AcpAdopted(AcpAdoptedClient::adopt(
                    Box::new(reader),
                    Box::new(stream),
                    shim_pid,
                    session_id,
                    ADOPTED_PROMPT_REQUEST_ID,
                    answered,
                )))
            }
            ajax_core::adapters::HarnessTransport::ClaudeSdk => {
                let process = attach_shim(reader, stream, shim_pid)?;
                Ok(SessionClient::claude(
                    ClaudeSdkClient::adopt(process, session_id),
                    true,
                ))
            }
            ajax_core::adapters::HarnessTransport::CursorSdk => {
                let process = attach_shim(reader, stream, shim_pid)?;
                Ok(SessionClient::cursor(
                    CursorSdkClient::adopt(process, session_id),
                    true,
                ))
            }
            ajax_core::adapters::HarnessTransport::PiRpc => {
                let process = attach_shim(reader, stream, shim_pid)?;
                Ok(SessionClient::pi(
                    PiRpcClient::adopt(process, session_id),
                    true,
                ))
            }
        }
    }

    pub fn is_adopted(&self) -> bool {
        match self {
            SessionClient::Acp(_) => false,
            SessionClient::AcpAdopted(_) => true,
            SessionClient::Pi(session) => session.adopted,
            SessionClient::Claude(session) => session.adopted,
            SessionClient::Cursor(session) => session.adopted,
        }
    }

    pub fn spawn_with_operator_pin(
        agent: AgentClient,
        worktree_path: &Path,
        operator_pin: &str,
        resume_session_id: Option<&str>,
    ) -> Result<(SessionClient, SessionSpawnReport), AcpSpawnError> {
        match transport_for(agent) {
            ajax_core::adapters::HarnessTransport::CursorSdk => {
                spawn_cursor_sdk(worktree_path, operator_pin, resume_session_id)
                    .map(|(client, report)| (SessionClient::from_cursor(client), report))
            }
            ajax_core::adapters::HarnessTransport::ClaudeSdk => {
                spawn_claude_sdk(worktree_path, operator_pin, resume_session_id)
                    .map(|(client, report)| (SessionClient::from_claude(client), report))
            }
            ajax_core::adapters::HarnessTransport::PiRpc => {
                SessionClient::spawn_pi_rpc(worktree_path, operator_pin, resume_session_id)
            }
            ajax_core::adapters::HarnessTransport::Acp => AcpStdioClient::spawn_with_operator_pin(
                agent,
                worktree_path,
                operator_pin,
                resume_session_id,
            )
            .map(|(client, report)| (SessionClient::from_acp(client), report.into_neutral())),
        }
    }

    fn spawn_pi_rpc(
        worktree_path: &Path,
        operator_pin: &str,
        resume_session_id: Option<&str>,
    ) -> Result<(SessionClient, SessionSpawnReport), AcpSpawnError> {
        let (program, extra_args) = pi_program_and_args(worktree_path)?;
        let client = PiRpcClient::spawn(
            &program,
            &extra_args,
            worktree_path,
            resume_session_id,
            HANDSHAKE_TIMEOUT,
        )
        .map_err(AcpSpawnError::Message)?;

        if let Some(expected) = resume_session_id {
            let actual = client.core().session_id();
            if actual != expected {
                client.core().shutdown();
                return Err(AcpSpawnError::Restore(RestoreFailure::Rejected {
                    session_id: expected.to_string(),
                    method: RestoreMethod::Resume,
                    reason: format!("Pi started session {actual} instead of resuming {expected}"),
                }));
            }
        }

        let model_apply_error = apply_pin_to_pi(&client, operator_pin);

        let report = SessionSpawnReport {
            load_session_advertised: true,
            restore_advertised: true,
            close_advertised: false,
            resumed: resume_session_id.is_some(),
            applied_model: client.applied_model(),
            model_apply_error,
            config_options: Some(client.config_options()),
            prompt_capabilities: PromptCapabilityDescriptor {
                image: true,
                embedded_context: false,
            },
        };
        Ok((SessionClient::from_pi(client), report))
    }

    pub fn session_id(&self) -> &str {
        match self {
            SessionClient::Acp(client) => client.session_id(),
            SessionClient::AcpAdopted(client) => client.session_id(),
            SessionClient::Pi(session) => &session.session_id,
            SessionClient::Claude(session) => &session.session_id,
            SessionClient::Cursor(session) => &session.session_id,
        }
    }

    pub fn shutdown(&mut self) -> Option<String> {
        match self.transport_mut() {
            TransportMut::Acp(client) => return client.shutdown(),
            TransportMut::Adopted(client) => client.shutdown(),
            TransportMut::Native(core) => {
                core.shutdown();
            }
        }
        None
    }

    pub fn detach(&mut self) -> Option<String> {
        match self.transport_mut() {
            TransportMut::Acp(client) => client.detach(),
            TransportMut::Adopted(_) | TransportMut::Native(_) => self.shutdown(),
        }
    }

    pub fn host_exited(&mut self) -> bool {
        match self.transport_mut() {
            TransportMut::Acp(client) => client.host_exited(),
            TransportMut::Adopted(client) => client.host_exited(),
            TransportMut::Native(core) => core.host_exited(),
        }
    }

    #[cfg(test)]
    pub(crate) fn kill_host_for_test(&mut self) {
        match self.transport_mut() {
            TransportMut::Acp(client) => client.kill_host_for_test(),
            TransportMut::Adopted(client) => client.shutdown(),
            TransportMut::Native(core) => {
                core.shutdown();
            }
        }
    }

    pub fn child_pid(&self) -> Option<u32> {
        match self.transport() {
            Transport::Acp(client) => Some(client.child_id()),
            Transport::Adopted(client) => Some(client.child_pid()),
            Transport::Native(core) => core.child_pid(),
        }
    }

    #[cfg(test)]
    pub(crate) fn child_id(&self) -> u32 {
        self.child_pid().unwrap_or(0)
    }

    pub fn poll_event(&self) -> Option<AgentEvent> {
        match self.transport() {
            Transport::Acp(client) => client.poll_event().map(AgentEvent::Acp),
            Transport::Adopted(client) => client.poll_event().map(AgentEvent::Acp),
            Transport::Native(core) => core.poll_event(),
        }
    }

    pub fn wait_event(&self, timeout: Duration) -> Option<AgentEvent> {
        match self.transport() {
            Transport::Acp(client) => client.wait_event(timeout).map(AgentEvent::Acp),
            Transport::Adopted(client) => client.wait_event(timeout).map(AgentEvent::Acp),
            Transport::Native(core) => core.wait_event(timeout),
        }
    }

    pub fn begin_prompt(&mut self, blocks: &[ContentBlock]) -> Result<u64, String> {
        match self {
            SessionClient::Acp(client) => client.begin_prompt(blocks),
            SessionClient::AcpAdopted(_) => Err(ADOPTED_TURN_BUSY.to_string()),
            SessionClient::Pi(session) => {
                let (text, images) = prompt_parts(blocks);
                session.client.begin_prompt_with_images(&text, &images)
            }
            SessionClient::Claude(session) => {
                let (text, images) = prompt_parts(blocks);
                session
                    .client
                    .core()
                    .begin_prompt_with_images(&text, &images)
            }
            SessionClient::Cursor(session) => {
                let (text, images) = prompt_parts(blocks);
                session
                    .client
                    .core()
                    .begin_prompt_with_images(&text, &images)
            }
        }
    }

    pub(crate) fn cancel(&mut self) -> Result<CancelOutcome, String> {
        match self.transport_mut() {
            TransportMut::Acp(client) => return client.cancel(),
            TransportMut::Adopted(client) => client.shutdown(),
            TransportMut::Native(core) => {
                if core.abortable() || core.host_exited() {
                    core.cancel()?;
                }
            }
        }
        Ok(CancelOutcome {
            permissions: vec![],
            elicitations: vec![],
        })
    }

    pub(crate) fn abortable(&self) -> bool {
        match self.transport() {
            Transport::Native(core) => core.abortable(),
            _ => self.prompt_in_flight(),
        }
    }

    pub(crate) fn prompt_in_flight(&self) -> bool {
        match self.transport() {
            Transport::Acp(client) => client.prompt_in_flight(),
            Transport::Adopted(client) => client.prompt_in_flight(),
            Transport::Native(core) => core.prompt_in_flight(),
        }
    }

    pub fn respond_client_request(
        &mut self,
        id: &serde_json::Value,
        result: serde_json::Value,
    ) -> Result<(), String> {
        match self {
            SessionClient::Acp(client) => client.respond_client_request(id, result),
            SessionClient::AcpAdopted(_) => Err(ADOPTED_TURN_BUSY.to_string()),
            SessionClient::Pi(_) => {
                Err("Pi RPC mode has no permission or elicitation requests".to_string())
            }
            SessionClient::Claude(_) => Err(
                "Claude SDK mode auto-approves permissions and declines elicitation".to_string(),
            ),
            SessionClient::Cursor(_) => {
                Err("Cursor SDK mode has no permission or elicitation requests".to_string())
            }
        }
    }

    pub fn respond_elicitation(
        &mut self,
        request_id: &str,
        action: &str,
        content: Option<&serde_json::Value>,
    ) -> Result<(), String> {
        match self {
            SessionClient::Acp(client) => {
                let action = super::sdk_elicitation::action_from_wire(action, content)?;
                client.respond_elicitation(request_id, action)
            }
            SessionClient::AcpAdopted(_) => Err(ADOPTED_TURN_BUSY.to_string()),
            SessionClient::Pi(session) => {
                let fields = if action == "accept" {
                    let mut fields = serde_json::Map::new();
                    if let Some(serde_json::Value::Object(obj)) = content {
                        if let Some(confirmed) = obj.get("confirmed").filter(|v| v.is_boolean()) {
                            fields.insert("confirmed".to_string(), confirmed.clone());
                        }
                        if let Some(value) = obj.get("value").filter(|v| v.is_string()) {
                            fields.insert("value".to_string(), value.clone());
                        }
                    }
                    if fields.is_empty() {
                        return Err("Pi dialog answer needs `confirmed` or `value`".to_string());
                    }
                    serde_json::Value::Object(fields)
                } else {
                    serde_json::json!({ "cancelled": true })
                };
                session.client.respond_dialog(request_id, fields)
            }
            SessionClient::Claude(session) => {
                let mut fields = serde_json::Map::new();
                match action {
                    "accept" | "decline" | "cancel" => {
                        fields.insert(
                            "action".to_string(),
                            serde_json::Value::String(action.to_string()),
                        );
                    }
                    _ => return Err("unsupported elicitation action".to_string()),
                };
                if action == "accept" {
                    if let Some(serde_json::Value::Object(obj)) = content {
                        fields.insert(
                            "content".to_string(),
                            serde_json::Value::Object(obj.clone()),
                        );
                    }
                }
                session
                    .client
                    .respond_elicitation(request_id, serde_json::Value::Object(fields))
            }
            SessionClient::Cursor(_) => {
                Err("Cursor SDK mode has no permission or elicitation requests".to_string())
            }
        }
    }

    pub fn session_new_result(&self) -> &serde_json::Value {
        match self {
            SessionClient::Acp(client) => client.session_new_result(),
            SessionClient::AcpAdopted(client) => client.session_new_result(),
            SessionClient::Pi(session) => &session.session_new_result,
            SessionClient::Claude(session) => &session.session_new_result,
            SessionClient::Cursor(session) => &session.session_new_result,
        }
    }

    pub fn apply_model_pin(&self, desired_model: &str) -> Result<SessionConfigOutcome, String> {
        match self {
            SessionClient::Acp(client) => client
                .apply_model_pin(desired_model)
                .map(ApplyModelOutcome::into_neutral),
            SessionClient::AcpAdopted(_) => Err(ADOPTED_TURN_BUSY.to_string()),
            SessionClient::Claude(session) => {
                let error = apply_pin_to_claude(&session.client, desired_model);
                Ok(SessionConfigOutcome {
                    applied_model: session.client.applied_model(),
                    config_options: Some(session.client.config_options()),
                    error,
                })
            }

            SessionClient::Cursor(session) => {
                let error = apply_pin_to_cursor(&session.client, desired_model);
                Ok(SessionConfigOutcome {
                    applied_model: session.client.applied_model(),
                    config_options: Some(session.client.config_options()),
                    error,
                })
            }
            SessionClient::Pi(session) => {
                let error = apply_pin_to_pi(&session.client, desired_model);
                Ok(SessionConfigOutcome {
                    applied_model: session.client.applied_model(),
                    config_options: Some(session.client.config_options()),
                    error,
                })
            }
        }
    }

    pub fn apply_config_option(
        &self,
        config_id: &str,
        value: SessionConfigValue,
    ) -> Result<SessionConfigOutcome, String> {
        match self {
            SessionClient::Acp(client) => client
                .apply_config_option(config_id, super::wire_value_to_session_value(value))
                .map(ApplyModelOutcome::into_neutral),
            SessionClient::AcpAdopted(_) => Err(ADOPTED_TURN_BUSY.to_string()),
            SessionClient::Claude(session) => {
                let error = match (config_id, value) {
                    ("model", SessionConfigValue::Select(value)) => {
                        session.client.set_model(&value).err()
                    }
                    ("effort", SessionConfigValue::Select(value)) => {
                        session.client.set_effort(&value).err()
                    }
                    _ => Some(format!("unsupported Claude option {config_id}")),
                };
                Ok(SessionConfigOutcome {
                    applied_model: session.client.applied_model(),
                    config_options: Some(session.client.config_options()),
                    error,
                })
            }

            SessionClient::Cursor(session) => {
                let error = match (config_id, value) {
                    ("model", SessionConfigValue::Select(value)) => {
                        session.client.set_model(&value).err()
                    }
                    ("mode", SessionConfigValue::Select(value)) => {
                        session.client.set_mode(&value).err()
                    }
                    (id, SessionConfigValue::Select(value)) => {
                        session.client.set_option(id, &value).err()
                    }
                    _ => Some(format!("unsupported Cursor option {config_id}")),
                };
                Ok(SessionConfigOutcome {
                    applied_model: session.client.applied_model(),
                    config_options: Some(session.client.config_options()),
                    error,
                })
            }
            SessionClient::Pi(session) => {
                let error = match (config_id, value) {
                    ("model", SessionConfigValue::Select(value)) => {
                        session.client.set_model(&value).err()
                    }
                    ("thought_level", SessionConfigValue::Select(value)) => {
                        session.client.set_thinking_level(&value).err()
                    }
                    _ => Some(format!("unsupported Pi option {config_id}")),
                };
                Ok(SessionConfigOutcome {
                    applied_model: session.client.applied_model(),
                    config_options: Some(session.client.config_options()),
                    error,
                })
            }
        }
    }
}

const ADOPTED_TURN_BUSY: &str =
    "reconnected agent is finishing a turn; wait for it to end before sending input";

fn attach_shim(reader: UnixStream, writer: UnixStream, pid: u32) -> Result<JsonlProcess, String> {
    JsonlProcess::attach(Box::new(reader), Box::new(writer), pid)
        .map_err(|error| format!("attach to session shim: {error}"))
}

#[cfg(test)]
pub(crate) fn assert_adopted_turn_finishes(
    agent: AgentClient,
    finish_record: &str,
    run_finished_probe: &str,
) {
    use super::agent_event::NativeEvent;
    use std::io::{Read, Write};
    use std::time::Instant;

    let (shim_end, mut peer) = UnixStream::pair().expect("socket pair");
    let session = SessionClient::adopt(
        agent,
        shim_end,
        4242,
        "adopted-session".to_string(),
        HashSet::new(),
    )
    .expect("adopt live shim");
    assert!(session.is_adopted());

    peer.write_all(format!("{finish_record}\n").as_bytes())
        .expect("write finish record to the adopted shim");
    let deadline = Instant::now() + Duration::from_secs(5);
    let finished = loop {
        assert!(Instant::now() < deadline, "adopted turn did not finish");
        if let Some(
            event @ AgentEvent::Native(NativeEvent::TurnFinished {
                request_id: ADOPTED_PROMPT_REQUEST_ID,
                ..
            }),
        ) = session.wait_event(Duration::from_millis(50))
        {
            break event;
        }
    };
    assert!(
        matches!(
            finished,
            AgentEvent::Native(NativeEvent::TurnFinished { result: Ok(_), .. })
        ),
        "finished: {finished:?}"
    );

    peer.set_read_timeout(Some(Duration::from_millis(200)))
        .expect("set read timeout");
    let mut received = Vec::new();
    let _ = peer.read_to_end(&mut received);
    for line in String::from_utf8_lossy(&received).lines() {
        let record: serde_json::Value = serde_json::from_str(line).expect("json record");
        assert_eq!(record["type"], run_finished_probe, "adopt wrote {line}");
    }
}

pub(super) fn transport_for(agent: AgentClient) -> ajax_core::adapters::HarnessTransport {
    let transport = ajax_core::adapters::acp_launch_for_agent(agent)
        .map_or(ajax_core::adapters::HarnessTransport::Acp, |launch| {
            launch.transport
        });
    #[cfg(test)]
    {
        let installed = match transport {
            ajax_core::adapters::HarnessTransport::Acp => true,
            ajax_core::adapters::HarnessTransport::PiRpc => pi_program_override().is_some(),
            ajax_core::adapters::HarnessTransport::ClaudeSdk => {
                super::claude_sdk_spawn::claude_sdk_module_override().is_some()
            }
            ajax_core::adapters::HarnessTransport::CursorSdk => {
                super::cursor_sdk_spawn::cursor_sdk_module_override().is_some()
            }
        };
        if !installed {
            return ajax_core::adapters::HarnessTransport::Acp;
        }
    }
    transport
}

fn apply_pin_to_pi(client: &PiRpcClient, pin: &str) -> Option<String> {
    let selection = ajax_core::adapters::parse_model_selection(pin)?;
    let mut first_error = None;
    if !super::is_unspecified_model(Some(&selection.model)) {
        if let Err(err) = client.set_model(&selection.model) {
            first_error.get_or_insert(err);
        }
    }
    for (id, value) in &selection.options {
        if id == "thought_level" {
            if let Err(err) = client.set_thinking_level(value) {
                first_error.get_or_insert(err);
            }
        }
    }
    first_error
}

pub(super) fn pi_program_and_args(
    worktree: &Path,
) -> Result<(PathBuf, Vec<String>), AcpSpawnError> {
    pi_program_for(sandbox_enabled_for(worktree))
}

fn pi_program_for(sandboxed: bool) -> Result<(PathBuf, Vec<String>), AcpSpawnError> {
    if sandboxed {
        return Ok((PathBuf::from("pi"), Vec::new()));
    }
    #[cfg(test)]
    if let Some(pair) = pi_program_override() {
        return Ok(pair);
    }
    let program = crate::adapters::program::resolve_program("pi").ok_or_else(|| {
        AcpSpawnError::Message(
            "pi is not installed - npm install -g @earendil-works/pi-coding-agent".to_string(),
        )
    })?;
    Ok((program, Vec::new()))
}

#[cfg(test)]
static TEST_PI_PROGRAM: std::sync::Mutex<Option<(PathBuf, Vec<String>)>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
fn pi_program_override() -> Option<(PathBuf, Vec<String>)> {
    TEST_PI_PROGRAM.lock().unwrap().clone()
}

#[cfg(test)]
pub(crate) fn with_test_pi_program<F, R>(path: &Path, extra_args: &[&str], f: F) -> R
where
    F: FnOnce() -> R,
{
    let args: Vec<String> = extra_args.iter().map(|arg| arg.to_string()).collect();
    *TEST_PI_PROGRAM.lock().unwrap() = Some((path.to_path_buf(), args));
    let result = f();
    *TEST_PI_PROGRAM.lock().unwrap() = None;
    result
}

fn prompt_parts(blocks: &[ContentBlock]) -> (String, Vec<NativeImage>) {
    let mut parts: Vec<String> = Vec::new();
    let mut images = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Text(tc) => parts.push(tc.text.clone()),
            ContentBlock::ResourceLink(rl) => parts.push(rl.uri.clone()),
            ContentBlock::Image(image) => images.push(NativeImage {
                data: image.data.clone(),
                mime_type: image.mime_type.clone(),
            }),
            _ => parts.push("[attachment omitted]".to_string()),
        }
    }
    (parts.join("\n\n"), images)
}

#[cfg(test)]
pub(super) fn prompt_text(blocks: &[ContentBlock]) -> String {
    let mut parts: Vec<String> = Vec::new();

    for block in blocks {
        match block {
            ContentBlock::Text(tc @ TextContent { .. }) => {
                parts.push(tc.text.clone());
            }
            ContentBlock::ResourceLink(rl @ ResourceLink { .. }) => {
                parts.push(rl.uri.clone());
            }
            _ => {
                parts.push("[image omitted]".to_string());
            }
        }
    }

    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sandboxed_pi_rpc_runs_the_bare_program_with_no_host_install() {
        let (program, args) = pi_program_for(true).expect("docker launch needs no host pi");

        assert_eq!(program, PathBuf::from("pi"));
        assert!(args.is_empty());
    }

    #[test]
    fn an_unsandboxed_pi_task_launches_the_host_pi_and_skips_the_docker_wrap() {
        use crate::adapters::program::{
            sandboxed_program, with_test_sandbox, with_test_unsandboxed, TEST_DOCKER,
        };

        let host_pi = Path::new("/ajax-test-bin/pi");
        let unsandboxed = Path::new("/ajax-test-worktrees/unsandboxed");
        let sandboxed = Path::new("/ajax-test-worktrees/sandboxed");
        with_test_sandbox(true, || {
            with_test_unsandboxed(unsandboxed, || {
                with_test_pi_program(host_pi, &[], || {
                    let (program, args) =
                        pi_program_and_args(unsandboxed).expect("native pi launch");
                    assert_eq!(program, host_pi);
                    let (launched, _) = sandboxed_program(&program, &args, unsandboxed, &[])
                        .expect("native pi launch needs no wrap");
                    assert_eq!(launched, host_pi);

                    let (program, args) =
                        pi_program_and_args(sandboxed).expect("sandboxed pi launch");
                    assert_eq!(program, PathBuf::from("pi"));
                    let (launched, _) = sandboxed_program(&program, &args, sandboxed, &[])
                        .expect("sandboxed pi launch is wrapped");
                    assert_eq!(launched, PathBuf::from(TEST_DOCKER));
                })
            })
        });
    }
}

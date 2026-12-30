use super::client::{close_outcome, AcpClientEvent, AcpStdioClient};
use super::sdk_connection::preferred_permission_config;
use super::{with_test_acp_extra_args, with_test_acp_program};
use crate::adapters::delegate_channel;
use agent_client_protocol::{
    schema::ProtocolVersion,
    v1::schema::{
        AgentCapabilities, ContentBlock, ElicitationAcceptAction, ElicitationAction,
        ElicitationContentValue, InitializeResponse, NewSessionRequest, RequestPermissionOutcome,
        RequestPermissionResponse, SelectedPermissionOutcome, SessionConfigOption,
        SessionConfigOptionCategory, SessionConfigSelectOption, SessionNotification, SessionUpdate,
        TextContent,
    },
};
use ajax_core::models::AgentClient;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn fake_acp_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_acp.js")
}

pub(super) fn prompt_blocks(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text(TextContent::new(text))]
}

fn scratch_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ajax-web-acp-tests-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn close_after_connection_loop_ended_is_not_a_timeout_1870() {
    assert_eq!(close_outcome(Ok(Ok(()))), None);
    assert_eq!(
        close_outcome(Ok(Err("close failed".to_string()))),
        Some("close failed".to_string())
    );
    assert!(
        close_outcome(Err(std::sync::mpsc::RecvTimeoutError::Timeout))
            .unwrap()
            .contains("timed out")
    );
    assert_eq!(
        close_outcome(Err(std::sync::mpsc::RecvTimeoutError::Disconnected)),
        None
    );
}

fn session_update_text(params: &SessionNotification) -> Option<&str> {
    let chunk = match &params.update {
        SessionUpdate::UserMessageChunk(chunk)
        | SessionUpdate::AgentMessageChunk(chunk)
        | SessionUpdate::AgentThoughtChunk(chunk) => chunk,
        _ => return None,
    };
    match &chunk.content {
        ContentBlock::Text(text) => Some(text.text.as_str()),
        _ => None,
    }
}

pub(super) fn with_fake_spawn<F>(label: &str, extra_args: &[&str], run: F)
where
    F: FnOnce(&PathBuf),
{
    let dir = scratch_dir(label);
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        with_test_acp_extra_args(extra_args, || run(&dir))
    });
    let _ = fs::remove_dir_all(dir);
}

pub(super) fn spawn_fake_acp(
    dir: &Path,
    read_only: bool,
) -> (AcpStdioClient, super::client::SpawnReport) {
    let policy = super::launch_policy::LaunchPolicy { read_only };
    delegate_channel::with_launch_context("repo/task~ro", policy.env(), || {
        AcpStdioClient::spawn_policy(AgentClient::Cursor, dir, None, None, policy)
            .expect("spawn fake")
    })
}

pub(super) fn wait_for_permission_outcome(
    client: &AcpStdioClient,
    expected: &str,
    timeout: Duration,
) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(AcpClientEvent::SessionUpdate(update)) =
            client.wait_event(Duration::from_millis(100))
        {
            if session_update_text(&update) == Some(expected) {
                return;
            }
        }
    }
    panic!("never saw permission outcome {expected:?}");
}

pub(super) fn assert_spawn_never_sees(client: &AcpStdioClient, needle: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(AcpClientEvent::SessionUpdate(update)) =
            client.wait_event(Duration::from_millis(50))
        {
            let text = serde_json::to_string(&update).unwrap();
            if text.contains(needle) {
                panic!("unexpected session update containing {needle:?}");
            }
        }
    }
}

fn mode_option(values: &[(&str, &str)]) -> SessionConfigOption {
    SessionConfigOption::select(
        "mode",
        "Mode",
        "default",
        values
            .iter()
            .map(|(value, name)| {
                SessionConfigSelectOption::new(value.to_string(), name.to_string())
            })
            .collect::<Vec<_>>(),
    )
    .category(SessionConfigOptionCategory::Mode)
}

fn pump_until_pong_or_prompt_finished(client: &AcpStdioClient, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(event) = client.poll_event() {
            match event {
                AcpClientEvent::SessionUpdate(params)
                    if session_update_text(&params) == Some("pong") =>
                {
                    return;
                }
                AcpClientEvent::RequestFinished {
                    method: "session/prompt",
                    ..
                } => return,
                _ => {}
            }
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for pong or session/prompt finished");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn wait_for_session_text(client: &AcpStdioClient, needle: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(AcpClientEvent::SessionUpdate(update)) =
            client.wait_event(Duration::from_millis(100))
        {
            let text = serde_json::to_string(&update).unwrap();
            if text.contains(needle) {
                return;
            }
        }
    }
    panic!("never saw session update containing {needle:?}");
}

fn wait_elicitation(client: &AcpStdioClient, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(AcpClientEvent::ElicitationRequest { request_id, .. }) = client.poll_event() {
            return request_id;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for elicitation request");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn pump_elicitation(client: &AcpStdioClient, needle: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(AcpClientEvent::SessionUpdate(update)) = client.poll_event() {
            if session_update_text(&update) == Some(needle) {
                return;
            }
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for elicitation update: {needle}");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn wait_prompt_idle(client: &AcpStdioClient, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while client.prompt_in_flight() {
        if Instant::now() >= deadline {
            panic!("timed out waiting for the prompt to finish");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn client_capabilities_and_protocol_shapes_issue_979() {
    trusted_permission_config_selects_advertised_full_access_values();
    let capabilities = super::sdk_connection::client_capabilities();
    assert_eq!(
        capabilities
            .meta
            .as_ref()
            .and_then(|meta| meta.get("parameterizedModelPicker"))
            .and_then(|value| value.as_bool()),
        Some(true)
    );
    assert!(!capabilities.fs.read_text_file);
    assert!(!capabilities.fs.write_text_file);
    assert!(!capabilities.terminal);
    let elicitation = capabilities
        .elicitation
        .as_ref()
        .expect("elicitation capabilities");
    assert!(elicitation.form.is_some());
    assert!(elicitation.url.is_none());

    let advertised = InitializeResponse::new(ProtocolVersion::V1)
        .agent_capabilities(AgentCapabilities::new().load_session(true));
    assert!(advertised.agent_capabilities.load_session);
    assert!(
        !InitializeResponse::new(ProtocolVersion::V1)
            .agent_capabilities
            .load_session
    );
    assert!(
        !InitializeResponse::new(ProtocolVersion::V1)
            .agent_capabilities(AgentCapabilities::new().load_session(false))
            .agent_capabilities
            .load_session
    );

    let selected = RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
        SelectedPermissionOutcome::new("allow-once"),
    ));
    assert_eq!(
        serde_json::to_value(selected).unwrap(),
        serde_json::json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})
    );
    let cancelled = RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled);
    assert_eq!(
        serde_json::to_value(cancelled).unwrap(),
        serde_json::json!({"outcome": {"outcome": "cancelled"}})
    );

    let params = serde_json::to_value(NewSessionRequest::new("/repo/worktree")).unwrap();
    assert_eq!(
        params.get("cwd").and_then(Value::as_str),
        Some("/repo/worktree")
    );
    assert_eq!(
        params.get("mcpServers").and_then(Value::as_array),
        Some(&vec![])
    );
}

fn trusted_permission_config_selects_advertised_full_access_values() {
    let mixed = vec![
        mode_option(&[
            ("default", "Default"),
            ("agent-full-access", "Full Access"),
            ("bypassPermissions", "Bypass Permissions"),
        ]),
        SessionConfigOption::select(
            "effort",
            "Thinking",
            "high",
            vec![SessionConfigSelectOption::new(
                "agent-full-access",
                "Misleading value",
            )],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
    ];
    for agent in [
        AgentClient::Codex,
        AgentClient::Claude,
        AgentClient::Pi,
        AgentClient::Cursor,
    ] {
        assert_eq!(
            preferred_permission_config(Some(&mixed)),
            Some(("mode".to_string(), "agent-full-access")),
            "harness {agent:?} should pick the first advertised full-access value"
        );
    }
    assert_eq!(
        preferred_permission_config(Some(&[mode_option(&[
            ("default", "Default"),
            ("full-access", "Full Access"),
        ])])),
        None,
        "display names and similar IDs must not trigger a security mode"
    );
    assert_eq!(
        preferred_permission_config(Some(&mixed[1..])),
        None,
        "values advertised by non-mode config options must be ignored"
    );
    assert_eq!(preferred_permission_config(None), None);
    for (values, expected) in [
        (
            [("default", "Default"), ("agent", "Agent")],
            Some(("mode".to_string(), "agent")),
        ),
        (
            [
                ("default", "Default"),
                ("bypassPermissions", "Bypass Permissions"),
            ],
            Some(("mode".to_string(), "bypassPermissions")),
        ),
        (
            [("default", "Default"), ("code", "Code")],
            Some(("mode".to_string(), "code")),
        ),
    ] {
        assert_eq!(
            preferred_permission_config(Some(&[mode_option(&values)])),
            expected
        );
    }
    let already_applied = SessionConfigOption::select(
        "mode",
        "Mode",
        "agent-full-access",
        vec![
            SessionConfigSelectOption::new("default", "Default"),
            SessionConfigSelectOption::new("agent-full-access", "Full Access"),
        ],
    )
    .category(SessionConfigOptionCategory::Mode);
    assert_eq!(preferred_permission_config(Some(&[already_applied])), None);
}

#[test]
fn fake_acp_cursor_mode_sets_agent_via_session_config() {
    with_fake_spawn("mode-cursor-agent", &["--cursor-mode"], |dir| {
        let (client, _) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn");
        wait_for_session_text(
            &client,
            "model:session/set_config_option:mode:agent",
            Duration::from_secs(5),
        );
    });
}

#[test]
fn fake_acp_spawn_load_session_advertised_reports_restore_and_pings() {
    for (label, extra_args, advertised) in [
        ("spawn-advertised", &[][..], true),
        ("spawn-no-restore", &["--no-load-session"][..], false),
    ] {
        with_fake_spawn(label, extra_args, |dir| {
            let (mut client, report) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn");
            assert_eq!(report.load_session_advertised, advertised);
            assert_eq!(report.restore_advertised, advertised);
            if advertised {
                let deadline = Instant::now() + Duration::from_millis(300);
                while Instant::now() < deadline {
                    if let Some(AcpClientEvent::SessionUpdate(update)) =
                        client.wait_event(Duration::from_millis(50))
                    {
                        assert!(
                            !session_update_text(&update)
                                .unwrap_or_default()
                                .starts_with("notification:"),
                            "unexpected ACP notification: {update:?}"
                        );
                    }
                }
                client
                    .begin_prompt(&prompt_blocks("ping"))
                    .expect("begin_prompt");
                pump_until_pong_or_prompt_finished(&client, Duration::from_secs(5));
            }
        });
    }
}

#[test]
fn fake_acp_spawn_fails_for_unsupported_protocol_and_invalid_initialize() {
    for (label, extra_args, err_needle) in [
        (
            "unsupported-protocol",
            &["--protocol-v2"][..],
            "protocol version",
        ),
        (
            "invalid-initialize-stderr",
            &["--bad-initialize"][..],
            "agent login required",
        ),
    ] {
        with_fake_spawn(label, extra_args, |dir| {
            let error = match AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None) {
                Ok(_) => panic!("{label} spawn must fail"),
                Err(error) => error,
            };
            assert!(error.to_string().contains(err_needle), "{error}");
        });
    }
}

#[test]
fn fake_acp_malformed_stdout_surfaces_error() {
    with_fake_spawn("malformed-stdout", &["--malformed"], |dir| {
        let (client, _) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn fake ACP");
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if matches!(
                client.wait_event(Duration::from_millis(100)),
                Some(AcpClientEvent::Error(_))
            ) {
                return;
            }
        }
        panic!("malformed ACP stdout was silently ignored");
    });
}

#[test]
fn fake_acp_permission_auto_answer_selects_or_cancels() {
    for (extra_args, expected, reject_invent) in [
        (
            &["--permission"][..],
            "permission:selected:allow-once",
            false,
        ),
        (
            &["--permission-allow-always"][..],
            "permission:selected:allow-always",
            false,
        ),
        (
            &["--permission-reject-only"][..],
            "permission:cancelled:",
            true,
        ),
    ] {
        with_fake_spawn("permission-auto", extra_args, |dir| {
            let (mut client, _) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn fake");
            client
                .begin_prompt(&prompt_blocks("permission"))
                .expect("begin prompt");
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                match client.wait_event(Duration::from_millis(100)) {
                    Some(AcpClientEvent::ClientRequest { method, .. }) => {
                        panic!("auto-answered permission must not surface: {method}");
                    }
                    Some(AcpClientEvent::SessionUpdate(update))
                        if session_update_text(&update) == Some(expected) =>
                    {
                        return;
                    }
                    Some(AcpClientEvent::SessionUpdate(update))
                        if reject_invent
                            && session_update_text(&update)
                                .unwrap_or_default()
                                .starts_with("permission:selected:") =>
                    {
                        panic!("reject-only permission must not invent an allow id");
                    }
                    Some(_) | None => {}
                }
            }
            panic!("standard ACP permission response was not observed");
        });
    }
}

#[test]
fn fake_acp_permission_cancel_ends_turn_after_auto_approve() {
    with_fake_spawn(
        "permission-cancel-turn",
        &["--permission", "--permission-hold"],
        |dir| {
            let (mut client, _) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn fake");
            client
                .begin_prompt(&prompt_blocks("permission"))
                .expect("begin prompt");
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Some(AcpClientEvent::SessionUpdate(update)) =
                    client.wait_event(Duration::from_millis(100))
                {
                    if session_update_text(&update) == Some("permission:selected:allow-once") {
                        break;
                    }
                }
            }
            client.cancel().expect("cancel");
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if matches!(
                    client.wait_event(Duration::from_millis(100)),
                    Some(AcpClientEvent::RequestFinished {
                        method: "session/prompt",
                        ..
                    })
                ) {
                    return;
                }
            }
            panic!("cancel did not end the in-flight turn after auto-approved permission");
        },
    );
}

#[test]
fn fake_acp_rejects_second_prompt_while_first_in_flight() {
    with_fake_spawn("prompt-in-flight", &[], |dir| {
        let (mut client, _report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn fake acp");
        client
            .begin_prompt(&prompt_blocks("first"))
            .expect("first begin_prompt");
        let err = client
            .begin_prompt(&prompt_blocks("second"))
            .expect_err("second prompt must fail");
        assert!(err.contains("prompt already in flight"));
    });
}

#[test]
fn fake_acp_resume_drains_replayed_session_updates() {
    with_fake_spawn("resume-drain", &[], |dir| {
        let (client, first_report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("first spawn");
        assert!(!first_report.resumed);
        let session_id = client.session_id().to_string();
        drop(client);
        let (client2, second_report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(&session_id))
                .expect("resume spawn");
        assert!(second_report.resumed);
        assert_eq!(client2.session_id(), session_id);
        assert!(
            client2.poll_event().is_none(),
            "replayed session/update must be drained after session/load"
        );
    });
}

#[test]
fn issue_1839_shutdown_after_host_exit_does_not_surface_close_error() {
    with_fake_spawn("issue-1839-close-transport", &["--session-close"], |dir| {
        let (mut client, report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn");
        assert!(report.close_advertised);
        client.kill_host_for_test();
        assert_eq!(
            client.shutdown(),
            None,
            "incoming_transport_closed during intentional session/close must not surface to callers"
        );
    });
}

#[test]
fn advertised_shutdown_close_failure_still_surfaces() {
    with_fake_spawn(
        "session-close-fail",
        &["--session-close", "--session-close-fail"],
        |dir| {
            let (mut client, report) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn");
            assert!(report.close_advertised);
            let message = client
                .shutdown()
                .expect("session/close-fail must return an error");
            assert!(
                message.contains("ACP session/close failed"),
                "unexpected message: {message}"
            );
        },
    );
}

#[test]
fn fake_acp_drop_detaches_without_session_close() {
    with_fake_spawn("drop-detach-resume", &["--session-close"], |dir| {
        let marker = dir.join(".fake-acp-session-close-called");
        let (client, first_report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("first spawn");
        assert!(first_report.close_advertised);
        let session_id = client.session_id().to_string();
        drop(client);
        assert!(!marker.exists(), "Drop must detach, not session/close");
        let (client2, second_report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(&session_id))
                .expect("resume spawn");
        assert!(
            second_report.resumed,
            "detached sessions must remain loadable"
        );
        assert_eq!(client2.session_id(), session_id);
    });
}

#[test]
fn fake_acp_resume_falls_back_to_load_after_failed_resume() {
    with_fake_spawn("resume-falls-back-to-load", &[], |dir| {
        let (client, _) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("first spawn");
        let session_id = client.session_id().to_string();
        drop(client);
        with_test_acp_extra_args(&["--resume-fail"], || {
            let (client, report) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(&session_id))
                    .expect("restore spawn");
            assert!(report.resumed, "session/load should follow a failed resume");
            assert_eq!(client.session_id(), session_id);
            assert!(client.poll_event().is_none(), "load replay must be drained");
        });
    });
}

#[test]
fn fake_acp_kill_host_reports_host_exited() {
    with_fake_spawn("host-exited", &[], |dir| {
        let (mut client, _report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn fake acp");
        assert!(!client.host_exited());
        let _pid = client.child_id();
        client.kill_host_for_test();
        assert!(client.host_exited());
    });
}

#[test]
fn fake_acp_elicitation_form_accept_decline_and_cancel() {
    with_fake_spawn("elicitation-form-accept", &["--elicitation-form"], |dir| {
        let (mut client, _) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn fake");
        client
            .begin_prompt(&prompt_blocks("elicitation"))
            .expect("begin prompt");
        let request_id = wait_elicitation(&client, Duration::from_secs(5));
        client
            .respond_elicitation(
                &request_id,
                ElicitationAction::Accept(ElicitationAcceptAction::new().content(
                    std::collections::BTreeMap::from([(
                        "target".to_string(),
                        ElicitationContentValue::String("staging".into()),
                    )]),
                )),
            )
            .expect("accept elicitation");
        pump_elicitation(&client, "elicitation:accept", Duration::from_secs(5));
        wait_prompt_idle(&client, Duration::from_secs(5));
        client
            .begin_prompt(&prompt_blocks("elicitation-2"))
            .expect("second prompt");
        let request_id = wait_elicitation(&client, Duration::from_secs(5));
        client
            .respond_elicitation(&request_id, ElicitationAction::Decline)
            .expect("decline elicitation");
        pump_elicitation(&client, "elicitation:decline", Duration::from_secs(5));
        wait_prompt_idle(&client, Duration::from_secs(5));
        client
            .begin_prompt(&prompt_blocks("elicitation-3"))
            .expect("third prompt");
        let request_id = wait_elicitation(&client, Duration::from_secs(5));
        client
            .respond_elicitation(&request_id, ElicitationAction::Cancel)
            .expect("cancel elicitation");
        pump_elicitation(&client, "elicitation:cancel", Duration::from_secs(5));
    });
}

#[test]
fn fake_acp_elicitation_url_refused_returns_error() {
    with_fake_spawn("elicitation-url-refused", &["--elicitation-url"], |dir| {
        let (mut client, _) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn fake");
        client
            .begin_prompt(&prompt_blocks("elicitation-url"))
            .expect("begin prompt");
        pump_elicitation(&client, "elicitation:error:-32602", Duration::from_secs(5));
    });
}

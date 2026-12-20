use super::client::AcpStdioClient;
use super::client_tests::{
    assert_spawn_never_sees, prompt_blocks, spawn_fake_acp, wait_for_permission_outcome,
    wait_for_session_text, with_fake_spawn,
};
use crate::adapters::delegate_channel;
use agent_client_protocol::v1::schema::SessionConfigOptionValue;
use ajax_core::models::AgentClient;
use std::time::Duration;

#[test]
fn fake_acp_read_only_delegate_permission_by_tool_kind() {
    for (read_only, kind, expected) in [
        (true, "edit", "permission:selected:reject-once"),
        (true, "read", "permission:selected:allow-once"),
        (false, "edit", "permission:selected:allow-once"),
    ] {
        with_fake_spawn(
            "permission-read-only",
            &["--codex-modes", "--permission", "--permission-kind", kind],
            |dir| {
                let (mut client, _) = spawn_fake_acp(dir, read_only);
                client
                    .begin_prompt(&prompt_blocks("permission"))
                    .expect("begin prompt");
                wait_for_permission_outcome(&client, expected, Duration::from_secs(5));
            },
        );
    }
}

#[test]
fn fake_acp_read_only_spawn_fails_when_read_only_mode_not_advertised() {
    with_fake_spawn("read-only-mode-missing", &[], |dir| {
        let policy = super::launch_policy::LaunchPolicy { read_only: true };
        let error = delegate_channel::with_launch_context("repo/task~ro", policy.env(), || {
            match AcpStdioClient::spawn_policy(AgentClient::Cursor, dir, None, None, policy) {
                Ok(_) => panic!("spawn must fail"),
                Err(error) => error,
            }
        });
        assert!(
            error
                .to_string()
                .contains("read-only mode unavailable for delegate child"),
            "{error}"
        );
    });
}

#[test]
fn fake_acp_read_only_spawn_fails_when_set_read_only_mode_refused() {
    with_fake_spawn(
        "read-only-mode-refused",
        &["--codex-modes", "--refuse-set-config"],
        |dir| {
            let policy = super::launch_policy::LaunchPolicy { read_only: true };
            let error = delegate_channel::with_launch_context("repo/task~ro", policy.env(), || {
                match AcpStdioClient::spawn_policy(AgentClient::Cursor, dir, None, None, policy) {
                    Ok(_) => panic!("spawn must fail"),
                    Err(error) => error,
                }
            });
            assert!(
                error
                    .to_string()
                    .contains("read-only mode unavailable for delegate child"),
                "{error}"
            );
        },
    );
}

#[test]
fn fake_acp_read_only_permission_prefers_allow_once_over_allow_always() {
    with_fake_spawn(
        "read-only-allow-once",
        &[
            "--codex-modes",
            "--permission-allow-always",
            "--permission",
            "--permission-kind",
            "read",
        ],
        |dir| {
            let (mut client, _) = spawn_fake_acp(dir, true);
            client
                .begin_prompt(&prompt_blocks("permission"))
                .expect("begin prompt");
            wait_for_permission_outcome(
                &client,
                "permission:selected:allow-once",
                Duration::from_secs(5),
            );
        },
    );
}

#[test]
fn fake_acp_read_only_spawn_skips_full_access_mode_promotion() {
    with_fake_spawn("permission-read-only-mode", &["--codex-modes"], |dir| {
        let (client, _) = spawn_fake_acp(dir, true);
        wait_for_session_text(
            &client,
            "model:session/set_config_option:mode:read-only",
            Duration::from_secs(5),
        );
        assert_spawn_never_sees(
            &client,
            "model:session/set_config_option:mode:agent-full-access",
            Duration::from_secs(1),
        );
    });
    with_fake_spawn("permission-write-mode", &["--codex-modes"], |dir| {
        let (client, _) = spawn_fake_acp(dir, false);
        wait_for_session_text(
            &client,
            "model:session/set_config_option:mode:agent-full-access",
            Duration::from_secs(5),
        );
    });
}

#[test]
fn fake_acp_read_only_refuses_mode_switch() {
    with_fake_spawn("read-only-mode-lock", &["--codex-modes"], |dir| {
        let (client, _) = spawn_fake_acp(dir, true);
        wait_for_session_text(
            &client,
            "model:session/set_config_option:mode:read-only",
            Duration::from_secs(5),
        );
        let outcome = client
            .apply_config_option(
                "mode",
                SessionConfigOptionValue::value_id("agent-full-access"),
            )
            .expect("apply config option");
        assert!(
            outcome
                .error
                .as_deref()
                .is_some_and(|error| error.contains("read-only")),
            "error: {:?}",
            outcome.error
        );
        assert_spawn_never_sees(
            &client,
            "model:session/set_config_option:mode:agent-full-access",
            Duration::from_secs(1),
        );
    });
}

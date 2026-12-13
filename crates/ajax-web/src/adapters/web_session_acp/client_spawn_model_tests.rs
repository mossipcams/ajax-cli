use super::client::{acp_args_for_program, AcpClientEvent, AcpStdioClient};
use super::{with_test_acp_extra_args, with_test_acp_program, LaunchPolicy};
use ajax_core::adapters::cursor_catalog_to_acp_spawn_token;
use ajax_core::models::AgentClient;
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CATALOG_GROK_HIGH: &str = "cursor-grok-4.6-high";
const MAPPED_GROK_HIGH: &str = "grok-4.6[effort=high,fast=false]";

fn fake_acp_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_acp.js")
}

fn session_new_count(dir: &std::path::Path) -> usize {
    std::fs::read_to_string(dir.join(".fake-acp-session-new-count"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

fn scratch_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ajax-web-acp-spawn-tests-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn with_script_spawn<F>(label: &str, extra_args: &[&str], run: F)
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

#[test]
fn bridge_spawn_model_selection_and_in_band_apply() {
    use ajax_core::adapters::{acp_launch_for_agent, AcpModelSelection};

    for agent in [AgentClient::Codex, AgentClient::Claude, AgentClient::Pi] {
        let launch = acp_launch_for_agent(agent).expect("bridge acp launch");
        assert!(
            !launch.model_pins_at_spawn(),
            "{agent:?} must not pin at spawn"
        );
        assert!(
            acp_args_for_program(launch, launch.candidates[0].1, Some("composer-2.5")).is_empty(),
            "{agent:?} argv must stay bare"
        );
        assert_eq!(
            launch.model_selection,
            AcpModelSelection::ConfigOption,
            "{agent:?} selects its model through a config option"
        );
    }
    assert_eq!(
        acp_launch_for_agent(AgentClient::Cursor)
            .expect("cursor")
            .native_program,
        None,
        "cursor's candidates are already its own binary"
    );
    #[allow(clippy::single_element_loop, reason = "more ACP rows")]
    for (agent, program) in [(AgentClient::Codex, "codex")] {
        assert_eq!(
            acp_launch_for_agent(agent).expect("bridge").native_program,
            Some(program),
            "{agent:?} should prefer its own CLI once it advertises acp"
        );
    }
    for agent in [AgentClient::Claude, AgentClient::Pi] {
        assert_eq!(
            acp_launch_for_agent(agent).expect("launch").native_program,
            None,
            "{agent:?} is not an ACP harness, so it has no native ACP program"
        );
    }

    let script = fake_acp_fixture();
    for agent in [AgentClient::Codex, AgentClient::Claude] {
        let dir = scratch_dir(&format!("model-in-band-{agent:?}"));
        with_test_acp_program(&script, || {
            let (_client, report) =
                AcpStdioClient::spawn(agent, &dir, Some("composer-2.5"), None).expect("spawn");
            assert_eq!(report.applied_model, "composer-2.5");
            assert!(
                report.model_apply_error.is_none(),
                "{agent:?} apply error: {:?}",
                report.model_apply_error
            );
        });
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn cursor_applies_in_band_when_model_is_advertised_issue_952() {
    with_script_spawn(
        "model-cursor-in-band-952",
        &["--ignore-spawn-model-once"],
        |dir| {
            let (client, report) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, Some("composer-2.5"), None)
                    .expect("spawn");
            assert_eq!(report.applied_model, "composer-2.5");
            assert!(report.model_apply_error.is_none());
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Some(AcpClientEvent::SessionUpdate(update)) =
                    client.wait_event(Duration::from_millis(100))
                {
                    let text = serde_json::to_string(&update).unwrap();
                    if text.contains("model:session/set_config_option:composer-2.5") {
                        return;
                    }
                }
            }
            panic!("cursor never applied its model in band when advertised");
        },
    );
}

#[test]
fn cursor_spawn_catalog_id_skips_in_band_when_not_advertised_issue_954() {
    with_script_spawn("model-cursor-catalog-954", &["--cursor-models"], |dir| {
        let (client, report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, Some(CATALOG_GROK_HIGH), None)
                .expect("spawn");
        assert!(
            report.model_apply_error.is_none(),
            "catalog id in a different id space must not refuse: {:?}",
            report.model_apply_error
        );
        assert!(
            super::config_options::pin_satisfied(
                report.config_options.as_deref(),
                CATALOG_GROK_HIGH,
                true
            ),
            "applied {:?} must satisfy pin without sending catalog id on wire",
            report.applied_model
        );
        assert_eq!(report.applied_model, MAPPED_GROK_HIGH);
        assert_ne!(report.applied_model, CATALOG_GROK_HIGH);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(AcpClientEvent::SessionUpdate(update)) =
                client.wait_event(Duration::from_millis(100))
            {
                let text = serde_json::to_string(&update).unwrap();
                assert!(
                    !text.contains("model:session/set_config_option:cursor-grok-4.6-high"),
                    "must not send catalog id as handshake value: {text}"
                );
            }
        }
    });
}

fn assert_grok_high_pin_report(
    report: &super::client::SpawnReport,
    pin_check: bool,
    not_applied: &str,
    context: &str,
) {
    assert!(
        report.model_apply_error.is_none(),
        "{context}: {:?}",
        report.model_apply_error
    );
    if pin_check {
        assert!(
            super::config_options::pin_satisfied(
                report.config_options.as_deref(),
                CATALOG_GROK_HIGH,
                true
            ),
            "{context}: applied {:?}",
            report.applied_model
        );
    }
    assert_eq!(report.applied_model, MAPPED_GROK_HIGH);
    assert_ne!(report.applied_model, not_applied);
}

#[test]
fn cursor_catalog_token_unmapped_passes_through_issue_979() {
    let mapped = cursor_catalog_to_acp_spawn_token(CATALOG_GROK_HIGH);
    assert_eq!(mapped, CATALOG_GROK_HIGH);
}

#[test]
fn cursor_grok_high_cli_default_spawn_satisfies_pin_issue_979() {
    with_script_spawn(
        "model-cursor-cli-default-979",
        &["--cli-default-model", "--cursor-models"],
        |dir| {
            let (_client, report) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, Some(CATALOG_GROK_HIGH), None)
                    .expect("spawn");
            assert_grok_high_pin_report(
                &report,
                true,
                "composer-2.5[fast=true]",
                "mapped spawn must satisfy pin",
            );
        },
    );
}

#[test]
fn cursor_grok_high_resume_recovery_keeps_session_issue_979() {
    with_script_spawn(
        "model-cursor-recover-resume-979",
        &["--cli-default-model", "--cursor-models"],
        |dir| {
            let (client, first_report) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("seed spawn");
            assert!(!first_report.resumed);
            let resume_id = client.session_id().to_string();
            drop(client);

            with_test_acp_extra_args(
                &[
                    "--cli-default-model",
                    "--cursor-models",
                    "--ignore-spawn-model",
                ],
                || {
                    let (_client, report) = AcpStdioClient::spawn_with_operator_pin(
                        AgentClient::Cursor,
                        dir,
                        CATALOG_GROK_HIGH,
                        Some(&resume_id),
                        LaunchPolicy::default(),
                    )
                    .expect("spawn");
                    assert!(
                        report.resumed,
                        "the restored session must be kept, not respawned (#1151)"
                    );
                    assert_grok_high_pin_report(
                        &report,
                        false,
                        "composer-2.5[fast=true]",
                        "resume recovery",
                    );
                    assert_eq!(session_new_count(dir), 1);
                },
            );
        },
    );
}

#[test]
fn cursor_grok_high_refused_in_band_recovery_satisfies_pin_issue_979() {
    for (label, extra_args) in [
        (
            "model-cursor-recover-979",
            &[
                "--cli-default-model",
                "--cursor-models",
                "--ignore-spawn-model-once",
                "--refuse-in-band-once",
            ][..],
        ),
        (
            "model-cursor-live-grok-979",
            &[
                "--cursor-models",
                "--cli-default-model",
                "--ignore-spawn-model-once",
                "--refuse-in-band-once",
            ][..],
        ),
    ] {
        with_script_spawn(label, extra_args, |dir| {
            let (_client, report) = AcpStdioClient::spawn_with_operator_pin(
                AgentClient::Cursor,
                dir,
                CATALOG_GROK_HIGH,
                None,
                LaunchPolicy::default(),
            )
            .expect("spawn");
            assert_grok_high_pin_report(&report, true, "composer-2.5", label);
        });
    }
}

#[test]
fn cursor_unadvertised_grok_refuses_pin_issue_997() {
    with_script_spawn(
        "model-cursor-unadvertised-grok-997",
        &[
            "--cursor-live-models",
            "--cli-default-model",
            "--ignore-spawn-model-once",
        ],
        |dir| {
            let (_client, report) = AcpStdioClient::spawn_with_operator_pin(
                AgentClient::Cursor,
                dir,
                CATALOG_GROK_HIGH,
                None,
                LaunchPolicy::default(),
            )
            .expect("spawn");
            assert!(
                report.model_apply_error.is_some(),
                "missing non-Fast advertisement must refuse pin"
            );
            assert_ne!(report.applied_model, "grok-4.6");
        },
    );
}

#[test]
fn codex_bridge_errors_when_grok_pin_not_advertised_issue_954() {
    with_script_spawn("model-bridge-not-advertised-954", &[], |dir| {
        let (_client, report) =
            AcpStdioClient::spawn(AgentClient::Codex, dir, Some(CATALOG_GROK_HIGH), None)
                .expect("spawn");
        assert!(
            report.model_apply_error.is_some(),
            "ConfigOption harness must error when pin is not advertised"
        );
        assert!(report
            .model_apply_error
            .as_deref()
            .is_some_and(|error| error.contains(CATALOG_GROK_HIGH)));
    });
}

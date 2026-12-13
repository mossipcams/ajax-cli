use std::path::Path;

use ajax_core::adapters::HarnessTransport;
use ajax_core::models::AgentClient;

use super::claude_sdk_client::DEFAULT_EFFORT;
use super::claude_sdk_spawn::{spawn_claude_sdk, with_test_claude_sdk_module};
use super::client::{AcpSpawnError, RestoreFailure};
use super::session_client::transport_for;

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn with_fake_sdk<R>(f: impl FnOnce(&Path) -> R) -> R {
    let fake = manifest_dir().join("tests/fixtures/fake_claude_sdk.mjs");
    with_test_claude_sdk_module(&fake, || f(manifest_dir()))
}

fn effort(options: &[super::NeutralConfigOption]) -> String {
    let option = options
        .iter()
        .find(|option| option.id == "effort")
        .expect("effort option must be advertised");
    let super::NeutralConfigKind::Select { current_value, .. } = &option.kind else {
        panic!("effort option must be a select");
    };
    current_value.clone()
}

#[test]
fn missing_sdk_error_names_the_install_command() {
    let dir = manifest_dir();
    let missing = dir.join("tests/fixtures/does-not-exist.mjs");
    match with_test_claude_sdk_module(&missing, || spawn_claude_sdk(dir, "default", None)) {
        Err(AcpSpawnError::Message(text)) => {
            assert!(text.contains("no loadable claude-agent-sdk module"));
            assert!(text.contains("npm install -g @anthropic-ai/claude-agent-sdk"));
        }
        Ok(_) => panic!("expected a spawn error for the missing SDK module"),
        Err(_) => panic!("expected a message spawn error for the missing SDK module"),
    }
}

#[test]
fn spawn_resume_and_default_report() {
    with_fake_sdk(|cwd| {
        let (client, report) = spawn_claude_sdk(cwd, "", None).expect("spawn must succeed");
        assert!(!client.core().session_id().is_empty());
        assert_eq!(report.applied_model, "default");
        assert!(report.restore_advertised);
        assert!(!report.close_advertised);
        assert!(!report.resumed);
        assert!(report.prompt_capabilities.image);
        assert!(report.prompt_capabilities.embedded_context);

        let options = report
            .config_options
            .as_ref()
            .expect("config options must be advertised");
        let ids: Vec<&str> = options.iter().map(|option| option.id.as_str()).collect();
        assert!(ids.contains(&"model"), "model option id: {ids:?}");
        assert!(ids.contains(&"effort"), "effort option id: {ids:?}");

        let (client, report) = spawn_claude_sdk(cwd, "", Some("r-1")).expect("resume must succeed");
        assert!(report.resumed);
        assert_eq!(client.core().session_id(), "r-1");

        match spawn_claude_sdk(cwd, "", Some("missing-1")) {
            Ok(_) => panic!("resuming a nonexistent session must fail"),
            Err(AcpSpawnError::Restore(RestoreFailure::Rejected { session_id, .. })) => {
                assert_eq!(session_id, "missing-1");
            }
            Err(other) => panic!("expected a restore failure, got: {other:?}"),
        }
    });
}

#[test]
fn pin_model_and_effort_combinations() {
    with_fake_sdk(|cwd| {
        let (client, report) = spawn_claude_sdk(cwd, "haiku|effort=high", None).expect("spawn");
        assert_eq!(report.applied_model, "haiku");
        assert_eq!(client.applied_model(), "haiku");
        assert!(report.model_apply_error.is_none());
        assert_eq!(
            effort(&report.config_options.expect("config options")),
            "high"
        );

        let report = spawn_claude_sdk(cwd, "nope|effort=low", None)
            .expect("a pin error must not fail the spawn")
            .1;
        let err = report
            .model_apply_error
            .expect("unknown model must be reported");
        assert!(err.contains("unknown model"), "error text: {err}");
        assert_eq!(report.applied_model, "default");
        assert_eq!(
            effort(&report.config_options.expect("config options")),
            "low"
        );

        for pin in ["default", ""] {
            let report = spawn_claude_sdk(cwd, pin, None).expect("spawn").1;
            assert!(
                report.model_apply_error.is_none(),
                "pin {pin:?} must not report an error"
            );
        }

        let (client, report) =
            spawn_claude_sdk(cwd, "haiku|thought_level=low", None).expect("spawn");
        assert_eq!(report.applied_model, "haiku");
        assert_eq!(client.applied_model(), "haiku");
        assert!(report.model_apply_error.is_none());
        assert_eq!(
            effort(&report.config_options.expect("config options")),
            DEFAULT_EFFORT
        );
    });
}

#[test]
fn uses_claude_sdk_gating() {
    assert!(transport_for(AgentClient::Claude) != HarnessTransport::ClaudeSdk);
    with_fake_sdk(|_cwd| {
        assert!(transport_for(AgentClient::Claude) == HarnessTransport::ClaudeSdk);
        assert!(transport_for(AgentClient::Cursor) != HarnessTransport::ClaudeSdk);
        assert!(transport_for(AgentClient::Codex) != HarnessTransport::ClaudeSdk);
        assert!(transport_for(AgentClient::Pi) != HarnessTransport::ClaudeSdk);
    });
}

#[test]
fn sdk_module_resolves_from_npm_root_fixtures() {
    let roots = manifest_dir().join("tests/fixtures/npm_roots");
    for (name, expected) in [
        (
            "direct",
            Some(
                roots
                    .join("direct")
                    .join("@anthropic-ai")
                    .join("claude-agent-sdk")
                    .join("sdk.mjs"),
            ),
        ),
        (
            "nested_only",
            Some(
                roots
                    .join("nested_only")
                    .join("@agentclientprotocol")
                    .join("claude-agent-acp")
                    .join("node_modules")
                    .join("@anthropic-ai")
                    .join("claude-agent-sdk")
                    .join("sdk.mjs"),
            ),
        ),
        (
            "both",
            Some(
                roots
                    .join("both")
                    .join("@anthropic-ai")
                    .join("claude-agent-sdk")
                    .join("sdk.mjs"),
            ),
        ),
        ("empty", None),
    ] {
        let root = roots.join(name);
        assert_eq!(
            super::claude_sdk_spawn::sdk_module_from_npm_root(&root).as_deref(),
            expected.as_deref(),
            "fixture {name}"
        );
    }
}

#[test]
fn respawn_from_persisted_default_effort_pin_issue_1815() {
    with_fake_sdk(|cwd| {
        let (client, report) = spawn_claude_sdk(cwd, "default|effort=xhigh", None).expect("spawn");
        assert!(
            report.model_apply_error.is_none(),
            "{:?}",
            report.model_apply_error
        );
        assert_eq!(client.applied_model(), "default");
        assert_eq!(
            effort(&report.config_options.expect("config options")),
            "xhigh",
            "issue #1815: the persisted effort must be re-applied on respawn"
        );
    });
}

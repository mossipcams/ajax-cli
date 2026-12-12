use std::path::Path;

use super::catalog::read_agent_model_catalog;
use super::claude_sdk_spawn::with_test_claude_sdk_module;
use super::session_client::transport_for;
use ajax_core::adapters::HarnessTransport;
use ajax_core::models::AgentClient;

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn claude_sdk_catalog_paths() {
    for (fixture, expect_populated) in [
        (
            manifest_dir().join("tests/fixtures/fake_claude_sdk.mjs"),
            true,
        ),
        (
            manifest_dir().join("tests/fixtures/definitely_not_a_claude_sdk.mjs"),
            false,
        ),
    ] {
        with_test_claude_sdk_module(&fixture, || {
            let catalog = read_agent_model_catalog(AgentClient::Claude, manifest_dir());
            if expect_populated {
                assert!(catalog
                    .models
                    .contains(&("default".to_string(), "Default".to_string())));
                assert!(catalog
                    .models
                    .contains(&("haiku".to_string(), "Haiku".to_string())));
                assert_eq!(catalog.default_model.as_deref(), Some("default"));
                let reasoning = catalog
                    .reasoning
                    .as_ref()
                    .unwrap_or_else(|| panic!("expected reasoning"));
                assert_eq!(reasoning.id, "effort");
                assert_eq!(reasoning.options.len(), 5);
                assert_eq!(
                    reasoning
                        .options
                        .iter()
                        .map(|(value, _)| value.as_str())
                        .collect::<Vec<_>>(),
                    vec!["low", "medium", "high", "xhigh", "max"]
                );
                assert_eq!(
                    reasoning.current.as_deref(),
                    Some("high"),
                    "initial Claude effort is sent at init (issue #1813)"
                );
            } else {
                assert!(catalog.models.is_empty());
                assert!(catalog.default_model.is_none());
                assert!(catalog.reasoning.is_none());
            }
        });
    }
    assert!(
        transport_for(AgentClient::Claude) != HarnessTransport::ClaudeSdk,
        "the test build only takes the SDK path inside with_test_claude_sdk_module"
    );
}

use std::path::{Path, PathBuf};

use super::catalog::read_agent_model_catalog;
use super::session_client::{transport_for, with_test_pi_program};
use ajax_core::adapters::HarnessTransport;
use ajax_core::models::AgentClient;

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_pi_rpc.js")
}

fn worktree_path() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn neutral_select(
    id: &str,
    name: &str,
    category: super::NeutralConfigCategory,
    current: &str,
    choices: &[(&str, &str)],
) -> super::NeutralConfigOption {
    super::NeutralConfigOption {
        id: id.to_string(),
        name: name.to_string(),
        description: None,
        category: Some(category),
        kind: super::NeutralConfigKind::Select {
            current_value: current.to_string(),
            choices: choices
                .iter()
                .map(|(value, label)| super::NeutralConfigChoice {
                    value: value.to_string(),
                    name: label.to_string(),
                    description: None,
                })
                .collect(),
        },
    }
}

#[test]
fn pi_rpc_catalog_and_transport_paths() {
    for (program, expect_model) in [
        (fixture_path(), Some("fake-provider/fake-model")),
        (
            PathBuf::from("/nonexistent/fake-pi-rpc"),
            None as Option<&str>,
        ),
    ] {
        with_test_pi_program(&program, &[], || {
            let catalog = read_agent_model_catalog(AgentClient::Pi, worktree_path());
            if let Some(model) = expect_model {
                assert!(catalog
                    .models
                    .contains(&(model.to_string(), "Fake Model".to_string(),)));
                assert_eq!(catalog.default_model.as_deref(), Some(model));
                let reasoning = catalog
                    .reasoning
                    .as_ref()
                    .unwrap_or_else(|| panic!("expected reasoning"));
                assert_eq!(reasoning.id, "thought_level");
                assert_eq!(reasoning.options.len(), 4);
                assert_eq!(reasoning.current.as_deref(), Some("medium"));
            } else {
                assert!(catalog.models.is_empty());
                assert!(catalog.default_model.is_none());
                assert!(catalog.reasoning.is_none());
            }
            assert!(transport_for(AgentClient::Pi) == HarnessTransport::PiRpc);
            for other in [AgentClient::Cursor, AgentClient::Codex, AgentClient::Claude] {
                assert!(transport_for(other) != HarnessTransport::PiRpc);
            }
        });
    }
}

#[test]
fn native_catalog_matches_the_acp_parser() {
    let neutral = vec![
        neutral_select(
            "model",
            "Model",
            super::NeutralConfigCategory::Model,
            "p/a",
            &[("p/a", "A"), ("p/b", "B")],
        ),
        neutral_select(
            "thought_level",
            "Thinking",
            super::NeutralConfigCategory::ThoughtLevel,
            "high",
            &[("low", "Low"), ("high", "High")],
        ),
    ];

    assert_eq!(
        super::catalog::catalog_from_neutral(&neutral),
        super::catalog::parse_session_new_catalog(&serde_json::json!({
            "configOptions": serde_json::to_value(super::acp_options(&neutral)).unwrap()
        }))
    );
    let catalog = super::catalog::catalog_from_neutral(&neutral);
    assert_eq!(
        catalog.models,
        vec![
            ("p/a".to_string(), "A".to_string()),
            ("p/b".to_string(), "B".to_string())
        ]
    );
    assert_eq!(catalog.default_model.as_deref(), Some("p/a"));
    assert_eq!(
        catalog.reasoning.as_ref().unwrap().current.as_deref(),
        Some("high")
    );

    let catalog = super::catalog::catalog_from_neutral(std::slice::from_ref(&neutral[1]));
    assert!(catalog.models.is_empty());
    assert!(catalog.default_model.is_none());
    assert!(catalog.reasoning.is_some());
}

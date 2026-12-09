use crate::adapters::web_session_acp::{
    with_test_acp_extra_args, with_test_acp_program, SessionConfigValue,
};
use crate::adapters::web_session_store;
use crate::slices::web_session::test_support::{self, fake_acp_fixture, scratch_dir};
use crate::slices::web_session::SessionServerEvent;
use ajax_core::models::AgentClient;

const PARAMETERIZED: &[&str] = &["--cursor-parameterized-models"];
const REFUSED: &[&str] = &["--cursor-parameterized-models", "--model-refuse"];

fn apply_model_change(label: &str, extra_args: &[&str]) -> (bool, Vec<SessionServerEvent>) {
    let dir = scratch_dir(label);
    let handle = "web/model-change-usage";
    let directory = test_support::BlockingSessionDirectory::new(dir.clone());
    let applied = with_test_acp_program(&fake_acp_fixture(), || {
        with_test_acp_extra_args(extra_args, || {
            directory
                .acquire(handle, &dir, "auto", AgentClient::Cursor)
                .expect("acquire");
            let select = SessionConfigValue::Select("grok-4.6".to_string());
            directory
                .apply_config_option(handle, "model", select)
                .is_ok()
        })
    });
    let stored = web_session_store::load::<SessionServerEvent>(&dir, handle);
    drop(directory);
    std::fs::remove_dir_all(dir).unwrap();
    (applied, stored.events)
}

#[test]
fn applied_and_refused_model_changes_differ_in_outcome_and_usage_reset() {
    for (label, extra_args, applied, expected_reset) in [
        ("model-change-usage-ok", PARAMETERIZED, true, true),
        ("model-change-usage-refused", REFUSED, false, false),
    ] {
        let (result, events) = apply_model_change(label, extra_args);
        let reset = events.contains(&SessionServerEvent::UsageReset);
        assert_eq!(result, applied, "{label}");
        assert_eq!(reset, expected_reset, "{label}");
    }
}

#[test]
fn unconfirmed_model_change_appends_error_and_keeps_persisted_model_1547() {
    let dir = scratch_dir("model-change-unconfirmed");
    let handle = "web/model-change-unconfirmed";
    let directory = test_support::BlockingSessionDirectory::new(dir.clone());
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/web_session/model_dependent_acp.cjs");
    let applied = with_test_acp_program(&fixture, || {
        with_test_acp_extra_args(&["--sticky-model"], || {
            directory
                .acquire(handle, &dir, "gpt-6-astra", AgentClient::Codex)
                .expect("acquire");
            let select = SessionConfigValue::Select("gpt-5.6-sol".to_string());
            directory
                .apply_config_option(handle, "model", select)
                .is_ok()
        })
    });
    let stored = web_session_store::load::<SessionServerEvent>(&dir, handle);
    drop(directory);
    std::fs::remove_dir_all(dir).unwrap();

    assert!(!applied, "unconfirmed model change must fail");
    assert_eq!(stored.model, "gpt-6-astra");
    assert!(!stored.events.contains(&SessionServerEvent::UsageReset));
    assert!(stored.events.iter().any(|event| matches!(
        event,
        SessionServerEvent::Error { message }
            if message == "session model gpt-5.6-sol was refused — harness is running gpt-6-astra"
    )));
}

use super::apply_model::read_applied_model;
use super::is_unspecified_model;
use agent_client_protocol::v1::schema::{
    NewSessionResponse, SessionConfigOption, SessionConfigSelectOption,
};
use serde_json::json;

fn model_dependent_fixture() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/web_session/model_dependent_acp.cjs")
}

#[test]
fn read_applied_model_sources_and_sentinels() {
    let options = vec![SessionConfigOption::select(
        "model",
        "Model",
        "composer-2.5",
        vec![SessionConfigSelectOption::new("composer-2.5", "Composer")],
    )];
    assert_eq!(
        read_applied_model(&json!({ "sessionId": "s1" }), Some(&options)),
        "composer-2.5"
    );
    assert_eq!(
        read_applied_model(
            &json!({
                "sessionId": "s1",
                "models": {
                    "currentModelId": "gpt-5.6-sol[medium]",
                    "availableModels": [
                        { "modelId": "gpt-5.6-sol[medium]", "name": "GPT-5.6-Sol (medium)" }
                    ]
                }
            }),
            None
        ),
        "gpt-5.6-sol[medium]"
    );
    for (model, unspecified) in [
        (None, true),
        (Some(""), true),
        (Some("auto"), true),
        (Some("default"), true),
        (Some("composer-2.5"), false),
    ] {
        assert_eq!(is_unspecified_model(model), unspecified);
    }
    let resp =
        NewSessionResponse::new("fake-sess-1").config_options(vec![SessionConfigOption::select(
            "model",
            "Model",
            "harness-default",
            vec![SessionConfigSelectOption::new("harness-default", "Default")],
        )]);
    assert_eq!(
        serde_json::to_value(&resp)
            .expect("json")
            .pointer("/configOptions/0/type")
            .and_then(|v| v.as_str()),
        Some("select")
    );
}

#[test]
fn operator_pin_satisfied_matches_thinking_bracket_issue_1013() {
    use super::apply_model::operator_pin_satisfied;

    assert!(operator_pin_satisfied(
        "claude-opus-5-thinking-medium",
        "claude-opus-5[thinking=true,effort=medium,fast=false]",
        true,
    ));
}

#[test]
fn applied_model_prefers_handshake_evidence_over_desired_pin_issue_952() {
    let options = vec![SessionConfigOption::select(
        "model",
        "Model",
        "harness-default",
        vec![
            SessionConfigSelectOption::new("harness-default", "Default"),
            SessionConfigSelectOption::new("composer-2.5", "Composer"),
        ],
    )];
    let handshake = json!({ "sessionId": "s1" });
    assert_eq!(
        read_applied_model(&handshake, Some(&options)),
        "harness-default"
    );
    assert_ne!(
        read_applied_model(&handshake, Some(&options)),
        "composer-2.5"
    );
}

fn with_model_dependent_session(
    pin: &str,
    resume: Option<&str>,
    check: impl FnOnce(super::SpawnReport, &[serde_json::Value]),
) {
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
        time::SystemTime,
    };

    static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "ajax-model-dependent-{}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT_DIR.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    let (client, report) = super::with_test_acp_program(&model_dependent_fixture(), || {
        super::AcpStdioClient::spawn(
            ajax_core::models::AgentClient::Codex,
            &dir,
            Some(pin),
            resume,
        )
        .expect("fake ACP spawn")
    });
    let requests: Vec<_> = fs::read_to_string(dir.join("model-dependent-requests.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    drop(client);
    fs::remove_dir_all(dir).unwrap();
    check(report, &requests);
}

fn applied_controls(
    requests: &[serde_json::Value],
) -> Vec<(&serde_json::Value, &serde_json::Value)> {
    requests
        .iter()
        .filter(|request| request["method"] == "session/set_config_option")
        .map(|request| (&request["params"]["configId"], &request["params"]["value"]))
        .collect()
}

#[test]
fn model_dependent_apply_cases_issue_1145() {
    for (resume, handshake) in [
        (None, "session/new"),
        (Some("existing"), "session/resume"),
        (Some("load-only"), "session/load"),
    ] {
        for effort in ["low", "high", "max"] {
            let pin = format!("gpt-5.6-sol|reasoning_effort={effort}|fast-mode=false");
            with_model_dependent_session(&pin, resume, |report, requests| {
                assert!(
                    report.model_apply_error.is_none(),
                    "{handshake}: {:?}",
                    report.model_apply_error
                );
                assert_eq!(report.applied_model, "gpt-5.6-sol");
                assert_eq!(report.resumed, resume.is_some());
                assert!(requests
                    .iter()
                    .any(|request| request["method"] == handshake));
                assert_eq!(
                    applied_controls(requests),
                    vec![
                        (&json!("model"), &json!("gpt-5.6-sol")),
                        (&json!("reasoning_effort"), &json!(effort)),
                        (&json!("fast-mode"), &json!(false)),
                    ]
                );
                assert_eq!(
                    super::applied_model_id_for_persist(report.config_options.as_deref().unwrap())
                        .unwrap(),
                    pin
                );
            });
        }
    }
    for setting in ["reasoning_effort=unsupported", "unknown=high"] {
        let pin = format!("gpt-5.6-sol|{setting}");
        with_model_dependent_session(&pin, None, |report, requests| {
            assert!(report
                .model_apply_error
                .as_deref()
                .is_some_and(|error| error.contains("did not advertise")));
            assert_eq!(report.applied_model, "gpt-5.6-sol");
            assert_eq!(
                read_applied_model(&json!({}), report.config_options.as_deref()),
                "gpt-5.6-sol"
            );
            assert_eq!(
                applied_controls(requests).len(),
                1,
                "unsupported settings must never be sent"
            );
            assert_eq!(
                requests
                    .iter()
                    .find(|request| request["method"] == "session/set_config_option")
                    .expect("model apply")["params"]["configId"],
                "model"
            );
        });
    }
}

fn spawn_sticky_codex(
    dir_label: &str,
    pin: Option<&str>,
) -> (
    super::AcpStdioClient,
    super::SpawnReport,
    std::path::PathBuf,
) {
    use std::fs;

    let dir = std::env::temp_dir().join(format!("ajax-{dir_label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (client, report) = super::with_test_acp_extra_args(&["--sticky-model"], || {
        super::with_test_acp_program(&model_dependent_fixture(), || {
            super::AcpStdioClient::spawn(ajax_core::models::AgentClient::Codex, &dir, pin, None)
                .expect("fake ACP spawn")
        })
    });
    (client, report, dir)
}

#[test]
fn sticky_model_refusal_cases_1547() {
    use agent_client_protocol::v1::schema::SessionConfigOptionValue;
    use std::fs;

    let (client, _report, dir) = spawn_sticky_codex("sticky-model", Some("gpt-6-astra"));
    let outcome = client
        .apply_config_option("model", SessionConfigOptionValue::value_id("gpt-5.6-sol"))
        .expect("apply config option");
    drop(client);
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(outcome.applied_model, "gpt-6-astra");
    assert_eq!(
        outcome.error.as_deref(),
        Some("session model gpt-5.6-sol was refused — harness is running gpt-6-astra")
    );

    let (client, report, dir) = spawn_sticky_codex(
        "sticky-spawn-pin",
        Some("gpt-5.6-sol|reasoning_effort=high"),
    );
    drop(client);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        report.model_apply_error.as_deref(),
        Some("session model gpt-5.6-sol|reasoning_effort=high was refused — harness is running gpt-6-astra")
    );
}

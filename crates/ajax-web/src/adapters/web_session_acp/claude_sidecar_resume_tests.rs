use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use super::claude_sdk_client::ClaudeSdkClient;
use super::claude_sidecar_tests::sidecar_harness::{events, subtype, Sidecar, STEP_TIMEOUT};

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn sidecar_path() -> PathBuf {
    manifest_dir().join("sidecar/claude_sdk_sidecar.mjs")
}

fn fixture(name: &str) -> PathBuf {
    manifest_dir().join("tests/fixtures").join(name)
}

fn legacy_sidecar() -> Sidecar {
    let manifest = manifest_dir();
    let args = [
        sidecar_path().to_string_lossy().into_owned(),
        "--sdk-module".to_owned(),
        fixture("fake_claude_sdk_legacy.mjs")
            .to_string_lossy()
            .into_owned(),
    ];
    let process = super::jsonl_process::JsonlProcess::spawn(Path::new("node"), &args, manifest)
        .unwrap_or_else(|error| panic!("legacy sidecar must spawn: {error}"));
    Sidecar {
        process,
        records: Vec::new(),
    }
}

#[test]
fn init_with_resume_preserves_session_id() {
    let mut sidecar = Sidecar::spawn();
    let response = sidecar.init_fields(json!({
        "cwd": env!("CARGO_MANIFEST_DIR"),
        "resume": "r-1",
    }));
    assert_eq!(response.get("success"), Some(&Value::Bool(true)));
    assert_eq!(
        response
            .get("data")
            .and_then(|data| data.get("sessionId"))
            .and_then(Value::as_str),
        Some("r-1")
    );
    assert_eq!(
        sidecar
            .ask("prompt", json!({ "message": "hello" }))
            .get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("system init", |records| {
        events(records, "system").any(|record| subtype(record) == "init")
    });
    let system = events(&sidecar.records, "system")
        .find(|record| subtype(record) == "init")
        .expect("system init");
    assert_eq!(
        system.get("session_id").and_then(Value::as_str),
        Some("r-1")
    );
}

#[test]
fn resume_init_outcomes() {
    let mut sidecar = Sidecar::spawn();
    let boom = sidecar.init_fields(json!({
        "cwd": env!("CARGO_MANIFEST_DIR"),
        "resume": "boom-1",
    }));
    assert_eq!(boom.get("success"), Some(&Value::Bool(true)), "{boom}");
    assert_eq!(
        boom.get("data")
            .and_then(|data| data.get("sessionId"))
            .and_then(Value::as_str),
        Some("boom-1")
    );

    let mut legacy = legacy_sidecar();
    let legacy_resp = legacy.init_fields(json!({
        "cwd": env!("CARGO_MANIFEST_DIR"),
        "resume": "missing-1",
    }));
    assert_eq!(
        legacy_resp.get("success"),
        Some(&Value::Bool(true)),
        "{legacy_resp}"
    );
}

#[test]
fn resume_missing_session_fails_closed_and_sidecar_stays_usable() {
    let mut sidecar = Sidecar::spawn();
    let response = sidecar.init_fields(json!({
        "cwd": env!("CARGO_MANIFEST_DIR"),
        "resume": "missing-1",
    }));
    assert_eq!(
        response.get("success"),
        Some(&Value::Bool(false)),
        "{response}"
    );
    let error = response
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(error.contains("session not found"), "error: {error}");

    let followup = sidecar.init();
    assert_eq!(
        followup.get("success"),
        Some(&Value::Bool(true)),
        "{followup}"
    );
    assert!(
        followup
            .get("data")
            .and_then(|data| data.get("sessionId"))
            .and_then(Value::as_str)
            .is_some(),
        "expected a fresh sessionId in {followup}"
    );
}

#[test]
fn client_resume_missing_session_fails_and_known_session_succeeds() {
    let args = vec![
        sidecar_path().to_string_lossy().into_owned(),
        "--sdk-module".to_owned(),
        fixture("fake_claude_sdk.mjs")
            .to_string_lossy()
            .into_owned(),
    ];
    let missing = ClaudeSdkClient::spawn(
        Path::new("node"),
        &args,
        manifest_dir(),
        None,
        Some("missing-1"),
        STEP_TIMEOUT,
    );
    let error = match missing {
        Err(error) => error,
        Ok(_) => panic!("expected an init failure for a missing session"),
    };
    assert!(
        error.contains("session not found"),
        "spawn error must mention the missing session"
    );
    let known = ClaudeSdkClient::spawn(
        Path::new("node"),
        &args,
        manifest_dir(),
        None,
        Some("r-1"),
        STEP_TIMEOUT,
    )
    .unwrap_or_else(|_| panic!("claude sdk client must spawn against the fake fixture"));
    assert_eq!(known.core().session_id(), "r-1");
}

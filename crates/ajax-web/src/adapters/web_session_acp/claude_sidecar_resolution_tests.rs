use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::jsonl_process::{JsonlProcess, JsonlRecord};

const STEP_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn sidecar_module() -> PathBuf {
    manifest_dir().join("sidecar/claude_sdk_sidecar.mjs")
}

fn spawn_sidecar(extra_sdk: Option<&Path>) -> JsonlProcess {
    let mut args = vec![sidecar_module().to_string_lossy().into_owned()];
    if let Some(module) = extra_sdk {
        args.push("--sdk-module".to_string());
        args.push(module.to_string_lossy().into_owned());
    }
    JsonlProcess::spawn(Path::new("node"), &args, manifest_dir())
        .expect("claude sdk sidecar must spawn (is node installed?)")
}

fn init_response(process: &mut JsonlProcess, cwd: &Path) -> Value {
    let id = process
        .send("init", json!({ "cwd": cwd.to_string_lossy() }))
        .unwrap_or_else(|error| panic!("send init: {error}"));

    let deadline = Instant::now() + STEP_TIMEOUT;
    loop {
        match process.try_recv() {
            Ok(JsonlRecord::Record(value))
                if value.get("id").and_then(Value::as_str) == Some(id.as_str())
                    && value["type"] == "response" =>
            {
                return value;
            }
            Ok(JsonlRecord::Error(text)) => {
                panic!("sidecar protocol error while waiting for init: {text}")
            }
            Ok(JsonlRecord::Exited) => {
                panic!(
                    "sidecar exited before answering init; stderr: {}",
                    process.stderr_tail()
                )
            }
            Ok(JsonlRecord::Record(_)) => {}
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                panic!(
                    "record stream ended before init response; stderr: {}",
                    process.stderr_tail()
                )
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for init; stderr: {}",
            process.stderr_tail()
        );
        sleep(POLL_INTERVAL);
    }
}

#[test]
fn sdk_module_init_outcomes() {
    let fake = manifest_dir().join("tests/fixtures/fake_claude_sdk.mjs");
    for (extra, expect_success) in [(None, false), (Some(fake.as_path()), true)] {
        let mut process = spawn_sidecar(extra);
        let response = init_response(&mut process, manifest_dir());
        assert_eq!(
            response["success"], expect_success,
            "init outcome: {response}"
        );
        if !expect_success {
            let error = response["error"].as_str().unwrap_or_default();
            assert!(
                error.contains("--sdk-module"),
                "error must name the missing flag: {error}"
            );
            for forbidden in ["package import", "npm root", "claude-agent-acp"] {
                assert!(
                    !error.contains(forbidden),
                    "unexpected fallback `{forbidden}` in error: {error}"
                );
            }
        }
    }
}

#[test]
fn sidecar_source_has_no_sdk_resolution_machinery() {
    let source = include_str!("../../../sidecar/claude_sdk_sidecar.mjs");
    let exec_file_sync = concat!("execFile", "Sync");
    let npm = concat!("n", "pm");
    let package_import_prefix = concat!("import(", "\"@", "anthropic-", "ai");
    assert!(
        !source.contains(exec_file_sync),
        "sidecar must not shell out for a module root"
    );
    assert!(
        !source.contains(npm),
        "sidecar must never consult an npm root"
    );
    assert!(
        !source.contains(package_import_prefix),
        "sidecar must not import the SDK by bare package name"
    );
}

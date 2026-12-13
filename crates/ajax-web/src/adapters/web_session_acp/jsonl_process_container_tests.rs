use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::jsonl_process::{JsonlProcess, JsonlRecord};
use super::jsonl_process_group_tests::pid_alive;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_docker.mjs")
}

fn container_name() -> String {
    format!(
        "ajax-container-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos())
    )
}

fn state_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("ajax-fake-docker-{name}"))
}

fn run_args(name: &str) -> Vec<String> {
    [
        "run",
        "--rm",
        "-i",
        "--init",
        "--name",
        name,
        "ajax-sandbox:test",
        "node",
    ]
    .iter()
    .map(|arg| (*arg).to_string())
    .collect()
}

fn started_container(process: &JsonlProcess) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match process.try_recv() {
            Ok(JsonlRecord::Record(value)) => {
                if let Some(Value::Number(pid)) = value.get("container") {
                    if let Some(pid) = pid.as_u64() {
                        return pid;
                    }
                }
            }
            Ok(JsonlRecord::Exited) => panic!("docker client exited before starting a container"),
            Ok(_) => {}
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => panic!("docker client closed stdout"),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for the fake container pid record");
}

fn kill(pid: u64) {
    let _ = Command::new("kill")
        .args(["-9", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[test]
fn dropping_the_sandbox_client_reaps_its_container() {
    let docker = fixture();
    let name = container_name();
    let args = run_args(&name);
    let process = crate::adapters::program::with_test_sandbox(false, || {
        JsonlProcess::spawn(&docker, &args, Path::new("/"))
    })
    .expect("spawn fake docker");

    let container = started_container(&process);
    assert!(
        pid_alive(container),
        "fake container {container} must be running before the drop"
    );
    drop(process);

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && pid_alive(container) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let gone = !pid_alive(container);
    if !gone {
        kill(container);
    }
    let dir = state_dir(&name);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        gone,
        "container {container} survived dropping JsonlProcess: the docker client must be reaped with docker rm -f"
    );
}

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::adapters::program::{probe_dir, sandbox_on, sandboxed_program};

use super::cursor_sdk_spawn::{cursor_login_launch, CONTAINER_SDK_MODULE, LOGIN_SOURCE};
use super::jsonl_process::{JsonlProcess, JsonlRecord};
use super::rpc_handshake::sidecar_launch_args;

const GLOBAL_TIMEOUT: Duration = Duration::from_secs(300);
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum CursorLoginPhase {
    Idle,
    Waiting {
        url: String,
    },
    Verifying,
    Succeeded {
        email: Option<String>,
        #[serde(rename = "expiresAtMs")]
        expires_at_ms: Option<u64>,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorCredentialStatus {
    pub present: bool,
    pub valid: Option<bool>,
    pub email: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub error: Option<String>,
}

struct Inner {
    phase: CursorLoginPhase,
    flow_id: u64,
    cancel_flag: Arc<AtomicBool>,
}

pub struct CursorLogin {
    store_path: Option<PathBuf>,
    timeout: Duration,
    state: Arc<Mutex<Inner>>,
}

impl CursorLogin {
    pub fn new(store_path: Option<PathBuf>, timeout: Duration) -> Self {
        Self {
            store_path,
            timeout,
            state: Arc::new(Mutex::new(Inner {
                phase: CursorLoginPhase::Idle,
                flow_id: 0,
                cancel_flag: Arc::new(AtomicBool::new(false)),
            })),
        }
    }

    pub fn global() -> &'static CursorLogin {
        static GLOBAL: OnceLock<CursorLogin> = OnceLock::new();
        GLOBAL.get_or_init(|| Self::new(None, GLOBAL_TIMEOUT))
    }

    pub fn phase(&self) -> CursorLoginPhase {
        self.lock().phase.clone()
    }

    pub fn start(&self) -> CursorLoginPhase {
        let mut state = self.lock();
        if in_flight(&state.phase) {
            return state.phase.clone();
        }
        state.flow_id += 1;
        state.cancel_flag = Arc::new(AtomicBool::new(false));
        let (flow, cancel_flag) = (state.flow_id, Arc::clone(&state.cancel_flag));
        drop(state);

        let process = match self.spawn_sidecar("login") {
            Ok(process) => process,
            Err(error) => return self.fail_flow(flow, error),
        };

        watch_sidecar(&self.state, flow, cancel_flag, process, self.timeout);
        self.phase()
    }

    pub fn cancel(&self) -> CursorLoginPhase {
        let state = self.lock();
        if in_flight(&state.phase) {
            state.cancel_flag.store(true, Ordering::Relaxed);
        }
        drop(state);
        self.phase()
    }

    pub fn status(&self) -> Result<CursorCredentialStatus, String> {
        let process = self.spawn_sidecar("status")?;
        let deadline = Instant::now() + STATUS_TIMEOUT;
        loop {
            match process.try_recv() {
                Ok(JsonlRecord::Record(value)) => {
                    if value.get("type").and_then(Value::as_str) == Some("status") {
                        return Ok(status_from_value(&value));
                    }
                }
                Ok(JsonlRecord::Error(text)) => {
                    return Err(format!("cursor status emitted non-JSON line: {text}"));
                }
                Ok(JsonlRecord::Exited) => {
                    return Err("cursor status exited before reporting".to_string());
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if Instant::now() >= deadline {
                        let ms = STATUS_TIMEOUT.as_millis();
                        return Err(format!("cursor status timed out after {ms} ms"));
                    }
                    std::thread::sleep(POLL_INTERVAL);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("cursor status channel closed".to_string());
                }
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.state.lock().expect("login state lock poisoned")
    }

    fn spawn_sidecar(&self, mode: &str) -> Result<JsonlProcess, String> {
        let (program, args, cwd) = sidecar_launch(mode, self.store_path.as_deref())?;
        JsonlProcess::spawn_unsandboxed(&program, &args, &cwd)
            .map_err(|error| format!("cursor {mode} spawn failed: {error}"))
    }

    fn fail_flow(&self, flow: u64, message: String) -> CursorLoginPhase {
        let mut state = self.lock();
        if state.flow_id == flow {
            state.phase = CursorLoginPhase::Failed { message };
        }
        drop(state);
        self.phase()
    }
}

fn sidecar_launch(
    mode: &str,
    store_path: Option<&Path>,
) -> Result<(PathBuf, Vec<String>, PathBuf), String> {
    if !sandbox_on() {
        let (program, args) =
            cursor_login_launch(mode, store_path).map_err(|error| error.to_string())?;
        return Ok((program, args, std::env::temp_dir()));
    }
    let mut args = sidecar_launch_args(LOGIN_SOURCE, Some(CONTAINER_SDK_MODULE));
    args.extend(["--mode".to_string(), mode.to_string()]);
    if let Some(path) = store_path {
        args.extend([
            "--store-path".to_string(),
            path.to_string_lossy().into_owned(),
        ]);
    }
    let cwd = probe_dir().map_err(|error| error.to_string())?;
    let (program, args) = sandboxed_program(Path::new("node"), &args, &cwd, &[])
        .map_err(|error| error.to_string())?;
    Ok((program, args, cwd))
}

fn in_flight(phase: &CursorLoginPhase) -> bool {
    matches!(
        phase,
        CursorLoginPhase::Waiting { .. } | CursorLoginPhase::Verifying
    )
}

fn apply_phase(state: &Mutex<Inner>, flow: u64, next: CursorLoginPhase) {
    let mut guard = state.lock().expect("login state lock poisoned");
    let terminal = matches!(
        guard.phase,
        CursorLoginPhase::Succeeded { .. } | CursorLoginPhase::Failed { .. }
    );
    if guard.flow_id == flow && !terminal {
        guard.phase = next;
    }
}

fn watch_sidecar(
    state: &Arc<Mutex<Inner>>,
    flow: u64,
    cancel_flag: Arc<AtomicBool>,
    mut process: JsonlProcess,
    timeout: Duration,
) {
    let state = Arc::clone(state);
    std::thread::spawn(move || {
        let deadline = Instant::now() + timeout;
        let mut stdin_closed = false;
        loop {
            match process.try_recv() {
                Ok(JsonlRecord::Record(value)) => {
                    if let Some(phase) = phase_from_record(&value) {
                        apply_phase(&state, flow, phase);
                    }
                }
                Ok(JsonlRecord::Exited) => {
                    let message = "cursor login exited unexpectedly".to_string();
                    apply_phase(&state, flow, CursorLoginPhase::Failed { message });
                    break;
                }
                Ok(JsonlRecord::Error(_)) | Err(_) => {}
            }

            if !stdin_closed && cancel_flag.load(Ordering::Relaxed) {
                process.close_stdin();
                stdin_closed = true;
            }
            if Instant::now() >= deadline {
                let message = format!("cursor login timed out after {} ms", timeout.as_millis());
                apply_phase(&state, flow, CursorLoginPhase::Failed { message });
                process.close_stdin();
                break;
            }

            std::thread::sleep(POLL_INTERVAL);
        }
    });
}

fn phase_from_record(value: &Value) -> Option<CursorLoginPhase> {
    match value.get("type").and_then(Value::as_str)? {
        "url" => Some(CursorLoginPhase::Waiting {
            url: text_field(value, "url").unwrap_or_default(),
        }),
        "verifying" => Some(CursorLoginPhase::Verifying),
        "succeeded" => Some(CursorLoginPhase::Succeeded {
            email: text_field(value, "email"),
            expires_at_ms: value.get("expiresAtMs").and_then(Value::as_u64),
        }),
        "failed" => Some(CursorLoginPhase::Failed {
            message: text_field(value, "error")
                .unwrap_or_else(|| "cursor login failed".to_string()),
        }),
        _ => None,
    }
}

fn text_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(String::from)
}

fn status_from_value(value: &Value) -> CursorCredentialStatus {
    let present = value.get("present").and_then(Value::as_bool);
    CursorCredentialStatus {
        present: present.unwrap_or(false),
        valid: value.get("valid").and_then(Value::as_bool),
        email: text_field(value, "email"),
        expires_at_ms: value.get("expiresAtMs").and_then(Value::as_u64),
        error: text_field(value, "error"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ajax_core::adapters::docker_sandbox::image_tag;

    use super::{sidecar_launch, CONTAINER_SDK_MODULE};
    use crate::adapters::program::{probe_dir, with_test_sandbox, TEST_DOCKER};

    #[test]
    fn a_sandboxed_login_sidecar_runs_bare_node_from_the_probe_directory() {
        let (program, args, cwd) = with_test_sandbox(true, || sidecar_launch("login", None))
            .expect("a docker launch needs no host node or sdk");

        assert_eq!(program, PathBuf::from(TEST_DOCKER));
        assert_eq!(cwd, probe_dir().expect("probe dir"));
        let at = args
            .iter()
            .position(|arg| arg == &image_tag())
            .expect("image argument");
        assert_eq!(args[at + 1], "node");
        let cwd_text = cwd.display().to_string();
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "-w" && pair[1] == cwd_text));
        assert!(args.ends_with(&[
            "--".to_string(),
            "--sdk-module".to_string(),
            CONTAINER_SDK_MODULE.to_string(),
            "--mode".to_string(),
            "login".to_string(),
        ]));
    }
}

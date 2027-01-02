use super::{lock_slot, DevDeployPhase, DevDeploySource, SharedDevDeploySlot};
use crate::adapters::{program, sbx_program};
use ajax_core::adapters::sbx::run::{kill_argv, run_id};
use ajax_core::adapters::sbx::{exec_argv, SandboxExec};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const BUILD_SCRIPT: &str = "set -eu\nnpm ci\nnpm run web:build\ntouch crates/ajax-web/src/adapters/assets.rs\ncargo build --locked -p ajax-cli";

const PORT_SPEC: &str = "0.0.0.0:8788:8788/tcp4";
const HOLDER_NAME: &str = ".config/ajax/sbx-dev-port";
const LOG_CAP: usize = 200;
const FAIL_TAIL: usize = 12;
const HEALTH_POLL: Duration = Duration::from_secs(1);
const HEALTH_DEADLINE: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct DevPortHolder {
    pub sandbox: String,
    pub run: String,
}

pub(crate) fn port_publish_argv(sandbox: &str) -> Vec<String> {
    port_argv(sandbox, "publish")
}

pub(crate) fn port_unpublish_argv(sandbox: &str) -> Vec<String> {
    port_argv(sandbox, "unpublish")
}

fn port_argv(sandbox: &str, verb: &str) -> Vec<String> {
    vec![
        "--no-input".into(),
        "port".into(),
        verb.into(),
        sandbox.into(),
        PORT_SPEC.into(),
    ]
}

pub(crate) fn sandbox_dev_build_argv(sandbox: &str, workdir: &Path) -> Vec<String> {
    exec_argv(&SandboxExec {
        name: sandbox,
        tty: false,
        workdir: Some(workdir),
        env: &[],
        env_file: None,
        program: "bash",
        args: &["-lc".to_string(), BUILD_SCRIPT.to_string()],
    })
}

type SbxSpawnHook = fn(&[String], Arc<Mutex<ExecLog>>) -> Result<Child, String>;

#[derive(Clone)]
pub(crate) struct SandboxDevOps {
    pub sbx_no_input: fn(&[&str]) -> Result<Output, String>,
    pub sbx_wait: fn(&[String], &mut ExecLog) -> Result<ExitStatus, String>,
    pub sbx_spawn: SbxSpawnHook,
    pub health_ready: fn() -> bool,
    pub bootout_dev_web: fn(u32),
}

impl SandboxDevOps {
    pub(crate) fn production() -> Self {
        Self {
            sbx_no_input: production_sbx_no_input,
            sbx_wait: production_sbx_wait,
            sbx_spawn: production_sbx_spawn,
            health_ready: production_health_ready,
            bootout_dev_web: production_bootout_dev_web,
        }
    }
}

pub(crate) struct ExecLog {
    lines: Vec<String>,
}

impl ExecLog {
    pub(crate) fn new() -> Self {
        Self { lines: Vec::new() }
    }

    pub(crate) fn push_line(&mut self, line: &str) {
        for part in line.split('\n') {
            if part.is_empty() {
                continue;
            }
            if self.lines.len() >= LOG_CAP {
                self.lines.remove(0);
            }
            self.lines.push(part.to_string());
        }
    }

    fn tail(&self) -> String {
        let start = self.lines.len().saturating_sub(FAIL_TAIL);
        self.lines[start..].join("\n")
    }
}

fn production_sbx_no_input(args: &[&str]) -> Result<Output, String> {
    let output =
        sbx_program::sbx_run(args, Duration::from_secs(120)).map_err(|error| error.to_string())?;
    Ok(output)
}

fn production_sbx_wait(argv: &[String], log: &mut ExecLog) -> Result<ExitStatus, String> {
    let mut command =
        sbx_program::sandbox_long_running_command(argv).map_err(|error| error.to_string())?;
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stdout = child.stdout.take().map(|reader| {
        thread::spawn(move || {
            BufReader::new(reader)
                .lines()
                .map_while(Result::ok)
                .collect::<Vec<_>>()
        })
    });
    let stderr = child.stderr.take().map(|reader| {
        thread::spawn(move || {
            BufReader::new(reader)
                .lines()
                .map_while(Result::ok)
                .collect::<Vec<_>>()
        })
    });
    let status = child.wait().map_err(|error| error.to_string())?;
    for line in stdout
        .and_then(|handle| handle.join().ok())
        .into_iter()
        .flatten()
    {
        log.push_line(&line);
    }
    for line in stderr
        .and_then(|handle| handle.join().ok())
        .into_iter()
        .flatten()
    {
        log.push_line(&line);
    }
    Ok(status)
}

fn pipe_lines_to_log<R: BufRead + Send + 'static>(reader: R, log: Arc<Mutex<ExecLog>>) {
    thread::spawn(move || {
        for line in reader.lines().map_while(Result::ok) {
            if let Ok(mut guard) = log.lock() {
                guard.push_line(&line);
            }
        }
    });
}

fn production_sbx_spawn(argv: &[String], log: Arc<Mutex<ExecLog>>) -> Result<Child, String> {
    let mut command =
        sbx_program::sandbox_long_running_command(argv).map_err(|error| error.to_string())?;
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    if let Some(stdout) = child.stdout.take() {
        pipe_lines_to_log(BufReader::new(stdout), Arc::clone(&log));
    }
    if let Some(stderr) = child.stderr.take() {
        pipe_lines_to_log(BufReader::new(stderr), log);
    }
    Ok(child)
}

fn production_health_ready() -> bool {
    Command::new("curl")
        .args([
            "-skf",
            "--max-time",
            "5",
            "https://127.0.0.1:8788/api/health",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn production_bootout_dev_web(uid: u32) {
    let target = format!("gui/{uid}/com.ajax.web.dev");
    let _ = Command::new("launchctl")
        .args(["bootout", &target])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub(crate) fn holder_path(home: &Path) -> PathBuf {
    home.join(HOLDER_NAME)
}

fn run_sbx_argv(argv: &[String], ops: &SandboxDevOps) {
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    let _ = (ops.sbx_no_input)(&args);
}

pub(crate) fn release_dev_port(home: &Path, ops: &SandboxDevOps) {
    let path = holder_path(home);
    let Ok(bytes) = fs::read(&path) else {
        return;
    };
    let Ok(holder) = serde_json::from_slice::<DevPortHolder>(&bytes) else {
        let _ = fs::remove_file(&path);
        return;
    };
    run_sbx_argv(&port_unpublish_argv(&holder.sandbox), ops);
    run_sbx_argv(&kill_argv(&holder.sandbox, &holder.run), ops);
    let _ = fs::remove_file(&path);
}

pub(crate) fn run_sandbox_dev_job(slot: Arc<SharedDevDeploySlot>, source: DevDeploySource) {
    let host = program::sandbox_docker_host(Some(&source.worktree_path));
    let Some(home) = host.home.clone() else {
        lock_slot(&slot).set_failed("HOME is unset");
        return;
    };
    run_sandbox_dev_job_with_ops(
        slot,
        source,
        home,
        host.boot_id,
        host.uid,
        SandboxDevOps::production(),
    );
}

pub(crate) fn run_sandbox_dev_job_with_ops(
    slot: Arc<SharedDevDeploySlot>,
    source: DevDeploySource,
    home: PathBuf,
    boot_id: String,
    uid: u32,
    ops: SandboxDevOps,
) {
    let sandbox = source.sandbox.clone().expect("sandbox source");
    let workdir = source.worktree_path.clone();
    let build_argv = sandbox_dev_build_argv(&sandbox, &workdir);
    let mut build_log = ExecLog::new();
    let build_status = match (ops.sbx_wait)(&build_argv, &mut build_log) {
        Ok(status) => status,
        Err(error) => {
            lock_slot(&slot).set_failed(format!("sandbox build failed to start: {error}"));
            return;
        }
    };
    if !build_status.success() {
        fail_with_log(
            &slot,
            &build_log,
            format!("sandbox build failed with status {build_status}"),
        );
        return;
    }

    lock_slot(&slot).set_restarting();
    release_dev_port(&home, &ops);
    (ops.bootout_dev_web)(uid);

    let run = run_id(&workdir, &boot_id, "dev-web");
    let holder = DevPortHolder {
        sandbox: sandbox.clone(),
        run: run.clone(),
    };
    if let Err(error) = write_holder(&home, &holder) {
        lock_slot(&slot).set_failed(error);
        return;
    }

    let publish_argv = port_publish_argv(&sandbox);
    let publish_args: Vec<&str> = publish_argv.iter().map(String::as_str).collect();
    match (ops.sbx_no_input)(&publish_args) {
        Err(error) => {
            lock_slot(&slot).set_failed(format!("port publish failed: {error}"));
            release_dev_port(&home, &ops);
            return;
        }
        Ok(output) if !output.status.success() => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let message = if stderr.is_empty() {
                format!("port publish failed with status {}", output.status)
            } else {
                stderr
            };
            lock_slot(&slot).set_failed(message);
            release_dev_port(&home, &ops);
            return;
        }
        Ok(_) => {}
    }

    let server_argv = sbx_program::sandbox_dev_web_argv(&sandbox, &workdir, &run);
    let server_log = Arc::new(Mutex::new(ExecLog::new()));
    let mut server_child = match (ops.sbx_spawn)(&server_argv, Arc::clone(&server_log)) {
        Ok(child) => child,
        Err(error) => {
            lock_slot(&slot).set_failed(format!("sandbox dev server failed to start: {error}"));
            release_dev_port(&home, &ops);
            return;
        }
    };

    let deadline = Instant::now() + HEALTH_DEADLINE;
    let mut ready = false;
    while Instant::now() < deadline {
        if server_child.try_wait().ok().flatten().is_some() {
            break;
        }
        if (ops.health_ready)() {
            ready = true;
            break;
        }
        thread::sleep(HEALTH_POLL);
    }

    if !ready {
        release_dev_port(&home, &ops);
        let detail = server_log.lock().map(|log| log.tail()).unwrap_or_default();
        let message = if detail.is_empty() {
            "dev server health check failed".to_string()
        } else {
            format!("dev server health check failed\n{detail}")
        };
        lock_slot(&slot).set_failed(message);
        return;
    }

    lock_slot(&slot).set_ready(&source);
    let wait_slot = Arc::clone(&slot);
    let wait_home = home.clone();
    let wait_ops = ops.clone();
    let wait_handle = source.task_handle.clone();
    thread::spawn(move || {
        let status = server_child.wait();
        let still_ready = {
            let guard = lock_slot(&wait_slot);
            guard.status().phase == DevDeployPhase::DevReady
                && guard
                    .status()
                    .occupant
                    .as_ref()
                    .is_some_and(|occupant| occupant.task_handle == wait_handle)
        };
        if !still_ready {
            return;
        }
        release_dev_port(&wait_home, &wait_ops);
        lock_slot(&wait_slot).set_failed(match status {
            Ok(status) => format!("the dev server in the sandbox stopped ({status})"),
            Err(error) => format!("the dev server in the sandbox stopped ({error})"),
        });
    });
}

fn fail_with_log(slot: &Arc<SharedDevDeploySlot>, log: &ExecLog, prefix: String) {
    let tail = log.tail();
    lock_slot(slot).set_failed(if tail.is_empty() {
        prefix
    } else {
        format!("{prefix}\n{tail}")
    });
}

fn write_holder(home: &Path, holder: &DevPortHolder) -> Result<(), String> {
    let path = holder_path(home);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let json = serde_json::to_string(holder).map_err(|error| error.to_string())?;
    fs::write(&path, json).map_err(|error| error.to_string())
}

use super::sandbox::{
    holder_path, port_publish_argv, port_unpublish_argv, release_dev_port,
    run_sandbox_dev_job_with_ops, sandbox_dev_build_argv, DevPortHolder, ExecLog, SandboxDevOps,
};
use super::{lock_slot, DevDeployPhase, DevDeploySource, SharedDevDeploySlot};
use ajax_core::adapters::sbx::run::kill_argv;
use std::cell::{Cell, RefCell};
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

mod test_controls {
    use super::*;
    thread_local! {
        static STEPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static WAIT_CODE: Cell<i32> = const { Cell::new(0) };
        static NO_INPUT_CODE: Cell<i32> = const { Cell::new(0) };
        static HEALTH_OK: Cell<bool> = const { Cell::new(false) };
        static SPAWN_MODE: Cell<u8> = const { Cell::new(0) };
        static SERVER_PID: Cell<Option<u32>> = const { Cell::new(None) };
        static SPAWN_HOME: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    pub(super) fn reset(wait_code: i32, health_ok: bool, spawn_mode: u8) {
        STEPS.with(|steps| steps.borrow_mut().clear());
        WAIT_CODE.set(wait_code);
        NO_INPUT_CODE.set(0);
        HEALTH_OK.set(health_ok);
        SPAWN_MODE.set(spawn_mode);
        SERVER_PID.set(None);
        SPAWN_HOME.with(|home| *home.borrow_mut() = None);
    }

    pub(super) fn set_no_input_code(code: i32) {
        NO_INPUT_CODE.set(code);
    }

    pub(super) fn set_spawn_home(home: PathBuf) {
        SPAWN_HOME.with(|slot| *slot.borrow_mut() = Some(home));
    }

    pub(super) fn take_steps() -> Vec<String> {
        STEPS.with(|steps| std::mem::take(&mut *steps.borrow_mut()))
    }

    pub(super) fn stop_server() {
        if let Some(pid) = SERVER_PID.get() {
            let _ = Command::new("kill")
                .arg(pid.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    fn record(label: &str, payload: &str) {
        STEPS.with(|steps| steps.borrow_mut().push(format!("{label}:{payload}")));
    }

    fn test_sbx_no_input(args: &[&str]) -> Result<Output, String> {
        record("no_input", &args.join(" "));
        let code = NO_INPUT_CODE.get();
        Ok(Output {
            status: ExitStatus::from_raw(code),
            stdout: Vec::new(),
            stderr: if code != 0 {
                b"port already published".to_vec()
            } else {
                Vec::new()
            },
        })
    }

    fn test_sbx_wait(argv: &[String], log: &mut ExecLog) -> Result<ExitStatus, String> {
        record("wait", &argv.join(" "));
        let code = WAIT_CODE.get();
        if code != 0 {
            log.push_line("build failed line");
        }
        Ok(ExitStatus::from_raw(code))
    }

    fn test_sbx_spawn(argv: &[String], _log: Arc<Mutex<ExecLog>>) -> Result<Child, String> {
        record("spawn", &argv.join(" "));
        if let Some(home) = SPAWN_HOME.with(|slot| slot.borrow().clone()) {
            assert!(
                holder_path(&home).is_file(),
                "holder file must exist before dev server spawn"
            );
        }
        match SPAWN_MODE.get() {
            1 => Command::new("true")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|error| error.to_string()),
            _ => {
                let child = Command::new("sleep")
                    .arg("300")
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|error| error.to_string())?;
                SERVER_PID.set(Some(child.id()));
                Ok(child)
            }
        }
    }

    fn test_health_ready() -> bool {
        record("health", "");
        HEALTH_OK.get()
    }

    fn test_bootout_dev_web(uid: u32) {
        record("bootout", &uid.to_string());
    }

    pub(super) fn test_ops() -> SandboxDevOps {
        SandboxDevOps {
            sbx_no_input: test_sbx_no_input,
            sbx_wait: test_sbx_wait,
            sbx_spawn: test_sbx_spawn,
            health_ready: test_health_ready,
            bootout_dev_web: test_bootout_dev_web,
        }
    }
}

use test_controls::{
    reset as reset_test_controls, set_no_input_code, set_spawn_home, stop_server, take_steps,
    test_ops,
};

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/dev-deploy-sandbox-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn source(worktree: PathBuf) -> DevDeploySource {
    DevDeploySource {
        task_handle: "ajax-cli/sbx".into(),
        title: "Sandbox".into(),
        branch: "feat/sbx".into(),
        worktree_path: worktree,
        commit_sha: "abc".into(),
        dirty: false,
        sandbox: Some("ajax-sbx-one".into()),
    }
}

fn run_job(
    home: PathBuf,
    worktree: PathBuf,
    wait_code: i32,
    health_ok: bool,
    spawn_mode: u8,
) -> Arc<SharedDevDeploySlot> {
    reset_test_controls(wait_code, health_ok, spawn_mode);
    let slot = Arc::new(std::sync::Mutex::new(super::DevDeploySlot::default()));
    lock_slot(&slot).begin(&source(worktree.clone())).unwrap();
    run_sandbox_dev_job_with_ops(
        Arc::clone(&slot),
        source(worktree.clone()),
        home,
        "boot-test".into(),
        501,
        test_ops(),
    );
    slot
}

#[test]
fn sandbox_dev_job_runs_steps_in_order_with_exact_argv() {
    let root = scratch("order");
    let home = root.join("home");
    let worktree = root.join("worktree");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    reset_test_controls(0, true, 0);
    set_spawn_home(home.clone());
    let slot = Arc::new(std::sync::Mutex::new(super::DevDeploySlot::default()));
    lock_slot(&slot).begin(&source(worktree.clone())).unwrap();
    let boot_id = "boot-test".to_string();
    let build_argv = sandbox_dev_build_argv("ajax-sbx-one", &worktree);
    run_sandbox_dev_job_with_ops(
        Arc::clone(&slot),
        source(worktree.clone()),
        home.clone(),
        boot_id.clone(),
        501,
        test_ops(),
    );
    let steps = take_steps();
    let publish = port_publish_argv("ajax-sbx-one").join(" ");
    assert_eq!(steps[0], format!("wait:{}", build_argv.join(" ")));
    assert_eq!(steps[1], "bootout:501");
    assert_eq!(steps[2], format!("no_input:{publish}"));
    assert!(steps[3].starts_with("spawn:"));
    assert_eq!(steps[4], "health:");
    assert_eq!(lock_slot(&slot).status().phase, DevDeployPhase::DevReady);
    assert!(holder_path(&home).is_file());
    stop_server();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if lock_slot(&slot).status().phase == DevDeployPhase::Failed {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(lock_slot(&slot).status().phase, DevDeployPhase::Failed);
    assert!(lock_slot(&slot)
        .status()
        .error
        .as_deref()
        .unwrap_or("")
        .contains("stopped"));
}

#[test]
fn build_failure_does_not_publish_port() {
    let root = scratch("build-fail");
    let home = root.join("home");
    let worktree = root.join("worktree");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    let slot = run_job(home.clone(), worktree, 1, false, 0);
    let steps = take_steps();
    assert_eq!(steps.len(), 1);
    assert_eq!(lock_slot(&slot).status().phase, DevDeployPhase::Failed);
    assert!(!holder_path(&home).exists());
}

#[test]
fn publish_failure_reports_stderr_and_releases_without_health_check() {
    let root = scratch("publish-fail");
    let home = root.join("home");
    let worktree = root.join("worktree");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    reset_test_controls(0, true, 0);
    set_no_input_code(1);
    let slot = Arc::new(std::sync::Mutex::new(super::DevDeploySlot::default()));
    lock_slot(&slot).begin(&source(worktree.clone())).unwrap();
    run_sandbox_dev_job_with_ops(
        Arc::clone(&slot),
        source(worktree),
        home.clone(),
        "boot-test".into(),
        501,
        test_ops(),
    );
    let steps = take_steps();
    let unpublish = port_unpublish_argv("ajax-sbx-one").join(" ");
    assert!(!steps.iter().any(|step| step.starts_with("spawn:")));
    assert!(!steps.iter().any(|step| step == "health:"));
    assert!(steps
        .iter()
        .any(|step| step == &format!("no_input:{unpublish}")));
    assert_eq!(
        steps
            .iter()
            .filter(|step| step.starts_with("no_input:"))
            .count(),
        3
    );
    assert!(!holder_path(&home).exists());
    assert_eq!(lock_slot(&slot).status().phase, DevDeployPhase::Failed);
    assert_eq!(
        lock_slot(&slot).status().error.as_deref(),
        Some("port already published")
    );
}

#[test]
fn health_failure_releases_port_holder() {
    let root = scratch("health-fail");
    let home = root.join("home");
    let worktree = root.join("worktree");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    let holder = DevPortHolder {
        sandbox: "ajax-old".into(),
        run: "old-run".into(),
    };
    fs::create_dir_all(holder_path(&home).parent().unwrap()).unwrap();
    fs::write(holder_path(&home), serde_json::to_string(&holder).unwrap()).unwrap();
    let slot = run_job(home.clone(), worktree, 0, false, 1);
    let steps = take_steps();
    let unpublish = port_unpublish_argv("ajax-old").join(" ");
    let kill = kill_argv("ajax-old", "old-run").join(" ");
    assert!(steps
        .iter()
        .any(|step| step == &format!("no_input:{unpublish}")));
    assert!(steps.iter().any(|step| step == &format!("no_input:{kill}")));
    assert!(!holder_path(&home).exists());
    assert_eq!(lock_slot(&slot).status().phase, DevDeployPhase::Failed);
}

#[test]
fn release_dev_port_without_file_is_ok() {
    let home = scratch("release-missing");
    release_dev_port(&home, &test_ops());
    assert!(!holder_path(&home).exists());
}

#[test]
fn release_dev_port_unpublishes_kills_and_removes_holder() {
    let home = scratch("release");
    fs::create_dir_all(home.join(".config/ajax")).unwrap();
    let holder = DevPortHolder {
        sandbox: "ajax-held".into(),
        run: "held-run".into(),
    };
    fs::write(holder_path(&home), serde_json::to_string(&holder).unwrap()).unwrap();
    reset_test_controls(0, false, 0);
    release_dev_port(&home, &test_ops());
    let steps = take_steps();
    let unpublish = port_unpublish_argv("ajax-held").join(" ");
    let kill = kill_argv("ajax-held", "held-run").join(" ");
    assert_eq!(
        steps,
        vec![format!("no_input:{unpublish}"), format!("no_input:{kill}"),]
    );
    assert!(!holder_path(&home).exists());
}

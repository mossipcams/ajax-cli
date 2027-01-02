use super::*;
use ajax_core::{
    config::{Config, ManagedRepo},
    models::{GitStatus, Task, TaskId},
    registry::InMemoryRegistry,
};
use std::fs;
use std::sync::Arc;
use std::thread;

fn ajax_task(worktree: impl Into<PathBuf>) -> Task {
    Task::new(
        TaskId::new("ajax-cli/test-in-dev"),
        "ajax-cli",
        "test-in-dev",
        "Test in Dev",
        "feat/test-in-dev",
        "main",
        worktree,
        "ajax-ajax-cli-test-in-dev",
        "task",
        ajax_core::models::AgentClient::Codex,
    )
}

fn other_repo_task() -> Task {
    Task::new(
        TaskId::new("autosnooze/other"),
        "autosnooze",
        "other",
        "Other",
        "feat/other",
        "main",
        "/tmp/not-ajax",
        "ajax-autosnooze-other",
        "task",
        ajax_core::models::AgentClient::Codex,
    )
}

fn context_with(tasks: Vec<Task>, repo_path: PathBuf) -> CommandContext<InMemoryRegistry> {
    let mut registry = InMemoryRegistry::default();
    for task in tasks {
        registry.create_task(task).unwrap();
    }
    let config = Config {
        repos: vec![
            ManagedRepo::new("ajax-cli", repo_path, "main"),
            ManagedRepo::new("autosnooze", "/tmp/autosnooze", "main"),
        ],
        ..Config::default()
    };
    CommandContext::new(config, registry)
}

#[test]
fn dev_deploy_status_has_no_open_url_field() {
    let status = DevDeploySlot::default().status();
    let value = serde_json::to_value(&status).expect("status serializes");
    assert!(value.get("open_url").is_none());
}

#[test]
fn phase_labels_match_required_ux() {
    assert_eq!(DevDeployPhase::ReadyToDeploy.label(), "Ready to deploy");
    assert_eq!(DevDeployPhase::Building.label(), "Building");
    assert_eq!(DevDeployPhase::Restarting.label(), "Restarting");
    assert_eq!(DevDeployPhase::DevReady.label(), "Dev ready");
    assert_eq!(DevDeployPhase::Failed.label(), "Failed");
}

#[test]
fn slot_rejects_concurrent_begin() {
    let mut slot = DevDeploySlot::default();
    let source = DevDeploySource {
        task_handle: "ajax-cli/one".into(),
        title: "One".into(),
        branch: "feat/one".into(),
        worktree_path: PathBuf::from("/tmp/one"),
        commit_sha: "abc".into(),
        dirty: true,
        sandbox: None,
    };
    slot.begin(&source).unwrap();
    assert_eq!(slot.status().phase, DevDeployPhase::Building);
    assert!(matches!(slot.begin(&source), Err(DevDeployError::Busy)));
}

#[test]
fn slot_state_transitions_and_failure_preserve_prior_occupant_fields() {
    let mut slot = DevDeploySlot::default();
    let source = DevDeploySource {
        task_handle: "ajax-cli/one".into(),
        title: "One".into(),
        branch: "feat/one".into(),
        worktree_path: PathBuf::from("/tmp/one"),
        commit_sha: "deadbeef".into(),
        dirty: true,
        sandbox: None,
    };
    slot.begin(&source).unwrap();
    slot.set_restarting();
    assert_eq!(slot.status().phase, DevDeployPhase::Restarting);
    slot.set_ready(&source);
    let ready = slot.status();
    assert_eq!(ready.phase, DevDeployPhase::DevReady);
    assert_eq!(ready.occupant.as_ref().unwrap().commit_sha, "deadbeef");
    assert!(ready.occupant.as_ref().unwrap().dirty);
    assert!(ready.occupant.as_ref().unwrap().deployed_at_unix_secs > 0);

    slot.set_failed("boom");
    let failed = slot.status();
    assert_eq!(failed.phase, DevDeployPhase::Failed);
    assert_eq!(failed.error.as_deref(), Some("boom"));
    assert_eq!(
        failed.occupant.as_ref().unwrap().task_handle,
        "ajax-cli/one"
    );
}

#[test]
fn global_lock_allows_only_one_active_deployment() {
    let slot = Arc::new(Mutex::new(DevDeploySlot::default()));
    let source = DevDeploySource {
        task_handle: "ajax-cli/one".into(),
        title: "One".into(),
        branch: "feat/one".into(),
        worktree_path: PathBuf::from("/tmp/one"),
        commit_sha: "abc".into(),
        dirty: false,
        sandbox: None,
    };

    {
        let mut guard = lock_slot(&slot);
        guard.begin(&source).unwrap();
    }

    let slot2 = Arc::clone(&slot);
    let source2 = source.clone();
    let handle = thread::spawn(move || {
        let mut guard = lock_slot(&slot2);
        guard.begin(&source2)
    });
    let result = handle.join().unwrap();
    assert!(matches!(result, Err(DevDeployError::Busy)));
}

#[test]
fn resolve_rejects_non_ajax_repo_tasks() {
    let context = context_with(vec![other_repo_task()], PathBuf::from("/tmp/ajax-cli"));
    let err = resolve_ajax_dev_deploy_source(&context, "autosnooze/other").unwrap_err();
    assert!(matches!(err, DevDeployError::NotAjaxRepo { .. }));
}

#[test]
fn resolve_rejects_missing_task() {
    let context = context_with(vec![], PathBuf::from("/tmp/ajax-cli"));
    let err = resolve_ajax_dev_deploy_source(&context, "ajax-cli/missing").unwrap_err();
    assert!(matches!(err, DevDeployError::TaskNotFound(_)));
}

#[test]
fn resolve_rejects_arbitrary_nonexistent_worktree_path() {
    let mut task = ajax_task("/tmp/definitely-not-an-ajax-worktree-path");
    task.git_status = Some(GitStatus {
        worktree_exists: false,
        branch_exists: true,
        current_branch: Some("feat/test-in-dev".into()),
        dirty: false,
        ahead: 0,
        behind: 0,
        merged: false,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: Some("abc123 message".into()),
    });
    let context = context_with(vec![task], PathBuf::from("/tmp/ajax-cli"));
    let err = resolve_ajax_dev_deploy_source(&context, "ajax-cli/test-in-dev").unwrap_err();
    assert!(matches!(err, DevDeployError::WorktreeMissing(_)));
}

#[test]
fn resolve_accepts_real_ajax_cli_worktree_when_present() {
    let repo = PathBuf::from("/Users/matt/Desktop/Projects/ajax-cli");
    let worktree =
        PathBuf::from("/Users/matt/Desktop/Projects/ajax-cli__worktrees/feat-test-in-dev");
    if !repo.exists() || !worktree.exists() {
        return;
    }
    let mut task = ajax_task(worktree.clone());
    task.git_status = Some(GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some("feat/test-in-dev".into()),
        dirty: true,
        ahead: 0,
        behind: 0,
        merged: false,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: Some("abcdef012345 message".into()),
    });
    let context = context_with(vec![task], repo);
    let source = resolve_ajax_dev_deploy_source(&context, "ajax-cli/test-in-dev").unwrap();
    assert_eq!(source.worktree_path, worktree);
    assert_eq!(source.commit_sha, "abcdef012345");
    assert!(source.dirty);
}

#[test]
fn resolve_rejects_path_outside_ajax_worktrees_even_if_directory_exists() {
    let scratch =
        std::env::temp_dir().join(format!("ajax-dev-deploy-reject-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).unwrap();
    let task = ajax_task(scratch.clone());
    let context = context_with(
        vec![task],
        PathBuf::from("/Users/matt/Desktop/Projects/ajax-cli"),
    );
    let err = resolve_ajax_dev_deploy_source(&context, "ajax-cli/test-in-dev").unwrap_err();
    assert!(
        matches!(err, DevDeployError::WorktreeNotManaged { .. }),
        "got {err:?}"
    );
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn test_in_dev_args_never_target_stable() {
    let args = test_in_dev_command_args(Path::new("/tmp/wt"));
    assert!(args.contains(&"--profile".to_string()));
    assert!(args.contains(&"dev".to_string()));
    assert!(args.contains(&"8788".to_string()));
    assert!(!args.iter().any(|arg| arg == "stable"));
    assert!(!args.iter().any(|arg| arg == "8787"));
}

#[test]
fn issue_1035_run_test_in_dev_job_invokes_worktree_restart_with_dev_profile() {
    let root = std::env::temp_dir().join(format!("ajax-issue-1035-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create temp root");
    let args_file = root.join("args.txt");
    let script = root.join("mock-restart.sh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n",
            args_file.display()
        ),
    )
    .expect("write mock restart script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod mock script");
    }

    let worktree = root.join("ajax-cli__worktrees").join("feat-demo");
    fs::create_dir_all(&worktree).expect("create worktree dir");
    let source = DevDeploySource {
        task_handle: "ajax-cli/demo".into(),
        title: "Demo".into(),
        branch: "feat/demo".into(),
        worktree_path: worktree.clone(),
        commit_sha: "abc123".into(),
        dirty: false,
        sandbox: None,
    };
    let slot = Arc::new(Mutex::new(DevDeploySlot::default()));
    slot.lock().unwrap().begin(&source).unwrap();

    run_test_in_dev_job(Arc::clone(&slot), script, source, worktree.clone());

    let args = fs::read_to_string(&args_file).expect("mock restart script should run");
    assert!(
        args.contains("--worktree"),
        "expected --worktree in restart args, got:\n{args}"
    );
    assert!(
        args.contains(&worktree.display().to_string()),
        "expected worktree path in restart args, got:\n{args}"
    );
    assert!(
        args.contains("--profile"),
        "expected --profile in restart args"
    );
    assert!(
        args.contains("dev"),
        "expected dev profile in restart args, got:\n{args}"
    );
    assert!(
        !args.contains("stable"),
        "Test in Dev must never target stable, got:\n{args}"
    );
    assert_eq!(lock_slot(&slot).status().phase, DevDeployPhase::DevReady);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn short_sha_parsing_trims_commit_subject() {
    assert_eq!(
        short_sha_from_last_commit("abc1234 Fix login").as_deref(),
        Some("abc1234")
    );
}

#[test]
fn resolve_accepts_recorded_sbx_task_with_empty_host_worktree() {
    use crate::adapters::sbx_program::with_test_sandbox_home;
    use ajax_core::adapters::sbx::task;
    use ajax_core::config::SandboxConfig;
    use std::process::{Command, Stdio};

    let root = std::env::temp_dir().join(format!("ajax-dev-sbx-accept-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let main = root.join("main");
    let worktree = root.join("worktree");
    let home = root.join("home");
    fs::create_dir_all(&main).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    fs::create_dir_all(&home).unwrap();
    Command::new("git")
        .args(["-C", main.to_str().unwrap(), "init", "-b", "main"])
        .stdin(Stdio::null())
        .status()
        .unwrap();
    Command::new("git")
        .args([
            "-C",
            main.to_str().unwrap(),
            "checkout",
            "-b",
            "feat/test-in-dev",
        ])
        .stdin(Stdio::null())
        .status()
        .unwrap();
    fs::write(main.join("README.md"), "x").unwrap();
    Command::new("git")
        .args(["-C", main.to_str().unwrap(), "add", "README.md"])
        .status()
        .unwrap();
    Command::new("git")
        .args([
            "-C",
            main.to_str().unwrap(),
            "config",
            "user.email",
            "a@b.c",
        ])
        .status()
        .unwrap();
    Command::new("git")
        .args(["-C", main.to_str().unwrap(), "config", "user.name", "a"])
        .status()
        .unwrap();
    Command::new("git")
        .args(["-C", main.to_str().unwrap(), "commit", "-m", "init"])
        .status()
        .unwrap();
    let mut task_model = ajax_task(worktree.clone());
    task_model.branch = "feat/test-in-dev".into();
    task::save(
        &home,
        &worktree,
        &task::SbxTask {
            sandbox: "ajax-sbx-host".into(),
            main_checkout: main.clone(),
            branch: "feat/test-in-dev".into(),
            resources: SandboxConfig {
                cpus: 2,
                memory: "4g".into(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        },
    )
    .unwrap();
    with_test_sandbox_home(&home, false, || {
        let context = context_with(vec![task_model], main.clone());
        let resolved = resolve_ajax_dev_deploy_source(&context, "ajax-cli/test-in-dev").unwrap();
        assert_eq!(resolved.sandbox.as_deref(), Some("ajax-sbx-host"));
        assert_eq!(resolved.worktree_path, worktree);
        assert_ne!(resolved.commit_sha, "unknown");
        assert!(!resolved.dirty);
    });
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn resolve_sandbox_source_does_not_run_sbx_commands() {
    use crate::adapters::sbx_program::{with_test_sandbox_home, with_test_sandbox_run};
    use ajax_core::adapters::sbx::task;
    use ajax_core::config::SandboxConfig;
    use std::cell::RefCell;
    use std::io;
    use std::os::unix::process::ExitStatusExt;
    use std::path::Path;
    use std::process::{ExitStatus, Output};

    let root = std::env::temp_dir().join(format!("ajax-dev-sbx-no-run-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let main = root.join("main");
    let worktree = root.join("worktree");
    let home = root.join("home");
    fs::create_dir_all(&main).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    fs::create_dir_all(&home).unwrap();
    task::save(
        &home,
        &worktree,
        &task::SbxTask {
            sandbox: "ajax-sbx-host".into(),
            main_checkout: main.clone(),
            branch: "feat/test-in-dev".into(),
            resources: SandboxConfig {
                cpus: 2,
                memory: "4g".into(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        },
    )
    .unwrap();
    thread_local! {
        static SBX_CALLS: RefCell<usize> = const { RefCell::new(0) };
    }
    fn counting_run(_: &Path, _: &[&str]) -> io::Result<Output> {
        SBX_CALLS.with(|calls| *calls.borrow_mut() += 1);
        Ok(Output {
            status: ExitStatus::from_raw(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }
    let mut task_model = ajax_task(worktree.clone());
    task_model.branch = "feat/test-in-dev".into();
    task_model.git_status = Some(GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some("feat/test-in-dev".into()),
        dirty: true,
        ahead: 0,
        behind: 0,
        merged: false,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: Some("abc123 message".into()),
    });
    with_test_sandbox_home(&home, false, || {
        with_test_sandbox_run(counting_run, || {
            SBX_CALLS.with(|calls| *calls.borrow_mut() = 0);
            let context = context_with(vec![task_model], main.clone());
            let resolved =
                resolve_ajax_dev_deploy_source(&context, "ajax-cli/test-in-dev").unwrap();
            assert_eq!(resolved.sandbox.as_deref(), Some("ajax-sbx-host"));
            assert!(resolved.dirty);
            assert_eq!(SBX_CALLS.with(|calls| *calls.borrow()), 0);
        });
    });
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn resolve_rejects_recorded_task_when_main_checkout_is_another_repo() {
    use crate::adapters::sbx_program::with_test_sandbox_home;
    use ajax_core::adapters::sbx::task;
    use ajax_core::config::SandboxConfig;

    let root = std::env::temp_dir().join(format!("ajax-dev-sbx-reject-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let main = root.join("main");
    let other = root.join("other-main");
    let worktree = root.join("worktree");
    let home = root.join("home");
    fs::create_dir_all(&main).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    fs::create_dir_all(&home).unwrap();
    task::save(
        &home,
        &worktree,
        &task::SbxTask {
            sandbox: "ajax-sbx-host".into(),
            main_checkout: other.clone(),
            branch: "feat/test-in-dev".into(),
            resources: SandboxConfig {
                cpus: 2,
                memory: "4g".into(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        },
    )
    .unwrap();
    let task_model = ajax_task(worktree.clone());
    with_test_sandbox_home(&home, false, || {
        let context = context_with(vec![task_model], main);
        let err = resolve_ajax_dev_deploy_source(&context, "ajax-cli/test-in-dev").unwrap_err();
        assert!(matches!(err, DevDeployError::WorktreeNotManaged { .. }));
    });
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn host_run_test_in_dev_job_releases_sandbox_port_before_restart_script() {
    use crate::adapters::sbx_program::{with_test_sandbox_home, with_test_sandbox_run};
    use std::cell::RefCell;
    use std::io;
    use std::os::unix::process::ExitStatusExt;
    use std::path::Path;
    use std::process::{ExitStatus, Output};
    let root = std::env::temp_dir().join(format!("ajax-dev-host-release-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let home = root.join("home");
    let worktree = root.join("worktree");
    fs::create_dir_all(home.join(".config/ajax")).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    fs::write(
        home.join(".config/ajax/sbx-dev-port"),
        r#"{"sandbox":"ajax-held","run":"held-run"}"#,
    )
    .unwrap();
    let args_file = root.join("args.txt");
    let script = root.join("mock-restart.sh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n",
            args_file.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    thread_local! {
        static ORDER: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }
    fn recording_run(_: &Path, args: &[&str]) -> io::Result<Output> {
        let label = if args
            .first()
            .is_some_and(|part| *part == "--no-input" && args.contains(&"port"))
        {
            "release"
        } else {
            "other"
        };
        ORDER.with(|order| order.borrow_mut().push(label));
        Ok(Output {
            status: ExitStatus::from_raw(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }
    let source = DevDeploySource {
        task_handle: "ajax-cli/demo".into(),
        title: "Demo".into(),
        branch: "feat/demo".into(),
        worktree_path: worktree.clone(),
        commit_sha: "abc123".into(),
        dirty: false,
        sandbox: None,
    };
    let slot = Arc::new(Mutex::new(DevDeploySlot::default()));
    slot.lock().unwrap().begin(&source).unwrap();
    with_test_sandbox_home(&home, false, || {
        with_test_sandbox_run(recording_run, || {
            run_test_in_dev_job(Arc::clone(&slot), script.clone(), source, worktree);
        });
    });
    let order = ORDER.with(|order| order.borrow().clone());
    assert_eq!(order.first(), Some(&"release"));
    assert!(args_file.is_file());
    let args = fs::read_to_string(&args_file).unwrap();
    assert!(args.contains("--worktree"));
    assert!(!home.join(".config/ajax/sbx-dev-port").exists());
    let _ = fs::remove_dir_all(&root);
}

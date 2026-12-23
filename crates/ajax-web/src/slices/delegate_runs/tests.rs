use super::super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::super::SessionServerEvent;
use super::fixtures::delegate_run;
use crate::adapters::web_session_acp::with_test_acp_program;
use ajax_core::{
    models::AgentClient,
    registry::{DelegateAccess, DelegateRun, DelegateRunState},
};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn request(prompt: &str) -> super::SpawnRequest {
    super::SpawnRequest {
        harness: AgentClient::Cursor,
        model: "auto".to_string(),
        prompt: prompt.to_string(),
        scope: vec!["crates/ajax-web".to_string()],
        routing: serde_json::json!({ "agent": "cursor" }),
        report_path: None,
        access: DelegateAccess::Write,
        isolation: super::isolation::SHARED,
        budget_seconds: None,
        group_id: None,
    }
}

fn request_with_budget(prompt: &str, budget_seconds: u64) -> super::SpawnRequest {
    let mut req = request(prompt);
    req.budget_seconds = Some(budget_seconds);
    req
}

fn read_only_request(prompt: &str) -> super::SpawnRequest {
    let mut req = request(prompt);
    req.access = DelegateAccess::ReadOnly;
    req
}

fn parent(handle: &str, worktree_path: std::path::PathBuf) -> super::ParentTask {
    super::ParentTask {
        handle: handle.to_string(),
        worktree_path,
    }
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn row_with_access(
    task_handle: &str,
    session_handle: &str,
    run_id: &str,
    prompt: &str,
    access: DelegateAccess,
) -> DelegateRun {
    let mut row = running_row(task_handle, session_handle, run_id, prompt);
    row.access = access;
    row
}

fn running_row(task_handle: &str, session_handle: &str, run_id: &str, prompt: &str) -> DelegateRun {
    let now = unix_ms();
    DelegateRun {
        session_handle: session_handle.to_string(),
        scope_json: serde_json::to_string(&["crates/ajax-web".to_string()]).unwrap(),
        routing_json: serde_json::json!({ "agent": "cursor" }).to_string(),
        artifacts_json: serde_json::json!({ "prompt": prompt }).to_string(),
        created_unix_ms: now,
        updated_unix_ms: now,
        ..delegate_run(task_handle, run_id, DelegateRunState::Running)
    }
}

fn wait_for(directory: &BlockingSessionDirectory, task_handle: &str, run_id: &str) -> DelegateRun {
    directory
        .runtime_handle()
        .block_on(super::wait(
            directory.inner(),
            task_handle,
            run_id,
            Duration::from_secs(30),
        ))
        .unwrap()
        .expect("run should reach a terminal state")
}

#[test]
fn spawn_completes_and_stores_final_text() {
    let dir = scratch_dir("delegate-runs-single");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let spawned = runtime
            .block_on(super::spawn(directory.inner(), &parent, request("ping")))
            .unwrap();
        assert!(spawned.session_handle.starts_with("web/swarm~"));
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        let artifacts: serde_json::Value = serde_json::from_str(&final_run.artifacts_json).unwrap();
        assert!(artifacts["message"].as_str().unwrap().contains("pong"));
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn completed_child_run_closes_its_child_session() {
    let dir = scratch_dir("delegate-runs-close-child");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let spawned = runtime
            .block_on(super::spawn(directory.inner(), &parent, request("ping")))
            .unwrap();
        let handle = spawned.session_handle.clone();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        let mut closed = !directory.has_live_entry(&handle);
        for _ in 0..3_000 {
            if closed {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            closed = !directory.has_live_entry(&handle);
        }
        assert!(
            closed,
            "child session {handle} must be closed once its run is completed"
        );
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn budget_deadline_is_null_while_queued_and_set_when_running() {
    let dir = scratch_dir("delegate-runs-budget-deadline");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let first = runtime
            .block_on(super::spawn(
                directory.inner(),
                &parent,
                request_with_budget("ping", 120),
            ))
            .unwrap();
        let second = runtime
            .block_on(super::spawn(
                directory.inner(),
                &parent,
                request_with_budget("pong", 90),
            ))
            .unwrap();
        assert_eq!(first.state, DelegateRunState::Running);
        assert_eq!(second.state, DelegateRunState::Queued);
        assert_eq!(first.budget_seconds, Some(120));
        assert!(first.deadline_unix_ms.is_some());
        let queued = super::status(directory.inner(), "web/swarm", &second.run_id)
            .unwrap()
            .expect("queued run");
        assert_eq!(queued.budget_seconds, Some(90));
        assert!(queued.deadline_unix_ms.is_none());
        wait_for(&directory, "web/swarm", &first.run_id);
        let started = wait_for(&directory, "web/swarm", &second.run_id);
        assert_eq!(started.budget_seconds, Some(90));
        assert!(started.deadline_unix_ms.is_some());
        wait_for(&directory, "web/swarm", &first.run_id);
        let started = wait_for(&directory, "web/swarm", &second.run_id);
        assert!(started.deadline_unix_ms.is_some());
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn queued_children_run_one_at_a_time() {
    let dir = scratch_dir("delegate-runs-queued");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let first = runtime
            .block_on(super::spawn(directory.inner(), &parent, request("ping")))
            .unwrap();
        let second = runtime
            .block_on(super::spawn(directory.inner(), &parent, request("pong")))
            .unwrap();
        assert_eq!(first.state, DelegateRunState::Running);
        assert_eq!(second.state, DelegateRunState::Queued);
        for run in [&first, &second] {
            let final_run = wait_for(&directory, "web/swarm", &run.run_id);
            assert_eq!(final_run.state, DelegateRunState::Completed);
        }
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn two_read_only_children_run_at_once() {
    let dir = scratch_dir("delegate-runs-parallel-read-only");
    let script = acp_fixture_with_args(&fake_acp_fixture(), &dir, &["--codex-modes"]);

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let first = runtime
            .block_on(super::spawn(
                directory.inner(),
                &parent,
                read_only_request("ping"),
            ))
            .unwrap();
        let second = runtime
            .block_on(super::spawn(
                directory.inner(),
                &parent,
                read_only_request("pong"),
            ))
            .unwrap();
        assert_eq!(first.state, DelegateRunState::Running);
        assert_eq!(second.state, DelegateRunState::Running);
        for run in [&first, &second] {
            let final_run = wait_for(&directory, "web/swarm", &run.run_id);
            assert_eq!(final_run.state, DelegateRunState::Completed);
        }
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn read_only_child_fails_closed_without_read_only_mode() {
    let dir = scratch_dir("delegate-runs-read-only-fail-closed");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let spawned = runtime
            .block_on(super::spawn(
                directory.inner(),
                &parent,
                read_only_request("ping"),
            ))
            .unwrap();
        let failed = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(failed.state, DelegateRunState::Failed);
        let artifacts: serde_json::Value = serde_json::from_str(&failed.artifacts_json).unwrap();
        assert!(artifacts["error"]
            .as_str()
            .unwrap()
            .contains("read-only mode unavailable"));
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn read_only_child_handle_cases() {
    let dir = scratch_dir("delegate-runs-read-only-child");
    let storage = super::super::SessionStorage::under(dir.clone());
    let directory = BlockingSessionDirectory::new(dir.clone());
    let handle = "web/swarm~ro001";
    let read_row = row_with_access(
        "web/swarm",
        handle,
        "ro001",
        "ping",
        DelegateAccess::ReadOnly,
    );
    super::insert_for_test(directory.inner(), &read_row);
    assert_eq!(super::read_only_child(&storage, handle), Ok(true));
    assert_eq!(
        super::read_only_child(&storage, "web/swarm~write01"),
        Ok(false)
    );
    super::insert_for_test(
        directory.inner(),
        &running_row("web/swarm", "web/swarm~write01", "write01", "pong"),
    );
    assert_eq!(
        super::read_only_child(&storage, "web/swarm~write01"),
        Ok(false)
    );
    assert_eq!(
        super::read_only_child(&storage, "web/swarm~missing"),
        Ok(false)
    );
    assert_eq!(super::read_only_child(&storage, "web/swarm"), Ok(false));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn read_only_child_registry_error_fails_closed() {
    let dir = scratch_dir("delegate-runs-read-only-child-registry-error");
    let storage = super::super::SessionStorage::under(dir.clone());
    std::fs::write(storage.registry_db.clone(), b"not a sqlite database").unwrap();
    assert!(super::read_only_child(&storage, "web/swarm~ro001").is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn status_filters_by_task_handle() {
    let dir = scratch_dir("delegate-runs-status");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let spawned = runtime
            .block_on(super::spawn(directory.inner(), &parent, request("ping")))
            .unwrap();
        let mismatched = super::status(directory.inner(), "web/other", &spawned.run_id).unwrap();
        assert!(mismatched.is_none());
        let matched = super::status(directory.inner(), "web/swarm", &spawned.run_id).unwrap();
        assert!(matched.is_some());
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn resume_drives_a_running_row_that_was_never_submitted() {
    let dir = scratch_dir("delegate-runs-resume-never-submitted");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let row = running_row("web/swarm", "web/swarm~resume01", "resume01", "hi");
        super::insert_for_test(directory.inner(), &row);
        let runtime = directory.runtime_handle();
        runtime.block_on(async {
            super::resume(&Arc::clone(directory.inner()), vec![parent.clone()]);
        });
        let final_run = wait_for(&directory, "web/swarm", "resume01");
        assert_eq!(final_run.state, DelegateRunState::Completed);
        let artifacts: serde_json::Value = serde_json::from_str(&final_run.artifacts_json).unwrap();
        assert!(artifacts["message"].as_str().unwrap().contains("pong"));
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn drive_does_not_submit_prompt_for_cancelled_row() {
    let dir = scratch_dir("delegate-runs-drive-cancelled");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let mut row = running_row("web/swarm", "web/swarm~cancel01", "cancel01", "hi");
        row.state = DelegateRunState::Cancelled;
        super::insert_for_test(directory.inner(), &row);
        let runtime = directory.runtime_handle();
        runtime.block_on(super::execute::drive(
            Arc::clone(directory.inner()),
            parent,
            row,
        ));
        let stored = super::status(directory.inner(), "web/swarm", "cancel01")
            .unwrap()
            .expect("cancelled run");
        assert_eq!(stored.state, DelegateRunState::Cancelled);
        let page =
            directory
                .inner()
                .retained_transcript_page("web/swarm~cancel01", None, Some(400));
        let user_messages = page
            .events
            .iter()
            .filter(|envelope| {
                matches!(
                    &envelope.payload,
                    SessionServerEvent::Message { role, .. } if role == "user"
                )
            })
            .count();
        assert_eq!(user_messages, 0);
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn resume_does_not_resubmit_a_delivered_prompt() {
    let dir = scratch_dir("delegate-runs-resume-no-resubmit");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let first = runtime
            .block_on(super::spawn(directory.inner(), &parent, request("ping")))
            .unwrap();
        wait_for(&directory, "web/swarm", &first.run_id);
        let second = running_row("web/swarm", &first.session_handle, "resume02", "hi");
        super::insert_for_test(directory.inner(), &second);
        runtime.block_on(async {
            super::resume(&Arc::clone(directory.inner()), vec![parent.clone()]);
        });
        let final_run = wait_for(&directory, "web/swarm", "resume02");
        assert_eq!(final_run.state, DelegateRunState::Completed);
        let artifacts: serde_json::Value = serde_json::from_str(&final_run.artifacts_json).unwrap();
        assert!(artifacts["message"].as_str().unwrap().contains("pong"));
        let page =
            directory
                .inner()
                .retained_transcript_page(&first.session_handle, None, Some(400));
        let user_messages = page
            .events
            .iter()
            .filter(|envelope| {
                matches!(
                    &envelope.payload,
                    SessionServerEvent::Message { role, .. } if role == "user"
                )
            })
            .count();
        assert_eq!(user_messages, 1);
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn spawn_rejects_child_separator_in_parent_handle() {
    let dir = scratch_dir("delegate-runs-separator");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm~abc", dir.clone());
        let runtime = directory.runtime_handle();
        let result = runtime.block_on(super::spawn(directory.inner(), &parent, request("ping")));
        assert!(result.is_err());
    });
    let _ = std::fs::remove_dir_all(dir);
}

fn acp_fixture_with_args(
    script: &std::path::Path,
    dir: &std::path::Path,
    args: &[&str],
) -> std::path::PathBuf {
    let wrapper = dir.join(format!("acp_fixture_{}.js", args.join("_")));
    let mut pushes = String::new();
    for arg in args {
        pushes.push_str(&format!("process.argv.push('{}');\n", arg));
    }
    std::fs::write(
        &wrapper,
        format!(
            "{pushes}require({});\n",
            serde_json::to_string(&script.to_string_lossy()).unwrap()
        ),
    )
    .unwrap();
    wrapper
}

fn hanging_acp_fixture(script: &std::path::Path, dir: &std::path::Path) -> std::path::PathBuf {
    acp_fixture_with_args(script, dir, &["--hold-prompt"])
}

#[test]
fn budget_expiry_fails_run_and_starts_queued_child() {
    let dir = scratch_dir("delegate-runs-budget-expiry");
    let script = fake_acp_fixture();
    let hanging_script = hanging_acp_fixture(&script, &dir);

    with_test_acp_program(&hanging_script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let first = runtime
            .block_on(super::spawn(
                directory.inner(),
                &parent,
                request_with_budget("ping", 1),
            ))
            .unwrap();
        let second = runtime
            .block_on(super::spawn(directory.inner(), &parent, request("pong")))
            .unwrap();
        assert_eq!(first.state, DelegateRunState::Running);
        assert_eq!(second.state, DelegateRunState::Queued);
        let failed = wait_for(&directory, "web/swarm", &first.run_id);
        assert_eq!(failed.state, DelegateRunState::Failed);
        let artifacts: serde_json::Value = serde_json::from_str(&failed.artifacts_json).unwrap();
        assert_eq!(artifacts["error"], serde_json::json!("budget exceeded"));
        let mut started = super::status(directory.inner(), "web/swarm", &second.run_id)
            .unwrap()
            .expect("queued run");
        for _ in 0..100 {
            if started.state == DelegateRunState::Running {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            started = super::status(directory.inner(), "web/swarm", &second.run_id)
                .unwrap()
                .expect("queued run");
        }
        assert_eq!(started.state, DelegateRunState::Running);
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn client_routing_budget_seconds_is_opaque_and_sets_no_deadline() {
    let dir = scratch_dir("delegate-runs-routing-budget");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let mut req = request("ping");
        req.routing = serde_json::json!({ "agent": "cursor", "budget_seconds": u64::MAX });
        let first = runtime
            .block_on(super::spawn(directory.inner(), &parent, req))
            .unwrap();
        assert_eq!(first.state, DelegateRunState::Running);
        assert!(first.deadline_unix_ms.is_none());
        assert_eq!(first.budget_seconds, None);
        let routing: serde_json::Value = serde_json::from_str(&first.routing_json).unwrap();
        assert_eq!(routing["budget_seconds"], serde_json::json!(u64::MAX));
        let second = runtime
            .block_on(super::spawn(directory.inner(), &parent, request("pong")))
            .unwrap();
        assert!(second.session_handle.starts_with("web/swarm~"));
        wait_for(&directory, "web/swarm", &first.run_id);
        wait_for(&directory, "web/swarm", &second.run_id);
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn running_deadline_clamps_huge_budget_seconds() {
    assert_eq!(
        super::running_deadline_unix_ms(Some(u32::MAX), 1_000),
        Some(1_000 + 86_400_000)
    );
    assert_eq!(
        super::running_deadline_unix_ms(Some(60), 1_000),
        Some(1_000 + 60_000)
    );
    assert_eq!(super::running_deadline_unix_ms(None, 1_000), None);
}

fn git_in(dir: &std::path::Path, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    command.arg("-C").arg(dir).args(args);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_repo(root: &std::path::Path, name: &str) -> std::path::PathBuf {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "delegate@example.invalid"],
        vec!["config", "user.name", "delegate worktree"],
        vec!["config", "commit.gpgsign", "false"],
    ] {
        git_in(&repo, &args);
    }
    std::fs::write(repo.join("tracked.txt"), "alpha\n").unwrap();
    git_in(&repo, &["add", "--all"]);
    git_in(&repo, &["commit", "-q", "-m", "init"]);
    repo
}

fn canonical(path: &std::path::Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[test]
fn worktree_run_creates_child_worktree_and_cleanup_removes_it() {
    let root = scratch_dir("delegate-runs-worktree");
    let script = fake_acp_fixture();
    let parent_worktree = git_repo(&root, "parent-repo");
    let cwd_record = root.join("child-cwd.txt");
    let wrapper = root.join("acp_cwd_wrapper.js");
    std::fs::write(
        &wrapper,
        format!(
            "require('fs').writeFileSync({}, process.cwd());\nrequire({});\n",
            serde_json::to_string(&cwd_record.to_string_lossy().to_string()).unwrap(),
            serde_json::to_string(&script.to_string_lossy().to_string()).unwrap()
        ),
    )
    .unwrap();

    with_test_acp_program(&wrapper, || {
        let directory = BlockingSessionDirectory::new(root.clone());
        let parent = parent("web/swarm", parent_worktree.clone());
        let runtime = directory.runtime_handle();
        let mut req = request("ping");
        req.isolation = super::isolation::WORKTREE;
        let spawned = runtime
            .block_on(super::spawn(directory.inner(), &parent, req))
            .unwrap();
        assert_eq!(spawned.state, DelegateRunState::Running);
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        let expected = parent_worktree
            .parent()
            .unwrap()
            .join(format!("parent-repo__delegate-{}", spawned.run_id));
        let expected_canonical = std::fs::canonicalize(expected.parent().unwrap())
            .unwrap()
            .join(expected.file_name().unwrap());
        let recorded_path = final_run.worktree_path.clone().expect("worktree path");
        assert_eq!(
            canonical(std::path::Path::new(&recorded_path)),
            expected_canonical
        );
        let base = final_run.base_commit.clone().expect("base commit");
        assert_eq!(base.len(), 40);
        assert!(parent_worktree.join(".git").exists());

        let acp_cwd = std::fs::read_to_string(&cwd_record).unwrap();
        assert_eq!(
            canonical(std::path::Path::new(acp_cwd.trim())),
            expected_canonical,
            "child session worktree must be the child worktree"
        );
        for _ in 0..100 {
            if !expected.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!expected.exists(), "ended child worktree must be removed");
        assert!(
            ajax_core::commands::child_worktree::has_result(&parent_worktree, &spawned.run_id)
                .unwrap()
        );

        directory.cleanup_session("web/swarm");
        assert!(
            !expected.exists(),
            "task cleanup must remove the child worktree"
        );
        assert!(parent_worktree.join("tracked.txt").is_file());
    });
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn stale_sweep_removes_child_worktrees_of_dropped_child_sessions() {
    let root = scratch_dir("delegate-runs-sweep");
    let parent_worktree = git_repo(&root, "parent-repo");
    let child = parent_worktree
        .parent()
        .unwrap()
        .join("parent-repo__delegate-run-sweep");
    let base = ajax_core::commands::child_worktree::base_commit(&parent_worktree).unwrap();
    ajax_core::commands::child_worktree::create(
        &parent_worktree,
        &child,
        "ajax/delegate-run-sweep",
        base.as_str(),
    )
    .unwrap();
    assert!(child.is_dir());

    let _directory = BlockingSessionDirectory::new(root.clone());
    let mut run = delegate_run("web/swarm", "run-sweep", DelegateRunState::Completed);
    run.isolation = super::isolation::WORKTREE.to_string();
    run.worktree_path = Some(child.to_string_lossy().to_string());
    run.base_commit = Some(base.as_str().to_string());
    let storage = super::super::SessionStorage::under(root.clone());
    storage.registry_store().create_delegate_run(&run).unwrap();

    super::isolation::cleanup_handle_worktrees(&storage, &[run.session_handle.clone()]);

    assert!(!child.exists(), "sweep must remove the child worktree");
    assert!(parent_worktree.join("tracked.txt").is_file());
    let _ = std::fs::remove_dir_all(root);
}

fn removed_keys_contains(key: &str) -> bool {
    super::isolation::REMOVED_KEYS
        .lock()
        .map(|keys| keys.iter().any(|recorded| recorded == key))
        .unwrap_or(false)
}

#[test]
fn child_volumes_are_removed_with_the_child_worktree_issue_1857() {
    let root = scratch_dir("delegate-runs-child-volume-1857");
    let parent_worktree = git_repo(&root, "parent-repo");
    let child = parent_worktree
        .parent()
        .unwrap()
        .join("parent-repo__delegate-run-child1857");
    let base = ajax_core::commands::child_worktree::base_commit(&parent_worktree).unwrap();
    ajax_core::commands::child_worktree::create(
        &parent_worktree,
        &child,
        "ajax/delegate-run-child1857",
        base.as_str(),
    )
    .unwrap();
    assert!(child.is_dir());

    let _directory = BlockingSessionDirectory::new(root.clone());
    let mut run = delegate_run("web/swarm", "run-child1857", DelegateRunState::Completed);
    run.isolation = super::isolation::WORKTREE.to_string();
    run.worktree_path = Some(child.to_string_lossy().to_string());
    run.base_commit = Some(base.as_str().to_string());
    let storage = super::super::SessionStorage::under(root.clone());
    storage.registry_store().create_delegate_run(&run).unwrap();

    super::isolation::cleanup_handle_worktrees(&storage, &[run.session_handle.clone()]);

    assert!(!child.exists(), "sweep must remove the child worktree");
    assert!(
        removed_keys_contains(&ajax_core::adapters::docker_sandbox::task_key(&child)),
        "removing the child worktree must remove its Docker volumes"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn child_volumes_are_removed_when_the_worktree_is_already_gone_issue_1857() {
    let root = scratch_dir("delegate-runs-child-volume-missing-1857");
    let child = root.join("missing-child-1857");
    assert!(!child.exists());

    let mut run = delegate_run("web/swarm", "run-missing1857", DelegateRunState::Completed);
    run.isolation = super::isolation::WORKTREE.to_string();
    run.worktree_path = Some(child.to_string_lossy().to_string());
    run.base_commit = Some("0000000000000000000000000000000000000000".to_string());
    let storage = super::super::SessionStorage::under(root.clone());
    storage.registry_store().create_delegate_run(&run).unwrap();

    super::isolation::cleanup_handle_worktrees(&storage, &[run.session_handle.clone()]);

    assert!(
        removed_keys_contains(&ajax_core::adapters::docker_sandbox::task_key(&child)),
        "missing worktree must still trigger Docker volume removal"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn running_child_volumes_count_as_live_issue_1857() {
    let root = scratch_dir("delegate-runs-active-worktree-keys-1857");
    let live_path = root.join("live-child-1857");
    let done_path = root.join("done-child-1857");
    let shared_path = root.join("shared-child-1857");

    let mut running = delegate_run("web/swarm", "run-live1857", DelegateRunState::Running);
    running.isolation = super::isolation::WORKTREE.to_string();
    running.worktree_path = Some(live_path.to_string_lossy().to_string());
    running.base_commit = Some("0000000000000000000000000000000000000000".to_string());

    let mut completed = delegate_run("web/swarm", "run-done1857", DelegateRunState::Completed);
    completed.isolation = super::isolation::WORKTREE.to_string();
    completed.worktree_path = Some(done_path.to_string_lossy().to_string());
    completed.base_commit = Some("0000000000000000000000000000000000000000".to_string());

    let mut shared = delegate_run("web/swarm", "run-shared1857", DelegateRunState::Running);
    shared.isolation = super::isolation::SHARED.to_string();
    shared.worktree_path = Some(shared_path.to_string_lossy().to_string());
    shared.base_commit = Some("0000000000000000000000000000000000000000".to_string());

    let storage = super::super::SessionStorage::under(root.clone());
    let store = storage.registry_store();
    store.create_delegate_run(&running).unwrap();
    store.create_delegate_run(&completed).unwrap();
    store.create_delegate_run(&shared).unwrap();

    let keys = super::isolation::active_worktree_keys(&store).unwrap();
    assert_eq!(
        keys,
        vec![ajax_core::adapters::docker_sandbox::task_key(&live_path)]
    );
    let _ = std::fs::remove_dir_all(root);
}

fn poll_until_gone(path: &std::path::Path) {
    for _ in 0..100 {
        if !path.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn ended_child(
    parent_worktree: &std::path::Path,
    task_handle: &str,
    run_id: &str,
) -> (std::path::PathBuf, String, DelegateRun) {
    let child = parent_worktree
        .parent()
        .unwrap()
        .join(format!("parent-repo__delegate-{run_id}"));
    let base = ajax_core::commands::child_worktree::base_commit(parent_worktree)
        .unwrap()
        .as_str()
        .to_string();
    ajax_core::commands::child_worktree::create(
        parent_worktree,
        &child,
        &format!("ajax/delegate-{run_id}"),
        base.as_str(),
    )
    .unwrap();
    let mut run = delegate_run(task_handle, run_id, DelegateRunState::Completed);
    run.isolation = super::isolation::WORKTREE.to_string();
    run.worktree_path = Some(child.to_string_lossy().to_string());
    run.base_commit = Some(base.clone());
    run.session_handle = format!("{task_handle}~{run_id}");
    (child, base, run)
}

#[test]
fn half_deleted_child_does_not_overwrite_its_saved_result() {
    let root = scratch_dir("delegate-runs-half-deleted");
    let parent_worktree = git_repo(&root, "parent-repo");
    let (child, base, run) = ended_child(&parent_worktree, "web/swarm", "half001");
    ajax_core::commands::child_worktree::save_result(&child, &base, "half001").unwrap();
    let before =
        ajax_core::commands::child_worktree::diff_result(&parent_worktree, &base, "half001")
            .unwrap();
    let directory = BlockingSessionDirectory::new(root.clone());
    directory
        .inner()
        .storage
        .registry_store()
        .create_delegate_run(&run)
        .unwrap();
    std::fs::remove_file(child.join("tracked.txt")).unwrap();
    let saved = directory
        .runtime_handle()
        .block_on(super::isolation::save_ended(
            directory.inner(),
            &parent_worktree,
            "half001",
        ));
    assert_eq!(saved.as_deref(), Some(child.as_path()));
    assert_eq!(
        ajax_core::commands::child_worktree::diff_result(&parent_worktree, &base, "half001")
            .unwrap(),
        before
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn child_is_kept_when_its_result_cannot_be_saved() {
    let root = scratch_dir("delegate-runs-invalid-base");
    let parent_worktree = git_repo(&root, "parent-repo");
    let (child, _base, mut run) = ended_child(&parent_worktree, "web/swarm", "badbase01");
    run.base_commit = Some("not-a-valid-id".to_string());
    let directory = BlockingSessionDirectory::new(root.clone());
    directory
        .inner()
        .storage
        .registry_store()
        .create_delegate_run(&run)
        .unwrap();
    let saved = directory
        .runtime_handle()
        .block_on(super::isolation::save_ended(
            directory.inner(),
            &parent_worktree,
            "badbase01",
        ));
    assert!(saved.is_none());
    assert!(child.is_dir());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn startup_removes_ended_child_worktrees() {
    let root = scratch_dir("delegate-runs-startup-teardown");
    let parent_worktree = git_repo(&root, "parent-repo");
    let (child, _base, run) = ended_child(&parent_worktree, "web/swarm", "startup01");
    let directory = BlockingSessionDirectory::new(root.clone());
    directory
        .inner()
        .storage
        .registry_store()
        .create_delegate_run(&run)
        .unwrap();
    let parent = parent("web/swarm", parent_worktree.clone());
    directory.runtime_handle().block_on(async {
        super::resume(&Arc::clone(directory.inner()), vec![parent]);
    });
    poll_until_gone(&child);
    assert!(!child.exists());
    assert!(
        ajax_core::commands::child_worktree::has_result(&parent_worktree, "startup01").unwrap()
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn startup_deletes_results_of_dropped_tasks_only() {
    let root = scratch_dir("delegate-runs-dropped-results");
    let parent_worktree = git_repo(&root, "parent-repo");
    let (live_child, base, live_run) = ended_child(&parent_worktree, "web/swarm", "live001");
    let (dropped_child, _base, dropped_run) = ended_child(&parent_worktree, "web/other", "drop001");
    let (no_row_child, _base, _no_row) = ended_child(&parent_worktree, "web/ghost", "norow001");
    for (child, id) in [
        (live_child.clone(), "live001"),
        (dropped_child.clone(), "drop001"),
        (no_row_child.clone(), "norow001"),
    ] {
        ajax_core::commands::child_worktree::save_result(&child, &base, id).unwrap();
    }
    let storage = super::super::SessionStorage::under(root.clone());
    let store = storage.registry_store();
    store.create_delegate_run(&live_run).unwrap();
    store.create_delegate_run(&dropped_run).unwrap();
    super::isolation::sweep_dropped_results(
        &storage,
        &[parent("web/swarm", parent_worktree.clone())],
    );
    assert!(ajax_core::commands::child_worktree::has_result(&parent_worktree, "live001").unwrap());
    assert!(!ajax_core::commands::child_worktree::has_result(&parent_worktree, "drop001").unwrap());
    assert!(ajax_core::commands::child_worktree::has_result(&parent_worktree, "norow001").unwrap());
    let _ = std::fs::remove_dir_all(root);
}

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
        resources: vec![],
        verify: None,
        group_id: None,
        node_key: None,
        depends_on: vec![],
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

fn request_in_group(
    prompt: &str,
    group_id: &str,
    node_key: &str,
    depends_on: &[&str],
) -> super::SpawnRequest {
    let mut req = read_only_request(prompt);
    req.group_id = Some(group_id.to_string());
    req.node_key = Some(node_key.to_string());
    req.depends_on = depends_on.iter().map(|key| key.to_string()).collect();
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
fn verify_result_is_stored_and_run_still_completes() {
    let dir = scratch_dir("delegate-runs-verify");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let mut req = request("ping");
        req.verify = Some("echo verified; exit 3".to_string());
        let verified = runtime
            .block_on(super::spawn(directory.inner(), &parent, req))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &verified.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        let artifacts: serde_json::Value = serde_json::from_str(&final_run.artifacts_json).unwrap();
        assert_eq!(artifacts["verify"]["exit"], 3);
        assert_eq!(artifacts["verify"]["timed_out"], false);
        assert!(artifacts["verify"]["tail"]
            .as_str()
            .unwrap()
            .contains("verified"));
        assert!(artifacts["message"].as_str().unwrap().contains("pong"));
        let plain = runtime
            .block_on(super::spawn(directory.inner(), &parent, request("pong")))
            .unwrap();
        let plain_run = wait_for(&directory, "web/swarm", &plain.run_id);
        assert_eq!(plain_run.state, DelegateRunState::Completed);
        let plain_artifacts: serde_json::Value =
            serde_json::from_str(&plain_run.artifacts_json).unwrap();
        assert!(plain_artifacts.get("verify").is_none());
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
fn dependent_node_starts_after_dependency_completes() {
    let dir = scratch_dir("delegate-runs-dependency-start");
    let script = acp_fixture_with_args(&fake_acp_fixture(), &dir, &["--codex-modes"]);

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let dependent = runtime
            .block_on(super::spawn(
                directory.inner(),
                &parent,
                request_in_group("pong", "plan", "b", &["a"]),
            ))
            .unwrap();
        assert_eq!(dependent.state, DelegateRunState::Queued);
        let first = runtime
            .block_on(super::spawn(
                directory.inner(),
                &parent,
                request_in_group("ping", "plan", "a", &[]),
            ))
            .unwrap();
        assert_eq!(first.state, DelegateRunState::Running);
        let completed_first = wait_for(&directory, "web/swarm", &first.run_id);
        assert_eq!(completed_first.state, DelegateRunState::Completed);
        let completed_dependent = wait_for(&directory, "web/swarm", &dependent.run_id);
        assert_eq!(completed_dependent.state, DelegateRunState::Completed);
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
    assert!(super::read_only_child(&storage, handle));
    assert!(!super::read_only_child(&storage, "web/swarm~write01"));
    super::insert_for_test(
        directory.inner(),
        &running_row("web/swarm", "web/swarm~write01", "write01", "pong"),
    );
    assert!(!super::read_only_child(&storage, "web/swarm~write01"));
    assert!(!super::read_only_child(&storage, "web/swarm~missing"));
    assert!(!super::read_only_child(&storage, "web/swarm"));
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
        assert!(
            expected.is_dir(),
            "child worktree must be created at {}",
            expected.display()
        );
        let recorded_path = final_run.worktree_path.clone().expect("worktree path");
        assert_eq!(
            canonical(std::path::Path::new(&recorded_path)),
            canonical(&expected)
        );
        let base = final_run.base_commit.clone().expect("base commit");
        assert_eq!(base.len(), 40);
        assert!(parent_worktree.join(".git").exists());

        let acp_cwd = std::fs::read_to_string(&cwd_record).unwrap();
        assert_eq!(
            canonical(std::path::Path::new(acp_cwd.trim())),
            canonical(&expected),
            "child session worktree must be the child worktree"
        );
        assert!(expected.join("tracked.txt").is_file());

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

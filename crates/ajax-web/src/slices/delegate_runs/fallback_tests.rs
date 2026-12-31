use super::super::super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::super::{isolation, ParentTask, SpawnRequest};
use super::super::{native::Native, route_health};
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use ajax_core::{
    models::AgentClient,
    registry::{DelegateAccess, DelegateRun, DelegateRunState},
};
use std::{path::PathBuf, process::Command, time::Duration};

fn parent(handle: &str, worktree_path: PathBuf) -> ParentTask {
    ParentTask {
        handle: handle.to_string(),
        worktree_path,
    }
}

fn wait_for(directory: &BlockingSessionDirectory, task_handle: &str, run_id: &str) -> DelegateRun {
    directory
        .runtime_handle()
        .block_on(super::super::wait(
            directory.inner(),
            task_handle,
            run_id,
            Duration::from_secs(30),
        ))
        .unwrap()
        .expect("run should reach a terminal state")
}

fn base_request(prompt: &str) -> SpawnRequest {
    SpawnRequest {
        harness: AgentClient::Cursor,
        model: "auto".to_string(),
        prompt: prompt.to_string(),
        scope: vec!["crates/ajax-web".to_string()],
        routing: serde_json::json!({ "agent": "cursor" }),
        report_path: None,
        access: DelegateAccess::Write,
        isolation: isolation::SHARED,
        budget_seconds: None,
        group_id: None,
    }
}

fn local_request(auto: bool, kind: Option<&str>) -> SpawnRequest {
    let mut ajax = serde_json::json!({ "auto": auto });
    if let Some(kind) = kind {
        ajax["kind"] = serde_json::json!(kind);
    }
    SpawnRequest {
        harness: AgentClient::Pi,
        model: "local/current".to_string(),
        prompt: "do the work".to_string(),
        scope: vec!["tracked.txt".to_string()],
        routing: serde_json::json!({ "ajax": ajax }),
        report_path: None,
        access: DelegateAccess::Write,
        isolation: isolation::SHARED,
        budget_seconds: None,
        group_id: None,
    }
}

fn poll_unfinished(directory: &BlockingSessionDirectory, handle: &str) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while directory.inner().unfinished_prompt_count(handle) != 1 {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn user_messages(directory: &BlockingSessionDirectory, handle: &str) -> Vec<String> {
    let page = directory
        .inner()
        .retained_transcript_page(handle, None, Some(400));
    page.events
        .iter()
        .filter_map(|envelope| match &envelope.payload {
            super::super::super::SessionServerEvent::Message { role, text, .. }
                if role == "user" =>
            {
                Some(text.clone())
            }
            _ => None,
        })
        .collect()
}

fn git_in(repo: &std::path::Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_repo(root: &std::path::Path, name: &str) -> PathBuf {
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

fn artifacts(run: &DelegateRun) -> serde_json::Value {
    serde_json::from_str(&run.artifacts_json).unwrap()
}

fn native(run: &DelegateRun) -> Native {
    Native::from_routing(&run.routing_json)
}

#[test]
fn local_server_down_moves_an_auto_run_to_deepseek() {
    let dir = scratch_dir("delegate-runs-local-down-auto");
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        let _guard = route_health::set_local_server_result(Err(
            "local model server is down (503)".to_string()
        ));
        route_health::reset_cooldowns();
        let directory = BlockingSessionDirectory::new(dir.clone());
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", dir.clone()),
                local_request(true, None),
            ))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        assert_eq!(final_run.harness, "pi");
        assert_eq!(final_run.model, "opencode-go/deepseek-v4.1-flash");
        let native = native(&final_run);
        assert_eq!(native.attempts.len(), 1);
        assert_eq!(native.attempts[0].reason, "server_down");
        assert_eq!(native.attempts[0].key, "local");
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deepseek_down_moves_an_auto_run_to_cursor() {
    let dir = scratch_dir("delegate-runs-deepseek-down-auto");
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        let _guard = route_health::set_local_server_result(Err(
            "local model server is down (503)".to_string()
        ));
        route_health::reset_cooldowns();
        route_health::mark_down("pi/opencode-go/deepseek-v4.1-flash", "quota");
        let directory = BlockingSessionDirectory::new(dir.clone());
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", dir.clone()),
                local_request(true, None),
            ))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        assert_eq!(final_run.harness, "cursor");
        assert_eq!(final_run.model, "composer-2.5");
        let native = native(&final_run);
        assert_eq!(native.attempts.len(), 1);
        assert_eq!(native.attempts[0].reason, "server_down");
        assert_eq!(native.attempts[0].key, "local");
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn named_local_run_fails_when_the_server_is_down() {
    let dir = scratch_dir("delegate-runs-local-down-named");
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        let _guard = route_health::set_local_server_result(Err(
            "local model server is down (503)".to_string()
        ));
        route_health::reset_cooldowns();
        let directory = BlockingSessionDirectory::new(dir.clone());
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", dir.clone()),
                local_request(false, Some("investigate")),
            ))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Failed);
        assert_eq!(final_run.harness, "pi");
        assert_eq!(final_run.model, "local/current");
        let value = artifacts(&final_run);
        assert!(
            value["error"]
                .as_str()
                .unwrap_or_default()
                .contains("named by the caller"),
            "{value}"
        );
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn server_loss_mid_run_resumes_on_the_next_route() {
    let dir = scratch_dir("delegate-runs-server-loss-mid-run");
    let script = fake_acp_fixture();
    let wrapper = dir.join("acp_hold_first.js");
    let hold = dir.join("hold");
    std::fs::write(
        &wrapper,
        format!(
            "const fs=require('fs');\nconst path=require('path');\nconst hold=path.join(path.dirname(process.argv[1]),'hold');\nif(fs.existsSync(hold)) process.argv.push('--hold-prompt');\nrequire({});\n",
            serde_json::to_string(&script.to_string_lossy().to_string()).unwrap()
        ),
    )
    .unwrap();
    with_test_acp_program(&wrapper, || {
        route_health::reset_cooldowns();
        std::fs::write(&hold, "1").unwrap();
        let directory = BlockingSessionDirectory::new(dir.clone());
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", dir.clone()),
                local_request(true, None),
            ))
            .unwrap();
        assert!(poll_unfinished(&directory, &spawned.session_handle));
        let _ = std::fs::remove_file(&hold);
        let _guard = route_health::set_local_server_result(Err(
            "local model server is down (503)".to_string()
        ));
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        assert_eq!(final_run.harness, "pi");
        assert_eq!(final_run.model, "opencode-go/deepseek-v4.1-flash");
        let native = native(&final_run);
        assert_eq!(native.attempts.len(), 1);
        assert_eq!(native.attempts[0].reason, "server_down");
        assert!(
            user_messages(&directory, &spawned.session_handle)
                .iter()
                .any(|message| message.contains("Ajax attempt 2:")),
            "expected resumed attempt marker in user messages"
        );
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn budget_expiry_is_not_rerun() {
    let dir = scratch_dir("delegate-runs-budget-not-rerun");
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            route_health::reset_cooldowns();
            let directory = BlockingSessionDirectory::new(dir.clone());
            let mut request = local_request(true, None);
            request.budget_seconds = Some(1);
            let spawned = directory
                .runtime_handle()
                .block_on(super::super::spawn(
                    directory.inner(),
                    &parent("web/swarm", dir.clone()),
                    request,
                ))
                .unwrap();
            let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
            assert_eq!(final_run.state, DelegateRunState::Failed);
            assert_eq!(final_run.harness, "pi");
            let value = artifacts(&final_run);
            assert_eq!(value["error"].as_str(), Some("budget exceeded"));
            assert!(native(&final_run).attempts.is_empty());
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restart_does_not_resend_a_resumed_work_order() {
    let dir = scratch_dir("delegate-runs-restart-no-resend");
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--hold-prompt", "--codex-modes"], || {
            route_health::reset_cooldowns();
            let directory = BlockingSessionDirectory::new(dir.clone());
            let mut request = base_request("do the work");
            request.harness = AgentClient::Cursor;
            request.model = "composer-2.5".to_string();
            request.access = DelegateAccess::ReadOnly;
            request.routing = serde_json::json!({
                "ajax": {
                    "auto": true,
                    "kind": "investigate",
                    "attempts": [{
                        "route": "pi/local/current",
                        "key": "local",
                        "reason": "server_down",
                        "detail": "server down",
                    }],
                },
            });
            let spawned = directory
                .runtime_handle()
                .block_on(super::super::spawn(
                    directory.inner(),
                    &parent("web/swarm", dir.clone()),
                    request,
                ))
                .unwrap();
            assert!(poll_unfinished(&directory, &spawned.session_handle));
            directory.runtime_handle().block_on(async {
                super::super::resume(directory.inner(), vec![parent("web/swarm", dir.clone())]);
                tokio::time::sleep(Duration::from_millis(600)).await;
            });
            assert_eq!(
                directory
                    .inner()
                    .unfinished_prompt_count(&spawned.session_handle),
                1
            );
            directory
                .runtime_handle()
                .block_on(super::super::cancel(
                    directory.inner(),
                    "web/swarm",
                    &spawned.run_id,
                ))
                .unwrap();
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn kind_run_records_report_files_and_problems() {
    let dir = scratch_dir("delegate-runs-kind-result-checks");
    let script = fake_acp_fixture();
    let repo = git_repo(&dir, "parent-repo");
    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let mut request = base_request("fix tracked.txt");
        request.harness = AgentClient::Cursor;
        request.model = "composer-2.5".to_string();
        request.scope = vec!["tracked.txt".to_string()];
        request.routing = serde_json::json!({ "ajax": { "kind": "implement", "auto": false } });
        request.isolation = isolation::WORKTREE;
        std::fs::write(repo.join(".gitignore"), ".fake-acp-*\n").unwrap();
        git_in(&repo, &["add", ".gitignore"]);
        git_in(&repo, &["commit", "-q", "-m", "ignore fake acp"]);
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", repo.clone()),
                request,
            ))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        assert!(final_run.base_commit.is_some());
        let value = artifacts(&final_run);
        assert_eq!(value["prompt"].as_str(), Some("fix tracked.txt"));
        assert_eq!(value["files"], serde_json::json!([]));
        let problems = value["problems"].as_array().expect("problems recorded");
        assert!(
            problems
                .iter()
                .any(|problem| problem.as_str() == Some("no structured report")),
            "{value}"
        );
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn shared_writer_result_is_saved_for_discard() {
    let dir = scratch_dir("delegate-runs-shared-save");
    let script = fake_acp_fixture();
    let repo = git_repo(&dir, "parent-repo");
    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let mut request = base_request("research the codebase");
        request.harness = AgentClient::Cursor;
        request.model = "composer-2.5".to_string();
        request.routing = serde_json::json!({ "ajax": { "kind": "research", "auto": false } });
        request.isolation = isolation::SHARED;
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", repo.clone()),
                request,
            ))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        assert!(final_run.base_commit.is_some());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut has_saved = false;
        while std::time::Instant::now() < deadline {
            if ajax_core::commands::child_worktree::has_result(&repo, &spawned.run_id).unwrap() {
                has_saved = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(has_saved, "expected saved shared result for discard");
        let saved = directory
            .runtime_handle()
            .block_on(super::super::isolation::save_ended(
                directory.inner(),
                &repo,
                &spawned.run_id,
            ));
        assert_eq!(saved, None);
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn kind_worktree_child_sees_untracked_parent_files() {
    let dir = scratch_dir("delegate-runs-kind-seed-untracked");
    let script = fake_acp_fixture();
    let repo = git_repo(&dir, "parent-seed");
    std::fs::write(repo.join("note.txt"), "seed me\n").unwrap();
    std::fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let mut request = base_request("inspect seeding");
        request.harness = AgentClient::Cursor;
        request.model = "composer-2.5".to_string();
        request.scope = vec!["note.txt".to_string()];
        request.routing = serde_json::json!({ "ajax": { "kind": "implement", "auto": false } });
        request.isolation = isolation::WORKTREE;
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", repo.clone()),
                request,
            ))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        let base = final_run.base_commit.clone().expect("base commit");
        let note_in_tree = Command::new("git")
            .args(["cat-file", "-e", &format!("{base}:note.txt")])
            .current_dir(&repo)
            .output()
            .unwrap()
            .status
            .success();
        assert!(note_in_tree, "note.txt missing from base commit {base}");
        let env_in_tree = Command::new("git")
            .args(["cat-file", "-e", &format!("{base}:.env")])
            .current_dir(&repo)
            .output()
            .unwrap()
            .status
            .success();
        assert!(!env_in_tree);
        let child_path = final_run.worktree_path.clone().expect("child worktree");
        if std::path::Path::new(&child_path).is_dir() {
            assert!(std::path::Path::new(&child_path).join("note.txt").is_file());
            assert!(!std::path::Path::new(&child_path).join(".env").exists());
        }
        let value = artifacts(&final_run);
        assert_eq!(
            value["not_seeded"].as_array().map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str())
                    .any(|path| path == ".env")
            }),
            Some(true),
            "{value}"
        );
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn auto_shared_writer_moves_when_its_route_is_cooling_down() {
    let dir = scratch_dir("delegate-runs-shared-writer-cooldown");
    let script = fake_acp_fixture();
    let repo = git_repo(&dir, "parent-repo");
    with_test_acp_program(&script, || {
        route_health::reset_cooldowns();
        route_health::mark_down("pi/local/current", "quota");
        let directory = BlockingSessionDirectory::new(dir.clone());
        let mut request = local_request(true, Some("research"));
        request.isolation = isolation::SHARED;
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", repo.clone()),
                request,
            ))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        assert_eq!(final_run.harness, "pi");
        assert_eq!(final_run.model, "opencode-go/deepseek-v4.1-flash");
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn unmanaged_run_is_not_rerouted() {
    let dir = scratch_dir("delegate-runs-unmanaged-no-reroute");
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        let _guard = route_health::set_local_server_result(Err(
            "local model server is down (503)".to_string()
        ));
        route_health::reset_cooldowns();
        let directory = BlockingSessionDirectory::new(dir.clone());
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", dir.clone()),
                SpawnRequest {
                    harness: AgentClient::Pi,
                    model: "local/current".to_string(),
                    prompt: "do the work".to_string(),
                    scope: vec!["tracked.txt".to_string()],
                    routing: serde_json::json!({}),
                    report_path: None,
                    access: DelegateAccess::Write,
                    isolation: isolation::SHARED,
                    budget_seconds: None,
                    group_id: None,
                },
            ))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        assert_eq!(final_run.harness, "pi");
        assert_eq!(final_run.model, "local/current");
        assert!(native(&final_run).attempts.is_empty());
    });
    let _ = std::fs::remove_dir_all(dir);
}

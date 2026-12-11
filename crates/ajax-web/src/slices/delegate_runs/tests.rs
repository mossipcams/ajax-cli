use super::super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use crate::adapters::web_session_acp::with_test_acp_program;
use ajax_core::{models::AgentClient, registry::DelegateRunState};
use std::time::Duration;

fn request(prompt: &str) -> super::SpawnRequest {
    super::SpawnRequest {
        harness: AgentClient::Cursor,
        model: "auto".to_string(),
        prompt: prompt.to_string(),
        scope: vec!["crates/ajax-web".to_string()],
        routing: serde_json::json!({ "agent": "cursor" }),
        report_path: None,
    }
}

fn parent(handle: &str, worktree_path: std::path::PathBuf) -> super::ParentTask {
    super::ParentTask {
        handle: handle.to_string(),
        worktree_path,
    }
}

fn wait_for(
    directory: &BlockingSessionDirectory,
    task_handle: &str,
    run_id: &str,
) -> ajax_core::registry::DelegateRun {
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

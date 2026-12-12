use super::super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::super::SessionServerEvent;
use crate::adapters::web_session_acp::with_test_acp_program;
use ajax_core::{
    models::AgentClient,
    registry::{DelegateRun, DelegateRunState},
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
    }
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

fn running_row(task_handle: &str, session_handle: &str, run_id: &str, prompt: &str) -> DelegateRun {
    let now = unix_ms();
    DelegateRun {
        run_id: run_id.to_string(),
        task_handle: task_handle.to_string(),
        parent_run_id: None,
        session_handle: session_handle.to_string(),
        harness: "cursor".to_string(),
        model: "auto".to_string(),
        scope_json: serde_json::to_string(&["crates/ajax-web".to_string()]).unwrap(),
        routing_json: serde_json::json!({ "agent": "cursor" }).to_string(),
        isolation: "shared".to_string(),
        state: DelegateRunState::Running,
        report_path: None,
        artifacts_json: serde_json::json!({ "prompt": prompt }).to_string(),
        created_unix_ms: now,
        updated_unix_ms: now,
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

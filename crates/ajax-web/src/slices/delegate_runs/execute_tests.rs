use super::super::super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::super::super::{SessionEventEnvelope, SessionServerEvent};
use super::super::{isolation, ParentTask, SpawnRequest};
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use ajax_core::{
    models::AgentClient,
    registry::{DelegateAccess, DelegateRunState},
};
use std::time::Duration;

fn envelope(cursor: usize, payload: SessionServerEvent) -> SessionEventEnvelope {
    SessionEventEnvelope {
        kind: "event".to_string(),
        protocol_version: 1,
        cursor,
        payload,
    }
}

fn message(role: &str, text: &str) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: role.to_string(),
        text: text.to_string(),
        content_blocks: Vec::new(),
        item_id: String::new(),
        message_id: None,
        at_ms: None,
    }
}

#[test]
fn turn_that_ends_in_an_error_after_text_fails_with_both_1851() {
    let events = vec![
        envelope(0, message("user", "ping")),
        envelope(1, message("agent", "partial")),
        envelope(
            2,
            SessionServerEvent::Error {
                message: "Context size has been exceeded.".to_string(),
            },
        ),
    ];
    let (state, artifacts) = super::turn_outcome(&events, true, "ping");
    assert_eq!(state, DelegateRunState::Failed);
    assert_eq!(
        artifacts["error"].as_str(),
        Some("Context size has been exceeded.")
    );
    assert_eq!(artifacts["message"].as_str(), Some("partial"));
    assert_eq!(artifacts["prompt"].as_str(), Some("ping"));
}

#[test]
fn recovered_error_does_not_fail_the_run_1851() {
    let events = vec![
        envelope(0, message("user", "ping")),
        envelope(1, message("agent", "one")),
        envelope(
            2,
            SessionServerEvent::Error {
                message: "boom".to_string(),
            },
        ),
        envelope(3, message("agent", "two")),
        envelope(
            4,
            SessionServerEvent::TurnEnd {
                stop_reason: Some("end_turn".to_string()),
            },
        ),
    ];
    let (state, artifacts) = super::turn_outcome(&events, false, "ping");
    assert_eq!(state, DelegateRunState::Completed);
    assert_eq!(artifacts["message"].as_str(), Some("one\n\ntwo"));
    assert!(artifacts.get("error").is_none());
}

#[test]
fn rate_limited_turn_fails_with_the_limit_note_1851() {
    let events = vec![
        envelope(0, message("user", "ping")),
        envelope(1, message("agent", "partial")),
        envelope(2, message("note", "Claude usage limit: resets 6pm")),
    ];
    let (state, artifacts) = super::turn_outcome(&events, true, "ping");
    assert_eq!(state, DelegateRunState::Failed);
    assert_eq!(
        artifacts["error"].as_str(),
        Some("Claude usage limit: resets 6pm")
    );
}

fn request() -> SpawnRequest {
    SpawnRequest {
        harness: AgentClient::Cursor,
        model: "auto".to_string(),
        prompt: "ping".to_string(),
        scope: vec!["crates/ajax-web".to_string()],
        routing: serde_json::json!({}),
        report_path: None,
        access: DelegateAccess::Write,
        isolation: isolation::SHARED,
        budget_seconds: None,
        group_id: None,
    }
}

#[test]
fn sent_follow_up_is_recorded_in_the_ledger_1851() {
    let dir = scratch_dir("delegate-runs-sent-follow-up");
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            let parent = ParentTask {
                handle: "web/swarm".to_string(),
                worktree_path: dir.clone(),
            };
            let runtime = directory.runtime_handle();
            let spawned = runtime
                .block_on(super::super::spawn(directory.inner(), &parent, request()))
                .unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while directory
                .inner()
                .unfinished_prompt_count(&spawned.session_handle)
                != 1
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(
                directory
                    .inner()
                    .unfinished_prompt_count(&spawned.session_handle),
                1
            );
            runtime
                .block_on(super::super::send(
                    directory.inner(),
                    "web/swarm",
                    &spawned.run_id,
                    "more".to_string(),
                ))
                .unwrap();
            assert_eq!(
                directory
                    .inner()
                    .unfinished_prompt_count(&spawned.session_handle),
                2
            );
            runtime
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
fn failed_prompt_is_read_from_the_ledger_1851() {
    let dir = scratch_dir("delegate-runs-prompt-fail");
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--prompt-fail"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            let parent = ParentTask {
                handle: "web/swarm".to_string(),
                worktree_path: dir.clone(),
            };
            let runtime = directory.runtime_handle();
            let spawned = runtime
                .block_on(super::super::spawn(directory.inner(), &parent, request()))
                .unwrap();
            let run = runtime
                .block_on(super::super::wait(
                    directory.inner(),
                    "web/swarm",
                    &spawned.run_id,
                    Duration::from_secs(30),
                ))
                .unwrap()
                .expect("terminal");
            assert_eq!(run.state, DelegateRunState::Failed);
            let artifacts: serde_json::Value = serde_json::from_str(&run.artifacts_json).unwrap();
            assert!(
                artifacts["error"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("prompt failed"),
                "{artifacts}"
            );
            assert!(directory
                .inner()
                .last_prompt_interrupted(&spawned.session_handle));
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

fn parent(handle: &str, worktree_path: std::path::PathBuf) -> super::super::ParentTask {
    super::super::ParentTask {
        handle: handle.to_string(),
        worktree_path,
    }
}

fn request_with_budget(prompt: &str, budget_seconds: u64) -> super::super::SpawnRequest {
    let mut req = request();
    req.budget_seconds = Some(budget_seconds);
    req.prompt = prompt.to_string();
    req
}

fn hanging_acp_fixture(script: &std::path::Path, dir: &std::path::Path) -> std::path::PathBuf {
    let wrapper = dir.join("acp-hold.js");
    std::fs::write(
        &wrapper,
        format!(
            "process.argv.push('--hold-prompt');\nrequire({});\n",
            serde_json::to_string(&script.to_string_lossy().to_string()).unwrap()
        ),
    )
    .unwrap();
    wrapper
}

fn wait_for(
    directory: &BlockingSessionDirectory,
    task_handle: &str,
    run_id: &str,
) -> ajax_core::registry::DelegateRun {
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

#[test]
fn queued_run_enforces_its_budget_after_it_starts() {
    let dir = scratch_dir("delegate-runs-queued-budget");
    let script = fake_acp_fixture();
    let hanging_script = hanging_acp_fixture(&script, &dir);

    with_test_acp_program(&hanging_script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent("web/swarm", dir.clone());
        let runtime = directory.runtime_handle();
        let first = runtime
            .block_on(super::super::spawn(directory.inner(), &parent, request()))
            .unwrap();
        let second = runtime
            .block_on(super::super::spawn(
                directory.inner(),
                &parent,
                request_with_budget("hold-second", 1),
            ))
            .unwrap();
        assert_eq!(first.state, DelegateRunState::Running);
        assert_eq!(second.state, DelegateRunState::Queued);
        runtime
            .block_on(super::super::cancel(
                directory.inner(),
                "web/swarm",
                &first.run_id,
            ))
            .unwrap();
        let failed = wait_for(&directory, "web/swarm", &second.run_id);
        assert_eq!(failed.state, DelegateRunState::Failed);
        let artifacts: serde_json::Value = serde_json::from_str(&failed.artifacts_json).unwrap();
        assert_eq!(artifacts["error"].as_str(), Some("budget exceeded"));
    });
    let _ = std::fs::remove_dir_all(dir);
}

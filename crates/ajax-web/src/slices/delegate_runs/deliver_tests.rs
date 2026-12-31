use super::super::super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::super::{isolation, ParentTask, SpawnRequest};
use super::{prompt_already_delivered, prompt_already_delivered_resumed};
use crate::adapters::web_session_acp::with_test_acp_program;
use crate::adapters::web_session_store::prompt_ledger::{self, PromptLedger};
use ajax_core::{
    models::AgentClient,
    registry::{DelegateAccess, DelegateRun, DelegateRunState},
};
use std::{path::PathBuf, process::Command, time::Duration};

fn persist_ledger(directory: &BlockingSessionDirectory, handle: &str, ledger: &PromptLedger) {
    let storage = directory.inner().execution_storages_for_test()[0];
    prompt_ledger::try_persist(
        &storage.registry_store(),
        &storage.state_dir,
        handle,
        ledger,
    )
    .expect("persist ledger");
}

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

#[test]
fn queued_prompt_counts_as_already_delivered_without_transcript_user_message() {
    let dir = scratch_dir("delegate-deliver-queued");
    let handle = "web/delegate-deliver-queued";
    let directory = BlockingSessionDirectory::new(dir.clone());
    let mut ledger = PromptLedger::default();
    ledger.upsert_queued(
        "run-first".to_string(),
        "work".to_string(),
        "work".to_string(),
        Vec::new(),
    );
    persist_ledger(&directory, handle, &ledger);
    assert!(prompt_already_delivered(directory.inner(), handle));
    assert!(directory
        .inner()
        .retained_transcript_page(handle, None, Some(400))
        .events
        .iter()
        .all(|envelope| !matches!(
            &envelope.payload,
            crate::slices::web_session::SessionServerEvent::Message { role, .. } if role == "user"
        )));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn resumed_attempt_treats_its_own_queued_ledger_entry_as_already_delivered() {
    let dir = scratch_dir("delegate-deliver-resumed-ledger");
    let handle = "web/delegate-deliver-resumed-ledger";
    let directory = BlockingSessionDirectory::new(dir.clone());
    let mut ledger = PromptLedger::default();
    ledger.upsert_queued(
        "run-stale-1".to_string(),
        "old".to_string(),
        "old".to_string(),
        Vec::new(),
    );
    assert!(ledger.mark_dispatching("run-stale-1"));
    ledger.upsert_queued(
        "run-resume-2".to_string(),
        "work".to_string(),
        "work".to_string(),
        Vec::new(),
    );
    persist_ledger(&directory, handle, &ledger);
    assert!(directory.inner().unfinished_prompt_count(handle) > 1);
    assert!(prompt_already_delivered_resumed(
        directory.inner(),
        handle,
        "run-resume",
        2,
    ));
    assert!(!prompt_already_delivered_resumed(
        directory.inner(),
        handle,
        "run-resume",
        3,
    ));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn spawn_without_kind_sends_the_raw_prompt() {
    let dir = scratch_dir("delegate-runs-raw-prompt");
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let spawned = directory
            .runtime_handle()
            .block_on(super::super::spawn(
                directory.inner(),
                &parent("web/swarm", dir.clone()),
                base_request("ping"),
            ))
            .unwrap();
        let final_run = wait_for(&directory, "web/swarm", &spawned.run_id);
        assert_eq!(final_run.state, DelegateRunState::Completed);
        assert_eq!(
            user_messages(&directory, &spawned.session_handle),
            vec!["ping".to_string()]
        );
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn review_with_no_change_fails_without_prompting() {
    let dir = scratch_dir("delegate-runs-review-no-change");
    let script = fake_acp_fixture();
    let repo = git_repo(&dir, "parent-review");
    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let mut request = base_request("review the tree");
        request.harness = AgentClient::Cursor;
        request.model = "composer-2.5".to_string();
        request.access = DelegateAccess::ReadOnly;
        request.routing = serde_json::json!({ "ajax": { "kind": "review", "auto": false } });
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
        assert_eq!(final_run.state, DelegateRunState::Failed);
        assert_eq!(
            artifacts(&final_run)["error"].as_str(),
            Some("there is no change to review")
        );
        assert_eq!(
            directory
                .inner()
                .unfinished_prompt_count(&spawned.session_handle),
            0
        );
        assert!(user_messages(&directory, &spawned.session_handle).is_empty());
    });
    let _ = std::fs::remove_dir_all(dir);
}

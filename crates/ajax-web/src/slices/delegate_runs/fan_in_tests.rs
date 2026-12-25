use super::super::super::test_support::{
    fake_acp_fixture, pump_until, scratch_dir, BlockingSessionDirectory,
};
use super::super::super::SessionServerEvent;
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use ajax_core::{
    agent_notification::AgentNotification,
    models::{AgentClient, Task, TaskId},
    registry::{DelegateAccess, DelegateRun, DelegateRunState, InMemoryRegistry, Registry},
};
use std::{path::Path, sync::Arc, time::Duration};

const PARENT: &str = "web/swarm";

fn parent(worktree_path: std::path::PathBuf) -> super::super::ParentTask {
    super::super::ParentTask {
        handle: PARENT.to_string(),
        worktree_path,
    }
}

fn group_request(prompt: &str, group: &str, report_slug: &str) -> super::super::SpawnRequest {
    super::super::SpawnRequest {
        harness: AgentClient::Cursor,
        model: "auto".to_string(),
        prompt: prompt.to_string(),
        scope: vec!["crates/ajax-web".to_string()],
        routing: serde_json::json!({ "agent": "cursor" }),
        report_path: Some(format!("reports/{report_slug}.md")),
        access: DelegateAccess::ReadOnly,
        isolation: super::super::isolation::SHARED,
        budget_seconds: None,
        group_id: Some(group.to_string()),
    }
}

fn ungrouped_request(prompt: &str) -> super::super::SpawnRequest {
    super::super::SpawnRequest {
        harness: AgentClient::Cursor,
        model: "auto".to_string(),
        prompt: prompt.to_string(),
        scope: vec!["crates/ajax-web".to_string()],
        routing: serde_json::json!({ "agent": "cursor" }),
        report_path: None,
        access: DelegateAccess::Write,
        isolation: super::super::isolation::SHARED,
        budget_seconds: None,
        group_id: None,
    }
}

fn seed_task(directory: &BlockingSessionDirectory, dir: &Path, task_id: &str) {
    let task = Task::new(
        TaskId::new(task_id),
        "web",
        "swarm",
        "Swarm",
        "ajax/swarm",
        "main",
        dir,
        "web-swarm",
        "task",
        AgentClient::Cursor,
    );
    let store = directory.inner().storage.registry_store();
    let mut registry = InMemoryRegistry::default();
    registry.create_task(task).unwrap();
    let revision = store.current_revision().unwrap();
    store.save_if_revision(&registry, revision).unwrap();
}

fn row(run_id: &str, report_slug: &str, group: &str, state: DelegateRunState) -> DelegateRun {
    let now = super::super::unix_ms();
    DelegateRun {
        run_id: run_id.to_string(),
        task_handle: PARENT.to_string(),
        parent_run_id: None,
        session_handle: format!("{PARENT}~{run_id}"),
        harness: "cursor".to_string(),
        model: "auto".to_string(),
        scope_json: serde_json::to_string(&["crates/ajax-web".to_string()]).unwrap(),
        routing_json: serde_json::json!({ "agent": "cursor" }).to_string(),
        isolation: "shared".to_string(),
        base_commit: None,
        worktree_path: None,
        apply_state: None,
        access: DelegateAccess::ReadOnly,
        group_id: Some(group.to_string()),
        state,
        report_path: Some(format!("reports/{report_slug}.md")),
        artifacts_json: serde_json::json!({ "prompt": "ping" }).to_string(),
        deadline_unix_ms: None,
        budget_seconds: None,
        created_unix_ms: now,
        updated_unix_ms: now,
    }
}

fn wait_for(directory: &BlockingSessionDirectory, run_id: &str) -> DelegateRun {
    directory
        .runtime_handle()
        .block_on(super::super::wait(
            directory.inner(),
            PARENT,
            run_id,
            Duration::from_secs(30),
        ))
        .unwrap()
        .expect("run should reach a terminal state")
}

fn follow_ups(events: &[SessionServerEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionServerEvent::Message { role, text, .. }
                if role == "user" && text.contains("has finished: no run in it is still") =>
            {
                Some(text.clone())
            }
            _ => None,
        })
        .collect()
}

fn parent_follow_ups(directory: &Arc<super::super::TaskSessionDirectory>) -> Vec<String> {
    let page = directory.retained_transcript_page(PARENT, None, Some(400));
    let events = page
        .events
        .into_iter()
        .map(|envelope| envelope.payload)
        .collect::<Vec<_>>();
    follow_ups(&events)
}

#[test]
fn group_fan_in_delivers_one_follow_up_after_the_last_node() {
    let dir = scratch_dir("delegate-fan-in");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--codex-modes"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            let parent = parent(dir.clone());
            seed_task(&directory, &dir, "task-swarm");
            let runtime = directory.runtime_handle();
            let api = runtime
                .block_on(super::super::spawn(
                    directory.inner(),
                    &parent,
                    group_request("ping", "swarm", "api"),
                ))
                .unwrap();
            let web = runtime
                .block_on(super::super::spawn(
                    directory.inner(),
                    &parent,
                    group_request("pong", "swarm", "web"),
                ))
                .unwrap();
            assert_eq!(api.state, DelegateRunState::Running);
            assert_eq!(web.state, DelegateRunState::Running);
            assert_eq!(
                wait_for(&directory, &api.run_id).state,
                DelegateRunState::Completed
            );
            assert_eq!(
                wait_for(&directory, &web.run_id).state,
                DelegateRunState::Completed
            );

            pump_until(&directory, PARENT, Duration::from_secs(15), |events| {
                follow_ups(events).len() == 1
            });
            runtime.block_on(super::notify_group_done(
                directory.inner(),
                PARENT,
                Some("swarm"),
            ));

            let delivered = parent_follow_ups(directory.inner());
            assert_eq!(delivered.len(), 1, "{delivered:?}");
            let prompt = &delivered[0];
            assert!(prompt.contains("group `swarm`"), "{prompt}");
            assert!(
                prompt.contains(&format!("{} — completed", api.run_id)),
                "{prompt}"
            );
            assert!(
                prompt.contains(&format!("{} — completed", web.run_id)),
                "{prompt}"
            );
            assert!(prompt.contains("report reports/api.md"), "{prompt}");
            assert!(
                prompt.ends_with(
                    "Decide what to do next: retry failed nodes, apply the results, or Create PR."
                ),
                "{prompt}"
            );
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn retry_after_a_settle_delivers_a_second_follow_up() {
    let dir = scratch_dir("delegate-fan-in-retry");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--codex-modes"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            let parent = parent(dir.clone());
            seed_task(&directory, &dir, "task-retry");
            let runtime = directory.runtime_handle();
            for (prompt, report_slug) in [("ping", "api"), ("pong", "web")] {
                runtime
                    .block_on(super::super::spawn(
                        directory.inner(),
                        &parent,
                        group_request(prompt, "retry", report_slug),
                    ))
                    .unwrap();
            }
            pump_until(&directory, PARENT, Duration::from_secs(15), |events| {
                follow_ups(events).len() == 1
            });
            runtime.block_on(super::notify_group_done(
                directory.inner(),
                PARENT,
                Some("retry"),
            ));
            assert_eq!(parent_follow_ups(directory.inner()).len(), 1);

            let retried = runtime
                .block_on(super::super::spawn(
                    directory.inner(),
                    &parent,
                    group_request("ping again", "retry", "api"),
                ))
                .unwrap();
            assert_eq!(
                wait_for(&directory, &retried.run_id).state,
                DelegateRunState::Completed
            );
            pump_until(&directory, PARENT, Duration::from_secs(15), |events| {
                follow_ups(events).len() == 2
            });
            runtime.block_on(super::notify_group_done(
                directory.inner(),
                PARENT,
                Some("retry"),
            ));

            let delivered = parent_follow_ups(directory.inner());
            assert_eq!(delivered.len(), 2, "{delivered:?}");
            let retry_prompt = &delivered[1];
            assert!(
                retry_prompt.contains(&format!("{} — completed", retried.run_id)),
                "{retry_prompt}"
            );
            assert_eq!(
                retry_prompt
                    .lines()
                    .filter(|line| line.starts_with("- "))
                    .count(),
                3,
                "{retry_prompt}"
            );
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cancelling_the_last_open_node_delivers_one_follow_up() {
    let dir = scratch_dir("delegate-fan-in-cancel");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--codex-modes"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            seed_task(&directory, &dir, "task-cancel");
            super::super::insert_for_test(
                directory.inner(),
                &row(
                    "run-done",
                    "api",
                    "cancel-group",
                    DelegateRunState::Completed,
                ),
            );
            super::super::insert_for_test(
                directory.inner(),
                &row("run-open", "web", "cancel-group", DelegateRunState::Queued),
            );

            let cancelled = directory
                .runtime_handle()
                .block_on(super::super::cancel(directory.inner(), PARENT, "run-open"))
                .unwrap()
                .expect("run should still exist");
            assert_eq!(cancelled.state, DelegateRunState::Cancelled);

            pump_until(&directory, PARENT, Duration::from_secs(15), |events| {
                follow_ups(events).len() == 1
            });
            let delivered = parent_follow_ups(directory.inner());
            assert_eq!(delivered.len(), 1, "{delivered:?}");
            let prompt = &delivered[0];
            assert!(prompt.contains("group `cancel-group`"), "{prompt}");
            assert!(prompt.contains("run-done — completed"), "{prompt}");
            assert!(prompt.contains("run-open — cancelled"), "{prompt}");
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn fan_in_prompt_names_the_group_title_and_id() {
    let dir = scratch_dir("delegate-fan-in-title");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--codex-modes"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            seed_task(&directory, &dir, "task-title");
            directory
                .inner()
                .group_open(PARENT, Some("review"), Some("Review swarm"))
                .expect("open group");
            super::super::insert_for_test(
                directory.inner(),
                &row(
                    "run-title-done",
                    "api",
                    "review",
                    DelegateRunState::Completed,
                ),
            );
            super::super::insert_for_test(
                directory.inner(),
                &row("run-title-open", "web", "review", DelegateRunState::Queued),
            );

            directory
                .runtime_handle()
                .block_on(super::super::cancel(
                    directory.inner(),
                    PARENT,
                    "run-title-open",
                ))
                .unwrap()
                .expect("run should still exist");

            pump_until(&directory, PARENT, Duration::from_secs(15), |events| {
                follow_ups(events).len() == 1
            });
            let delivered = parent_follow_ups(directory.inner());
            assert_eq!(delivered.len(), 1, "{delivered:?}");
            let prompt = &delivered[0];
            assert!(prompt.starts_with(
                "Delegate group \"Review swarm\" (`review`) has finished: no run in it is still queued or running."
            ), "{prompt}");
            let task = Task::new(
                TaskId::new("task-title"),
                "web",
                "swarm",
                "Swarm",
                "ajax/swarm",
                "main",
                &dir,
                "web-swarm",
                "task",
                AgentClient::Cursor,
            );
            let notification = super::group_done_notification(
                &task,
                "review",
                Some(&"Review swarm".to_string()),
                "group:episode".to_string(),
                vec![],
            );
            let AgentNotification::GroupDone { group_id, .. } = notification else {
                panic!("expected group done notification");
            };
            assert_eq!(group_id, "review");
            assert!(prompt.contains("run-title-done — completed"), "{prompt}");
            assert!(prompt.contains("run-title-open — cancelled"), "{prompt}");
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn run_without_group_produces_no_follow_up() {
    let dir = scratch_dir("delegate-fan-in-ungrouped");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let parent = parent(dir.clone());
        seed_task(&directory, &dir, "task-ungrouped");
        let runtime = directory.runtime_handle();
        let spawned = runtime
            .block_on(super::super::spawn(
                directory.inner(),
                &parent,
                ungrouped_request("ping"),
            ))
            .unwrap();
        assert_eq!(
            wait_for(&directory, &spawned.run_id).state,
            DelegateRunState::Completed
        );
        runtime.block_on(super::notify_group_done(directory.inner(), PARENT, None));

        assert!(parent_follow_ups(directory.inner()).is_empty());
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn group_settle_pushes_the_phone_once_and_repeat_notify_is_silent() {
    let dir = scratch_dir("delegate-fan-in-push");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--codex-modes"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            seed_task(&directory, &dir, "task-push");
            for (run_id, report_slug, state) in [
                ("run-push-done", "api", DelegateRunState::Completed),
                ("run-push-failed", "web", DelegateRunState::Failed),
                ("run-push-open", "docs", DelegateRunState::Queued),
            ] {
                super::super::insert_for_test(
                    directory.inner(),
                    &row(run_id, report_slug, "phones", state),
                );
            }
            let recorder = crate::slices::push::record_pushes();
            let runtime = directory.runtime_handle();
            runtime
                .block_on(super::super::cancel(
                    directory.inner(),
                    PARENT,
                    "run-push-open",
                ))
                .unwrap()
                .expect("run should still exist");

            let pushes = recorder.matching(":phones:");
            assert_eq!(pushes.len(), 1, "one phone push per settle: {pushes:?}");
            assert_eq!(pushes[0].title, "Delegate group done");
            assert_eq!(pushes[0].body, "1 of 3 done, 1 failed");

            runtime.block_on(super::notify_group_done(
                directory.inner(),
                PARENT,
                Some("phones"),
            ));
            assert_eq!(
                recorder.matching(":phones:").len(),
                1,
                "a repeat notify for the same settle must not push again"
            );
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failed_group_delivery_is_retried_until_it_succeeds_1869() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let attempts = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counter = std::sync::Arc::clone(&attempts);
    let delivered = runtime.block_on(async move {
        super::retry_delivery(
            &[
                Duration::from_millis(1),
                Duration::from_millis(1),
                Duration::from_millis(1),
            ],
            move || {
                let counter = std::sync::Arc::clone(&counter);
                async move {
                    let mut count = counter.lock().unwrap();
                    *count += 1;
                    if *count <= 2 {
                        Err("delivery failed".to_string())
                    } else {
                        Ok(true)
                    }
                }
            },
        )
        .await
    });
    assert_eq!(*attempts.lock().unwrap(), 3);
    assert!(delivered);
}

#[test]
fn group_delivery_gives_up_after_the_last_delay_1869() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let attempts = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counter = std::sync::Arc::clone(&attempts);
    let delivered = runtime.block_on(async move {
        super::retry_delivery(
            &[
                Duration::from_millis(1),
                Duration::from_millis(1),
                Duration::from_millis(1),
            ],
            move || {
                let counter = std::sync::Arc::clone(&counter);
                async move {
                    *counter.lock().unwrap() += 1;
                    Err("delivery failed".to_string())
                }
            },
        )
        .await
    });
    assert_eq!(*attempts.lock().unwrap(), 3);
    assert!(!delivered);
}

#[test]
fn released_group_claim_can_be_taken_again_1869() {
    let episode_id = "group:1869-release-test:unique";
    assert!(super::claim(episode_id));
    assert!(!super::claim(episode_id));
    super::release_claim(episode_id);
    assert!(super::claim(episode_id));
}

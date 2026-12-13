use super::super::super::test_support::{
    fake_acp_fixture, pump_until, scratch_dir, BlockingSessionDirectory,
};
use super::super::super::SessionServerEvent;
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use ajax_core::{
    models::{AgentClient, Task, TaskId},
    registry::{
        DelegateAccess, DelegateGroup, DelegateGroupState, DelegateRun, DelegateRunState,
        GroupApproval, InMemoryRegistry, Registry,
    },
};
use std::{path::Path, sync::Arc, time::Duration};

const PARENT: &str = "web/swarm";

fn parent(worktree_path: std::path::PathBuf) -> super::super::ParentTask {
    super::super::ParentTask {
        handle: PARENT.to_string(),
        worktree_path,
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

fn seed_group(directory: &BlockingSessionDirectory, group_id: &str, deadline_unix_ms: Option<i64>) {
    let now = super::super::unix_ms();
    let group = DelegateGroup {
        group_id: group_id.to_string(),
        task_handle: PARENT.to_string(),
        title: String::new(),
        state: DelegateGroupState::Open,
        deadline_unix_ms,
        max_attempts: 3,
        approval: GroupApproval::None,
        created_unix_ms: now,
        updated_unix_ms: now,
    };
    directory
        .inner()
        .storage
        .registry_store()
        .create_delegate_group(&group)
        .unwrap();
}

fn seed_run(
    directory: &BlockingSessionDirectory,
    group_id: &str,
    run_id: &str,
    node_key: &str,
    state: DelegateRunState,
    depends_on: &[&str],
) {
    let now = super::super::unix_ms();
    let run = DelegateRun {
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
        resources: vec![],
        group_id: Some(group_id.to_string()),
        node_key: Some(node_key.to_string()),
        depends_on: depends_on.iter().map(|key| key.to_string()).collect(),
        state,
        report_path: None,
        artifacts_json: serde_json::json!({ "prompt": "ping" }).to_string(),
        deadline_unix_ms: None,
        budget_seconds: None,
        created_unix_ms: now,
        updated_unix_ms: now,
    };
    directory
        .inner()
        .storage
        .registry_store()
        .create_delegate_run(&run)
        .unwrap();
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

fn group_state(directory: &BlockingSessionDirectory, group_id: &str) -> DelegateGroupState {
    directory
        .inner()
        .storage
        .registry_store()
        .delegate_group(group_id)
        .unwrap()
        .expect("group should exist")
        .state
}

fn run_state(directory: &BlockingSessionDirectory, run_id: &str) -> DelegateRunState {
    directory
        .inner()
        .storage
        .registry_store()
        .delegate_run(run_id)
        .unwrap()
        .expect("run should exist")
        .state
}

fn wait_for_group_state(
    directory: &BlockingSessionDirectory,
    group_id: &str,
    want: DelegateGroupState,
) {
    for _ in 0..500 {
        if group_state(directory, group_id) == want {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("group {group_id} never reached {want:?}");
}

#[test]
fn group_deadline_cancels_active_runs_and_delivers_one_follow_up() {
    let dir = scratch_dir("delegate-group-deadline");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--codex-modes"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            seed_task(&directory, &dir, "task-deadline");
            let past = super::super::unix_ms() - 1_000;
            seed_group(&directory, "deadline-past", Some(past));
            seed_run(
                &directory,
                "deadline-past",
                "queued-node",
                "api",
                DelegateRunState::Queued,
                &[],
            );
            seed_run(
                &directory,
                "deadline-past",
                "running-node",
                "web",
                DelegateRunState::Running,
                &[],
            );
            let group = directory
                .inner()
                .storage
                .registry_store()
                .delegate_group("deadline-past")
                .unwrap()
                .unwrap();
            let runtime = directory.runtime_handle();
            runtime.block_on(async {
                super::arm(directory.inner(), &group);
            });

            wait_for_group_state(&directory, "deadline-past", DelegateGroupState::Cancelled);
            pump_until(&directory, PARENT, Duration::from_secs(15), |events| {
                follow_ups(events).len() == 1
            });
            runtime.block_on(super::super::fan_in::notify_group_done(
                directory.inner(),
                PARENT,
                Some("deadline-past"),
            ));

            assert_eq!(
                group_state(&directory, "deadline-past"),
                DelegateGroupState::Cancelled
            );
            assert_eq!(
                run_state(&directory, "queued-node"),
                DelegateRunState::Cancelled
            );
            assert_eq!(
                run_state(&directory, "running-node"),
                DelegateRunState::Cancelled
            );
            let delivered = parent_follow_ups(directory.inner());
            assert_eq!(delivered.len(), 1, "{delivered:?}");
            assert!(
                delivered[0].contains("group `deadline-past`"),
                "{delivered:?}"
            );
            assert!(delivered[0].contains("api — cancelled"), "{delivered:?}");
            assert!(delivered[0].contains("web — cancelled"), "{delivered:?}");
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn group_without_a_deadline_is_left_running() {
    let dir = scratch_dir("delegate-group-deadline-none");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--codex-modes"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            seed_task(&directory, &dir, "task-no-deadline");
            seed_group(&directory, "deadline-none", None);
            seed_run(
                &directory,
                "deadline-none",
                "queued-node",
                "api",
                DelegateRunState::Queued,
                &["web"],
            );
            seed_run(
                &directory,
                "deadline-none",
                "running-node",
                "web",
                DelegateRunState::Running,
                &[],
            );
            let runtime = directory.runtime_handle();
            runtime.block_on(async {
                super::arm_for_task(directory.inner(), PARENT);
                tokio::time::sleep(Duration::from_millis(200)).await;
            });

            assert_eq!(
                group_state(&directory, "deadline-none"),
                DelegateGroupState::Open
            );
            assert_eq!(
                run_state(&directory, "queued-node"),
                DelegateRunState::Queued
            );
            assert_eq!(
                run_state(&directory, "running-node"),
                DelegateRunState::Running
            );
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn resume_arms_the_deadline_of_an_open_group() {
    let dir = scratch_dir("delegate-group-deadline-resume");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--codex-modes"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            let parent = parent(dir.clone());
            seed_task(&directory, &dir, "task-resume-deadline");
            let past = super::super::unix_ms() - 1_000;
            seed_group(&directory, "deadline-resume", Some(past));
            seed_run(
                &directory,
                "deadline-resume",
                "waiting-node",
                "api",
                DelegateRunState::Queued,
                &["missing"],
            );
            let runtime = directory.runtime_handle();
            runtime.block_on(async {
                super::super::resume(directory.inner(), vec![parent]);
            });

            wait_for_group_state(&directory, "deadline-resume", DelegateGroupState::Cancelled);
            pump_until(&directory, PARENT, Duration::from_secs(15), |events| {
                follow_ups(events).len() == 1
            });
            assert_eq!(
                group_state(&directory, "deadline-resume"),
                DelegateGroupState::Cancelled
            );
            assert_eq!(
                run_state(&directory, "waiting-node"),
                DelegateRunState::Cancelled
            );
            assert_eq!(parent_follow_ups(directory.inner()).len(), 1);
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deadline_of_a_closed_group_is_a_noop() {
    let dir = scratch_dir("delegate-group-deadline-closed");
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--codex-modes"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            seed_task(&directory, &dir, "task-closed-deadline");
            let past = super::super::unix_ms() - 1_000;
            seed_group(&directory, "deadline-closed", Some(past));
            seed_run(
                &directory,
                "deadline-closed",
                "done-node",
                "api",
                DelegateRunState::Completed,
                &[],
            );
            directory
                .inner()
                .group_close(PARENT, "deadline-closed")
                .expect("group closes");
            let group = directory
                .inner()
                .storage
                .registry_store()
                .delegate_group("deadline-closed")
                .unwrap()
                .unwrap();
            let runtime = directory.runtime_handle();
            runtime.block_on(async {
                super::arm(directory.inner(), &group);
                directory
                    .inner()
                    .group_deadline(PARENT, "deadline-closed")
                    .await
                    .expect("an expired deadline of a closed group is ignored");
                tokio::time::sleep(Duration::from_millis(200)).await;
            });

            assert_eq!(
                group_state(&directory, "deadline-closed"),
                DelegateGroupState::Done
            );
            assert_eq!(
                run_state(&directory, "done-node"),
                DelegateRunState::Completed
            );
            assert!(parent_follow_ups(directory.inner()).is_empty());
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

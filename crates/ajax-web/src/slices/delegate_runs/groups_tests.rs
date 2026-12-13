use super::super::super::test_support::{scratch_dir, BlockingSessionDirectory};
use super::super::fixtures::delegate_run;
use super::super::{
    insert_for_test, parse_spawn, spawn, DelegateRun, DelegateRunState, ParentTask,
};
use ajax_core::registry::DelegateGroupState;
use std::path::PathBuf;

fn directory(label: &str) -> BlockingSessionDirectory {
    BlockingSessionDirectory::new(scratch_dir(label))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime")
}

fn run(
    task_handle: &str,
    run_id: &str,
    group_id: &str,
    node_key: &str,
    depends_on: &[&str],
    state: DelegateRunState,
    created_unix_ms: i64,
) -> DelegateRun {
    DelegateRun {
        group_id: Some(group_id.to_string()),
        node_key: Some(node_key.to_string()),
        depends_on: depends_on.iter().map(|key| (*key).to_string()).collect(),
        created_unix_ms,
        updated_unix_ms: created_unix_ms,
        ..delegate_run(task_handle, run_id, state)
    }
}

fn insert(directory: &BlockingSessionDirectory, runs: &[DelegateRun]) {
    for run in runs {
        insert_for_test(directory.inner(), run);
    }
}

#[test]
fn open_creates_group_with_generated_id() {
    let directory = directory("group-open");
    let group = directory
        .inner()
        .group_open("web/swarm", None, Some("plan"), None, None)
        .expect("group opens");
    assert_eq!(group.task_handle, "web/swarm");
    assert_eq!(group.title, "plan");
    assert_eq!(group.state, DelegateGroupState::Open);
    assert!(group.group_id.starts_with("grp-"));
}

#[test]
fn open_with_id_is_idempotent() {
    let directory = directory("group-open-id");
    let first = directory
        .inner()
        .group_open("web/swarm", Some("g1"), Some("plan"), None, None)
        .expect("group opens");
    let second = directory
        .inner()
        .group_open("web/swarm", Some("g1"), None, None, None)
        .expect("group reopens");
    assert_eq!(first, second);
    assert_eq!(second.title, "plan");
}

#[test]
fn open_hides_another_tasks_group() {
    let directory = directory("group-open-other-task");
    directory
        .inner()
        .group_open("api/fix-auth", Some("g1"), None, None, None)
        .expect("group opens");
    let error = directory
        .inner()
        .group_open("web/swarm", Some("g1"), None, None, None)
        .expect_err("other task is rejected");
    assert_eq!(error.0, 404);
}

#[test]
fn status_lists_only_group_runs() {
    let directory = directory("group-status");
    directory
        .inner()
        .group_open("web/swarm", Some("g1"), None, None, None)
        .expect("group opens");
    insert(
        &directory,
        &[
            run(
                "web/swarm",
                "r1",
                "g1",
                "a",
                &[],
                DelegateRunState::Queued,
                10,
            ),
            run(
                "web/swarm",
                "r2",
                "g2",
                "b",
                &[],
                DelegateRunState::Queued,
                20,
            ),
        ],
    );
    let (group, runs) = directory
        .inner()
        .group_status("web/swarm", "g1")
        .expect("status");
    assert_eq!(group.group_id, "g1");
    assert_eq!(
        runs.iter()
            .map(|run| run.run_id.as_str())
            .collect::<Vec<_>>(),
        vec!["r1"]
    );
}

#[test]
fn status_hides_another_tasks_group() {
    let directory = directory("group-status-other-task");
    directory
        .inner()
        .group_open("api/fix-auth", Some("g1"), None, None, None)
        .expect("group opens");
    let error = directory
        .inner()
        .group_status("web/swarm", "g1")
        .expect_err("other task is rejected");
    assert_eq!(error.0, 404);
}

#[test]
fn cancel_cancels_active_runs_and_marks_group_cancelled() {
    let directory = directory("group-cancel");
    runtime().block_on(async {
        directory
            .inner()
            .group_open("web/swarm", Some("g1"), None, None, None)
            .expect("group opens");
        insert(
            &directory,
            &[
                run(
                    "web/swarm",
                    "r1",
                    "g1",
                    "a",
                    &[],
                    DelegateRunState::Queued,
                    10,
                ),
                run(
                    "web/swarm",
                    "r2",
                    "g1",
                    "b",
                    &[],
                    DelegateRunState::Completed,
                    20,
                ),
            ],
        );
        let (group, runs) = directory
            .inner()
            .group_cancel("web/swarm", "g1")
            .await
            .expect("cancel");
        assert_eq!(group.state, DelegateGroupState::Cancelled);
        let states: Vec<(String, DelegateRunState)> = runs
            .iter()
            .map(|run| (run.run_id.clone(), run.state))
            .collect();
        assert_eq!(
            states,
            vec![
                ("r1".to_string(), DelegateRunState::Cancelled),
                ("r2".to_string(), DelegateRunState::Completed),
            ]
        );
    });
}

#[test]
fn cancel_hides_another_tasks_group() {
    let directory = directory("group-cancel-other-task");
    runtime().block_on(async {
        directory
            .inner()
            .group_open("api/fix-auth", Some("g1"), None, None, None)
            .expect("group opens");
        let error = directory
            .inner()
            .group_cancel("web/swarm", "g1")
            .await
            .expect_err("other task is rejected");
        assert_eq!(error.0, 404);
        let group = directory
            .inner()
            .group_status("api/fix-auth", "g1")
            .expect("owner still sees the group")
            .0;
        assert_eq!(group.state, DelegateGroupState::Open);
    });
}

#[test]
fn close_refuses_active_runs_then_marks_done() {
    let directory = directory("group-close");
    directory
        .inner()
        .group_open("web/swarm", Some("g1"), None, None, None)
        .expect("group opens");
    insert(
        &directory,
        &[run(
            "web/swarm",
            "r1",
            "g1",
            "a",
            &[],
            DelegateRunState::Running,
            10,
        )],
    );
    let error = directory
        .inner()
        .group_close("web/swarm", "g1")
        .expect_err("active runs block close");
    assert_eq!(error, (400, "group has active runs".to_string()));
    directory
        .inner()
        .storage
        .registry_store()
        .update_delegate_run_state("r1", DelegateRunState::Completed, None, 11, None)
        .expect("run completes");
    let directory_state = directory
        .inner()
        .group_close("web/swarm", "g1")
        .expect("close succeeds")
        .0;
    assert_eq!(directory_state.state, DelegateGroupState::Done);
}

#[test]
fn fail_node_cancels_transitive_dependents_only() {
    let directory = directory("group-fail-node");
    runtime().block_on(async {
        directory
            .inner()
            .group_open("web/swarm", Some("g1"), None, None, None)
            .expect("group opens");
        insert(
            &directory,
            &[
                run(
                    "web/swarm",
                    "r-a",
                    "g1",
                    "a",
                    &[],
                    DelegateRunState::Queued,
                    10,
                ),
                run(
                    "web/swarm",
                    "r-b",
                    "g1",
                    "b",
                    &["a"],
                    DelegateRunState::Queued,
                    20,
                ),
                run(
                    "web/swarm",
                    "r-c",
                    "g1",
                    "c",
                    &["b"],
                    DelegateRunState::Queued,
                    30,
                ),
                run(
                    "web/swarm",
                    "r-d",
                    "g1",
                    "d",
                    &[],
                    DelegateRunState::Queued,
                    40,
                ),
            ],
        );
        let (_, runs, cancelled) = directory
            .inner()
            .group_fail_node("web/swarm", "g1", "a")
            .await
            .expect("fail node");
        assert_eq!(
            cancelled,
            vec!["r-a".to_string(), "r-b".to_string(), "r-c".to_string()]
        );
        let states: Vec<(&str, DelegateRunState)> = runs
            .iter()
            .map(|run| (run.run_id.as_str(), run.state))
            .collect();
        assert_eq!(
            states,
            vec![
                ("r-a", DelegateRunState::Cancelled),
                ("r-b", DelegateRunState::Cancelled),
                ("r-c", DelegateRunState::Cancelled),
                ("r-d", DelegateRunState::Queued),
            ]
        );
    });
}

#[test]
fn fail_node_rejects_unknown_node() {
    let directory = directory("group-fail-node-unknown");
    runtime().block_on(async {
        directory
            .inner()
            .group_open("web/swarm", Some("g1"), None, None, None)
            .expect("group opens");
        insert(
            &directory,
            &[run(
                "web/swarm",
                "r-a",
                "g1",
                "a",
                &[],
                DelegateRunState::Queued,
                10,
            )],
        );
        let error = directory
            .inner()
            .group_fail_node("web/swarm", "g1", "zzz")
            .await
            .expect_err("unknown node is rejected");
        assert_eq!(error.0, 404);
    });
}

#[test]
fn ensure_open_for_spawn_creates_missing_group() {
    let directory = directory("group-ensure-open");
    super::ensure_attempt_allowed(directory.inner(), "web/swarm", "g9", None)
        .expect("group is created");
    let group = directory
        .inner()
        .group_status("web/swarm", "g9")
        .expect("group exists")
        .0;
    assert_eq!(group.state, DelegateGroupState::Open);
}

#[test]
fn mark_running_moves_open_group_only() {
    let directory = directory("group-mark-running");
    directory
        .inner()
        .group_open("web/swarm", Some("g1"), None, None, None)
        .expect("group opens");
    super::mark_running(directory.inner(), Some("g1"));
    assert_eq!(
        directory
            .inner()
            .group_status("web/swarm", "g1")
            .expect("status")
            .0
            .state,
        DelegateGroupState::Running
    );
    directory
        .inner()
        .group_open("web/swarm", Some("g2"), None, None, None)
        .expect("group opens");
    directory
        .inner()
        .storage
        .registry_store()
        .update_delegate_group_state("g2", DelegateGroupState::Cancelled, 20)
        .expect("group cancelled");
    super::mark_running(directory.inner(), Some("g2"));
    assert_eq!(
        directory
            .inner()
            .group_status("web/swarm", "g2")
            .expect("status")
            .0
            .state,
        DelegateGroupState::Cancelled
    );
}
#[test]
fn spawn_rejects_closed_group() {
    let directory = directory("group-spawn-closed");
    runtime().block_on(async {
        directory
            .inner()
            .group_open("web/swarm", Some("g1"), None, None, None)
            .expect("group opens");
        directory
            .inner()
            .group_close("web/swarm", "g1")
            .expect("group closes");
        let parent = ParentTask {
            handle: "web/swarm".to_string(),
            worktree_path: PathBuf::from("/tmp/ajax-group-spawn"),
        };
        let request = parse_spawn(&serde_json::json!({
            "prompt": "wire the panel",
            "harness": "cursor",
            "group": "g1",
            "node": "a",
        }))
        .expect("request parses");
        let error = spawn(directory.inner(), &parent, request)
            .await
            .expect_err("closed group rejects spawn");
        assert_eq!(error, "group closed");
    });
}

#[test]
fn open_stores_the_group_budget_and_attempt_limit() {
    let directory = directory("group-open-limits");
    let before = super::unix_ms();
    let group = directory
        .inner()
        .group_open("web/swarm", Some("g1"), None, Some(60), Some(2))
        .expect("group opens");
    assert_eq!(group.max_attempts, 2);
    let deadline = group.deadline_unix_ms.expect("deadline is stored");
    assert!(
        (before + 60_000..=super::unix_ms() + 60_000).contains(&deadline),
        "{deadline}"
    );
    let unbounded = directory
        .inner()
        .group_open("web/swarm", Some("g2"), None, None, None)
        .expect("group opens");
    assert_eq!(unbounded.deadline_unix_ms, None);
    assert_eq!(unbounded.max_attempts, 3);
}

#[test]
fn open_rejects_out_of_range_limits() {
    let directory = directory("group-open-invalid-limits");
    for (budget, attempts) in [(Some(0), None), (Some(86_401), None), (None, Some(0))] {
        let error = directory
            .inner()
            .group_open("web/swarm", Some("g1"), None, budget, attempts)
            .expect_err("invalid limits are rejected");
        assert_eq!(error.0, 400);
    }
    let error = directory
        .inner()
        .group_open("web/swarm", Some("g1"), None, None, Some(11))
        .expect_err("invalid attempt limit is rejected");
    assert_eq!(error.0, 400);
    assert_eq!(error.1, "invalid max_attempts");
}

#[test]
fn spawn_gate_rejects_attempts_over_max_but_allows_other_nodes() {
    let directory = directory("group-max-attempts");
    directory
        .inner()
        .group_open("web/swarm", Some("g1"), None, None, Some(2))
        .expect("group opens");
    insert(
        &directory,
        &[
            run(
                "web/swarm",
                "r1",
                "g1",
                "a",
                &[],
                DelegateRunState::Failed,
                10,
            ),
            run(
                "web/swarm",
                "r2",
                "g1",
                "a",
                &[],
                DelegateRunState::Completed,
                20,
            ),
        ],
    );
    let error = directory
        .inner()
        .group_spawn_gate("web/swarm", "g1", Some("a"))
        .expect_err("third attempt is rejected");
    assert_eq!(error.0, 400);
    assert_eq!(error.1, "max attempts reached");
    directory
        .inner()
        .group_spawn_gate("web/swarm", "g1", Some("b"))
        .expect("another node has attempts left");
    directory
        .inner()
        .group_spawn_gate("web/swarm", "g1", None)
        .expect("a node-less run is not capped");
}

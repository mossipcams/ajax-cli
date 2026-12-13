use super::tests::{
    accept, active_ctx, ci_runner, fail_run_1, refresh_ci, set_task, task0, CiRunner,
    FAILURE_CHECKS,
};
use super::{load_state, pending_notification_at, store_state, FOLLOW_UP_AFTER_SECS};
use crate::agent_notification::AgentNotification;
use crate::commands::CommandContext;
use crate::registry::{
    DelegateAccess, DelegateRun, DelegateRunState, InMemoryRegistry, SqliteRegistryStore,
};
use crate::runtime_refresh::tests::task_fixture;

fn delegate_store(tag: &str, runs: &[DelegateRun]) -> (std::path::PathBuf, SqliteRegistryStore) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "ajax-ci-monitor-{tag}-{}-{nanos}.db",
        std::process::id()
    ));
    let store = SqliteRegistryStore::new(&path);
    for run in runs {
        store.create_delegate_run(run).expect("delegate run row");
    }
    (path, store)
}

fn delegate_run(run_id: &str, group_id: Option<&str>, state: DelegateRunState) -> DelegateRun {
    DelegateRun {
        run_id: run_id.to_string(),
        task_handle: task_fixture().qualified_handle(),
        parent_run_id: None,
        session_handle: format!("{run_id}-session"),
        harness: "pi".to_string(),
        model: "auto".to_string(),
        scope_json: "[]".to_string(),
        routing_json: "{}".to_string(),
        isolation: "worktree".to_string(),
        base_commit: None,
        worktree_path: None,
        apply_state: None,
        access: DelegateAccess::Write,
        resources: Vec::new(),
        group_id: group_id.map(str::to_string),
        node_key: Some("node-a".to_string()),
        depends_on: Vec::new(),
        state,
        report_path: None,
        artifacts_json: "{}".to_string(),
        deadline_unix_ms: None,
        budget_seconds: None,
        created_unix_ms: 1,
        updated_unix_ms: 1,
    }
}

fn notified_ctx(
    tag: &str,
    runs: &[DelegateRun],
) -> (
    CommandContext<InMemoryRegistry>,
    CiRunner,
    SqliteRegistryStore,
) {
    let (state_db, store) = delegate_store(tag, runs);
    let mut ctx = active_ctx();
    ctx.runtime_paths.state_db = state_db;
    let mut runner = ci_runner("2222222", FAILURE_CHECKS);
    refresh_ci(&mut ctx, &mut runner, 1000);
    accept(set_task(&mut ctx));
    (ctx, runner, store)
}

fn follow_up_due_at(ctx: &CommandContext<InMemoryRegistry>) -> u64 {
    load_state(&task0(&ctx.registry))
        .prompted_at
        .expect("prompted_at")
        + FOLLOW_UP_AFTER_SECS
}

#[test]
fn follow_up_is_held_while_a_delegate_group_is_open() {
    let (mut ctx, mut runner, store) = notified_ctx(
        "group-open",
        &[delegate_run(
            "run-1",
            Some("group-1"),
            DelegateRunState::Running,
        )],
    );
    let due = follow_up_due_at(&ctx);

    refresh_ci(&mut ctx, &mut runner, due);
    let task = task0(&ctx.registry);
    assert!(load_state(&task).delegate_group_open);
    assert!(
        pending_notification_at(&task, due).is_none(),
        "an open delegate group holds the follow-up"
    );

    store
        .update_delegate_run_state("run-1", DelegateRunState::Completed, None, 2, None)
        .expect("close the group");
    refresh_ci(&mut ctx, &mut runner, due + 1);
    let task = task0(&ctx.registry);
    assert!(!load_state(&task).delegate_group_open);
    let follow_up =
        pending_notification_at(&task, due + 1).expect("follow-up once the group closes");
    assert!(matches!(
        follow_up,
        AgentNotification::FollowUp { attempt: 1, .. }
    ));
}

#[test]
fn only_open_grouped_delegate_runs_hold_the_follow_up() {
    let (mut ctx, mut runner, _store) = notified_ctx(
        "group-filters",
        &[
            delegate_run("run-1", None, DelegateRunState::Running),
            delegate_run("run-2", Some("group-1"), DelegateRunState::Completed),
        ],
    );
    let due = follow_up_due_at(&ctx);

    refresh_ci(&mut ctx, &mut runner, due);
    let task = task0(&ctx.registry);
    assert!(!load_state(&task).delegate_group_open);
    let follow_up = pending_notification_at(&task, due).expect("follow-up without an open group");
    assert!(matches!(
        follow_up,
        AgentNotification::FollowUp { attempt: 1, .. }
    ));
}

#[test]
fn open_delegate_group_does_not_hold_the_first_failure_notification() {
    let mut task = task_fixture();
    assert!(fail_run_1(&mut task));
    let mut state = load_state(&task);
    state.delegate_group_open = true;
    store_state(&mut task, &state);

    let notification = pending_notification_at(&task, 10_000).expect("first notification");
    assert!(matches!(notification, AgentNotification::CiFailed { .. }));
}

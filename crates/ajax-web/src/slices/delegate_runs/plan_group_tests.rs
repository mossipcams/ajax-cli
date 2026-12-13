use super::tests::run_with_access;
use super::{plan_cancels, plan_starts};
use ajax_core::registry::{DelegateAccess, DelegateRun, DelegateRunState};

#[test]
fn queued_run_starts_when_dependency_completed() {
    let runs = vec![
        node_run(
            "web/swarm",
            "r-a",
            "plan",
            "a",
            &[],
            DelegateRunState::Completed,
            100,
        ),
        node_run(
            "web/swarm",
            "r-b",
            "plan",
            "b",
            &["a"],
            DelegateRunState::Queued,
            200,
        ),
    ];
    assert_eq!(plan_starts(&runs), vec!["r-b".to_string()]);
}

#[test]
fn queued_run_waits_for_running_dependency_and_skips_to_next() {
    let runs = vec![
        node_run(
            "web/swarm",
            "r-a",
            "plan",
            "a",
            &[],
            DelegateRunState::Running,
            100,
        ),
        node_run(
            "web/swarm",
            "r-b",
            "plan",
            "b",
            &["a"],
            DelegateRunState::Queued,
            200,
        ),
        node_run(
            "web/swarm",
            "r-c",
            "plan",
            "c",
            &[],
            DelegateRunState::Queued,
            300,
        ),
    ];
    assert_eq!(plan_starts(&runs), vec!["r-c".to_string()]);
}

#[test]
fn failed_dependency_never_unblocks_queued_run() {
    let runs = vec![
        node_run(
            "web/swarm",
            "r-a",
            "plan",
            "a",
            &[],
            DelegateRunState::Failed,
            100,
        ),
        node_run(
            "web/swarm",
            "r-b",
            "plan",
            "b",
            &["a"],
            DelegateRunState::Queued,
            200,
        ),
    ];
    assert!(plan_starts(&runs).is_empty());
}

#[test]
fn completed_retry_attempt_satisfies_dependency() {
    let runs = vec![
        node_run(
            "web/swarm",
            "r-a-1",
            "plan",
            "a",
            &[],
            DelegateRunState::Failed,
            100,
        ),
        node_run(
            "web/swarm",
            "r-a-2",
            "plan",
            "a",
            &[],
            DelegateRunState::Completed,
            200,
        ),
        node_run(
            "web/swarm",
            "r-b",
            "plan",
            "b",
            &["a"],
            DelegateRunState::Queued,
            300,
        ),
    ];
    assert_eq!(plan_starts(&runs), vec!["r-b".to_string()]);
}

#[test]
fn same_node_key_in_another_group_does_not_satisfy_dependency() {
    let runs = vec![
        node_run(
            "web/swarm",
            "r-a",
            "other",
            "a",
            &[],
            DelegateRunState::Completed,
            100,
        ),
        node_run(
            "web/swarm",
            "r-b",
            "plan",
            "b",
            &["a"],
            DelegateRunState::Queued,
            200,
        ),
    ];
    assert!(plan_starts(&runs).is_empty());
}

fn failed_node(task_handle: &str, group_id: &str, node_key: &str) -> Vec<(String, String, String)> {
    vec![(
        task_handle.to_string(),
        group_id.to_string(),
        node_key.to_string(),
    )]
}

fn node(run_id: &str, node_key: &str, depends_on: &[&str], state: DelegateRunState) -> DelegateRun {
    node_run(
        "web/swarm",
        run_id,
        "plan",
        node_key,
        depends_on,
        state,
        100,
    )
}

#[test]
fn queued_direct_dependent_is_cancelled() {
    let runs = vec![
        node("ra", "a", &[], DelegateRunState::Failed),
        node("rb", "b", &["a"], DelegateRunState::Queued),
    ];
    assert_eq!(
        plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
        vec!["rb".to_string()]
    );
    assert!(plan_cancels(&runs, &[]).is_empty());
}

#[test]
fn queued_transitive_dependents_are_cancelled() {
    let runs = vec![
        node("ra", "a", &[], DelegateRunState::Failed),
        node("rb", "b", &["a"], DelegateRunState::Queued),
        node("rc", "c", &["b"], DelegateRunState::Queued),
        node("rd", "d", &[], DelegateRunState::Queued),
    ];
    assert_eq!(
        plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
        vec!["rb".to_string(), "rc".to_string()]
    );
}

#[test]
fn only_queued_dependents_are_cancelled() {
    let runs = vec![
        node("rd", "d", &["a"], DelegateRunState::Completed),
        node("rr", "r", &["a"], DelegateRunState::Running),
        node("rq", "q", &["a"], DelegateRunState::Queued),
    ];
    assert_eq!(
        plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
        vec!["rq".to_string()]
    );
}

#[test]
fn other_groups_and_tasks_are_untouched() {
    let mut other_group = node("ro", "b", &["a"], DelegateRunState::Queued);
    other_group.group_id = Some("other".to_string());
    let mut other_task = node("rt", "b", &["a"], DelegateRunState::Queued);
    other_task.task_handle = "web/other".to_string();
    let runs = vec![
        node("rb", "b", &["a"], DelegateRunState::Queued),
        other_group,
        other_task,
    ];
    assert_eq!(
        plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
        vec!["rb".to_string()]
    );
    assert_eq!(
        plan_cancels(&runs, &failed_node("web/swarm", "other", "a")),
        vec!["ro".to_string()]
    );
    assert_eq!(
        plan_cancels(&runs, &failed_node("web/other", "plan", "a")),
        vec!["rt".to_string()]
    );
    assert!(plan_cancels(&runs, &failed_node("web/other", "other", "a")).is_empty());
}

#[test]
fn cycles_terminate() {
    let runs = vec![
        node("ra", "a", &["b"], DelegateRunState::Queued),
        node("rb", "b", &["a"], DelegateRunState::Queued),
    ];
    assert!(plan_cancels(&runs, &[]).is_empty());
    assert_eq!(
        plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
        vec!["ra".to_string(), "rb".to_string()]
    );
}
fn node_run(
    task_handle: &str,
    run_id: &str,
    group_id: &str,
    node_key: &str,
    depends_on: &[&str],
    state: DelegateRunState,
    created_unix_ms: i64,
) -> DelegateRun {
    let mut run = run_with_access(
        task_handle,
        run_id,
        state,
        created_unix_ms,
        DelegateAccess::ReadOnly,
    );
    run.group_id = Some(group_id.to_string());
    run.node_key = Some(node_key.to_string());
    run.depends_on = depends_on.iter().map(|key| key.to_string()).collect();
    run
}

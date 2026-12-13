use super::super::fixtures::delegate_run;
use super::plan_starts;
use ajax_core::registry::{DelegateAccess, DelegateRun, DelegateRunState};

fn run(
    task_handle: &str,
    run_id: &str,
    state: DelegateRunState,
    created_unix_ms: i64,
) -> DelegateRun {
    DelegateRun {
        created_unix_ms,
        updated_unix_ms: created_unix_ms,
        ..delegate_run(task_handle, run_id, state)
    }
}
pub(super) fn run_with_access(
    task_handle: &str,
    run_id: &str,
    state: DelegateRunState,
    created_unix_ms: i64,
    access: DelegateAccess,
) -> DelegateRun {
    let mut run = run(task_handle, run_id, state, created_unix_ms);
    run.access = access;
    run
}
fn run_with_resources(
    task_handle: &str,
    run_id: &str,
    state: DelegateRunState,
    created_unix_ms: i64,
    access: DelegateAccess,
    resources: Vec<String>,
) -> DelegateRun {
    let mut run = run_with_access(task_handle, run_id, state, created_unix_ms, access);
    run.resources = resources;
    run
}

#[test]
fn empty_input_starts_nothing() {
    assert!(plan_starts(&[]).is_empty());
}

#[test]
fn one_queued_run_is_started() {
    let runs = vec![run("web/swarm", "r1", DelegateRunState::Queued, 100)];
    assert_eq!(plan_starts(&runs), vec!["r1".to_string()]);
}

#[test]
fn queued_run_behind_running_is_not_started() {
    let runs = vec![
        run("web/swarm", "r1", DelegateRunState::Running, 100),
        run("web/swarm", "r2", DelegateRunState::Queued, 200),
    ];
    assert!(plan_starts(&runs).is_empty());
}

#[test]
fn two_tasks_each_start_their_queued_run() {
    let runs = vec![
        run("web/swarm", "r1", DelegateRunState::Queued, 100),
        run("web/other", "r2", DelegateRunState::Queued, 200),
    ];
    let mut starts = plan_starts(&runs);
    starts.sort();
    assert_eq!(starts, vec!["r1".to_string(), "r2".to_string()]);
}

#[test]
fn fifo_picks_the_oldest_queued() {
    let runs = vec![
        run("web/swarm", "r-b", DelegateRunState::Queued, 200),
        run("web/swarm", "r-a", DelegateRunState::Queued, 100),
    ];
    assert_eq!(plan_starts(&runs), vec!["r-a".to_string()]);
}

#[test]
fn tie_on_created_breaks_by_run_id() {
    let runs = vec![
        run("web/swarm", "r2", DelegateRunState::Queued, 100),
        run("web/swarm", "r1", DelegateRunState::Queued, 100),
    ];
    assert_eq!(plan_starts(&runs), vec!["r1".to_string()]);
}

#[test]
fn terminal_rows_are_ignored() {
    let runs = vec![
        run("web/swarm", "done", DelegateRunState::Completed, 100),
        run("web/swarm", "failed", DelegateRunState::Failed, 200),
        run("web/swarm", "cancelled", DelegateRunState::Cancelled, 300),
        run("web/swarm", "r1", DelegateRunState::Queued, 400),
    ];
    assert_eq!(plan_starts(&runs), vec!["r1".to_string()]);
}
#[test]
fn three_queued_read_only_runs_all_start() {
    let runs = vec![
        run_with_access(
            "web/swarm",
            "r1",
            DelegateRunState::Queued,
            100,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r2",
            DelegateRunState::Queued,
            200,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r3",
            DelegateRunState::Queued,
            300,
            DelegateAccess::ReadOnly,
        ),
    ];
    let mut starts = plan_starts(&runs);
    starts.sort();
    assert_eq!(
        starts,
        vec!["r1".to_string(), "r2".to_string(), "r3".to_string()]
    );
}

#[test]
fn four_queued_read_only_runs_start_three() {
    let runs = vec![
        run_with_access(
            "web/swarm",
            "r1",
            DelegateRunState::Queued,
            100,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r2",
            DelegateRunState::Queued,
            200,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r3",
            DelegateRunState::Queued,
            300,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r4",
            DelegateRunState::Queued,
            400,
            DelegateAccess::ReadOnly,
        ),
    ];
    let mut starts = plan_starts(&runs);
    starts.sort();
    assert_eq!(
        starts,
        vec!["r1".to_string(), "r2".to_string(), "r3".to_string()]
    );
}

#[test]
fn running_write_with_queued_read_only_starts_read_only() {
    let runs = vec![
        run_with_access(
            "web/swarm",
            "r1",
            DelegateRunState::Running,
            100,
            DelegateAccess::Write,
        ),
        run_with_access(
            "web/swarm",
            "r2",
            DelegateRunState::Queued,
            200,
            DelegateAccess::ReadOnly,
        ),
    ];
    assert_eq!(plan_starts(&runs), vec!["r2".to_string()]);
}

#[test]
fn running_write_with_queued_write_starts_nothing() {
    let runs = vec![
        run_with_access(
            "web/swarm",
            "r1",
            DelegateRunState::Running,
            100,
            DelegateAccess::Write,
        ),
        run_with_access(
            "web/swarm",
            "r2",
            DelegateRunState::Queued,
            200,
            DelegateAccess::Write,
        ),
    ];
    assert!(plan_starts(&runs).is_empty());
}

#[test]
fn queued_write_write_read_only_starts_first_write_and_read_only() {
    let runs = vec![
        run_with_access(
            "web/swarm",
            "w1",
            DelegateRunState::Queued,
            100,
            DelegateAccess::Write,
        ),
        run_with_access(
            "web/swarm",
            "w2",
            DelegateRunState::Queued,
            200,
            DelegateAccess::Write,
        ),
        run_with_access(
            "web/swarm",
            "r1",
            DelegateRunState::Queued,
            300,
            DelegateAccess::ReadOnly,
        ),
    ];
    let mut starts = plan_starts(&runs);
    starts.sort();
    assert_eq!(starts, vec!["r1".to_string(), "w1".to_string()]);
}

fn worktree_run(run_id: &str, scope: &[&str], created_unix_ms: i64) -> DelegateRun {
    let mut run = run_with_access(
        "web/swarm",
        run_id,
        DelegateRunState::Queued,
        created_unix_ms,
        DelegateAccess::Write,
    );
    run.isolation = super::super::isolation::WORKTREE.to_string();
    run.scope_json = serde_json::to_string(scope).unwrap();
    run
}

#[test]
fn two_worktree_writers_with_disjoint_scopes_both_start() {
    let runs = vec![
        worktree_run("w1", &["crates/ajax-web"], 100),
        worktree_run("w2", &["crates/ajax-core"], 200),
    ];
    let mut starts = plan_starts(&runs);
    starts.sort();
    assert_eq!(starts, vec!["w1".to_string(), "w2".to_string()]);
}

#[test]
fn overlapping_worktree_scopes_start_only_the_older() {
    let runs = vec![
        worktree_run("w-old", &["crates/ajax-web/src/slices"], 100),
        worktree_run("w-new", &["crates/ajax-web"], 200),
    ];
    assert_eq!(plan_starts(&runs), vec!["w-old".to_string()]);
}

#[test]
fn worktree_writer_and_shared_writer_both_start() {
    let runs = vec![
        worktree_run("w1", &["crates/ajax-web"], 100),
        run_with_access(
            "web/swarm",
            "s1",
            DelegateRunState::Queued,
            200,
            DelegateAccess::Write,
        ),
    ];
    let mut starts = plan_starts(&runs);
    starts.sort();
    assert_eq!(starts, vec!["s1".to_string(), "w1".to_string()]);
}

#[test]
fn cap_counts_existing_running_runs() {
    let runs = vec![
        run_with_access(
            "web/swarm",
            "r0",
            DelegateRunState::Running,
            50,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r1",
            DelegateRunState::Running,
            60,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r2",
            DelegateRunState::Queued,
            100,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r3",
            DelegateRunState::Queued,
            200,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r4",
            DelegateRunState::Queued,
            300,
            DelegateAccess::ReadOnly,
        ),
    ];
    assert_eq!(plan_starts(&runs), vec!["r2".to_string()]);
}

#[test]
fn full_cap_starts_nothing() {
    let runs = vec![
        run_with_access(
            "web/swarm",
            "r0",
            DelegateRunState::Running,
            50,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r1",
            DelegateRunState::Running,
            60,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r2",
            DelegateRunState::Running,
            70,
            DelegateAccess::ReadOnly,
        ),
        run_with_access(
            "web/swarm",
            "r3",
            DelegateRunState::Queued,
            100,
            DelegateAccess::ReadOnly,
        ),
    ];
    assert!(plan_starts(&runs).is_empty());
}

#[test]
fn two_queued_gpu_read_only_runs_start_only_the_oldest() {
    let runs = vec![
        run_with_resources(
            "web/swarm",
            "r-old",
            DelegateRunState::Queued,
            100,
            DelegateAccess::ReadOnly,
            vec!["gpu".to_string()],
        ),
        run_with_resources(
            "web/swarm",
            "r-new",
            DelegateRunState::Queued,
            200,
            DelegateAccess::ReadOnly,
            vec!["gpu".to_string()],
        ),
    ];
    assert_eq!(plan_starts(&runs), vec!["r-old".to_string()]);
}

#[test]
fn running_gpu_blocks_queued_gpu() {
    let runs = vec![
        run_with_resources(
            "web/swarm",
            "r1",
            DelegateRunState::Running,
            100,
            DelegateAccess::ReadOnly,
            vec!["gpu".to_string()],
        ),
        run_with_resources(
            "web/swarm",
            "r2",
            DelegateRunState::Queued,
            200,
            DelegateAccess::ReadOnly,
            vec!["gpu".to_string()],
        ),
    ];
    assert!(plan_starts(&runs).is_empty());
}

#[test]
fn running_gpu_does_not_block_queued_untagged_read_only() {
    let runs = vec![
        run_with_resources(
            "web/swarm",
            "r1",
            DelegateRunState::Running,
            100,
            DelegateAccess::ReadOnly,
            vec!["gpu".to_string()],
        ),
        run_with_access(
            "web/swarm",
            "r2",
            DelegateRunState::Queued,
            200,
            DelegateAccess::ReadOnly,
        ),
    ];
    assert_eq!(plan_starts(&runs), vec!["r2".to_string()]);
}

#[test]
fn different_resource_tags_do_not_block_each_other() {
    let runs = vec![
        run_with_resources(
            "web/swarm",
            "r1",
            DelegateRunState::Running,
            100,
            DelegateAccess::ReadOnly,
            vec!["gpu".to_string()],
        ),
        run_with_resources(
            "web/swarm",
            "r2",
            DelegateRunState::Queued,
            200,
            DelegateAccess::ReadOnly,
            vec!["local-model".to_string()],
        ),
    ];
    assert_eq!(plan_starts(&runs), vec!["r2".to_string()]);
}

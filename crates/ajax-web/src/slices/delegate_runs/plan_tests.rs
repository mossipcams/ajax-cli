use super::super::fixtures::delegate_run;
use super::plan_starts;

const CAP: usize = 5;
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
fn run_with_access(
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
fn local_run(
    task_handle: &str,
    run_id: &str,
    state: DelegateRunState,
    created_unix_ms: i64,
    access: DelegateAccess,
) -> DelegateRun {
    let mut run = run_with_access(task_handle, run_id, state, created_unix_ms, access);
    run.model = "local/current".to_string();
    run
}
#[test]
fn empty_input_starts_nothing() {
    assert!(plan_starts(&[], CAP).is_empty());
}

#[test]
fn one_queued_run_is_started() {
    let runs = vec![run("web/swarm", "r1", DelegateRunState::Queued, 100)];
    assert_eq!(plan_starts(&runs, CAP), vec!["r1".to_string()]);
}

#[test]
fn queued_run_behind_running_is_not_started() {
    let runs = vec![
        run("web/swarm", "r1", DelegateRunState::Running, 100),
        run("web/swarm", "r2", DelegateRunState::Queued, 200),
    ];
    assert!(plan_starts(&runs, CAP).is_empty());
}

#[test]
fn two_tasks_each_start_their_queued_run() {
    let runs = vec![
        run("web/swarm", "r1", DelegateRunState::Queued, 100),
        run("web/other", "r2", DelegateRunState::Queued, 200),
    ];
    let mut starts = plan_starts(&runs, CAP);
    starts.sort();
    assert_eq!(starts, vec!["r1".to_string(), "r2".to_string()]);
}

#[test]
fn fifo_picks_the_oldest_queued() {
    let runs = vec![
        run("web/swarm", "r-b", DelegateRunState::Queued, 200),
        run("web/swarm", "r-a", DelegateRunState::Queued, 100),
    ];
    assert_eq!(plan_starts(&runs, CAP), vec!["r-a".to_string()]);
}

#[test]
fn tie_on_created_breaks_by_run_id() {
    let runs = vec![
        run("web/swarm", "r2", DelegateRunState::Queued, 100),
        run("web/swarm", "r1", DelegateRunState::Queued, 100),
    ];
    assert_eq!(plan_starts(&runs, CAP), vec!["r1".to_string()]);
}

#[test]
fn terminal_rows_are_ignored() {
    let runs = vec![
        run("web/swarm", "done", DelegateRunState::Completed, 100),
        run("web/swarm", "failed", DelegateRunState::Failed, 200),
        run("web/swarm", "cancelled", DelegateRunState::Cancelled, 300),
        run("web/swarm", "r1", DelegateRunState::Queued, 400),
    ];
    assert_eq!(plan_starts(&runs, CAP), vec!["r1".to_string()]);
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
    let mut starts = plan_starts(&runs, CAP);
    starts.sort();
    assert_eq!(
        starts,
        vec!["r1".to_string(), "r2".to_string(), "r3".to_string()]
    );
}

#[test]
fn four_queued_read_only_runs_start_three_with_lower_cap() {
    let runs: Vec<DelegateRun> = (1..=4)
        .map(|n| {
            run_with_access(
                "web/swarm",
                &format!("r{n}"),
                DelegateRunState::Queued,
                n * 100,
                DelegateAccess::ReadOnly,
            )
        })
        .collect();
    let mut starts = plan_starts(&runs, 3);
    starts.sort();
    assert_eq!(
        starts,
        vec!["r1".to_string(), "r2".to_string(), "r3".to_string()]
    );
}

#[test]
fn six_queued_read_only_runs_start_five() {
    let runs: Vec<DelegateRun> = (1..=6)
        .map(|n| {
            run_with_access(
                "web/swarm",
                &format!("r{n}"),
                DelegateRunState::Queued,
                n * 100,
                DelegateAccess::ReadOnly,
            )
        })
        .collect();
    let mut starts = plan_starts(&runs, CAP);
    starts.sort();
    assert_eq!(
        starts,
        vec![
            "r1".to_string(),
            "r2".to_string(),
            "r3".to_string(),
            "r4".to_string(),
            "r5".to_string()
        ]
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
    assert_eq!(plan_starts(&runs, CAP), vec!["r2".to_string()]);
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
    assert!(plan_starts(&runs, CAP).is_empty());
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
    let mut starts = plan_starts(&runs, CAP);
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

fn sandbox_run(run_id: &str, scope: &[&str], created_unix_ms: i64) -> DelegateRun {
    let mut run = worktree_run(run_id, scope, created_unix_ms);
    run.isolation = super::super::isolation::SANDBOX.to_string();
    run
}

#[test]
fn two_worktree_writers_with_disjoint_scopes_both_start() {
    let runs = vec![
        worktree_run("w1", &["crates/ajax-web"], 100),
        worktree_run("w2", &["crates/ajax-core"], 200),
    ];
    let mut starts = plan_starts(&runs, CAP);
    starts.sort();
    assert_eq!(starts, vec!["w1".to_string(), "w2".to_string()]);
}

#[test]
fn overlapping_worktree_scopes_start_only_the_older() {
    let runs = vec![
        worktree_run("w-old", &["crates/ajax-web/src/slices"], 100),
        worktree_run("w-new", &["crates/ajax-web"], 200),
    ];
    assert_eq!(plan_starts(&runs, CAP), vec!["w-old".to_string()]);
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
    let mut starts = plan_starts(&runs, CAP);
    starts.sort();
    assert_eq!(starts, vec!["s1".to_string(), "w1".to_string()]);
}

#[test]
fn sandbox_write_run_plans_as_isolated() {
    let runs = vec![
        sandbox_run("sb1", &["crates/ajax-web"], 100),
        run_with_access(
            "web/swarm",
            "s1",
            DelegateRunState::Queued,
            200,
            DelegateAccess::Write,
        ),
    ];
    let mut starts = plan_starts(&runs, CAP);
    starts.sort();
    assert_eq!(starts, vec!["s1".to_string(), "sb1".to_string()]);
}

#[test]
fn cap_counts_existing_running_runs() {
    let mut runs: Vec<DelegateRun> = (0..4)
        .map(|n| {
            run_with_access(
                "web/swarm",
                &format!("r{n}"),
                DelegateRunState::Running,
                50 + n * 10,
                DelegateAccess::ReadOnly,
            )
        })
        .collect();
    runs.extend((2..=4).map(|n| {
        run_with_access(
            "web/swarm",
            &format!("r{n}"),
            DelegateRunState::Queued,
            n * 100,
            DelegateAccess::ReadOnly,
        )
    }));
    assert_eq!(plan_starts(&runs, CAP), vec!["r2".to_string()]);
}

#[test]
fn full_cap_starts_nothing() {
    let mut runs: Vec<DelegateRun> = (0..5)
        .map(|n| {
            run_with_access(
                "web/swarm",
                &format!("r{n}"),
                DelegateRunState::Running,
                50 + n * 10,
                DelegateAccess::ReadOnly,
            )
        })
        .collect();
    runs.push(run_with_access(
        "web/swarm",
        "r5",
        DelegateRunState::Queued,
        100,
        DelegateAccess::ReadOnly,
    ));
    assert!(plan_starts(&runs, CAP).is_empty());
}

#[test]
fn local_children_run_three_at_a_time() {
    let runs: Vec<DelegateRun> = (1..=4)
        .map(|n| {
            local_run(
                "web/swarm",
                &format!("r{n}"),
                DelegateRunState::Queued,
                n * 100,
                DelegateAccess::ReadOnly,
            )
        })
        .collect();
    assert_eq!(
        plan_starts(&runs, CAP),
        vec!["r1".to_string(), "r2".to_string(), "r3".to_string()]
    );
    let mut runs: Vec<DelegateRun> = (1..=3)
        .map(|n| {
            local_run(
                "web/swarm",
                &format!("r{n}"),
                DelegateRunState::Running,
                50 + n * 10,
                DelegateAccess::ReadOnly,
            )
        })
        .collect();
    runs.push(local_run(
        "web/swarm",
        "queued",
        DelegateRunState::Queued,
        100,
        DelegateAccess::ReadOnly,
    ));
    assert!(plan_starts(&runs, CAP).is_empty());
}

#[test]
fn a_waiting_local_child_does_not_block_remote_children() {
    let mut runs: Vec<DelegateRun> = (1..=3)
        .map(|n| {
            local_run(
                "web/swarm",
                &format!("running{n}"),
                DelegateRunState::Running,
                50 + n * 10,
                DelegateAccess::ReadOnly,
            )
        })
        .collect();
    runs.push(local_run(
        "web/swarm",
        "local",
        DelegateRunState::Queued,
        100,
        DelegateAccess::Write,
    ));
    runs.push(run_with_access(
        "web/swarm",
        "remote",
        DelegateRunState::Queued,
        200,
        DelegateAccess::Write,
    ));
    assert_eq!(plan_starts(&runs, CAP), vec!["remote".to_string()]);
}

#[test]
fn local_cap_is_per_parent_task() {
    let mut runs: Vec<DelegateRun> = (1..=3)
        .map(|n| {
            local_run(
                "web/swarm",
                &format!("swarm-{n}"),
                DelegateRunState::Queued,
                n * 100,
                DelegateAccess::ReadOnly,
            )
        })
        .collect();
    runs.extend((1..=3).map(|n| {
        local_run(
            "web/other",
            &format!("other-{n}"),
            DelegateRunState::Queued,
            n * 100,
            DelegateAccess::ReadOnly,
        )
    }));
    let mut starts = plan_starts(&runs, CAP);
    starts.sort();
    assert_eq!(
        starts,
        vec![
            "other-1".to_string(),
            "other-2".to_string(),
            "other-3".to_string(),
            "swarm-1".to_string(),
            "swarm-2".to_string(),
            "swarm-3".to_string()
        ]
    );
}

#[test]
fn cap_for_uses_sandbox_cap_when_task_is_recorded() {
    use crate::adapters::sbx_program;
    use ajax_core::adapters::sbx::task;
    use ajax_core::config::SandboxConfig;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn sbx_scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/delegate-runs-cap-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    assert_eq!(
        super::DEFAULT_SUBAGENT_CAP,
        super::cap_for(Path::new("/work/no-sbx-record"))
    );

    let home = sbx_scratch("recorded");
    let worktree = Path::new("/work/ajax-delegate-cap");
    task::save(
        &home,
        worktree,
        &task::SbxTask {
            sandbox: "ajax-delegate-cap".to_string(),
            main_checkout: PathBuf::from("/main"),
            branch: "ajax/fix".to_string(),
            resources: SandboxConfig {
                cpus: 4,
                memory: "8g".to_string(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        },
    )
    .unwrap();
    sbx_program::with_test_sandbox_home(&home, false, || {
        assert_eq!(super::SANDBOX_SUBAGENT_CAP, super::cap_for(worktree));
    });
}

use crate::lifecycle::{
    hydrate_lifecycle_status, mark_active, transition_lifecycle, validate_lifecycle_transition,
    LifecycleTransitionReason,
};
use crate::models::{
    AgentClient, GitStatus, LifecycleStatus, LiveObservation, LiveStatusKind, OperatorAction,
    SideFlag, Task, TaskId, TaskWindowStatus, TmuxStatus,
};
use crate::recommended::{available_operator_actions, operator_action, primary_blocker_reason};
use proptest::prelude::*;
use rstest::rstest;

const BRANCH: &str = "ajax/handle";
const SESSION: &str = "ajax-repo-handle";
const WINDOW: &str = "task";
const WORKTREE: &str = "/tmp/worktrees/repo-handle";

fn sample_task() -> Task {
    Task::new(
        TaskId::new("fsm-task"),
        "repo",
        "handle",
        "title",
        BRANCH,
        "main",
        WORKTREE,
        SESSION,
        WINDOW,
        AgentClient::Codex,
    )
}

fn present_git() -> GitStatus {
    GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some(BRANCH.to_string()),
        dirty: false,
        ahead: 0,
        behind: 0,
        merged: false,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: Some("abc123".to_string()),
    }
}

fn healthy_active_task() -> Task {
    let mut task = sample_task();
    mark_active(&mut task).expect("Created -> Active");
    task.apply_git_status(present_git());
    task.apply_tmux_status(Some(TmuxStatus::present(SESSION)));
    task.apply_task_window_status(Some(TaskWindowStatus::present(WINDOW, WORKTREE)));
    task
}

fn lifecycle_status_strategy() -> impl Strategy<Value = LifecycleStatus> {
    prop_oneof![
        Just(LifecycleStatus::Created),
        Just(LifecycleStatus::Provisioning),
        Just(LifecycleStatus::Active),
        Just(LifecycleStatus::Waiting),
        Just(LifecycleStatus::Reviewable),
        Just(LifecycleStatus::Mergeable),
        Just(LifecycleStatus::Merged),
        Just(LifecycleStatus::Cleanable),
        Just(LifecycleStatus::Removing),
        Just(LifecycleStatus::TeardownIncomplete),
        Just(LifecycleStatus::Removed),
        Just(LifecycleStatus::Orphaned),
        Just(LifecycleStatus::Error),
    ]
}

fn transition_reason_strategy() -> impl Strategy<Value = LifecycleTransitionReason> {
    prop_oneof![
        Just(LifecycleTransitionReason::Generic),
        Just(LifecycleTransitionReason::Recovery),
        Just(LifecycleTransitionReason::OperationResult),
        Just(LifecycleTransitionReason::ForceRemove),
        Just(LifecycleTransitionReason::Restore),
    ]
}

#[derive(Clone, Copy, Debug)]
enum SubstrateOp {
    Tmux(bool),
    Window(bool),
    Git(bool),
    Live(LiveStatusKind, &'static str),
    ClearLive,
}

fn substrate_op_strategy() -> impl Strategy<Value = SubstrateOp> {
    prop::sample::select(vec![
        SubstrateOp::Tmux(true),
        SubstrateOp::Tmux(false),
        SubstrateOp::Window(true),
        SubstrateOp::Window(false),
        SubstrateOp::Git(true),
        SubstrateOp::Git(false),
        SubstrateOp::Live(LiveStatusKind::TmuxMissing, "tmux session missing"),
        SubstrateOp::Live(LiveStatusKind::TaskWindowMissing, "task window missing"),
        SubstrateOp::Live(LiveStatusKind::WorktreeMissing, "worktree missing"),
        SubstrateOp::Live(LiveStatusKind::ShellIdle, "idle"),
        SubstrateOp::Live(LiveStatusKind::AgentRunning, "agent running"),
        SubstrateOp::ClearLive,
    ])
}

fn apply_substrate_op(task: &mut Task, op: SubstrateOp) {
    match op {
        SubstrateOp::Tmux(exists) => {
            task.apply_tmux_status(Some(TmuxStatus {
                exists,
                session_name: SESSION.to_string(),
            }));
        }
        SubstrateOp::Window(present) => task.apply_task_window_status(Some(if present {
            TaskWindowStatus::present(WINDOW, WORKTREE)
        } else {
            TaskWindowStatus::missing(WINDOW, WORKTREE)
        })),
        SubstrateOp::Git(worktree_exists) => {
            let mut git = present_git();
            git.worktree_exists = worktree_exists;
            task.apply_git_status(git);
        }
        SubstrateOp::Live(kind, note) => task.live_status = Some(LiveObservation::new(kind, note)),
        SubstrateOp::ClearLive => task.live_status = None,
    }
}

fn durable_all_present(task: &Task) -> bool {
    task.tmux_status
        .as_ref()
        .is_some_and(|status| status.exists)
        && task
            .task_window_status
            .as_ref()
            .is_some_and(|status| status.exists && status.points_at_expected_path)
        && task
            .git_status
            .as_ref()
            .is_some_and(|status| status.worktree_exists && status.branch_exists)
        && !task.has_side_flag(SideFlag::TmuxMissing)
        && !task.has_side_flag(SideFlag::TaskWindowMissing)
        && !task.has_side_flag(SideFlag::WorktreeMissing)
        && !task.has_side_flag(SideFlag::BranchMissing)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn lifecycle_transition_sequences_match_validator(
        start in lifecycle_status_strategy(),
        ops in prop::collection::vec(
            (lifecycle_status_strategy(), transition_reason_strategy()),
            0..64,
        ),
    ) {
        let mut task = sample_task();
        hydrate_lifecycle_status(&mut task, start);

        for (to, reason) in ops {
            let from = task.lifecycle_status;
            let expected = validate_lifecycle_transition(from, to, reason);
            let applied = transition_lifecycle(&mut task, to, reason);
            match (expected, applied) {
                (Ok(()), Ok(())) => prop_assert_eq!(task.lifecycle_status, to),
                (Err(expected_err), Err(applied_err)) => {
                    prop_assert_eq!(expected_err, applied_err);
                    prop_assert_eq!(task.lifecycle_status, from);
                }
                (expected, applied) => prop_assert_eq!(expected, applied),
            }
        }
    }

    #[test]
    fn durable_substrate_facts_win_over_stale_live_missing(
        ops in prop::collection::vec(substrate_op_strategy(), 1..48),
    ) {
        let mut task = healthy_active_task();

        for op in ops {
            apply_substrate_op(&mut task, op);
            if !durable_all_present(&task) {
                continue;
            }

            prop_assert!(!task.has_missing_substrate() && !task.has_missing_worktree());
            if let Some(blocker) = primary_blocker_reason(&task) {
                prop_assert!(
                    !matches!(
                        blocker,
                        "tmux session missing" | "task window missing" | "worktree missing"
                    )
                );
            }

            let actions = available_operator_actions(&task);
            let plan = operator_action(&task);
            prop_assert_ne!(&actions, &vec![OperatorAction::Drop]);
            prop_assert!(actions.contains(&OperatorAction::Resume));
            prop_assert_ne!(plan.action, OperatorAction::Drop);
            prop_assert_ne!(plan.reason.as_str(), "invalid_task");
        }
    }
}

#[rstest]
#[case::issue_788_tmux(LiveStatusKind::TmuxMissing, "tmux session missing")]
#[case::task_window(LiveStatusKind::TaskWindowMissing, "task window missing")]
#[case::worktree(LiveStatusKind::WorktreeMissing, "worktree missing")]
fn stale_live_missing_with_durable_substrate_is_not_drop_only(
    #[case] kind: LiveStatusKind,
    #[case] blocker: &str,
) {
    let mut task = healthy_active_task();
    task.live_status = Some(LiveObservation::new(kind, "stale"));

    assert!(durable_all_present(&task));
    assert!(!task.has_missing_substrate() && !task.has_missing_worktree());
    assert_ne!(primary_blocker_reason(&task), Some(blocker));

    let actions = available_operator_actions(&task);
    let plan = operator_action(&task);
    assert_ne!(actions, vec![OperatorAction::Drop], "{actions:?}");
    assert!(
        !actions.contains(&OperatorAction::Repair) || actions.contains(&OperatorAction::Resume),
        "{actions:?}"
    );
    assert!(actions.contains(&OperatorAction::Resume), "{actions:?}");
    assert_ne!(plan.action, OperatorAction::Drop, "{plan:?}");
    assert_ne!(plan.reason, "invalid_task", "{plan:?}");
}

#[test]
fn apply_tmux_present_clears_stale_live_tmux_missing() {
    let mut task = healthy_active_task();
    task.live_status = Some(LiveObservation::new(LiveStatusKind::TmuxMissing, "stale"));
    task.apply_tmux_status(Some(TmuxStatus::present(SESSION)));

    let live_kind = task.live_status.as_ref().map(|live| live.kind);
    assert_ne!(live_kind, Some(LiveStatusKind::TmuxMissing));
}

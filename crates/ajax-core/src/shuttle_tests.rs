use crate::lifecycle::mark_active;
use crate::models::{
    AgentClient, GitStatus, LiveObservation, LiveStatusKind, OperatorAction, SideFlag, Task,
    TaskId, TaskWindowStatus, TmuxStatus,
};
use crate::recommended::{available_operator_actions, operator_action, primary_blocker_reason};
use crate::registry::{InMemoryRegistry, Registry};
use shuttle::sync::{Arc, Mutex};
use shuttle::thread;

const WORKTREE: &str = "/tmp/worktrees/repo-handle";

fn present_git() -> GitStatus {
    GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some("ajax/handle".to_string()),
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

fn tmux() -> Option<TmuxStatus> {
    Some(TmuxStatus::present("ajax-repo-handle"))
}

fn window() -> Option<TaskWindowStatus> {
    Some(TaskWindowStatus::present("task", WORKTREE))
}

fn stale_op(kind: LiveStatusKind) -> impl FnOnce(&mut Task) + Send + 'static {
    move |task| task.live_status = Some(LiveObservation::new(kind, "stale missing"))
}

fn seeded_task() -> Task {
    let mut task = Task::new(
        TaskId::new("shuttle-task"),
        "repo",
        "handle",
        "title",
        "ajax/handle",
        "main",
        WORKTREE,
        "ajax-repo-handle",
        "task",
        AgentClient::Codex,
    );
    mark_active(&mut task).expect("Created -> Active");
    task.apply_git_status(present_git());
    task.apply_tmux_status(tmux());
    task.apply_task_window_status(window());
    task
}

fn durable_present(task: &Task) -> bool {
    let t = task.tmux_status.as_ref();
    let w = task.task_window_status.as_ref();
    let g = task.git_status.as_ref();
    t.is_some_and(|s| s.exists)
        && w.is_some_and(|s| s.exists && s.points_at_expected_path)
        && g.is_some_and(|s| s.worktree_exists && s.branch_exists)
        && !task.has_side_flag(SideFlag::TmuxMissing)
        && !task.has_side_flag(SideFlag::TaskWindowMissing)
        && !task.has_side_flag(SideFlag::WorktreeMissing)
        && !task.has_side_flag(SideFlag::BranchMissing)
        && !task.has_missing_substrate()
}

fn assert_durable_present_is_operable(task: &Task) {
    let live = task.live_status.as_ref().map(|l| l.kind);
    assert!(durable_present(task), "durable substrate; live={live:?}");
    let blocker = primary_blocker_reason(task);
    assert_ne!(blocker, Some("tmux session missing"), "blocker={blocker:?}");
    assert_ne!(blocker, Some("task window missing"), "blocker={blocker:?}");
    assert_ne!(blocker, Some("worktree missing"), "blocker={blocker:?}");
    let actions = available_operator_actions(task);
    let plan = operator_action(task);
    assert_ne!(actions, vec![OperatorAction::Drop], "#788: not Drop-only");
    assert!(actions.contains(&OperatorAction::Resume), "Resume expected");
    assert_ne!(plan.action, OperatorAction::Drop, "{plan:?}");
    assert_ne!(plan.reason, "invalid_task", "{plan:?}");
}

fn spawn_op(
    reg: &Arc<Mutex<InMemoryRegistry>>,
    id: &TaskId,
    op: impl FnOnce(&mut Task) + Send + 'static,
) -> thread::JoinHandle<()> {
    let (reg, id) = (Arc::clone(reg), id.clone());
    thread::spawn(move || op(reg.lock().unwrap().get_task_mut(&id).expect("task")))
}

fn stale_live_missing_vs_durable_applies_sample() {
    let reg = Arc::new(Mutex::new(InMemoryRegistry::default()));
    reg.lock().unwrap().create_task(seeded_task()).unwrap();
    let id = TaskId::new("shuttle-task");
    let handles = vec![
        spawn_op(&reg, &id, |task| task.apply_tmux_status(tmux())),
        spawn_op(&reg, &id, |task| task.apply_task_window_status(window())),
        spawn_op(&reg, &id, |task| task.apply_git_status(present_git())),
        spawn_op(&reg, &id, stale_op(LiveStatusKind::TmuxMissing)),
        spawn_op(&reg, &id, stale_op(LiveStatusKind::TaskWindowMissing)),
        spawn_op(&reg, &id, stale_op(LiveStatusKind::WorktreeMissing)),
    ];
    handles.into_iter().for_each(|h| h.join().unwrap());
    let mut reg = reg.lock().unwrap();
    let task = reg.get_task_mut(&id).expect("task remains");
    task.apply_git_status(present_git());
    task.apply_tmux_status(tmux());
    task.apply_task_window_status(window());
    let live = task.live_status.as_ref().map(|l| l.kind);
    assert_ne!(live, Some(LiveStatusKind::TmuxMissing), "clears stale tmux");
    assert_durable_present_is_operable(task);
}

#[test]
fn concurrent_stale_live_missing_vs_durable_applies_stay_operable() {
    shuttle::check_random(stale_live_missing_vs_durable_applies_sample, 2000);
}

#[test]
fn concurrent_apply_tmux_present_clears_stale_live_tmux_missing() {
    shuttle::check_random(
        || {
            let task = Arc::new(Mutex::new({
                let mut task = seeded_task();
                task.live_status = Some(LiveObservation::new(LiveStatusKind::TmuxMissing, "stale"));
                task
            }));

            let clearer = {
                let task = Arc::clone(&task);
                thread::spawn(move || {
                    let mut task = task.lock().unwrap();
                    task.apply_tmux_status(Some(TmuxStatus::present("ajax-repo-handle")));
                })
            };
            let staler = {
                let task = Arc::clone(&task);
                thread::spawn(move || {
                    let mut task = task.lock().unwrap();
                    task.live_status = Some(LiveObservation::new(
                        LiveStatusKind::TmuxMissing,
                        "stale again",
                    ));
                })
            };
            clearer.join().unwrap();
            staler.join().unwrap();

            let mut task = task.lock().unwrap();
            task.apply_tmux_status(Some(TmuxStatus::present("ajax-repo-handle")));
            assert!(
                !matches!(
                    task.live_status.as_ref().map(|live| live.kind),
                    Some(LiveStatusKind::TmuxMissing)
                ),
                "apply_tmux_status(present) must clear stale live TmuxMissing; live={:?}",
                task.live_status
            );
            assert_durable_present_is_operable(&task);
        },
        1000,
    );
}

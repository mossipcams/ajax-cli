use crate::adapters::{CiChecksReport, CiChecksState};
use crate::agent_notification::CiFailedCheck;
use crate::diff_review::{PullRequestRef, PullRequestState};
use crate::lifecycle::mark_active;
use crate::models::{
    AgentClient, AgentRuntimeStatus, GitStatus, LiveObservation, LiveStatusKind, SideFlag, Task,
    TaskId,
};
use crate::runtime_refresh::ci_monitor::{
    checks_in_flight, load_state, pending_notification, reduce_report, CiAttemptStatus,
};
use rstest::rstest;

fn active_task(handle: &str) -> Task {
    let mut task = Task::new(
        TaskId::new(format!("task-{handle}")),
        "web",
        handle,
        format!("Task {handle}"),
        format!("ajax/{handle}"),
        "main",
        format!("/tmp/worktrees/{handle}"),
        format!("ajax-web-{handle}"),
        "task",
        AgentClient::Codex,
    );
    mark_active(&mut task).unwrap();
    task
}

fn at(seconds: u64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)
}

fn conflicted_git_status() -> GitStatus {
    GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some("ajax/fix".to_string()),
        dirty: false,
        ahead: 0,
        behind: 0,
        merged: false,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: true,
        last_commit: Some("abc".to_string()),
    }
}

fn ci_pr() -> PullRequestRef {
    PullRequestRef {
        number: 42,
        title: "Fix".to_string(),
        url: "https://github.test/pull/42".to_string(),
        state: PullRequestState::Open,
        head_ref: "ajax/fix".to_string(),
        head_sha: Some("aaa".to_string()),
    }
}

fn ci_report(run: u32, state: CiChecksState, has_pending: bool) -> CiChecksReport {
    let failed_checks = if state == CiChecksState::Failed {
        vec![CiFailedCheck {
            name: "lint".to_string(),
            link: Some(format!("https://github.test/runs/{run}")),
            identity: Some(format!("run:{run}")),
        }]
    } else {
        vec![]
    };
    CiChecksReport {
        state,
        failed_checks,
        check_identities: vec![format!("run:{run}")],
        has_pending,
        error: None,
    }
}

fn seed_ci_monitor_rerun(task: &mut Task) {
    let pr = ci_pr();
    reduce_report(task, &pr, ci_report(1, CiChecksState::Failed, false), 100);
    reduce_report(task, &pr, ci_report(2, CiChecksState::Pending, true), 101);
    reduce_report(task, &pr, ci_report(1, CiChecksState::Failed, true), 102);
    assert!(load_state(task).saw_pending_after_failure);
}

fn seed_ci_monitor_first_attempt_pending(task: &mut Task) {
    let report = ci_report(1, CiChecksState::Pending, true);
    reduce_report(task, &ci_pr(), report, 100);
    let state = load_state(task);
    assert_eq!(state.status, CiAttemptStatus::Pending);
    assert!(!state.saw_pending_after_failure);
    assert!(checks_in_flight(&state));
}

#[derive(Clone, Copy)]
enum CiSeed {
    None,
    FirstPending,
    Rerun,
}

#[rstest]
#[case("agent_running_still_notifies", CiSeed::None, true, true, true)]
#[case("pending_ci_notifies", CiSeed::FirstPending, true, false, true)]
#[case("rerun_suppresses", CiSeed::Rerun, true, false, false)]
#[case("unconfirmed_git_status_suppresses", CiSeed::None, false, false, false)]
fn merge_conflict_attention_push_requires_confirmation_and_no_ci_rerun(
    #[case] case: &str,
    #[case] seed: CiSeed,
    #[case] confirmed: bool,
    #[case] agent_running: bool,
    #[case] notify: bool,
) {
    let mut task = active_task(case);
    match seed {
        CiSeed::None => {}
        CiSeed::FirstPending => seed_ci_monitor_first_attempt_pending(&mut task),
        CiSeed::Rerun => seed_ci_monitor_rerun(&mut task),
    }
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(LiveStatusKind::MergeConflict, "merge conflict"),
        at(1_000),
    );
    if confirmed {
        task.git_status = Some(conflicted_git_status());
    }
    if agent_running {
        task.agent_status = AgentRuntimeStatus::Running;
        task.add_side_flag(SideFlag::AgentRunning);
    }
    task.metadata.insert(
        super::NOTIFY_CANDIDATE_SINCE_KEY.to_string(),
        "985".to_string(),
    );
    let transition = super::take_attention_transition_at(&mut task, at(1_015));
    if notify {
        assert!(transition.is_some(), "{case}");
    } else {
        assert_eq!(transition, None, "{case}");
    }
}

#[test]
fn ci_failure_rerun_suppresses_until_poll_records_settled_failure() {
    let mut task = active_task("ci-rerun");
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(LiveStatusKind::CiFailed, "ci failed: lint"),
        at(1_000),
    );
    seed_ci_monitor_rerun(&mut task);
    task.metadata.insert(
        super::NOTIFY_CANDIDATE_SINCE_KEY.to_string(),
        "985".to_string(),
    );
    assert_eq!(
        super::take_attention_transition_at(&mut task, at(1_000)),
        None
    );
    assert_eq!(
        super::take_attention_transition_at(&mut task, at(1_015)),
        None,
        "stale CiFailed must not phone-ping while checks are still in flight"
    );
    assert!(pending_notification(&task).is_none());

    reduce_report(
        &mut task,
        &ci_pr(),
        ci_report(2, CiChecksState::Failed, false),
        103,
    );
    assert!(!checks_in_flight(&load_state(&task)));
    assert!(pending_notification(&task).is_some());
    task.metadata.insert(
        super::NOTIFY_CANDIDATE_SINCE_KEY.to_string(),
        "1030".to_string(),
    );
    assert!(
        super::take_attention_transition_at(&mut task, at(1_045)).is_some(),
        "notify after poll records settled failure"
    );
}

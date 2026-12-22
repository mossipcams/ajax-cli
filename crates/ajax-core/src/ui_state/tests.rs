use std::time::{Duration, UNIX_EPOCH};

use super::{
    attention_band, canonical_error_explanation, canonical_running_explanation,
    canonical_waiting_explanation, derive_operator_status, AttentionBand, AttentionBand as Band,
    TaskStatus, AGENT_PROCESS_ALIVE_KEY, SUMMARY_BACKGROUND_WORK_RUNNING,
};
use crate::{
    lifecycle::{
        mark_active, mark_cleanable, mark_error, mark_mergeable, mark_merged, mark_removed,
        mark_reviewable,
    },
    models::{
        AgentClient, AgentRuntimeStatus, GitStatus, LifecycleStatus, LiveObservation,
        LiveStatusClass, LiveStatusKind, RuntimeHealth, RuntimeObservationSource, SideFlag, Task,
        TaskId,
    },
};
use LiveStatusKind::*;
use Step::*;
use TaskStatus::{Error, Idle, Running, Unknown, Waiting};

fn base_task() -> Task {
    Task::new(
        TaskId::new("task-1"),
        "web",
        "fix-login",
        "Fix login",
        "ajax/fix-login",
        "main",
        "/tmp/worktrees/web-fix-login",
        "ajax-web-fix-login",
        "task",
        AgentClient::Codex,
    )
}

fn active_task() -> Task {
    let mut task = base_task();
    mark_active(&mut task).unwrap();
    task
}

fn claude_active_task() -> Task {
    let mut task = base_task();
    task.selected_agent = AgentClient::Claude;
    mark_active(&mut task).unwrap();
    task
}

fn clean_git_status() -> GitStatus {
    GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some("ajax/fix-login".to_string()),
        dirty: false,
        ahead: 0,
        behind: 0,
        merged: true,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: Some("abc123".to_string()),
    }
}

#[derive(Debug)]
enum Step {
    Active,
    Reviewable,
    Mergeable,
    Merged,
    Cleanable,
    Removed,
    Failed,
    NeedsInput,
    Conflicted,
    Dirty,
    WaitingAgent,
    AgentStatusRunning,
    RunningAgent,
    MissingWorktree,
    CleanGit,
    DirtyGit,
    UnmergedGit,
    RateLimit,
    ApprovalWaiting,
    TestsRunningLive,
    ConflictLive,
    Acknowledged,
    AcknowledgedWaiting,
}

fn run(task: &mut Task, steps: &[Step]) {
    for step in steps {
        match step {
            Step::Active => mark_active(task).unwrap(),
            Step::Reviewable => mark_reviewable(task).unwrap(),
            Step::Mergeable => mark_mergeable(task).unwrap(),
            Step::Merged => mark_merged(task).unwrap(),
            Step::Cleanable => mark_cleanable(task).unwrap(),
            Step::Removed => mark_removed(task).unwrap(),
            Step::Failed => mark_error(task).unwrap(),
            Step::NeedsInput => task.add_side_flag(SideFlag::NeedsInput),
            Step::Conflicted => task.add_side_flag(SideFlag::Conflicted),
            Step::Dirty => task.add_side_flag(SideFlag::Dirty),
            Step::WaitingAgent => task.agent_status = AgentRuntimeStatus::Waiting,
            Step::AgentStatusRunning => task.agent_status = AgentRuntimeStatus::Running,
            Step::RunningAgent => {
                task.agent_status = AgentRuntimeStatus::Running;
                task.add_side_flag(SideFlag::AgentRunning);
            }
            Step::MissingWorktree => task.mark_resource_missing(SideFlag::WorktreeMissing),
            Step::CleanGit => task.git_status = Some(clean_git_status()),
            Step::DirtyGit => {
                let mut git = clean_git_status();
                git.dirty = true;
                task.git_status = Some(git);
            }
            Step::UnmergedGit => {
                let mut git = clean_git_status();
                git.merged = false;
                task.git_status = Some(git);
            }
            Step::RateLimit => crate::live::apply_observation(
                task,
                LiveObservation::new(RateLimited, "rate limited"),
            ),
            Step::ApprovalWaiting => crate::live::apply_observation(
                task,
                LiveObservation::new(WaitingForApproval, "waiting for approval"),
            ),
            Step::TestsRunningLive => {
                task.live_status = Some(LiveObservation::new(TestsRunning, "tests"));
            }
            Step::ConflictLive => {
                task.live_status = Some(LiveObservation::new(MergeConflict, "conflict"));
            }
            Step::Acknowledged => {
                let at = task.last_activity_at + Duration::from_secs(1);
                crate::live::acknowledge_attention(task, at);
            }
            Step::AcknowledgedWaiting => {
                crate::live::apply_observation_at(
                    task,
                    LiveObservation::new(WaitingForInput, "waiting"),
                    UNIX_EPOCH + Duration::from_secs(100),
                );
                let at = task.last_activity_at + Duration::from_secs(1);
                crate::live::acknowledge_attention(task, at);
            }
        }
    }
}

const LIVE_EVIDENCE_CASES: [(LiveStatusKind, TaskStatus, &str, bool); 13] = [
    (AgentRunning, Running, "Agent working", false),
    (CommandRunning, Running, "Running command", false),
    (TestsRunning, Running, "Running tests", false),
    (WaitingForApproval, Waiting, "Waiting for approval", true),
    (WaitingForInput, Waiting, "Waiting for input", true),
    (AuthRequired, Waiting, "Authentication required", false),
    (RateLimited, Waiting, "Rate limited", false),
    (ContextLimit, Waiting, "Context limit reached", false),
    (Done, Waiting, "Response ready", false),
    (CommandFailed, Error, "Command failed", true),
    (CiFailed, Error, "CI failed", true),
    (MergeConflict, Error, "Merge conflict", true),
    (Blocked, Error, "Agent blocked", true),
];

#[test]
fn canonical_status_maps_live_evidence() {
    for (kind, expected_status, explanation, actionable) in LIVE_EVIDENCE_CASES {
        let mut task = active_task();
        crate::live::apply_observation_at(
            &mut task,
            LiveObservation::new(kind, "raw summary"),
            UNIX_EPOCH + Duration::from_secs(100),
        );

        let status = derive_operator_status(&task);

        assert_eq!(status.status, expected_status, "{kind:?}");
        assert_eq!(status.explanation.as_deref(), Some(explanation), "{kind:?}");
        assert_eq!(status.actionable, actionable, "{kind:?}");
    }
}

const STATUS_CASES: [(&[Step], TaskStatus); 18] = [
    (&[Active], Unknown),
    (&[Active, NeedsInput], Waiting),
    (&[Active, WaitingAgent], Waiting),
    (&[Active, RunningAgent], Running),
    (&[Active, Reviewable, RunningAgent], Running),
    (&[Active, Reviewable], Waiting),
    (&[Active, Reviewable, Conflicted], Error),
    (&[Active, Reviewable, Mergeable], Waiting),
    (&[Active, Reviewable, Mergeable, Conflicted], Error),
    (&[Active, Reviewable, Merged, Cleanable], Idle),
    (&[Active, Reviewable, Merged, CleanGit], Idle),
    (&[Active, Reviewable, Merged, DirtyGit, Dirty], Idle),
    (&[Active, Reviewable, UnmergedGit], Waiting),
    (&[Active, MissingWorktree], Error),
    (&[Active, TestsRunningLive], Running),
    (&[Active, ConflictLive], Error),
    (&[Failed], Error),
    (
        &[Active, Reviewable, Merged, Removed, NeedsInput, Dirty],
        Idle,
    ),
];

#[test]
fn operator_status_reflects_task_evidence() {
    for (steps, expected) in STATUS_CASES {
        let mut task = base_task();
        run(&mut task, steps);
        assert_eq!(derive_operator_status(&task).status, expected, "{steps:?}");
    }
}

const BAND_CASES: [(&[Step], TaskStatus, bool, Band); 7] = [
    (&[Failed], Error, true, Band::NeedsYou),
    (&[Active, WaitingAgent], Waiting, true, Band::NeedsYou),
    (&[Active, RateLimit], Waiting, false, Band::Active),
    (
        &[Active, Reviewable, Acknowledged],
        Idle,
        false,
        Band::Review,
    ),
    (
        &[Active, Reviewable, ApprovalWaiting],
        Waiting,
        true,
        Band::NeedsYou,
    ),
    (&[Active, AgentStatusRunning], Running, false, Band::Active),
    (&[Active, AcknowledgedWaiting], Idle, false, Band::Idle),
];

#[test]
fn attention_band_follows_status_actionability_and_lifecycle() {
    for (steps, expected_status, actionable, expected_band) in BAND_CASES {
        let mut task = base_task();
        run(&mut task, steps);

        let status = derive_operator_status(&task);

        assert_eq!(status.status, expected_status, "{steps:?}");
        assert_eq!(status.actionable, actionable, "{steps:?}");
        assert_eq!(
            attention_band(&status, task.lifecycle_status),
            expected_band
        );
    }
}

#[test]
fn new_waiting_after_acknowledgment_projects_needs_input() {
    let mut task = claude_active_task();
    let observed_at = UNIX_EPOCH + Duration::from_secs(400);
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(WaitingForInput, "waiting for input"),
        observed_at,
    );
    crate::live::acknowledge_attention(&mut task, observed_at + Duration::from_secs(100));
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(WaitingForInput, "waiting for input"),
        observed_at + Duration::from_secs(200),
    );

    let status = derive_operator_status(&task);

    assert_eq!(status.status, Waiting);
    assert_eq!(status.explanation.as_deref(), Some("Waiting for input"));
}

#[test]
fn acknowledgment_does_not_hide_failure_or_missing_substrate() {
    for status in [CommandFailed, TmuxMissing] {
        let mut task = claude_active_task();
        crate::live::apply_observation(&mut task, LiveObservation::new(status, "evidence"));
        let before = derive_operator_status(&task);

        crate::live::acknowledge_attention(&mut task, UNIX_EPOCH + Duration::from_secs(500));
        let after = derive_operator_status(&task);

        assert_eq!(after, before, "{status:?}");
        assert_ne!(after.status, Idle, "{status:?}");
    }
}

#[test]
fn runtime_probe_failure_is_failed_without_changing_lifecycle() {
    let mut task = active_task();
    task.record_runtime_probe_failure(
        RuntimeObservationSource::TmuxProbe,
        "tmux server unavailable",
    );

    assert_eq!(derive_operator_status(&task).status, Error);
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
}

#[test]
fn acknowledged_waiting_evidence_projects_idle_without_deleting_evidence() {
    let mut task = claude_active_task();
    let observed_at = UNIX_EPOCH + Duration::from_secs(100);
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(WaitingForInput, "waiting"),
        observed_at,
    );
    crate::live::acknowledge_attention(&mut task, observed_at + Duration::from_secs(1));

    let status = derive_operator_status(&task);

    assert_eq!(status.status, Idle);
    assert_eq!(status.explanation, None);
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
    assert_eq!(
        task.live_status.as_ref().map(|live| live.kind),
        Some(WaitingForInput)
    );
}

#[test]
fn reviewable_lifecycle_is_soft_waiting_until_acknowledged() {
    let mut task = active_task();
    run(&mut task, &[Reviewable]);

    let before = derive_operator_status(&task);
    assert_eq!(before.status, Waiting);
    assert_eq!(before.explanation.as_deref(), Some("Ready for review"));
    assert!(!before.actionable);

    run(&mut task, &[Acknowledged]);
    let after = derive_operator_status(&task);
    assert_eq!(after.status, Idle);
    assert_eq!(after.explanation, None);
}

#[test]
fn background_work_observation_keeps_its_running_explanation() {
    let mut task = active_task();
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(AgentRunning, SUMMARY_BACKGROUND_WORK_RUNNING),
        UNIX_EPOCH + Duration::from_secs(100),
    );

    let status = derive_operator_status(&task);

    assert_eq!(status.status, Running);
    assert_eq!(
        status.explanation.as_deref(),
        Some(SUMMARY_BACKGROUND_WORK_RUNNING)
    );
}

#[test]
fn live_process_without_native_events_is_idle_not_unknown() {
    let mut task = active_task();
    assert_eq!(
        derive_operator_status(&task).status,
        Unknown,
        "no evidence at all is still Unknown"
    );

    task.metadata.insert(
        AGENT_PROCESS_ALIVE_KEY.to_string(),
        "1700000000".to_string(),
    );

    let projected = derive_operator_status(&task);
    assert_eq!(projected.status, Idle);
    assert_ne!(projected.status, Running);
    assert!(!projected.actionable);

    task.metadata.remove(AGENT_PROCESS_ALIVE_KEY);
    assert_eq!(derive_operator_status(&task).status, Unknown);
}

#[test]
fn live_status_class_matches_canonical_explanations() {
    let all = [
        WorktreeMissing,
        TmuxMissing,
        TaskWindowMissing,
        ShellIdle,
        CommandRunning,
        TestsRunning,
        AgentRunning,
        WaitingForApproval,
        WaitingForInput,
        Blocked,
        RateLimited,
        AuthRequired,
        MergeConflict,
        CiFailed,
        ContextLimit,
        CommandFailed,
        Done,
        LiveStatusKind::Unknown,
    ];
    for kind in all {
        let explained = [
            (
                canonical_waiting_explanation(kind).is_some(),
                LiveStatusClass::Waiting,
            ),
            (
                canonical_error_explanation(kind).is_some(),
                LiveStatusClass::Error,
            ),
            (
                canonical_running_explanation(kind).is_some(),
                LiveStatusClass::Running,
            ),
        ];
        for (present, class) in explained {
            assert_eq!(present, kind.class() == class, "{kind:?}");
        }
    }
}

#[test]
fn stale_checkout_mismatch_health_defers_to_missing_worktree_status() {
    let mut task = active_task();
    let mut git = clean_git_status();
    git.worktree_exists = false;
    git.current_branch = Some("fix/pane-stuck".to_string());
    task.git_status = Some(git);
    task.mark_resource_missing(SideFlag::WorktreeMissing);
    task.runtime_projection.health = RuntimeHealth::CheckoutMismatch;

    let status = derive_operator_status(&task);

    assert_eq!(status.status, Error);
    assert_eq!(status.explanation.as_deref(), Some("Worktree missing"));
    assert!(!status.explanation.unwrap_or_default().contains("expected"));
    assert!(task.has_missing_substrate());
}

const CHECKOUT_CASES: [(Option<&str>, Option<RuntimeHealth>, &str); 2] = [
    (
        Some("fix/pane-stuck"),
        Some(RuntimeHealth::CheckoutMismatch),
        "Worktree on fix/pane-stuck; expected ajax/fix-login",
    ),
    (None, None, "Worktree detached; expected ajax/fix-login"),
];

#[test]
fn checkout_mismatch_status_names_observed_and_expected_checkout() {
    for (current_branch, health, expected_explanation) in CHECKOUT_CASES {
        let mut task = active_task();
        let mut git = clean_git_status();
        git.current_branch = current_branch.map(str::to_string);
        task.git_status = Some(git);
        if let Some(health) = health {
            task.runtime_projection.health = health;
        }

        let status = derive_operator_status(&task);

        assert_eq!(status.status, Error);
        assert_eq!(status.explanation.as_deref(), Some(expected_explanation));
        assert!(!status.explanation.unwrap_or_default().contains("missing"));
        assert!(!task.has_missing_substrate());
    }
}

#[test]
fn canonical_status_labels_are_stable_and_unique() {
    let labels = [Running, Waiting, Idle, Error].map(TaskStatus::as_str);

    let mut sorted = labels.to_vec();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), labels.len());
}

#[test]
fn acknowledged_claude_waiting_projects_idle() {
    let mut task = claude_active_task();
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(LiveStatusKind::WaitingForInput, "waiting for input"),
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(400),
    );
    crate::live::acknowledge_attention(
        &mut task,
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(500),
    );

    let status = super::derive_operator_status(&task);

    assert_eq!(status.status, TaskStatus::Idle);
    assert_eq!(status.explanation, None);
    assert_eq!(
        task.lifecycle_status,
        crate::models::LifecycleStatus::Active
    );
}

#[test]
fn waiting_live_statuses_need_input_instead_of_blocking() {
    for live_status in [
        LiveStatusKind::WaitingForApproval,
        LiveStatusKind::WaitingForInput,
    ] {
        let mut task = base_task();
        mark_active(&mut task).unwrap();
        task.live_status = Some(LiveObservation::new(live_status, "waiting"));

        assert_eq!(
            derive_operator_status(&task).status,
            TaskStatus::Waiting,
            "{live_status:?}"
        );
    }
}

#[test]
fn failure_live_statuses_project_error_and_operator_boundaries_project_waiting() {
    for live_status in [
        LiveStatusKind::CiFailed,
        LiveStatusKind::MergeConflict,
        LiveStatusKind::CommandFailed,
        LiveStatusKind::Blocked,
    ] {
        let mut task = base_task();
        mark_active(&mut task).unwrap();
        task.live_status = Some(LiveObservation::new(live_status, "blocked"));

        assert_eq!(
            derive_operator_status(&task).status,
            TaskStatus::Error,
            "{live_status:?}"
        );
    }

    for live_status in [
        LiveStatusKind::AuthRequired,
        LiveStatusKind::RateLimited,
        LiveStatusKind::ContextLimit,
    ] {
        let mut task = base_task();
        mark_active(&mut task).unwrap();
        task.live_status = Some(LiveObservation::new(live_status, "attention"));

        assert_eq!(
            derive_operator_status(&task).status,
            TaskStatus::Waiting,
            "{live_status:?}"
        );
    }
}

#[test]
fn plain_agent_running_observation_keeps_agent_working_explanation() {
    let mut task = base_task();
    mark_active(&mut task).unwrap();
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(LiveStatusKind::AgentRunning, "Agent working"),
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(100),
    );

    let status = derive_operator_status(&task);

    assert_eq!(status.status, TaskStatus::Running);
    assert_eq!(status.explanation.as_deref(), Some("Agent working"));
}

#[test]
fn active_lifecycle_with_acknowledged_waiting_is_idle_not_unknown() {
    let mut task = claude_active_task();
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(LiveStatusKind::WaitingForInput, "waiting for input"),
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(400),
    );
    crate::live::acknowledge_attention(
        &mut task,
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(500),
    );

    assert_eq!(derive_operator_status(&task).status, TaskStatus::Idle);
}

#[test]
fn actionable_flag_is_set_structurally_per_evidence() {
    let mut approval = claude_active_task();
    crate::live::apply_observation(
        &mut approval,
        LiveObservation::new(LiveStatusKind::WaitingForApproval, "waiting for approval"),
    );
    assert!(derive_operator_status(&approval).actionable);

    let mut ci = claude_active_task();
    crate::live::apply_observation(
        &mut ci,
        LiveObservation::new(LiveStatusKind::CiFailed, "ci failed: ci"),
    );
    assert!(derive_operator_status(&ci).actionable);

    let mut rate_limited = claude_active_task();
    crate::live::apply_observation(
        &mut rate_limited,
        LiveObservation::new(LiveStatusKind::RateLimited, "rate limited"),
    );
    let rate_limited = derive_operator_status(&rate_limited);
    assert_eq!(rate_limited.status, TaskStatus::Waiting);
    assert!(!rate_limited.actionable);

    let mut reviewable = claude_active_task();
    crate::lifecycle::mark_reviewable(&mut reviewable).unwrap();
    let reviewable = derive_operator_status(&reviewable);
    assert_eq!(reviewable.status, TaskStatus::Waiting);
    assert!(!reviewable.actionable);

    let mut running = claude_active_task();
    crate::live::apply_observation(
        &mut running,
        LiveObservation::new(LiveStatusKind::AgentRunning, "agent running"),
    );
    assert!(!derive_operator_status(&running).actionable);
}

#[test]
fn soft_waiting_bands_as_active() {
    let mut task = base_task();
    mark_active(&mut task).unwrap();
    task.live_status = Some(LiveObservation::new(
        LiveStatusKind::RateLimited,
        "rate limited",
    ));

    let status = derive_operator_status(&task);

    assert_eq!(status.status, TaskStatus::Waiting);
    assert!(!status.actionable);
    assert_eq!(
        attention_band(&status, task.lifecycle_status),
        AttentionBand::Active
    );
}

#[test]
fn resting_task_bands_as_idle() {
    let mut task = base_task();
    mark_active(&mut task).unwrap();
    let observed_at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(100);
    crate::live::apply_observation_at(
        &mut task,
        LiveObservation::new(LiveStatusKind::WaitingForInput, "waiting"),
        observed_at,
    );
    crate::live::acknowledge_attention(&mut task, observed_at + std::time::Duration::from_secs(1));

    let status = derive_operator_status(&task);

    assert_eq!(status.status, TaskStatus::Idle);
    assert_eq!(
        attention_band(&status, task.lifecycle_status),
        AttentionBand::Idle
    );
}

#[test]
fn issue_1833_start_failure_surfaces_recorded_error_instead_of_generic_task_failed() {
    let mut task = base_task();
    mark_error(&mut task).unwrap();
    let git_error =
        "git exited with status 128: fatal: 'origin' does not appear to be a git repository";
    task.metadata.insert(
        crate::models::START_FAILED_MESSAGE_KEY.to_string(),
        git_error.to_string(),
    );

    let status = derive_operator_status(&task);

    assert_eq!(status.status, Error);
    assert_eq!(status.explanation.as_deref(), Some(git_error));
    assert_ne!(status.explanation.as_deref(), Some("Task failed"));
}

#[test]
fn lifecycle_error_without_start_message_falls_back_to_task_failed() {
    let mut task = base_task();
    mark_error(&mut task).unwrap();

    let status = derive_operator_status(&task);

    assert_eq!(status.status, Error);
    assert_eq!(status.explanation.as_deref(), Some("Task failed"));
}

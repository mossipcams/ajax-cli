use crate::agent_status::{
    EXPLANATION_DELEGATED_STILL_ACTIVE, EXPLANATION_WAITING_ON_DELEGATED,
    SUMMARY_DELEGATED_STILL_ACTIVE, SUMMARY_WAITING_ON_DELEGATED,
};
use crate::lifecycle::{mark_active, mark_cleanable, mark_merged, mark_reviewable};
use crate::models::{
    AgentClient, AgentRuntimeStatus, Annotation, AnnotationKind, Evidence, GitStatus,
    LifecycleStatus, LiveObservation, LiveStatusKind, OperatorAction, RuntimeHealth,
    RuntimeObservationSource, SideFlag, SubstrateGap, Task, TaskId,
};
use crate::ui_state::TaskStatus;
use rstest::rstest;

fn task_with_flags(handle: &str, flags: &[SideFlag]) -> Task {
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
    for flag in flags {
        task.add_side_flag(*flag);
    }
    task
}

fn active_task(handle: &str) -> Task {
    let mut task = task_with_flags(handle, &[]);
    mark_active(&mut task).unwrap();
    task
}

fn waiting_task(handle: &str) -> Task {
    let mut task = active_task(handle);
    task.add_side_flag(SideFlag::NeedsInput);
    task
}

fn reviewable_task(handle: &str) -> Task {
    let mut task = active_task(handle);
    mark_reviewable(&mut task).unwrap();
    task
}

fn cleanable_task(handle: &str) -> Task {
    let mut task = active_task(handle);
    mark_reviewable(&mut task).unwrap();
    mark_merged(&mut task).unwrap();
    mark_cleanable(&mut task).unwrap();
    task
}

fn claude_active_task() -> Task {
    let mut task = active_task("ack");
    task.selected_agent = AgentClient::Claude;
    task
}

fn acked_waiting_task() -> Task {
    let mut task = claude_active_task();
    observe(&mut task, LiveStatusKind::WaitingForInput, "waiting", 400);
    crate::live::acknowledge_attention(&mut task, at(500));
    task
}

fn ci_failed_task(handle: &str) -> Task {
    let mut task = active_task(handle);
    observe(&mut task, LiveStatusKind::CiFailed, "ci failed", 1_000);
    confirm_at(&mut task, 1_001);
    task
}

fn healthy_git_status(worktree_exists: bool) -> GitStatus {
    GitStatus {
        worktree_exists,
        branch_exists: true,
        current_branch: Some("fix/pane-stuck".to_string()),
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

fn at(seconds: u64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)
}

fn observe(task: &mut Task, kind: LiveStatusKind, summary: &str, seconds: u64) {
    crate::live::apply_observation_at(task, LiveObservation::new(kind, summary), at(seconds));
}

fn observe_now(task: &mut Task, kind: LiveStatusKind, summary: &str) {
    crate::live::apply_observation(task, LiveObservation::new(kind, summary));
}

fn broken(evidence: Evidence) -> Annotation {
    Annotation::new(AnnotationKind::Broken, evidence)
}

fn has_kind(task: &Task, kind: AnnotationKind) -> bool {
    super::annotate(task)
        .iter()
        .any(|annotation| annotation.kind == kind)
}

fn has_meta(task: &Task, key: &str) -> bool {
    task.metadata.contains_key(key)
}

fn assert_only_annotation(task: &Task, annotation: Annotation) {
    assert_eq!(super::annotate(task), vec![annotation]);
}

fn assert_suggests(task: &Task, action: OperatorAction) {
    assert_eq!(super::annotate(task)[0].suggests, action);
}

fn assert_no_transition_at(task: &mut Task, seconds: u64) {
    assert_eq!(super::take_attention_transition_at(task, at(seconds)), None);
}

fn status_at(task: &mut Task, seconds: u64) -> Option<TaskStatus> {
    super::take_attention_transition_at(task, at(seconds)).map(|status| status.status)
}

fn confirm_at(task: &mut Task, seconds: u64) {
    assert_no_transition_at(task, seconds);
    assert!(super::take_attention_transition_at(task, at(seconds + 15)).is_some());
}

fn reduce_report_for_ci(task: &mut Task, pending: bool) {
    use crate::runtime_refresh::ci_monitor::reduce_report;
    use crate::{
        adapters::{CiChecksReport, CiChecksState},
        diff_review::{PullRequestRef, PullRequestState},
    };
    let pr = PullRequestRef {
        number: 42,
        title: "Fix".to_string(),
        url: "https://github.test/pull/42".to_string(),
        state: PullRequestState::Open,
        head_ref: "ajax/fix".to_string(),
        head_sha: Some("aaa".to_string()),
    };
    reduce_report(
        task,
        &pr,
        CiChecksReport {
            state: CiChecksState::Failed,
            failed_checks: vec![crate::agent_notification::CiFailedCheck {
                name: "lint".to_string(),
                link: Some("https://github.test/runs/1".to_string()),
                identity: Some("run:1".to_string()),
            }],
            check_identities: vec!["run:1".to_string()],
            has_pending: pending,
            error: None,
        },
        100,
    );
}

#[test]
fn acknowledged_waiting_hides_needs_me_until_next_waiting_event() {
    let mut task = acked_waiting_task();
    assert!(!has_kind(&task, AnnotationKind::NeedsMe));
    observe_now(&mut task, LiveStatusKind::WaitingForInput, "waiting");
    let needs_me = super::annotate(&task)
        .into_iter()
        .filter(|annotation| annotation.kind == AnnotationKind::NeedsMe)
        .count();
    assert_eq!(needs_me, 1);
}

#[test]
fn acknowledgment_does_not_remove_broken_or_reviewable_annotations() {
    let mut task = claude_active_task();
    observe_now(&mut task, LiveStatusKind::MergeConflict, "merge conflict");
    crate::live::acknowledge_attention(&mut task, at(500));
    assert!(has_kind(&task, AnnotationKind::Broken));
    let mut reviewable = claude_active_task();
    mark_reviewable(&mut reviewable).unwrap();
    crate::live::acknowledge_attention(&mut reviewable, at(500));
    assert!(has_kind(&reviewable, AnnotationKind::Reviewable));
}

#[test]
fn dead_agent_error_outranks_waiting_evidence() {
    let mut task = task_with_flags("blocked", &[SideFlag::NeedsInput, SideFlag::AgentDead]);
    task.agent_status = AgentRuntimeStatus::Waiting;
    task.live_status = Some(LiveObservation::new(
        LiveStatusKind::WaitingForApproval,
        "waiting for approval",
    ));
    assert_only_annotation(&task, broken(Evidence::SideFlag(SideFlag::AgentDead)));
    assert_suggests(&task, OperatorAction::Repair);
}

#[rstest]
#[case(false, Evidence::Substrate(SubstrateGap::WorktreeMissing), true)]
#[case(true, Evidence::CheckoutMismatch, false)]
fn checkout_mismatch_health_yields_broken_without_substrate_gap(
    #[case] worktree_exists: bool,
    #[case] evidence: Evidence,
    #[case] substrate_missing: bool,
) {
    let mut task = active_task("checkout-mismatch");
    if !worktree_exists {
        task.add_side_flag(SideFlag::WorktreeMissing);
    }
    task.git_status = Some(healthy_git_status(worktree_exists));
    task.runtime_projection.health = RuntimeHealth::CheckoutMismatch;
    assert_eq!(
        super::substrate_gap_for_runtime_health(RuntimeHealth::CheckoutMismatch),
        None
    );
    assert_eq!(task.has_missing_substrate(), substrate_missing);
    assert_only_annotation(&task, broken(evidence));
    assert_suggests(&task, OperatorAction::Repair);
}

#[test]
fn annotate_emits_broken_for_missing_substrate() {
    let task = task_with_flags("broken", &[SideFlag::WorktreeMissing]);
    assert_only_annotation(
        &task,
        broken(Evidence::Substrate(SubstrateGap::WorktreeMissing)),
    );
}

#[test]
fn annotate_emits_broken_for_runtime_probe_failure() {
    let mut task = active_task("probe-failed");
    task.record_runtime_probe_failure(RuntimeObservationSource::TmuxProbe, "probe failed");
    assert_only_annotation(&task, broken(Evidence::RuntimeObservationFailed));
    assert_suggests(&task, OperatorAction::Repair);
}

#[test]
fn blocked_agent_is_broken_without_lifecycle_error() {
    let mut task = active_task("blocked");
    task.agent_status = AgentRuntimeStatus::Blocked;
    assert_only_annotation(&task, broken(Evidence::Lifecycle(LifecycleStatus::Active)));
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
}

#[rstest]
#[case(AnnotationKind::Reviewable)]
#[case(AnnotationKind::Cleanable)]
fn annotate_emits_lifecycle_annotation(#[case] kind: AnnotationKind) {
    let (task, lifecycle) = match kind {
        AnnotationKind::Cleanable => (cleanable_task("clean"), LifecycleStatus::Cleanable),
        _ => (reviewable_task("review"), LifecycleStatus::Reviewable),
    };
    assert_only_annotation(&task, Annotation::new(kind, Evidence::Lifecycle(lifecycle)));
}

#[test]
fn ci_failed_agent_turn_does_not_suppress_settled_failure_attention() {
    use crate::runtime_refresh::ci_monitor::pending_notification;
    let mut task = active_task("ci-busy");
    observe(&mut task, LiveStatusKind::CiFailed, "ci failed", 1_000);
    reduce_report_for_ci(&mut task, false);
    task.agent_status = AgentRuntimeStatus::Running;
    task.add_side_flag(SideFlag::AgentRunning);
    task.metadata.insert(
        super::NOTIFY_CANDIDATE_SINCE_KEY.to_string(),
        "985".to_string(),
    );
    assert!(
        super::take_attention_transition_at(&mut task, at(1_015)).is_some(),
        "settled CI failure must phone-ping even while the agent is running"
    );
    assert!(pending_notification(&task).is_some());
}

#[test]
fn idle_to_waiting_fires_once() {
    let mut task = waiting_task("notify");
    assert_no_transition_at(&mut task, 1_000);
    assert!(has_meta(&task, super::NOTIFY_CANDIDATE_SINCE_KEY));
    assert_eq!(
        super::take_attention_transition_at(&mut task, at(1_015)),
        Some(super::AttentionTransition {
            repo: "web".to_string(),
            handle: "notify".to_string(),
            status: TaskStatus::Waiting,
            explanation: Some("Waiting for input".to_string()),
            client: "codex".to_string(),
        })
    );
    assert_no_transition_at(&mut task, 1_016);
}

#[rstest]
#[case(false, 1_010, 1_015)]
#[case(true, 1_010, 1_025)]
#[case(true, 1_030, 1_045)]
fn waiting_to_error_fires_only_after_shared_debounce(
    #[case] notified: bool,
    #[case] quiet_at: u64,
    #[case] fire_at: u64,
) {
    let mut task = waiting_task("notify");
    if notified {
        confirm_at(&mut task, 1_000);
    } else {
        assert_no_transition_at(&mut task, 1_000);
    }
    task.add_side_flag(SideFlag::Conflicted);
    assert_no_transition_at(&mut task, quiet_at);
    assert_eq!(status_at(&mut task, fire_at), Some(TaskStatus::Error));
}

#[test]
fn waiting_then_idle_past_episode_clear_then_waiting_fires_again() {
    let mut task = waiting_task("notify");
    confirm_at(&mut task, 1_000);
    task.remove_side_flag(SideFlag::NeedsInput);
    assert_no_transition_at(&mut task, 1_010);
    assert!(has_meta(&task, super::LAST_NOTIFIED_STATUS_KEY));
    assert!(has_meta(&task, super::NOTIFY_QUIET_SINCE_KEY));
    assert_no_transition_at(&mut task, 1_039);
    assert!(has_meta(&task, super::LAST_NOTIFIED_STATUS_KEY));
    assert_no_transition_at(&mut task, 1_040);
    assert!(!has_meta(&task, super::LAST_NOTIFIED_STATUS_KEY));
    assert!(!has_meta(&task, super::LAST_NOTIFIED_AT_KEY));
    assert!(!has_meta(&task, super::NOTIFY_QUIET_SINCE_KEY));
    task.add_side_flag(SideFlag::NeedsInput);
    confirm_at(&mut task, 1_041);
}

#[test]
fn waiting_cycle_within_episode_clear_fires_once() {
    let mut task = waiting_task("notify");
    confirm_at(&mut task, 1_000);
    task.remove_side_flag(SideFlag::NeedsInput);
    assert_no_transition_at(&mut task, 1_010);
    task.add_side_flag(SideFlag::NeedsInput);
    assert_no_transition_at(&mut task, 1_020);
    task.remove_side_flag(SideFlag::NeedsInput);
    assert_no_transition_at(&mut task, 1_030);
    assert_no_transition_at(&mut task, 1_060);
    task.add_side_flag(SideFlag::NeedsInput);
    confirm_at(&mut task, 1_061);
}

#[rstest]
#[case(LiveStatusKind::CiFailed, "ci failed again")]
#[case(LiveStatusKind::MergeConflict, "merge conflict")]
fn error_evidence_does_not_refire_within_error_class(
    #[case] kind: LiveStatusKind,
    #[case] summary: &str,
) {
    let mut task = active_task("err");
    observe(&mut task, LiveStatusKind::CiFailed, "ci failed", 1_000);
    assert_no_transition_at(&mut task, 1_001);
    let first = super::take_attention_transition_at(&mut task, at(1_016));
    assert_eq!(
        first.as_ref().map(|t| (t.status, t.explanation.as_deref())),
        Some((TaskStatus::Error, Some("CI failed")))
    );
    observe(&mut task, kind, summary, 1_010);
    assert_no_transition_at(&mut task, 1_011);
}

#[rstest]
#[case(false, "Waiting")]
#[case(true, "Error")]
fn acknowledge_silences_current_episode(#[case] ci_failed: bool, #[case] stamp: &str) {
    let mut task = if ci_failed {
        ci_failed_task("ack-reason")
    } else {
        waiting_task("notify")
    };
    let ack_at = if ci_failed { 1_020 } else { 1_010 };
    crate::live::acknowledge_attention(&mut task, at(ack_at));
    assert_eq!(
        task.metadata
            .get(super::LAST_NOTIFIED_STATUS_KEY)
            .map(String::as_str),
        Some(stamp)
    );
    assert_no_transition_at(&mut task, ack_at + 1);
}

#[test]
fn ready_for_review_does_not_notify() {
    let mut task = reviewable_task("review");
    let status = crate::ui_state::derive_operator_status(&task);
    assert_eq!(status.explanation.as_deref(), Some("Ready for review"));
    assert_eq!(super::take_attention_transition(&mut task), None);
    assert!(task.metadata.is_empty());
}

#[test]
fn running_and_idle_never_fire() {
    let mut running = task_with_flags("running", &[SideFlag::AgentRunning]);
    mark_active(&mut running).unwrap();
    running.agent_status = AgentRuntimeStatus::Running;
    assert_eq!(super::take_attention_transition(&mut running), None);
    assert!(running.metadata.is_empty());
    let mut idle = active_task("idle");
    assert_eq!(super::take_attention_transition(&mut idle), None);
    assert!(idle.metadata.is_empty());
}

#[test]
fn removing_with_missing_substrate_does_not_notify() {
    let mut task = active_task("removing");
    task.mark_resource_missing(SideFlag::TmuxMissing);
    task.lifecycle_status = LifecycleStatus::Removing;
    assert_eq!(super::take_attention_transition(&mut task), None);
    assert!(!has_meta(&task, super::LAST_NOTIFIED_STATUS_KEY));
}

#[test]
fn teardown_incomplete_still_notifies() {
    let mut task = active_task("teardown");
    task.lifecycle_status = LifecycleStatus::TeardownIncomplete;
    confirm_at(&mut task, 1_000);
    assert_no_transition_at(&mut task, 1_015);
}

#[rstest]
#[case(SUMMARY_WAITING_ON_DELEGATED, EXPLANATION_WAITING_ON_DELEGATED)]
#[case(SUMMARY_DELEGATED_STILL_ACTIVE, EXPLANATION_DELEGATED_STILL_ACTIVE)]
fn delegated_waiting_does_not_notify(#[case] summary: &str, #[case] explanation: &str) {
    let mut task = active_task("delegated");
    observe_now(&mut task, LiveStatusKind::WaitingForInput, summary);
    assert!(!task.has_side_flag(SideFlag::NeedsInput));
    let status = crate::ui_state::derive_operator_status(&task);
    assert_eq!(status.explanation.as_deref(), Some(explanation));
    assert_eq!(super::take_attention_transition(&mut task), None);
}

#[test]
fn real_user_waiting_still_notifies() {
    let mut task = active_task("ask");
    observe_now(&mut task, LiveStatusKind::WaitingForApproval, "approval");
    assert!(task.has_side_flag(SideFlag::NeedsInput));
    confirm_at(&mut task, 1_000);
}

#[rstest]
#[case(LiveStatusKind::RateLimited, "rate limited", "Rate limited")]
#[case(LiveStatusKind::Done, "done", "Response ready")]
#[case(LiveStatusKind::AuthRequired, "auth", "Authentication required")]
fn non_actionable_waiting_does_not_notify(
    #[case] kind: LiveStatusKind,
    #[case] summary: &str,
    #[case] explanation: &str,
) {
    let mut task = active_task("non-actionable");
    observe_now(&mut task, kind, summary);
    let status = crate::ui_state::derive_operator_status(&task);
    assert_eq!(status.status, TaskStatus::Waiting);
    assert_eq!(status.explanation.as_deref(), Some(explanation));
    assert_eq!(super::take_attention_transition(&mut task), None);
    assert_no_transition_at(&mut task, 1_000);
    assert_no_transition_at(&mut task, 1_020);
    assert!(task.metadata.is_empty());
}

#[test]
fn waiting_explanation_churn_does_not_refire_within_episode() {
    let mut task = active_task("churn");
    observe(&mut task, LiveStatusKind::WaitingForInput, "waiting", 1_000);
    assert_no_transition_at(&mut task, 1_001);
    assert_eq!(
        super::take_attention_transition_at(&mut task, at(1_016))
            .map(|t| t.explanation.unwrap_or_default()),
        Some("Waiting for input".to_string())
    );
    observe(&mut task, LiveStatusKind::WaitingForApproval, "wait", 1_002);
    assert_no_transition_at(&mut task, 1_002);
    observe(&mut task, LiveStatusKind::Blocked, "blocked", 1_003);
    assert_no_transition_at(&mut task, 1_017);
    assert_eq!(
        super::take_attention_transition_at(&mut task, at(1_032))
            .map(|t| (t.status, t.explanation.unwrap_or_default())),
        Some((TaskStatus::Error, "Agent blocked".to_string()))
    );
}

#[test]
fn debounce_clears_when_returns_to_running() {
    let mut task = waiting_task("debounce-clear");
    assert_no_transition_at(&mut task, 1_000);
    assert!(has_meta(&task, super::NOTIFY_CANDIDATE_SINCE_KEY));
    task.remove_side_flag(SideFlag::NeedsInput);
    task.add_side_flag(SideFlag::AgentRunning);
    task.agent_status = AgentRuntimeStatus::Running;
    assert_no_transition_at(&mut task, 1_005);
    assert!(!has_meta(&task, super::NOTIFY_CANDIDATE_SINCE_KEY));
    task.remove_side_flag(SideFlag::AgentRunning);
    task.agent_status = AgentRuntimeStatus::Waiting;
    task.add_side_flag(SideFlag::NeedsInput);
    assert_no_transition_at(&mut task, 1_010);
    assert!(super::take_attention_transition_at(&mut task, at(1_025)).is_some());
}

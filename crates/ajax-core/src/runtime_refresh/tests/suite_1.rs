use super::super::*;
use super::*;

use crate::adapters::CiChecksObservation::{Failed, Healthy, Pending, Unobservable};
use crate::adapters::CiChecksState;
use rstest::rstest;
use RefreshTier::{Full, Live};

const CI_FAILED: (LiveStatusKind, &str) = (LiveStatusKind::CiFailed, "ci failed: ci");
const CI_FAILED_LINT: (LiveStatusKind, &str) = (LiveStatusKind::CiFailed, "ci failed: lint");
const LOCAL_FAILED: (LiveStatusKind, &str) = (LiveStatusKind::CiFailed, "check failed");
const MERGE_FAILED: (LiveStatusKind, &str) = (LiveStatusKind::MergeConflict, "merge failed");
const AGENT_RUNNING: (LiveStatusKind, &str) = (LiveStatusKind::AgentRunning, "running");
const DROP_INCOMPLETE: (LiveStatusKind, &str) = (
    LiveStatusKind::CommandFailed,
    "drop incomplete at delete branch",
);
const TMUX_MISSING: (LiveStatusKind, &str) = (LiveStatusKind::TmuxMissing, "tmux session missing");
const TEARDOWN_INCOMPLETE: LifecycleStatus = LifecycleStatus::TeardownIncomplete;

fn refresh_with<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    agent_status: &impl AgentStatusSource,
    tier: RefreshTier,
) -> bool {
    refresh_runtime_context_with_tier(context, runner, agent_status, tier).unwrap()
}

fn live_status(task: &Task) -> Option<(LiveStatusKind, &str)> {
    task.live_status
        .as_ref()
        .map(|status| (status.kind, status.summary.as_str()))
}

fn live_kind(task: &Task) -> Option<LiveStatusKind> {
    live_status(task).map(|(kind, _)| kind)
}

fn task_mut<R: Registry>(context: &mut CommandContext<R>) -> &mut Task {
    let id = TaskId::new(TASK_ID);
    context.registry.get_task_mut(&id).unwrap()
}

#[test]
fn native_running_observation_drives_agent_running() {
    let mut context = context_with_active_task();
    let mut runner = RuntimeRefreshRunner;
    let cache = ObsSource::new(vec![lifecycle_obs(ActivityKind::Working, 1, 120)]);
    refresh_with(&mut context, &mut runner, &cache, Full);
    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    assert_eq!(derive_operator_status(task).status, TaskStatus::Running);
}

#[test]
fn wrapper_exit_success_is_terminal_done_fallback() {
    let mut context = context_with_active_task();
    let mut runner = RuntimeRefreshRunner;
    let cache = ObsSource::new(vec![exit_obs(ActivityKind::Done, 1)]);
    refresh_with(&mut context, &mut runner, &cache, Full);
    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    assert_eq!(live_kind(task), Some(LiveStatusKind::Done));
}

#[test]
fn wrapper_liveness_alone_does_not_set_agent_running() {
    let mut context = context_with_active_task();
    let mut runner = RuntimeRefreshRunner;
    let cache = ObsSource::new(vec![]).with_liveness(ProcessLiveness {
        alive: true,
        observed_at: SystemTime::now(),
    });
    refresh_with(&mut context, &mut runner, &cache, Full);
    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    assert_ne!(live_kind(task), Some(LiveStatusKind::AgentRunning));
    assert!(!task.has_side_flag(SideFlag::AgentRunning));
}

#[rstest]
#[case(false, LifecycleStatus::Active, Some(TMUX_MISSING), TaskStatus::Error)]
#[case(true, TEARDOWN_INCOMPLETE, Some(DROP_INCOMPLETE), TaskStatus::Error)]
fn missing_session_refresh_reports_missing_tmux_and_task_failure_state(
    #[case] teardown_incomplete: bool,
    #[case] expected_lifecycle: LifecycleStatus,
    #[case] expected_live: Option<(LiveStatusKind, &'static str)>,
    #[case] expected_operator: TaskStatus,
) {
    let mut context = if teardown_incomplete {
        context_with_teardown_incomplete_task()
    } else {
        context_with_task_for_missing_session()
    };
    let mut runner = MissingSessionRunner::default();
    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();
    assert!(changed);
    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    assert_eq!(task.lifecycle_status, expected_lifecycle);
    let tmux_exists = task.tmux_status.as_ref().map(|status| status.exists);
    assert_eq!(tmux_exists, Some(false));
    assert!(task.has_side_flag(SideFlag::TmuxMissing));
    assert_eq!(live_status(task), expected_live);
    assert_eq!(derive_operator_status(task).status, expected_operator);
}

#[test]
fn orphan_recovery_reuses_registry_snapshot_while_recovering_worktree_tasks() {
    let base = context_with_unchanged_running_task();
    let mut context =
        CommandContext::new(base.config, CountingRegistry::from_registry(base.registry));
    let task = task_mut(&mut context);
    task.runtime_projection = RuntimeProjection::new(
        RuntimeHealth::Healthy,
        SystemTime::UNIX_EPOCH,
        RuntimeObservationSource::TmuxProbe,
    );
    let mut runner = OrphanRecoveryRunner::default();
    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();
    assert!(changed);
    assert!(context.registry.get_task(&TaskId::new("web/a")).is_some());
    assert!(context.registry.get_task(&TaskId::new("web/b")).is_some());
    assert!(context.registry.get_task(&TaskId::new("web/c")).is_some());
    assert_eq!(context.registry.list_tasks_calls(), 2);
}

#[test]
fn failed_ci_projects_error_and_actionable_attention() {
    let mut context = context_with_active_task();
    let mut runner = CiChecksRunner::with_gh(&ci_failed_stdout("lint"), "", 1);
    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();
    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    assert!(changed);
    assert_eq!(runner.gh_command_count(), 1);
    assert_eq!(derive_operator_status(task).status, TaskStatus::Error);
    assert_eq!(live_status(task), Some(CI_FAILED_LINT));
    let probed = task.metadata.get("ci_checks_probed_at");
    let probed_at = probed
        .and_then(|value| value.parse::<u64>().ok())
        .expect("ci probe timestamp should be stamped");
    assert!(unix_seconds_for_test(SystemTime::now()).saturating_sub(probed_at) <= 5);
    let mut task_for_attention = task.clone();
    let now_secs = unix_seconds_for_test(SystemTime::now());
    task_for_attention.metadata.insert(
        crate::attention::NOTIFY_CANDIDATE_SINCE_KEY.to_string(),
        (now_secs.saturating_sub(20)).to_string(),
    );
    let transition = crate::attention::take_attention_transition(&mut task_for_attention);
    assert_eq!(
        transition.map(|transition| transition.status),
        Some(TaskStatus::Error)
    );
}

#[rstest]
#[case(CI_FAILED, true, Pending, Some((LiveStatusKind::CiPending, "ci running")), false)]
#[case(LOCAL_FAILED, true, Pending, Some(LOCAL_FAILED), true)]
#[case(MERGE_FAILED, false, Pending, Some(MERGE_FAILED), false)]
#[case(CI_FAILED, true, Healthy, None, false)]
#[case(LOCAL_FAILED, true, Healthy, Some(LOCAL_FAILED), true)]
#[case(MERGE_FAILED, false, Healthy, Some(MERGE_FAILED), false)]
#[case(AGENT_RUNNING, true, Healthy, Some(AGENT_RUNNING), false)]
#[case(MERGE_FAILED, false, Failed { summary: "ci".to_string() }, Some(MERGE_FAILED), false)]
fn github_checks_observation_preserves_non_github_evidence(
    #[case] initial: (LiveStatusKind, &'static str),
    #[case] tests_failed: bool,
    #[case] observation: CiChecksObservation,
    #[case] expected_live: Option<(LiveStatusKind, &'static str)>,
    #[case] expected_tests_failed: bool,
) {
    let mut task = task_with_live(initial.0, initial.1);
    if tests_failed {
        task.add_side_flag(SideFlag::TestsFailed);
    }
    apply_github_checks_observation(&mut task, observation, SystemTime::now());
    assert_eq!(live_status(&task), expected_live);
    assert_eq!(
        task.has_side_flag(SideFlag::TestsFailed),
        expected_tests_failed
    );
    assert!(task.metadata.contains_key("ci_checks_probed_at"));
}

#[test]
fn pending_ci_does_not_mask_operator_approval_gate() {
    let now = SystemTime::now();
    let observed_at = now - Duration::from_secs(60);
    let mut gate = task_with_live(LiveStatusKind::WaitingForApproval, "waiting for approval");
    gate.live_status_observed_at = Some(observed_at);
    gate.add_side_flag(SideFlag::NeedsInput);
    apply_github_checks_observation(&mut gate, Pending, now);
    assert_eq!(
        live_kind(&gate),
        Some(LiveStatusKind::WaitingForApproval),
        "pending CI must not overwrite an unacknowledged approval gate"
    );
    assert!(
        gate.has_side_flag(SideFlag::NeedsInput),
        "GitHub CI state must not clear the agent's needs-input flag"
    );
    let projected = derive_operator_status(&gate);
    assert_eq!(projected.status, TaskStatus::Waiting);
    assert!(projected.actionable, "the operator still has to act");
    let mut acknowledged =
        task_with_live(LiveStatusKind::WaitingForApproval, "waiting for approval");
    acknowledged.live_status_observed_at = Some(observed_at);
    acknowledged.record_attention_acknowledgment(now);
    apply_github_checks_observation(&mut acknowledged, Pending, now);
    assert_eq!(live_kind(&acknowledged), Some(LiveStatusKind::CiPending));
}

#[test]
fn retired_ci_evidence_no_longer_changes_operator_status() {
    let now = SystemTime::now();
    let mut merged = task_with_live(LiveStatusKind::CiPending, "ci running");
    merged.lifecycle_status = LifecycleStatus::Merged;
    assert!(github_probe_is_retired(&merged));
    clear_github_ci_evidence(&mut merged);
    assert!(merged.live_status.is_none());
    assert_eq!(
        derive_operator_status(&merged).status,
        TaskStatus::Idle,
        "a merged task must not report CI running forever"
    );
    let mut active = task_with_live(LiveStatusKind::CiPending, "ci running");
    assert!(!github_probe_is_retired(&active));
    let unobservable = Unobservable {
        reason: "no pull request for branch".to_string(),
    };
    apply_github_checks_observation(&mut active, unobservable, now);
    assert!(active.live_status.is_none());
    assert!(active.metadata.contains_key(CI_PROBE_ERROR_KEY));
}

#[test]
fn unavailable_ci_probe_does_not_invent_operator_error() {
    for (stderr, reason) in [
        ("HTTP 401: gh auth failed", "HTTP 401"),
        (
            "no pull requests found for branch ajax/fix-login",
            "no pull request for branch",
        ),
    ] {
        let output = Ok(CommandOutput {
            status_code: 1,
            stdout: String::new(),
            stderr: stderr.to_string(),
        });
        let report = GithubChecksAdapter::parse_pr_checks_report(&output);
        assert_eq!(report.state, CiChecksState::Unobservable);
        let observation = Unobservable {
            reason: report
                .error
                .unwrap_or_else(|| "CI checks unobservable".to_string()),
        };
        let mut task = task_with_live(CI_FAILED.0, CI_FAILED.1);
        let previous_projection = task.runtime_projection.clone();
        apply_github_checks_observation(&mut task, observation, SystemTime::now());
        assert_eq!(live_status(&task), Some(CI_FAILED));
        assert_eq!(task.runtime_projection, previous_projection);
        assert_ne!(
            derive_operator_status(&task).explanation.as_deref(),
            Some("Status unavailable")
        );
        assert!(task
            .metadata
            .get("ci_probe_error")
            .is_some_and(|error| error.contains(reason)));
        assert!(task.metadata.contains_key("ci_checks_probed_at"));
    }
}

#[rstest]
#[case(Full, None, Some(60), 0)]
#[case(Full, None, Some(301), 1)]
#[case(Full, Some(LiveStatusKind::CiFailed), Some(31), 1)]
#[case(Full, None, Some(31), 0)]
#[case(Live, None, None, 0)]
fn ci_probe_interval_depends_on_tier_and_previous_ci_state(
    #[case] tier: RefreshTier,
    #[case] live_kind: Option<LiveStatusKind>,
    #[case] probed_ago_secs: Option<u64>,
    #[case] expected_gh_calls: usize,
) {
    let now = unix_seconds_for_test(SystemTime::now());
    let mut context = context_with_active_task();
    let task = task_mut(&mut context);
    if let Some(kind) = live_kind {
        task.live_status = Some(LiveObservation::new(kind, "ci failed: ci"));
    }
    if let Some(age) = probed_ago_secs {
        task.metadata
            .insert("ci_checks_probed_at".to_string(), (now - age).to_string());
    }
    let mut runner = CiChecksRunner::with_gh(&ci_failed_stdout("ci"), "", 1);
    refresh_with(&mut context, &mut runner, &NoAgentStatusSource, tier);
    assert_eq!(runner.gh_command_count(), expected_gh_calls);
}

#[test]
fn steady_state_fresh_projections_skip_orphan_git_scan_on_live_tier() {
    let mut context = context_with_unchanged_running_task();
    let mut runner = OrphanRecoveryRunner::default();
    refresh_with(&mut context, &mut runner, &NoAgentStatusSource, Live);
    assert!(
        !runner.commands.iter().any(|command| {
            command.args.len() >= 5 && command.args[2] == "worktree" && command.args[3] == "list"
        }),
        "live tier with fresh projections should not list worktrees: {:?}",
        runner.commands
    );
}

#[test]
fn steady_state_recovers_orphan_when_tmux_lists_unregistered_ajax_session() {
    let base = context_with_unchanged_running_task();
    let mut context = CommandContext::new(base.config, base.registry);
    let mut runner = OrphanRecoveryRunner {
        sessions_output: Some("ajax-web-fix-login\najax-web-a\n".to_string()),
        ..Default::default()
    };
    let changed = refresh_with(&mut context, &mut runner, &NoAgentStatusSource, Live);
    assert!(changed);
    assert!(context.registry.get_task(&TaskId::new("web/a")).is_some());
}

#[test]
fn steady_state_refresh_reuses_initial_task_snapshot() {
    let base = context_with_unchanged_running_task();
    let mut context =
        CommandContext::new(base.config, CountingRegistry::from_registry(base.registry));
    seed_fresh_ci_probe(&mut context);
    let mut runner = GitSkippingRunner::default();
    let _changed = refresh_runtime_context(&mut context, &mut runner).unwrap();
    assert_eq!(context.registry.get_task_calls(), 0);
}

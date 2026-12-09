use super::{load_state, pending_notification, reduce_report, refresh_ci_monitor, CiAttemptStatus};
use crate::runtime_refresh::tests::{context_with_active_task, task_fixture, TASK_BRANCH};
use crate::{
    adapters::{
        CiChecksReport, CiChecksState, CommandOutput, CommandRunError, CommandRunner, CommandSpec,
    },
    agent_notification::{
        record_delivery, AgentNotification, AgentNotificationDelivery,
        AgentNotificationDeliveryStatus, CiFailedCheck, CI_MONITOR_STATE_KEY,
    },
    commands::CommandContext,
    diff_review::{PullRequestRef, PullRequestState},
    live::{apply_observation, LiveObservation, LiveStatusKind},
    models::{AgentRuntimeStatus, LifecycleStatus, OperatorAction, SideFlag, Task, TaskId},
    recommended::available_operator_actions,
    registry::{InMemoryRegistry, Registry},
};
use rstest::rstest;

const SUCCESS_CHECKS: &str =
    r#"[{"name":"CI","state":"SUCCESS","link":"https://github.test/actions/runs/1"}]"#;
const FAILURE_CHECKS: &str =
    r#"[{"name":"CI","state":"FAILURE","link":"https://github.test/actions/runs/1"}]"#;
const IN_PROGRESS_CHECKS: &str =
    r#"[{"name":"CI","state":"IN_PROGRESS","link":"https://github.test/actions/runs/1"}]"#;
const OPEN_PR_JSON_PREFIX: &str =
    r#"[{"number":42,"title":"Fix","url":"https://github.test/pull/42","state":"OPEN","#;
const OPEN_PR_JSON_HEAD: &str = r#""headRefName":"ajax/fix-login","headRefOid":""#;

struct CiRunner {
    prs: String,
    checks: String,
    mergeable: String,
    commands: Vec<CommandSpec>,
}

impl CommandRunner for CiRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        self.commands.push(command.clone());
        let stdout = match command.args.get(1).map(String::as_str) {
            Some("list") => self.prs.clone(),
            Some("view") => self.mergeable.clone(),
            _ => self.checks.clone(),
        };
        Ok(CommandOutput {
            status_code: 0,
            stdout,
            stderr: String::new(),
        })
    }
}

fn pr_list_json(head: &str) -> String {
    format!("{OPEN_PR_JSON_PREFIX}{OPEN_PR_JSON_HEAD}{head}\"}}]")
}

fn mergeable_json(state: &str) -> String {
    format!(r#"{{"mergeable":"{state}"}}"#)
}

fn ci_runner(prs: String, checks: &str) -> CiRunner {
    CiRunner {
        prs,
        checks: checks.to_string(),
        mergeable: mergeable_json("UNKNOWN"),
        commands: Vec::new(),
    }
}

fn merge_runner(checks: &str, mergeable: &str) -> CiRunner {
    CiRunner {
        prs: pr_list_json("aaa"),
        checks: checks.to_string(),
        mergeable: mergeable_json(mergeable),
        commands: Vec::new(),
    }
}

fn open_pr(number: u64, head: &str) -> PullRequestRef {
    PullRequestRef {
        number,
        title: "Fix login".to_string(),
        url: format!("https://github.test/pull/{number}"),
        state: PullRequestState::Open,
        head_ref: "ajax/fix-login".to_string(),
        head_sha: Some(head.to_string()),
    }
}

fn failed_report(ids: &[&str], pending: bool) -> CiChecksReport {
    CiChecksReport {
        state: CiChecksState::Failed,
        failed_checks: ids
            .iter()
            .enumerate()
            .map(|(i, id)| CiFailedCheck {
                name: format!("check-{i}"),
                link: Some(format!("https://github.test/{id}")),
                identity: Some((*id).to_string()),
            })
            .collect(),
        check_identities: ids.iter().map(|id| (*id).to_string()).collect(),
        has_pending: pending,
        error: None,
    }
}

fn pending_report(ids: &[&str]) -> CiChecksReport {
    CiChecksReport {
        state: CiChecksState::Pending,
        failed_checks: vec![],
        check_identities: ids.iter().map(|id| (*id).to_string()).collect(),
        has_pending: true,
        error: None,
    }
}

fn reduce_on_head(task: &mut Task, head: &str, report: CiChecksReport, now: u64) -> bool {
    reduce_report(task, &open_pr(42, head), report, now)
}

fn fail_run_1(task: &mut Task) -> bool {
    reduce_on_head(task, "aaa", failed_report(&["run-1"], false), 100)
}

fn deliver(task: &mut Task, status: AgentNotificationDeliveryStatus) {
    let id = pending_notification(task)
        .expect("notification")
        .id()
        .to_string();
    let delivery = AgentNotificationDelivery {
        notification_id: id,
        status,
        detail: None,
    };
    record_delivery(task, delivery);
}

fn accept(task: &mut Task) {
    deliver(task, AgentNotificationDeliveryStatus::Accepted);
}

fn snapshots<R: Registry>(registry: &R) -> Vec<Task> {
    registry.list_tasks().into_iter().cloned().collect()
}

fn task0<R: Registry>(registry: &R) -> Task {
    registry.list_tasks()[0].clone()
}

fn set_task(ctx: &mut CommandContext<InMemoryRegistry>) -> &mut Task {
    ctx.registry.get_task_mut(&TaskId::new("task-1")).unwrap()
}

fn active_ctx() -> CommandContext<InMemoryRegistry> {
    let mut ctx = context_with_active_task();
    set_task(&mut ctx).metadata.remove(CI_MONITOR_STATE_KEY);
    ctx
}

fn refresh_ci(ctx: &mut CommandContext<InMemoryRegistry>, runner: &mut CiRunner, now: u64) -> bool {
    let mut changed = false;
    refresh_ci_monitor(ctx, runner, now, &snapshots(&ctx.registry), &mut changed);
    changed
}

fn ci_state(ctx: &CommandContext<InMemoryRegistry>) -> super::CiMonitorState {
    load_state(&task0(&ctx.registry))
}

fn gh_command_count(runner: &CiRunner) -> usize {
    runner.commands.iter().filter(|c| c.program == "gh").count()
}

fn pr_view_count(runner: &CiRunner) -> usize {
    runner
        .commands
        .iter()
        .filter(|c| c.program == "gh" && c.args.get(1).is_some_and(|arg| arg == "view"))
        .count()
}

fn pr_list_head(runner: &CiRunner) -> Option<String> {
    let command = runner
        .commands
        .iter()
        .find(|c| c.program == "gh" && c.args.get(1).is_some_and(|arg| arg == "list"))?;
    let head = command.args.iter().position(|arg| arg == "--head")?;
    command.args.get(head + 1).cloned()
}

#[test]
fn terminal_failure_with_pending_siblings_starts_episode_and_notification() {
    let mut task = task_fixture();
    let report = failed_report(&["lint-run-1"], true);
    assert!(reduce_on_head(&mut task, "aaa", report, 100));
    let state = load_state(&task);
    assert!(state.has_pending);
    assert!(state.episode_id.is_some());
    assert!(pending_notification(&task).is_some());

    let both = failed_report(&["lint-run-1", "codeql-run-2"], true);
    reduce_on_head(&mut task, "aaa", both.clone(), 101);
    assert_eq!(load_state(&task).episode_id, state.episode_id);
    assert!(pending_notification(&task).is_some());
    accept(&mut task);
    reduce_on_head(&mut task, "aaa", both, 102);
    assert!(pending_notification(&task).is_none());
}

#[test]
fn active_check_min_gap_is_ten_seconds() {
    let state = super::CiMonitorState {
        status: CiAttemptStatus::Failed,
        last_check_probe_at: Some(100),
        ..Default::default()
    };
    assert!(super::checks_due(&state, 110));
    assert!(!super::checks_due(&state, 109));
}

#[rstest]
#[case::same_identities(&["run-1"])]
#[case::distinct_identities(&["run-1", "run-2"])]
fn pending_status_holds_rerun_episode_and_notification_until_settled(#[case] rerun_ids: &[&str]) {
    let mut task = task_fixture();
    assert!(fail_run_1(&mut task));
    reduce_on_head(&mut task, "aaa", pending_report(&["run-2"]), 101);
    let state = load_state(&task);
    assert!(state.saw_pending_after_failure);
    assert!(super::rerun_in_progress(&state));
    assert!(super::checks_in_flight(&state));
    assert!(pending_notification(&task).is_none());
    let episode_before = state.episode_id;

    reduce_on_head(&mut task, "aaa", failed_report(rerun_ids, true), 102);
    let state = load_state(&task);
    assert!(state.saw_pending_after_failure);
    assert!(super::rerun_in_progress(&state));
    assert_eq!(state.episode_id, episode_before);
    assert!(pending_notification(&task).is_none());

    reduce_on_head(&mut task, "aaa", failed_report(&["run-2"], false), 103);
    assert!(!super::rerun_in_progress(&load_state(&task)));
    assert!(pending_notification(&task).is_some());
}

#[test]
fn busy_agent_does_not_suppress_pending_notification() {
    let mut task = task_fixture();
    task.agent_status = AgentRuntimeStatus::Running;
    task.add_side_flag(SideFlag::AgentRunning);
    assert!(fail_run_1(&mut task));
    assert!(pending_notification(&task).is_some());
}

#[test]
fn failure_episode_rules_cover_dedupe_rerun_and_incremental_completion() {
    let mut task = task_fixture();
    let first = failed_report(&["run-1"], false);
    assert!(reduce_on_head(&mut task, "aaa", first.clone(), 100));
    accept(&mut task);
    reduce_on_head(&mut task, "aaa", first, 101);
    assert!(pending_notification(&task).is_none());
    let rerun = failed_report(&["run-1"], false);
    assert!(reduce_on_head(&mut task, "bbb", rerun, 102));
    assert_eq!(load_state(&task).head_sha.as_deref(), Some("bbb"));
    reduce_on_head(&mut task, "bbb", pending_report(&["run-2"]), 103);
    reduce_on_head(&mut task, "bbb", failed_report(&["run-2"], false), 104);
    assert!(pending_notification(&task).is_some());
}

#[test]
fn refresh_polls_active_checks_and_records_pass() {
    let mut ctx = active_ctx();
    let mut runner = ci_runner(pr_list_json("aaa"), IN_PROGRESS_CHECKS);
    refresh_ci(&mut ctx, &mut runner, 1000);
    refresh_ci(&mut ctx, &mut runner, 1009);
    assert_eq!(
        gh_command_count(&runner),
        2,
        "9s after probe must not re-probe"
    );
    refresh_ci(&mut ctx, &mut runner, 1010);
    assert_eq!(
        gh_command_count(&runner),
        3,
        "10s active interval should probe again at 10s"
    );
    assert_eq!(ci_state(&ctx).status, CiAttemptStatus::Pending);
    runner.checks = SUCCESS_CHECKS.to_string();
    refresh_ci(&mut ctx, &mut runner, 1020);
    assert_eq!(ci_state(&ctx).status, CiAttemptStatus::Passed);
}

fn reviewable_ctx_with_green_runner() -> (CommandContext<InMemoryRegistry>, CiRunner) {
    let mut ctx = active_ctx();
    set_task(&mut ctx).lifecycle_status = LifecycleStatus::Reviewable;
    (ctx, ci_runner(pr_list_json("aaa"), SUCCESS_CHECKS))
}

#[test]
fn red_ci_demotes_mergeable_task_so_ship_is_not_offered() {
    let (mut ctx, mut runner) = reviewable_ctx_with_green_runner();
    refresh_ci(&mut ctx, &mut runner, 1000);
    let green = task0(&ctx.registry);
    assert_eq!(green.lifecycle_status, LifecycleStatus::Mergeable);

    runner.checks = FAILURE_CHECKS.to_string();
    refresh_ci(&mut ctx, &mut runner, 1300);
    let task = task0(&ctx.registry);
    assert_eq!(
        load_state(&task).status,
        CiAttemptStatus::Failed,
        "red CI must be observed"
    );
    assert_eq!(task.lifecycle_status, LifecycleStatus::Reviewable);
    let offers_ship = available_operator_actions(&task).contains(&OperatorAction::Ship);
    assert!(!offers_ship, "red CI must not offer Ship");
}

#[test]
fn red_ci_under_approval_gate_still_withholds_ship() {
    let (mut ctx, mut runner) = reviewable_ctx_with_green_runner();
    refresh_ci(&mut ctx, &mut runner, 1000);
    let green = task0(&ctx.registry);
    assert_eq!(green.lifecycle_status, LifecycleStatus::Mergeable);

    apply_observation(
        set_task(&mut ctx),
        LiveObservation::new(LiveStatusKind::WaitingForApproval, "approval needed"),
    );

    runner.checks = FAILURE_CHECKS.to_string();
    refresh_ci(&mut ctx, &mut runner, 1300);
    let task = task0(&ctx.registry);
    assert_eq!(
        task.live_status.as_ref().map(|status| status.kind),
        Some(LiveStatusKind::WaitingForApproval),
        "the approval gate keeps the live status while CI is red"
    );
    assert_eq!(task.lifecycle_status, LifecycleStatus::Reviewable);
    assert!(
        !available_operator_actions(&task).contains(&OperatorAction::Ship),
        "stored red CI must withhold Ship even when another live status masks CiFailed"
    );
}

#[rstest]
#[case::observed_worktree_branch(Some("fix/web/login"), "fix/web/login")]
#[case::task_branch(Some(TASK_BRANCH), TASK_BRANCH)]
#[case::unknown_worktree_branch(None, TASK_BRANCH)]
#[case::base_branch_checked_out(Some("main"), TASK_BRANCH)]
fn pr_discovery_queries_the_worktree_branch_or_task_branch_never_the_base_branch(
    #[case] current_branch: Option<&str>,
    #[case] expected_head: &str,
) {
    let mut ctx = active_ctx();
    let task = set_task(&mut ctx);
    task.git_status.as_mut().unwrap().current_branch = current_branch.map(str::to_string);
    let mut runner = ci_runner("[]".into(), SUCCESS_CHECKS);
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert_eq!(pr_list_head(&runner).as_deref(), Some(expected_head));
}

#[test]
fn retiring_a_task_without_ci_state_leaves_it_unchanged() {
    let mut ctx = active_ctx();
    set_task(&mut ctx).lifecycle_status = LifecycleStatus::Cleanable;
    let before = task0(&ctx.registry);
    let mut runner = ci_runner("[]".into(), "[]");
    assert!(
        !refresh_ci(&mut ctx, &mut runner, 1000),
        "must not report a change"
    );
    let after = task0(&ctx.registry);
    assert_eq!(after, before);
    assert!(!after.metadata.contains_key(CI_MONITOR_STATE_KEY));
}

fn conflicted_ctx(checks: &str) -> (CommandContext<InMemoryRegistry>, CiRunner) {
    let mut ctx = active_ctx();
    let mut runner = merge_runner(checks, "CONFLICTING");
    refresh_ci(&mut ctx, &mut runner, 1000);
    refresh_ci(&mut ctx, &mut runner, 1400);
    (ctx, runner)
}

#[test]
fn merge_conflict_notifies_once_until_delivery_is_queued() {
    let (mut ctx, mut runner) = conflicted_ctx(SUCCESS_CHECKS);
    let notification = pending_notification(&task0(&ctx.registry)).expect("conflict notification");
    assert!(matches!(
        notification,
        AgentNotification::MergeConflict { .. }
    ));
    assert_eq!(notification.id(), "merge-conflict:task-1:42:aaa");

    deliver(set_task(&mut ctx), AgentNotificationDeliveryStatus::Error);
    assert!(pending_notification(&task0(&ctx.registry)).is_some());

    deliver(set_task(&mut ctx), AgentNotificationDeliveryStatus::Queued);
    refresh_ci(&mut ctx, &mut runner, 1800);
    assert!(pending_notification(&task0(&ctx.registry)).is_none());
}

#[test]
fn merge_conflict_on_new_head_notifies_again() {
    let (mut ctx, mut runner) = conflicted_ctx(SUCCESS_CHECKS);
    deliver(
        set_task(&mut ctx),
        AgentNotificationDeliveryStatus::Accepted,
    );
    assert!(pending_notification(&task0(&ctx.registry)).is_none());

    runner.prs = pr_list_json("bbb");
    refresh_ci(&mut ctx, &mut runner, 1800);
    assert_eq!(pr_view_count(&runner), 1);
    assert!(!load_state(&task0(&ctx.registry)).merge_conflict);
    assert!(pending_notification(&task0(&ctx.registry)).is_none());
    refresh_ci(&mut ctx, &mut runner, 2200);
    let notification = pending_notification(&task0(&ctx.registry)).expect("new head notification");
    assert_eq!(notification.id(), "merge-conflict:task-1:42:bbb");
}

#[rstest]
#[case::mergeable_clears_conflict("MERGEABLE", false, None)]
#[case::unknown_keeps_prior_conflict("UNKNOWN", true, Some("merge-conflict:task-1:42:aaa"))]
fn mergeability_probe_outcome_decides_conflict_and_notification(
    #[case] probe: &str,
    #[case] conflict: bool,
    #[case] notification_id: Option<&str>,
) {
    let (mut ctx, mut runner) = conflicted_ctx(SUCCESS_CHECKS);
    assert!(load_state(&task0(&ctx.registry)).merge_conflict);

    runner.mergeable = mergeable_json(probe);
    refresh_ci(&mut ctx, &mut runner, 1800);
    let task = task0(&ctx.registry);
    assert_eq!(load_state(&task).merge_conflict, conflict);
    assert_eq!(load_state(&task).last_mergeable_probe_at, Some(1800));
    assert_eq!(pr_view_count(&runner), 2);
    let notified = pending_notification(&task).map(|n| n.id().to_string());
    assert_eq!(notified, notification_id.map(str::to_string));

    refresh_ci(&mut ctx, &mut runner, 1810);
    assert_eq!(pr_view_count(&runner), 2);
}

#[test]
fn failing_ci_on_conflicted_head_yields_merge_conflict_not_ci_failed() {
    let (ctx, _) = conflicted_ctx(FAILURE_CHECKS);
    let state = load_state(&task0(&ctx.registry));
    assert_eq!(state.status, CiAttemptStatus::Failed);
    assert!(state.episode_id.is_some());
    let notification = pending_notification(&task0(&ctx.registry)).expect("notification");
    assert!(matches!(
        notification,
        AgentNotification::MergeConflict { .. }
    ));
}

#[test]
fn mergeability_probe_uses_discovery_cadence_while_checks_are_active() {
    let mut ctx = active_ctx();
    let mut runner = merge_runner(FAILURE_CHECKS, "CONFLICTING");
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert_eq!(pr_view_count(&runner), 0);
    assert_eq!(runner.commands.len(), 2);

    refresh_ci(&mut ctx, &mut runner, 1010);
    assert_eq!(pr_view_count(&runner), 0);
    assert_eq!(runner.commands.len(), 3);

    refresh_ci(&mut ctx, &mut runner, 1290);
    assert_eq!(pr_view_count(&runner), 0);
    refresh_ci(&mut ctx, &mut runner, 1300);
    assert_eq!(pr_view_count(&runner), 1);

    refresh_ci(&mut ctx, &mut runner, 1310);
    assert_eq!(pr_view_count(&runner), 1);
    refresh_ci(&mut ctx, &mut runner, 1600);
    assert_eq!(pr_view_count(&runner), 2);
}

#[test]
fn unknown_mergeable_keeps_prior_merge_conflict() {
    let (mut ctx, mut runner) = conflicted_ctx(SUCCESS_CHECKS);
    runner.mergeable = mergeable_json("UNKNOWN");
    runner.checks = FAILURE_CHECKS.into();
    refresh_ci(&mut ctx, &mut runner, 1800);
    assert!(ci_state(&ctx).merge_conflict);
    assert_eq!(ci_state(&ctx).last_mergeable_probe_at, Some(1800));
    assert_eq!(pr_view_count(&runner), 2);
    refresh_ci(&mut ctx, &mut runner, 1810);
    assert_eq!(pr_view_count(&runner), 2);
}

#[test]
fn mergeability_probe_skipped_on_first_head_probe_then_runs_once_when_due() {
    let mut ctx = active_ctx();
    let mut runner = merge_runner(SUCCESS_CHECKS, "CONFLICTING");
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert_eq!(pr_view_count(&runner), 0);
    refresh_ci(&mut ctx, &mut runner, 1300);
    assert_eq!(pr_view_count(&runner), 1);
}

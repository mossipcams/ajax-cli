use super::{
    load_state, pending_notification, pending_notification_at, reduce_report, refresh_ci_monitor,
    store_state, CiAttemptStatus, FOLLOW_UP_AFTER_SECS, MAX_AUTO_PROMPTS,
};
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
    diff_review::{
        remember_pull_requests, PullRequestRef, PullRequestState, AJAX_PULL_REQUESTS_KEY,
    },
    lifecycle::reopen_for_new_work,
    live::{apply_observation, LiveObservation, LiveStatusKind},
    models::{AgentRuntimeStatus, LifecycleStatus, OperatorAction, SideFlag, Task, TaskId},
    recommended::available_operator_actions,
    registry::{InMemoryRegistry, Registry},
};
use rstest::rstest;

const SUCCESS_CHECKS: &str = r#"[{"__typename":"CheckRun","name":"CI","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://github.test/actions/runs/1"}]"#;
pub(super) const FAILURE_CHECKS: &str = r#"[{"__typename":"CheckRun","name":"CI","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://github.test/actions/runs/1"}]"#;
const IN_PROGRESS_CHECKS: &str = r#"[{"__typename":"CheckRun","name":"CI","status":"IN_PROGRESS","conclusion":"","detailsUrl":"https://github.test/actions/runs/1"}]"#;

pub(super) struct CiRunner {
    head: String,
    checks: String,
    mergeable: String,
    batch: Option<CommandOutput>,
    commands: Vec<CommandSpec>,
}

impl CiRunner {
    fn output(&self, stdout: &str) -> CommandOutput {
        CommandOutput {
            status_code: 0,
            stdout: stdout.to_string(),
            stderr: String::new(),
        }
    }

    fn batch_stdout(&self) -> String {
        format!(
            "[{},{}]",
            batch_row(
                42,
                "ajax/fix-login",
                &self.head,
                &self.mergeable,
                &self.checks
            ),
            batch_row(
                43,
                "fix/web/other",
                &self.head,
                &self.mergeable,
                &self.checks
            )
        )
    }
}

impl CommandRunner for CiRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        self.commands.push(command.clone());
        let is_pr_list = command.program == "gh"
            && command.args.get(1).is_some_and(|arg| arg == "list")
            && command.args.iter().any(|arg| arg == "all" || arg == "open");
        if !is_pr_list {
            panic!("unexpected gh command: {:?}", command.args);
        }
        if command.args.iter().any(|arg| arg == "open") {
            return Ok(match self.batch.clone() {
                Some(batch) => batch,
                None => self.output(&self.batch_stdout()),
            });
        }
        if self.head.is_empty() {
            return Ok(self.output("[]"));
        }
        let (number, head_ref) = if command.args.iter().any(|arg| arg == "fix/web/other") {
            (43, "fix/web/other")
        } else {
            (42, TASK_BRANCH)
        };
        Ok(self.output(&discovery_pr_json(number, head_ref, &self.head)))
    }
}

fn discovery_pr_json(number: u64, head_ref: &str, head: &str) -> String {
    format!(
        r#"[{{"number":{number},"title":"Fix","url":"https://github.test/pull/{number}","state":"OPEN","headRefName":"{head_ref}","headRefOid":"{head}"}}]"#
    )
}

fn batch_row(number: u64, head_ref: &str, head: &str, mergeable: &str, checks: &str) -> String {
    format!(
        r#"{{"number":{number},"title":"Fix","url":"https://github.test/pull/{number}","state":"OPEN","headRefName":"{head_ref}","headRefOid":"{head}","mergeable":"{mergeable}","statusCheckRollup":{checks}}}"#
    )
}

pub(super) fn ci_runner(head: &str, checks: &str) -> CiRunner {
    CiRunner {
        head: head.to_string(),
        checks: checks.to_string(),
        mergeable: "UNKNOWN".to_string(),
        batch: None,
        commands: Vec::new(),
    }
}

fn merge_runner(checks: &str, mergeable: &str) -> CiRunner {
    CiRunner {
        head: "aaa".to_string(),
        checks: checks.to_string(),
        mergeable: mergeable.to_string(),
        batch: None,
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

pub(super) fn fail_run_1(task: &mut Task) -> bool {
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

pub(super) fn accept(task: &mut Task) {
    deliver(task, AgentNotificationDeliveryStatus::Accepted);
}

fn snapshots<R: Registry>(registry: &R) -> Vec<Task> {
    registry.list_tasks().into_iter().cloned().collect()
}

pub(super) fn task0<R: Registry>(registry: &R) -> Task {
    registry.list_tasks()[0].clone()
}

fn task_by_id<R: Registry>(registry: &R, id: &str) -> Task {
    registry.get_task(&TaskId::new(id)).cloned().expect("task")
}

pub(super) fn set_task(ctx: &mut CommandContext<InMemoryRegistry>) -> &mut Task {
    ctx.registry.get_task_mut(&TaskId::new("task-1")).unwrap()
}

pub(super) fn active_ctx() -> CommandContext<InMemoryRegistry> {
    let mut ctx = context_with_active_task();
    set_task(&mut ctx).metadata.remove(CI_MONITOR_STATE_KEY);
    ctx
}

pub(super) fn refresh_ci(
    ctx: &mut CommandContext<InMemoryRegistry>,
    runner: &mut CiRunner,
    now: u64,
) -> bool {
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

fn batch_count(runner: &CiRunner) -> usize {
    runner
        .commands
        .iter()
        .filter(|c| {
            c.program == "gh"
                && c.args.get(1).is_some_and(|arg| arg == "list")
                && c.args.iter().any(|arg| arg == "open")
        })
        .count()
}

fn discovery_count(runner: &CiRunner) -> usize {
    runner
        .commands
        .iter()
        .filter(|c| {
            c.program == "gh"
                && c.args.get(1).is_some_and(|arg| arg == "list")
                && c.args.iter().any(|arg| arg == "--head")
        })
        .count()
}

fn pr_list_head(runner: &CiRunner) -> Option<String> {
    let command = runner.commands.iter().find(|c| {
        c.program == "gh"
            && c.args.get(1).is_some_and(|arg| arg == "list")
            && c.args.iter().any(|arg| arg == "--head")
    })?;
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
    let mut runner = ci_runner("aaa", IN_PROGRESS_CHECKS);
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
    (ctx, ci_runner("aaa", SUCCESS_CHECKS))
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
    let mut runner = ci_runner("", SUCCESS_CHECKS);
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert_eq!(pr_list_head(&runner).as_deref(), Some(expected_head));
}

#[test]
fn retiring_a_task_without_ci_state_leaves_it_unchanged() {
    let mut ctx = active_ctx();
    set_task(&mut ctx).lifecycle_status = LifecycleStatus::Cleanable;
    let before = task0(&ctx.registry);
    let mut runner = ci_runner("", "[]");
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
    let (mut ctx, mut runner) = conflicted_ctx(FAILURE_CHECKS);
    deliver(
        set_task(&mut ctx),
        AgentNotificationDeliveryStatus::Accepted,
    );
    assert!(pending_notification(&task0(&ctx.registry)).is_none());

    runner.head = "bbb".into();
    refresh_ci(&mut ctx, &mut runner, 1010);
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
    let batches_before = batch_count(&runner);

    runner.mergeable = probe.to_string();
    refresh_ci(&mut ctx, &mut runner, 1300);
    let task = task0(&ctx.registry);
    assert_eq!(load_state(&task).merge_conflict, conflict);
    assert_eq!(
        batch_count(&runner),
        batches_before + 1,
        "one batch per due refresh"
    );
    let notified = pending_notification(&task).map(|n| n.id().to_string());
    assert_eq!(notified, notification_id.map(str::to_string));

    refresh_ci(&mut ctx, &mut runner, 1400);
    assert_eq!(
        batch_count(&runner),
        batches_before + 1,
        "not due within the 300s passed cadence"
    );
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
fn mergeability_rides_on_every_checks_probe() {
    let mut ctx = active_ctx();
    let mut runner = merge_runner(FAILURE_CHECKS, "CONFLICTING");
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert!(load_state(&task0(&ctx.registry)).merge_conflict);
    assert_eq!(batch_count(&runner), 1);
    assert_eq!(gh_command_count(&runner), 2);

    refresh_ci(&mut ctx, &mut runner, 1005);
    assert_eq!(batch_count(&runner), 1);
    assert_eq!(gh_command_count(&runner), 2);

    refresh_ci(&mut ctx, &mut runner, 1010);
    assert_eq!(batch_count(&runner), 2);
    assert_eq!(gh_command_count(&runner), 3);
}

#[test]
fn unknown_mergeable_keeps_prior_merge_conflict() {
    let (mut ctx, mut runner) = conflicted_ctx(SUCCESS_CHECKS);
    runner.mergeable = "UNKNOWN".to_string();
    runner.checks = FAILURE_CHECKS.into();
    refresh_ci(&mut ctx, &mut runner, 1800);
    assert!(ci_state(&ctx).merge_conflict);
    assert_eq!(batch_count(&runner), 2);
    refresh_ci(&mut ctx, &mut runner, 1805);
    assert!(ci_state(&ctx).merge_conflict);
    assert_eq!(batch_count(&runner), 2, "failed checks cadence is 10s");
}

#[test]
fn first_checks_probe_reports_conflict() {
    let mut ctx = active_ctx();
    let mut runner = merge_runner(SUCCESS_CHECKS, "CONFLICTING");
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert_eq!(batch_count(&runner), 1);
    assert!(load_state(&task0(&ctx.registry)).merge_conflict);
}

#[test]
fn one_batch_serves_every_due_task_in_a_repo() {
    let mut ctx = active_ctx();
    let mut second = task0(&ctx.registry);
    second.id = TaskId::new("task-2");
    second.handle = "other".to_string();
    second.branch = "fix/web/other".to_string();
    if let Some(git_status) = second.git_status.as_mut() {
        git_status.current_branch = Some("fix/web/other".to_string());
    }
    second.metadata.remove(CI_MONITOR_STATE_KEY);
    ctx.registry.create_task(second).unwrap();

    let mut runner = ci_runner("aaa", FAILURE_CHECKS);
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert_eq!(batch_count(&runner), 1, "one batch serves every due task");

    let first = ci_state(&ctx);
    assert_eq!(first.status, CiAttemptStatus::Failed);
    assert_eq!(first.pr_number, Some(42));

    let second_state = load_state(&task_by_id(&ctx.registry, "task-2"));
    assert_eq!(second_state.status, CiAttemptStatus::Failed);
    assert_eq!(second_state.pr_number, Some(43));
}

#[test]
fn open_pr_missing_from_batch_forces_rediscovery() {
    let mut ctx = active_ctx();
    let mut runner = ci_runner("aaa", IN_PROGRESS_CHECKS);
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert_eq!(ci_state(&ctx).last_pr_discovery_at, Some(1000));

    runner.batch = Some(CommandOutput {
        status_code: 0,
        stdout: "[]".to_string(),
        stderr: String::new(),
    });
    refresh_ci(&mut ctx, &mut runner, 1010);
    assert_eq!(
        ci_state(&ctx).last_pr_discovery_at,
        None,
        "a PR missing from the batch must force rediscovery"
    );

    let before = discovery_count(&runner);
    refresh_ci(&mut ctx, &mut runner, 1011);
    assert_eq!(discovery_count(&runner), before + 1);
}

#[test]
fn batch_failure_records_probe_error() {
    let mut ctx = active_ctx();
    let mut runner = ci_runner("aaa", SUCCESS_CHECKS);
    runner.batch = Some(CommandOutput {
        status_code: 1,
        stdout: String::new(),
        stderr: "HTTP 502".to_string(),
    });
    refresh_ci(&mut ctx, &mut runner, 1000);
    let error = task0(&ctx.registry)
        .metadata
        .get("ci_probe_error")
        .cloned()
        .expect("probe error recorded");
    assert!(
        error.contains("HTTP 502"),
        "probe error must carry stderr: {error}"
    );
}

#[test]
fn follow_up_fires_after_delay_when_the_same_problem_remains() {
    let mut task = task_fixture();
    assert!(fail_run_1(&mut task));
    accept(&mut task);
    let at = load_state(&task).prompted_at.expect("prompted_at");
    assert!(pending_notification_at(&task, at + FOLLOW_UP_AFTER_SECS - 1).is_none());

    let follow_up =
        pending_notification_at(&task, at + FOLLOW_UP_AFTER_SECS).expect("follow-up after delay");
    assert!(matches!(
        follow_up,
        AgentNotification::FollowUp { attempt: 1, .. }
    ));
    assert!(follow_up.id().ends_with(":follow-up-1"));
    assert!(follow_up.prompt().contains("PR #42"));

    let notification_id = follow_up.id().to_string();
    record_delivery(
        &mut task,
        AgentNotificationDelivery {
            notification_id,
            status: AgentNotificationDeliveryStatus::Accepted,
            detail: None,
        },
    );
    assert_eq!(load_state(&task).prompt_streak, 2);
    let new_prompted_at = load_state(&task).prompted_at.expect("prompted_at again");
    assert!(pending_notification_at(&task, new_prompted_at + 1).is_none());
}

#[test]
fn auto_prompts_stop_at_the_cap() {
    let mut task = task_fixture();
    assert!(fail_run_1(&mut task));
    accept(&mut task);
    loop {
        let at = load_state(&task).prompted_at.expect("prompted_at");
        let Some(notification) = pending_notification_at(&task, at + FOLLOW_UP_AFTER_SECS) else {
            break;
        };
        record_delivery(
            &mut task,
            AgentNotificationDelivery {
                notification_id: notification.id().to_string(),
                status: AgentNotificationDeliveryStatus::Accepted,
                detail: None,
            },
        );
    }
    assert_eq!(load_state(&task).prompt_streak, MAX_AUTO_PROMPTS);
    assert!(pending_notification_at(&task, u64::MAX).is_none());
}

#[test]
fn new_head_on_same_pr_keeps_streak_and_prompts_fresh() {
    let mut task = task_fixture();
    assert!(fail_run_1(&mut task));
    accept(&mut task);
    assert!(reduce_on_head(
        &mut task,
        "bbb",
        failed_report(&["run-2"], false),
        200
    ));
    assert_eq!(load_state(&task).prompt_streak, 1);
    let notification = pending_notification(&task).expect("fresh notification on new head");
    assert!(matches!(notification, AgentNotification::CiFailed { .. }));
    match notification {
        AgentNotification::CiFailed { head_sha, .. } => assert_eq!(head_sha, "bbb"),
        _ => unreachable!(),
    }
}

#[test]
fn passed_and_mergeable_probe_resets_streak() {
    let mut ctx = active_ctx();
    let mut runner = merge_runner(SUCCESS_CHECKS, "MERGEABLE");
    refresh_ci(&mut ctx, &mut runner, 1000);
    let task = set_task(&mut ctx);
    let mut state = load_state(task);
    state.prompt_streak = 3;
    store_state(task, &state);
    refresh_ci(&mut ctx, &mut runner, 1300);
    assert_eq!(ci_state(&ctx).prompt_streak, 0);
}

fn merged_pr(number: u64) -> PullRequestRef {
    PullRequestRef {
        number,
        title: "Fix login".to_string(),
        url: format!("https://github.test/pull/{number}"),
        state: PullRequestState::Merged,
        head_ref: "ajax/fix-login".to_string(),
        head_sha: None,
    }
}

fn reopened_ctx() -> CommandContext<InMemoryRegistry> {
    let mut ctx = active_ctx();
    let task = set_task(&mut ctx);
    task.metadata.insert(
        AJAX_PULL_REQUESTS_KEY.to_string(),
        serde_json::to_string(&[merged_pr(7)]).unwrap(),
    );
    task.lifecycle_status = LifecycleStatus::Merged;
    reopen_for_new_work(task).unwrap();
    store_state(
        task,
        &super::CiMonitorState {
            last_pr_discovery_at: Some(1000),
            ..Default::default()
        },
    );
    ctx
}

#[test]
fn reopened_task_stays_active_when_refreshed_with_the_same_merged_pr() {
    let mut ctx = reopened_ctx();
    assert_eq!(
        task0(&ctx.registry).lifecycle_status,
        LifecycleStatus::Active
    );
    let mut runner = ci_runner("", SUCCESS_CHECKS);
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert_eq!(
        task0(&ctx.registry).lifecycle_status,
        LifecycleStatus::Active
    );
    assert_eq!(runner.commands.len(), 0);
}

#[test]
fn reopened_task_becomes_merged_when_a_newer_pr_merges() {
    let mut ctx = reopened_ctx();
    remember_pull_requests(set_task(&mut ctx), &[merged_pr(9)]);
    let mut runner = ci_runner("", SUCCESS_CHECKS);
    refresh_ci(&mut ctx, &mut runner, 1000);
    assert_eq!(
        task0(&ctx.registry).lifecycle_status,
        LifecycleStatus::Merged
    );
}

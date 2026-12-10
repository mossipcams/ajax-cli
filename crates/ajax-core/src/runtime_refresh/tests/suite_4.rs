use super::super::*;
use super::*;
use rstest::rstest;

fn context_with_live_task(stored_kind: LiveStatusKind) -> CommandContext<InMemoryRegistry> {
    let config = Config {
        repos: vec![ManagedRepo::new(REPO_NAME, REPO_PATH, BASE_BRANCH)],
        ..Config::default()
    };
    let task = task_with_live(stored_kind, "waiting for input");
    let mut registry = InMemoryRegistry::default();
    registry.create_task(task).unwrap();

    CommandContext::new(config, registry)
}

fn delegated_child_obs() -> StatusObservation {
    StatusObservation {
        run_id: "child-1".to_string(),
        parent_run_id: Some(PRIMARY_RUN_ID.to_string()),
        ..lifecycle_obs(ActivityKind::Working, 1, 120)
    }
}

fn task_mut<R: Registry>(context: &mut CommandContext<R>) -> &mut Task {
    context
        .registry
        .get_task_mut(&TaskId::new(TASK_ID))
        .unwrap()
}

fn context_with_mergeable_task(healthy_runtime: bool) -> CommandContext<InMemoryRegistry> {
    let mut context = context_with_active_task();
    let task = task_mut(&mut context);
    task.lifecycle_status = LifecycleStatus::Mergeable;
    task.tmux_status = Some(TmuxStatus::present(TASK_SESSION));
    task.task_window_status = Some(TaskWindowStatus::present(TASK_WINDOW, TASK_WORKTREE));
    if healthy_runtime {
        task.runtime_projection = RuntimeProjection::new(
            RuntimeHealth::Healthy,
            SystemTime::now(),
            RuntimeObservationSource::TmuxProbe,
        );
    }
    context
}

fn live_status_and_stamp(context: &CommandContext<impl Registry>) -> (LiveObservation, SystemTime) {
    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    (
        task.live_status
            .clone()
            .expect("refresh applies a live status"),
        task.live_status_observed_at
            .expect("refresh stamps live_status_observed_at"),
    )
}

fn assert_preserved_stamp(context: &CommandContext<impl Registry>, stamped_at: SystemTime) {
    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    assert_eq!(task.live_status_observed_at, Some(stamped_at));
}

#[rstest]
#[case(LiveStatusKind::WaitingForInput)]
#[case(LiveStatusKind::AgentRunning)]
fn issue_1355_untimestamped_live_projection_applies_once_and_is_not_reapplied(
    #[case] stored_kind: LiveStatusKind,
) {
    let mut context = context_with_live_task(stored_kind);
    let cache = ObsSource::new(vec![delegated_child_obs()]);
    let mut runner = HealthyRefreshRunner::default();
    let before = SystemTime::now();

    let first =
        refresh_runtime_context_with_tier(&mut context, &mut runner, &cache, RefreshTier::Live)
            .unwrap();
    assert!(first);
    let (live, stamped_at) = live_status_and_stamp(&context);
    assert_eq!(live.kind, LiveStatusKind::WaitingForInput);
    assert_eq!(live.summary, "waiting on delegated runs");
    assert!(stamped_at >= before);

    std::thread::sleep(Duration::from_millis(2));

    let second =
        refresh_runtime_context_with_tier(&mut context, &mut runner, &cache, RefreshTier::Live)
            .unwrap();
    assert!(!second);
    assert_preserved_stamp(&context, stamped_at);
}

#[rstest]
#[case(None)]
#[case(Some(LiveStatusKind::AgentRunning))]
fn issue_1355_tmux_missing_applies_once_and_is_not_reapplied(
    #[case] previous_kind: Option<LiveStatusKind>,
) {
    let mut context = context_with_task_for_missing_session();
    if let Some(kind) = previous_kind {
        let task = task_mut(&mut context);
        task.live_status = Some(LiveObservation::new(kind, "agent running"));
        task.live_status_observed_at = Some(SystemTime::now() - Duration::from_secs(60));
    }
    let mut runner = MissingSessionRunner::default();
    let before = SystemTime::now();

    let first = refresh_runtime_context(&mut context, &mut runner).unwrap();
    assert!(first);
    let (live, stamped_at) = live_status_and_stamp(&context);
    assert_eq!(live.kind, LiveStatusKind::TmuxMissing);
    assert!(stamped_at >= before);

    std::thread::sleep(Duration::from_millis(2));

    let second = refresh_runtime_context(&mut context, &mut runner).unwrap();
    assert!(!second);
    assert_preserved_stamp(&context, stamped_at);
}

#[test]
fn issue_1457_idle_mergeable_task_folds_turn_started_observation() {
    let mut context = context_with_mergeable_task(true);
    let cache = ObsSource::new(vec![lifecycle_obs(ActivityKind::Working, 1, 120)]);
    let mut runner = HealthyRefreshRunner::default();

    refresh_runtime_context_with_tier(&mut context, &mut runner, &cache, RefreshTier::Live)
        .unwrap();

    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    assert_eq!(task.agent_status, AgentRuntimeStatus::Running);
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
}

const MERGED_PR_JSON: &str = concat!(
    r#"[{"number":42,"title":"Fix login","url":"https://example.test/pull/42","#,
    r#""state":"MERGED","headRefName":"ajax/fix-login","headRefOid":"2222222"}]"#,
);

struct TmuxSessionsFailRunner(String);

impl CommandRunner for TmuxSessionsFailRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        let (status_code, stdout, stderr) = match command.program.as_str() {
            "gh" => (0, self.0.clone(), String::new()),
            _ if arg(&command.args, 0) == "list-sessions" => (1, String::new(), "boom".to_string()),
            _ => (0, runtime_stdout(&command.args).to_string(), String::new()),
        };
        Ok(CommandOutput {
            status_code,
            stdout,
            stderr,
        })
    }
}

#[test]
fn issue_1456_full_refresh_monitors_merged_pr_when_tmux_probe_fails() {
    let mut context = context_with_mergeable_task(false);
    task_mut(&mut context)
        .metadata
        .remove(crate::agent_notification::CI_MONITOR_STATE_KEY);
    let mut runner = TmuxSessionsFailRunner(MERGED_PR_JSON.to_string());

    refresh_runtime_context(&mut context, &mut runner).unwrap();

    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::Merged);
}

fn context_with_merged_task_holding_ci_failure() -> CommandContext<InMemoryRegistry> {
    let mut context = context_with_active_task();
    let task = task_mut(&mut context);
    task.lifecycle_status = LifecycleStatus::Merged;
    crate::runtime_refresh::ci_monitor::store_state(
        task,
        &crate::runtime_refresh::ci_monitor::CiMonitorState {
            pr_number: Some(42),
            head_sha: Some("2222222".into()),
            status: crate::runtime_refresh::ci_monitor::CiAttemptStatus::Failed,
            episode_id: Some("ci-failed:task-1:42:2222222:run-1".into()),
            ..Default::default()
        },
    );
    context
}

#[rstest]
#[case(RefreshTier::Full, false)]
#[case(RefreshTier::Live, true)]
fn issue_1456_ci_monitor_runs_only_for_full_refresh_when_no_task_is_probe_eligible(
    #[case] tier: RefreshTier,
    #[case] episode_retained: bool,
) {
    let mut context = context_with_merged_task_holding_ci_failure();
    let mut runner = HealthyRefreshRunner::default();

    refresh_runtime_context_with_tier(&mut context, &mut runner, &NoAgentStatusSource, tier)
        .unwrap();

    let task = context.registry.get_task(&TaskId::new(TASK_ID)).unwrap();
    let state = crate::runtime_refresh::ci_monitor::load_state(task);
    assert_eq!(state.episode_id.is_some(), episode_retained);
}

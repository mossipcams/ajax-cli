use rstest::rstest;

use ActivityKind::{Done as Completed, Working};
use AgentClient::{Claude, Codex, Cursor, Pi};
use LiveStatusKind::{Done as LiveDone, WaitingForApproval, WaitingForInput};

use super::super::*;
use super::*;

const CURSOR_MENU: &str =
    "Run this command?\n\n> Allow this command\n  Deny\n\nenter to select · esc to cancel";
const PI_PARKED_PANE: &str = "complete\npi>";
const THINKING_PANE: &str = "{\"type\":\"thinking\"}\n";
const CONTINUE_PANE: &str = "› Continue implementation\n\n  gpt-5.5 high · ~/repo\n";
const FIX_LOGIN_SESSIONS: &str = "ajax-web-fix-login\n";
const FIX_LOGIN_WINDOWS: &str = "ajax-web-fix-login\ttask\t/tmp/worktrees/web-fix-login\n";
const OTHER_TASK_SESSIONS: &str = "ajax-other-task\n";
const OTHER_TASK_WINDOWS: &str = "ajax-other-task\ttask\t/tmp/worktrees/web-other-task\n";
const UNRELATED_SESSIONS: &str = "unrelated-session\n";
const STALE_TASK_SESSIONS: &str = "ajax-web-stale-task\n";
const STALE_TASK_WINDOWS: &str = "ajax-web-stale-task\ttask\t/tmp/worktrees/web-fix-login\n";
const RENAMED_BRANCHES: &str = "main\najax/renamed-task\n";
const RENAMED_WORKTREES: &str = concat!(
    "worktree /Users/matt/projects/web\nHEAD 1111111\nbranch refs/heads/main\n\n",
    "worktree /tmp/worktrees/web-fix-login\nHEAD 2222222\nbranch refs/heads/ajax/renamed-task\n\n",
);
const STALE_TASK_ID: &str = "web/stale-task";
const RENAMED_TASK_ID: &str = "web/renamed-task";

fn task_of<R: Registry>(context: &CommandContext<R>) -> &Task {
    task_by_id(context, TASK_ID)
}

fn task_by_id<'a, R: Registry>(context: &'a CommandContext<R>, id: &str) -> &'a Task {
    context.registry.get_task(&TaskId::new(id)).unwrap()
}

fn has_task<R: Registry>(context: &CommandContext<R>, id: &str) -> bool {
    context.registry.get_task(&TaskId::new(id)).is_some()
}

fn task_mut<R: Registry>(context: &mut CommandContext<R>) -> &mut Task {
    context
        .registry
        .get_task_mut(&TaskId::new(TASK_ID))
        .unwrap()
}

fn live_status_of<R: Registry>(context: &CommandContext<R>) -> Option<LiveStatusKind> {
    task_of(context).live_status.as_ref().map(|s| s.kind)
}

fn count_where(commands: &[CommandSpec], predicate: fn(&[String]) -> bool) -> usize {
    commands
        .iter()
        .filter(|command| predicate(&command.args))
        .count()
}

fn count_command(commands: &[CommandSpec], verb: &str) -> usize {
    commands
        .iter()
        .filter(|command| command.args.first().map(String::as_str) == Some(verb))
        .count()
}

fn assert_command_count(commands: &[CommandSpec], verb: &str, expected: usize) {
    assert_eq!(
        count_command(commands, verb),
        expected,
        "unexpected {verb} count"
    );
}

fn liveness_only_cache() -> ObsSource {
    ObsSource::new(vec![]).with_liveness(ProcessLiveness {
        alive: true,
        observed_at: SystemTime::now(),
    })
}

fn refresh_full(
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut impl CommandRunner,
    cache: &ObsSource,
) {
    refresh_runtime_context_with_tier(context, runner, cache, RefreshTier::Full).unwrap();
}

struct StubRunner {
    capture: &'static str,
    sessions: &'static str,
    windows: &'static str,
    renamed: bool,
    fail: Option<(&'static str, &'static str)>,
    commands: Vec<CommandSpec>,
}

impl Default for StubRunner {
    fn default() -> Self {
        Self {
            capture: "",
            sessions: FIX_LOGIN_SESSIONS,
            windows: FIX_LOGIN_WINDOWS,
            renamed: false,
            fail: None,
            commands: Vec::new(),
        }
    }
}

impl StubRunner {
    fn pane(capture: &'static str) -> Self {
        Self {
            capture,
            ..Self::default()
        }
    }

    fn renamed(sessions: &'static str, windows: &'static str, capture: &'static str) -> Self {
        Self {
            capture,
            sessions,
            windows,
            renamed: true,
            ..Self::default()
        }
    }
}

impl CommandRunner for StubRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        self.commands.push(command.clone());
        if let Some((verb, error)) = self.fail {
            if command.args.first().map(String::as_str) == Some(verb) {
                return Err(CommandRunError::SpawnFailed(error.to_string()));
            }
        }
        let stdout = match command.args.as_slice() {
            [command, ..] if command == "capture-pane" => self.capture,
            [command, ..] if command == "list-sessions" => self.sessions,
            [command, ..] if command == "list-windows" => self.windows,
            _ if self.renamed && git_worktree_list(&command.args) => RENAMED_WORKTREES,
            _ if self.renamed && git_branch_list(&command.args) => RENAMED_BRANCHES,
            _ => runtime_stdout(&command.args),
        };

        Ok(CommandOutput {
            status_code: 0,
            stdout: stdout.to_string(),
            stderr: String::new(),
        })
    }
}

fn context_with_stale_task(agent: AgentClient) -> CommandContext<InMemoryRegistry> {
    let config = Config {
        repos: vec![ManagedRepo::new(REPO_NAME, REPO_PATH, BASE_BRANCH)],
        ..Config::default()
    };
    let mut registry = InMemoryRegistry::default();
    let mut stale = Task::new(
        TaskId::new(STALE_TASK_ID),
        REPO_NAME,
        "stale-task",
        "Stale task",
        "ajax/stale-task",
        BASE_BRANCH,
        TASK_WORKTREE,
        "ajax-web-stale-task",
        TASK_WINDOW,
        agent,
    );
    stale.lifecycle_status = LifecycleStatus::Active;
    registry.create_task(stale).unwrap();
    CommandContext::new(config, registry)
}

fn stale_task_mut(context: &mut CommandContext<InMemoryRegistry>) -> &mut Task {
    context
        .registry
        .get_task_mut(&TaskId::new(STALE_TASK_ID))
        .unwrap()
}

fn context_with_chat_task() -> CommandContext<InMemoryRegistry> {
    let mut context = context_with_stale_task(Claude);
    stale_task_mut(&mut context).metadata.extend([
        (
            crate::models::SKIP_INTERACTIVE_AGENT_KEY.to_string(),
            "1".to_string(),
        ),
        (
            crate::models::SESSION_MODEL_KEY.to_string(),
            "opus".to_string(),
        ),
    ]);
    context
}

fn tasks_in_worktree<R: Registry>(context: &CommandContext<R>) -> Vec<&Task> {
    context
        .registry
        .list_tasks()
        .into_iter()
        .filter(|task| task.worktree_path == Path::new(TASK_WORKTREE))
        .collect()
}

#[test]
fn pane_wait_observed_only_when_no_lifecycle_evidence() {
    let mut context = context_with_active_task();
    task_mut(&mut context).selected_agent = AgentClient::Other;
    let mut runner = PermissionMenuRunner::default();

    refresh_full(&mut context, &mut runner, &liveness_only_cache());

    assert_command_count(&runner.commands, "capture-pane", 1);
    assert_eq!(live_status_of(&context), Some(WaitingForApproval));
}

#[test]
fn running_lifecycle_reconciles_to_waiting_on_permission_pane() {
    let mut context = context_with_unchanged_running_task();
    let mut runner = StubRunner::pane(CLAUDE_PERMISSION_MENU);
    let cache = ObsSource::new(vec![lifecycle_obs(Working, 1, 120)]);

    refresh_full(&mut context, &mut runner, &cache);

    assert_command_count(&runner.commands, "capture-pane", 1);
    assert_eq!(live_status_of(&context), Some(WaitingForApproval));
}

#[rstest]
#[case::cursor_running(Cursor, CURSOR_MENU, Working, WaitingForApproval)]
#[case::claude_running(Claude, CLAUDE_PERMISSION_MENU, Working, WaitingForApproval)]
#[case::claude_completed(Claude, CLAUDE_PERMISSION_MENU, Completed, WaitingForApproval)]
#[case::codex_completed(Codex, CLAUDE_PERMISSION_MENU, Completed, WaitingForApproval)]
#[case::cursor_completed(Cursor, CURSOR_MENU, Completed, WaitingForApproval)]
#[case::pi_parked_pane(Pi, PI_PARKED_PANE, Working, WaitingForInput)]
fn agent_pane_chrome_reconciles_live_status(
    #[case] agent: AgentClient,
    #[case] capture: &'static str,
    #[case] activity: ActivityKind,
    #[case] expected: LiveStatusKind,
) {
    let mut context = context_with_unchanged_running_task();
    task_mut(&mut context).selected_agent = agent;
    let mut runner = StubRunner::pane(capture);
    let cache = ObsSource::new(vec![lifecycle_obs(activity, 1, 120)]);

    refresh_full(&mut context, &mut runner, &cache);

    assert_eq!(live_status_of(&context), Some(expected));
}

#[test]
fn ack_blocked_pane_wait_does_not_fall_through_to_agent_running() {
    let mut context = context_with_unchanged_running_task();
    let task = task_mut(&mut context);
    task.selected_agent = Claude;
    task.live_status = Some(LiveObservation::new(
        WaitingForApproval,
        "waiting for approval",
    ));
    task.live_status_observed_at = Some(SystemTime::now() - Duration::from_secs(30));
    task.record_attention_acknowledgment(SystemTime::now() + Duration::from_secs(3600));
    let mut runner = StubRunner::pane(CLAUDE_PERMISSION_MENU);
    let cache = ObsSource::new(vec![lifecycle_obs(Working, 1, 120)]);

    refresh_full(&mut context, &mut runner, &cache);

    assert_eq!(
        live_status_of(&context),
        Some(WaitingForApproval),
        "ack-blocked pane wait chrome must not fall through to AgentRunning"
    );
}

#[test]
fn steady_state_refresh_skips_capture_pane_when_agent_cache_is_stable() {
    let mut context = context_with_unchanged_running_task();
    let task = task_mut(&mut context);
    task.live_status = Some(LiveObservation::new(LiveDone, "done"));
    task.agent_status = AgentRuntimeStatus::Done;
    task.remove_side_flag(SideFlag::AgentRunning);
    let mut runner = StubRunner::pane(THINKING_PANE);
    let cache = ObsSource::new(vec![lifecycle_obs(Completed, 1, 120)]);

    refresh_full(&mut context, &mut runner, &cache);

    assert_command_count(&runner.commands, "capture-pane", 0);
}

#[test]
fn claude_unknown_phase_preserves_prior_waiting_live_status() {
    let mut context = context_with_unchanged_running_task();
    let task = task_mut(&mut context);
    task.selected_agent = Claude;
    task.live_status = Some(LiveObservation::new(
        WaitingForApproval,
        "waiting for approval",
    ));
    task.agent_status = AgentRuntimeStatus::Waiting;
    task.add_side_flag(SideFlag::NeedsInput);
    task.remove_side_flag(SideFlag::AgentRunning);
    let mut runner = StubRunner::pane(CLAUDE_PERMISSION_MENU);

    refresh_full(&mut context, &mut runner, &liveness_only_cache());

    assert_eq!(
        live_status_of(&context),
        Some(WaitingForApproval),
        "Unknown must not clear prior waiting live status for Claude"
    );
    assert!(task_of(&context).has_side_flag(SideFlag::NeedsInput));
    assert_command_count(&runner.commands, "capture-pane", 0);
}

#[test]
fn claude_done_fully_completed_does_not_idle_reconcile_on_permission_pane() {
    let mut context = context_with_unchanged_running_task();
    let task = task_mut(&mut context);
    task.selected_agent = Claude;
    task.live_status = Some(LiveObservation::new(LiveDone, "done"));
    task.agent_status = AgentRuntimeStatus::Done;
    task.remove_side_flag(SideFlag::AgentRunning);
    let mut runner = StubRunner::pane(CLAUDE_PERMISSION_MENU);
    let cache = ObsSource::new(vec![lifecycle_obs(Completed, 1, 120)]);

    refresh_full(&mut context, &mut runner, &cache);

    assert_command_count(&runner.commands, "capture-pane", 0);
    assert_eq!(live_status_of(&context), Some(LiveDone));
}

#[test]
fn steady_state_refresh_skips_global_list_windows_when_no_probed_session_exists() {
    let mut context = context_with_active_task();
    task_mut(&mut context).tmux_session = "ajax-web-missing-session".to_string();
    let mut runner = MissingSessionRunner::default();

    let _changed = refresh_runtime_context(&mut context, &mut runner).unwrap();

    assert_command_count(&runner.commands, "list-windows", 0);
}

#[test]
fn steady_state_refresh_operation_budget() {
    let mut context = context_with_unchanged_running_task();
    let mut runner = StubRunner::pane(THINKING_PANE);
    let cache = ObsSource::new(vec![lifecycle_obs(Working, 1, 120)]);

    refresh_runtime_context_with_tier(&mut context, &mut runner, &cache, RefreshTier::Live)
        .unwrap();

    let tmux_commands = count_command(&runner.commands, "list-sessions")
        + count_command(&runner.commands, "list-windows");

    assert_eq!(count_where(&runner.commands, git_worktree_list), 0);
    assert_command_count(&runner.commands, "capture-pane", 1);
    assert!(
        tmux_commands <= 2,
        "expected at most list-sessions + list-windows, got {tmux_commands}"
    );
}

#[rstest]
#[case::inserts_stamp_when_process_alive(false, Some(true), true, Some("1"))]
#[case::keeps_stamp_stable_when_already_present(true, Some(true), false, Some("1"))]
#[case::removes_stamp_when_process_not_alive(true, None, true, None)]
fn process_alive_stamp_tracks_process_liveness(
    #[case] stamp_present: bool,
    #[case] process_alive: Option<bool>,
    #[case] expected_changed: bool,
    #[case] expected_stamp: Option<&str>,
) {
    let mut context = context_with_unchanged_running_task();
    seed_fresh_ci_probe(&mut context);
    if stamp_present {
        let stamp = AGENT_PROCESS_ALIVE_KEY.to_string();
        task_mut(&mut context)
            .metadata
            .insert(stamp, "1".to_string());
    }
    assert_eq!(agent_process_is_alive(task_of(&context)), stamp_present);
    let mut runner = StubRunner::pane(THINKING_PANE);
    let cache = match process_alive {
        Some(alive) => ObsSource::new(vec![]).with_liveness(ProcessLiveness {
            alive,
            observed_at: SystemTime::now(),
        }),
        None => ObsSource::new(vec![]),
    };

    let changed =
        refresh_runtime_context_with_tier(&mut context, &mut runner, &cache, RefreshTier::Live)
            .unwrap();

    let task = task_of(&context);
    assert_eq!(changed, expected_changed);
    let stamp = task.metadata.get(AGENT_PROCESS_ALIVE_KEY);
    assert_eq!(stamp.map(String::as_str), expected_stamp);
    assert_eq!(agent_process_is_alive(task), expected_stamp.is_some());
}

#[test]
fn steady_state_refresh_skips_branch_refresh_when_git_state_is_fresh() {
    let mut context = context_with_unchanged_running_task();
    seed_fresh_ci_probe(&mut context);
    let mut runner = StubRunner::pane(THINKING_PANE);

    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();

    assert!(!changed);
    assert_eq!(
        count_where(&runner.commands, git_branch_list),
        0,
        "fresh runtime refresh should not list repo branches"
    );
}

#[test]
fn missing_git_status_with_missing_flags_still_refreshes_git_substrate() {
    let mut context = context_with_active_task();
    let task = task_mut(&mut context);
    task.git_status = None;
    task.add_side_flag(SideFlag::WorktreeMissing);
    task.add_side_flag(SideFlag::BranchMissing);
    let mut runner = StubRunner::pane(THINKING_PANE);

    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();

    assert!(changed);
    let task = task_of(&context);
    assert_eq!(task.git_status.as_ref(), Some(&clean_git_status()));
    assert!(!task.has_side_flag(SideFlag::WorktreeMissing));
    assert!(!task.has_side_flag(SideFlag::BranchMissing));
    assert!(count_where(&runner.commands, git_worktree_list) > 0);
    assert!(count_where(&runner.commands, git_branch_list) > 0);
}

#[test]
fn tmux_probe_failure_preserves_session_and_records_probe_error() {
    let mut context = context_with_task_for_missing_session();
    let mut runner = StubRunner {
        sessions: OTHER_TASK_SESSIONS,
        windows: OTHER_TASK_WINDOWS,
        fail: Some(("list-sessions", "tmux unavailable")),
        ..StubRunner::default()
    };

    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();

    assert!(changed);
    let task = task_of(&context);
    assert!(task.tmux_status.as_ref().is_some_and(|s| s.exists));
    assert!(!task.has_side_flag(SideFlag::TmuxMissing));
    assert_eq!(
        task.runtime_projection.observation_error.as_deref(),
        Some("tmux list-sessions probe failed: failed to start command: tmux unavailable")
    );
}

#[test]
fn window_probe_failure_preserves_task_window_evidence() {
    let mut context = context_with_task_for_missing_session();
    let mut runner = StubRunner {
        capture: THINKING_PANE,
        fail: Some(("list-windows", "tmux windows unavailable")),
        ..StubRunner::default()
    };

    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();

    assert!(changed);
    let task = task_of(&context);
    assert!(task
        .task_window_status
        .as_ref()
        .is_some_and(|status| status.exists && status.points_at_expected_path));
    assert!(!task.has_side_flag(SideFlag::TaskWindowMissing));
    assert_eq!(
        task.runtime_projection.observation_error.as_deref(),
        Some("tmux list-windows probe failed: failed to start command: tmux windows unavailable")
    );
}

#[test]
fn orphan_recovery_keeps_same_worktree_task_id_on_branch_switch_issue_1564() {
    let mut context = context_with_stale_task(Codex);
    stale_task_mut(&mut context).git_status = Some(GitStatus {
        current_branch: Some("ajax/stale-task".to_string()),
        ..clean_git_status()
    });
    let mut runner = OrphanRecoveryRunner::default();

    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();

    assert!(changed);
    assert!(!has_task(&context, "web/fix-login"));
    let kept = task_by_id(&context, STALE_TASK_ID);
    assert_eq!(kept.branch, "ajax/fix-login");
    assert_eq!(kept.handle, "stale-task");
    assert_eq!(tasks_in_worktree(&context).len(), 1);
}

#[test]
fn branch_rename_preserves_live_session_for_same_worktree() {
    let mut context = context_with_stale_task(Codex);
    let mut runner = StubRunner::renamed(STALE_TASK_SESSIONS, STALE_TASK_WINDOWS, CONTINUE_PANE);

    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();

    assert!(changed);
    assert!(!has_task(&context, RENAMED_TASK_ID));
    let renamed = task_by_id(&context, STALE_TASK_ID);
    assert_eq!(renamed.branch, "ajax/renamed-task");
    assert_eq!(renamed.tmux_session, "ajax-web-stale-task");
    let live = renamed.tmux_status.as_ref().map(|status| status.exists);
    assert_eq!(live, Some(true));
    assert!(!renamed.has_side_flag(SideFlag::TmuxMissing));
}

#[test]
fn branch_switch_preserves_chat_task_identity_issue_1544() {
    let mut context = context_with_chat_task();
    let mut runner = StubRunner::renamed(UNRELATED_SESSIONS, "", "");

    let changed = refresh_runtime_context(&mut context, &mut runner).unwrap();

    assert!(changed);
    assert!(!has_task(&context, RENAMED_TASK_ID));
    let switched = task_by_id(&context, STALE_TASK_ID);
    assert_eq!(switched.handle, "stale-task");
    assert_eq!(switched.selected_agent, Claude);
    assert!(switched.skip_interactive_agent());
    let model = switched.metadata.get(crate::models::SESSION_MODEL_KEY);
    assert_eq!(model.map(String::as_str), Some("opus"));
    assert_eq!(switched.title, "Stale task");
    assert_eq!(switched.branch, "ajax/renamed-task");
    assert!(!switched.has_side_flag(SideFlag::TmuxMissing));
}

#[test]
fn branch_switch_keeps_task_id_across_repeated_refreshes_issue_1564() {
    let mut context = context_with_chat_task();
    let mut runner = StubRunner::renamed(UNRELATED_SESSIONS, "", "");

    refresh_runtime_context(&mut context, &mut runner).unwrap();
    refresh_runtime_context(&mut context, &mut runner).unwrap();

    let tasks = tasks_in_worktree(&context);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, TaskId::new(STALE_TASK_ID));
    assert_eq!(tasks[0].branch, "ajax/renamed-task");
    assert!(!has_task(&context, RENAMED_TASK_ID));
}

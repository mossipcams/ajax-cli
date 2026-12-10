use super::*;

use crate::adapters::CommandRunError;

fn is_tmux(command: &CommandSpec, subcommand: &str) -> bool {
    command.program == "tmux" && command.args.first().map(String::as_str) == Some(subcommand)
}

fn is_worktree_list(command: &CommandSpec) -> bool {
    command.program == "git"
        && command.args.iter().any(|arg| arg == "worktree")
        && command.args.iter().any(|arg| arg == "list")
}

fn is_branch_list(command: &CommandSpec) -> bool {
    let format = "--format=%(refname:short)";
    command.program == "git" && command.args.iter().any(|arg| arg.contains(format))
}

fn plan_command_count(context: &CommandContext<InMemoryRegistry>, candidate: &str) -> usize {
    let plan = crate::commands::clean_task_plan(context, candidate).unwrap();
    plan.commands.len()
}

struct TmuxListSessionsRunner(VecDeque<CommandOutput>);

impl CommandRunner for TmuxListSessionsRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        if command.args.first().map(String::as_str) != Some("list-sessions") {
            return Ok(output(0, "", ""));
        }
        let reply = self.0.pop_front();
        Ok(reply.unwrap_or_else(|| output(0, "", "")))
    }
}

#[test]
fn sweep_cleanup_operation_reuses_observations_and_cleans_both_candidates() {
    let mut context = context_with_two_cleanable_tasks();
    let candidates = crate::commands::sweep_cleanup_candidates(&context);
    assert_eq!(candidates.len(), 2);
    let trash_sweeps = crate::commands::sweep_trash_commands(&context);
    let plans = candidates.iter().map(|c| plan_command_count(&context, c));
    let total_plan_commands: usize = plans.sum();
    let mut runner = RecordingQueuedRunner::new(sweep_success_runner_outputs(&context));

    let (outputs, state_changed) =
        execute_sweep_cleanup_operation(&mut context, true, &mut runner, None).unwrap();

    assert_eq!(outputs.len(), total_plan_commands + trash_sweeps.len());
    assert!(state_changed);
    for handle in ["web/fix-login", "web/fix-sidebar"] {
        assert!(context.registry.get_task(&TaskId::new(handle)).is_none());
    }

    let cmds = &runner.commands;
    let sessions = cmds.iter().filter(|c| is_tmux(c, "list-sessions")).count();
    let worktrees = cmds.iter().filter(|c| is_worktree_list(c)).count();
    let branches = cmds.iter().filter(|c| is_branch_list(c)).count();

    assert_eq!(
        (sessions, worktrees, branches),
        (1, 1, 2),
        "shared tmux listing and repo observations should be reused"
    );
}

#[test]
fn sweep_cleanup_operation_reports_partial_failure_state() {
    let mut context = context_with_two_cleanable_tasks();
    let candidates = crate::commands::sweep_cleanup_candidates(&context);
    let trash_sweeps = crate::commands::sweep_trash_commands(&context);
    let first_commands = plan_command_count(&context, &candidates[0]);
    let mut outputs: Vec<CommandOutput> = trash_sweeps.iter().map(|_| output(0, "", "")).collect();
    outputs.push(output(0, "ajax-web-fix-login\n", ""));
    outputs.extend((0..first_commands.saturating_sub(1)).map(|_| output(0, "", "")));
    outputs.push(output(2, "", "branch delete failed"));
    let mut runner = RecordingQueuedRunner::new(outputs);

    let (error, state_changed) =
        execute_sweep_cleanup_operation(&mut context, true, &mut runner, None).unwrap_err();

    assert!(state_changed);
    assert!(matches!(
        error,
        CommandError::CommandRun(CommandRunError::NonZeroExit { status_code: 2, .. })
    ));
    for handle in ["web/fix-login", "web/fix-sidebar"] {
        let id = TaskId::new(handle);
        let task = context.registry.get_task(&id).expect("candidate remains");
        assert_eq!(task.lifecycle_status, LifecycleStatus::Cleanable);
    }
}

#[rstest::rstest]
#[case::missing_session_tolerated(1, "can't find session: ajax-web-fix-login")]
#[case::planned_kill(0, "")]
fn sweep_cleanup_targets_exact_merged_session_and_tolerates_missing_session(
    #[case] kill_status: i32,
    #[case] kill_stderr: &str,
) {
    let mut context = context_with_two_cleanable_tasks();
    for handle in ["web/fix-login", "web/fix-sidebar"] {
        let id = TaskId::new(handle);
        let task = context.registry.get_task_mut(&id);
        task.expect("candidate task").lifecycle_status = LifecycleStatus::Merged;
    }
    let login = TaskId::new("web/fix-login");
    let first = context.registry.get_task_mut(&login);
    first.expect("first candidate").tmux_status = Some(TmuxStatus::present("ajax-web-fix-login"));
    let trash_sweeps = crate::commands::sweep_trash_commands(&context);
    let plan = crate::commands::clean_task_plan(&context, "web/fix-login").unwrap();
    let planned = &plan.commands;
    let at = planned.iter().position(|c| is_tmux(c, "kill-session"));
    let kill_at = trash_sweeps.len() + 1 + at.expect("first candidate plans a kill-session");
    let mut outputs = sweep_success_runner_outputs(&context);
    outputs[kill_at] = output(kill_status, "", kill_stderr);
    let mut runner = RecordingQueuedRunner::new(outputs);

    let (_outputs, state_changed) =
        execute_sweep_cleanup_operation(&mut context, true, &mut runner, None).unwrap();

    let cmds = &runner.commands;
    let kill_cmds: Vec<&CommandSpec> = cmds.iter().filter(|c| is_tmux(c, "kill-session")).collect();
    let targets: Vec<&str> = kill_cmds.iter().map(|c| c.args[2].as_str()).collect();
    let sidebar = TaskId::new("web/fix-sidebar");
    assert_eq!(targets, vec!["=ajax-web-fix-login"]);
    assert!(state_changed);
    assert!(context.registry.get_task(&login).is_none());
    assert!(context.registry.get_task(&sidebar).is_none());
}

#[rstest::rstest]
#[case::no_tmux_server_is_absent_1507("no server running on /tmp/tmux-501/default", false)]
#[case::unexpected_listing_failure_1507("permission denied", true)]
fn drop_tmux_listing_failure_1507(#[case] stderr: &str, #[case] incomplete: bool) {
    let mut context = context_with_cleanable_task();
    let task_id = TaskId::new("web/fix-login");
    let replies = vec![output(0, "ajax-web-fix-login\n", ""), output(1, "", stderr)];
    let mut runner = TmuxListSessionsRunner(replies.into());
    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();

    let (_outputs, completion) =
        execute_drop_task_operation(&mut context, "web/fix-login", operation, true, &mut runner)
            .unwrap();

    if !incomplete {
        assert_eq!(completion, DropTaskCompletion::Removed);
        assert!(context.registry.get_task(&task_id).is_none());
        return;
    }
    let DropTaskCompletion::TeardownIncomplete { failed_step, .. } = completion else {
        panic!("expected teardown incomplete, got {completion:?}");
    };
    assert_eq!(failed_step, DropOp::EnsureTmuxSessionAbsent);
    let task = context.registry.get_task(&task_id).expect("task remains");
    let status = task.lifecycle_status;
    assert_eq!(status, LifecycleStatus::TeardownIncomplete);
}

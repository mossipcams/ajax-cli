use super::*;

type TestContext = CommandContext<InMemoryRegistry>;
type DropResult = Result<(Vec<CommandOutput>, DropTaskCompletion), CommandError>;

fn is_script_command(command: &CommandSpec, verb: &str) -> bool {
    command.program == "sh"
        && command.args.first().map(String::as_str) == Some("-c")
        && command.args.get(2).map(String::as_str) == Some(verb)
}

fn script_command<'a>(runner: &'a RecordingQueuedRunner, verb: &str) -> &'a CommandSpec {
    let mut matches = runner
        .commands
        .iter()
        .filter(|command| is_script_command(command, verb));
    let command = matches.next().expect("shell script command");
    assert!(
        matches.next().is_none(),
        "expected one {verb} script command"
    );
    command
}

fn ran_any(runner: &RecordingQueuedRunner, program: &str, args: &[&str]) -> bool {
    runner.commands.iter().any(|command| {
        command.program == program
            && args
                .iter()
                .all(|arg| command.args.iter().any(|value| value.as_str() == *arg))
    })
}

fn run_drop(
    context: &mut TestContext,
    outputs: Vec<CommandOutput>,
) -> (RecordingQueuedRunner, DropResult) {
    let mut runner = RecordingQueuedRunner::new(outputs);
    let operation = plan_drop_task_operation(context, "web/fix-login", &mut runner).unwrap();
    let execution =
        execute_drop_task_operation(context, "web/fix-login", operation, true, &mut runner);
    (runner, execution)
}

fn worktree_removal_failure_outputs(stdout: &str, stderr: &str) -> Vec<CommandOutput> {
    let mut outputs = present_drop_observation_outputs();
    outputs.push(output(2, stdout, stderr));
    outputs.extend(present_drop_observation_outputs().into_iter().take(3));
    outputs
}

fn record_drop_receipt(context: &mut TestContext, step_key: &str, target: &str) {
    let task = TaskId::new("web/fix-login");
    let receipt = StepReceipt::succeeded(task, TaskOperationKind::Drop, step_key, target, "{}");
    context.registry.record_step_receipt(receipt).unwrap();
}

fn teardown_incomplete_task(context: &TestContext) -> &Task {
    let task = context
        .registry
        .get_task(&TaskId::new("web/fix-login"))
        .expect("failed step should leave task resumable");
    assert_eq!(task.lifecycle_status, LifecycleStatus::TeardownIncomplete);
    task
}

fn drop_metadata<'a>(task: &'a Task, key: &str) -> Option<&'a str> {
    task.metadata.get(key).map(String::as_str)
}

fn task_is_removed(context: &TestContext) -> bool {
    context
        .registry
        .get_task(&TaskId::new("web/fix-login"))
        .is_none()
}

fn step_receipts_are_empty(context: &TestContext) -> bool {
    context
        .registry
        .step_receipts_for_task(&TaskId::new("web/fix-login"))
        .is_empty()
}

#[test]
fn adapter_contract_drop_trashes_worktree_and_force_cleans_branch_and_session() {
    let mut context = context_with_cleanable_task();
    let (runner, execution) = run_drop(&mut context, present_drop_observation_outputs());
    let (command_outputs, completion) = execution.unwrap();

    let fast_remove = script_command(&runner, "ajax-fast-worktree-remove");
    assert_eq!(
        fast_remove.args[1],
        "mkdir -p \"$(dirname \"$3\")\" && { [ ! -e \"$2\" ] || mv \"$2\" \"$3\"; } && { git -C \"$1\" worktree prune || git -C \"$1\" worktree remove --force \"$2\"; } && { rm -rf \"$3\" >/dev/null 2>&1 & }"
    );
    assert_eq!(fast_remove.args[3], "/repo/web");
    assert_eq!(fast_remove.args[4], "/repo/web__worktrees/ajax-fix-login");
    assert!(fast_remove.args[5].starts_with("/repo/web__worktrees/.ajax-trash/fix-login-"));
    assert!(!ran_any(&runner, "git", &["worktree", "remove"]));
    let delete_branch = script_command(&runner, "ajax-delete-branch");
    assert!(delete_branch.args[1].contains("branch -D"));
    assert_eq!(delete_branch.args[4], "ajax/fix-login");
    assert!(!delete_branch.args[1].contains("branch -d"));
    assert!(ran_any(&runner, "tmux", &["kill-session"]));
    assert_eq!(command_outputs.len(), 3);
    assert_eq!(completion, DropTaskCompletion::Removed);
    assert!(task_is_removed(&context));
    assert!(step_receipts_are_empty(&context));
}

#[test]
fn failed_branch_removal_keeps_task_for_retry() {
    let mut context = context_with_cleanable_task();
    let mut outputs = present_drop_observation_outputs();
    outputs.extend([output(0, "", ""), output(0, "", "")]);
    outputs.push(output(
        2,
        "",
        "error: refusing to delete checked out branch",
    ));
    outputs.push(output(0, "ajax-web-fix-login\n", ""));
    outputs.push(output(0, "", ""));
    outputs.push(output(0, "ajax/fix-login\n", ""));
    let (_runner, execution) = run_drop(&mut context, outputs);
    execution.unwrap_err();

    let task = teardown_incomplete_task(&context);
    assert!(task.tmux_status.as_ref().unwrap().exists);
}

#[rstest::rstest]
#[case::stderr_detail("", "error: failed to remove worktree: permission denied")]
#[case::empty_stderr_reports_stdout_1554(
    "error: failed to remove worktree: permission denied\n",
    ""
)]
fn failed_worktree_removal_keeps_task_and_live_session_and_reports_step(
    #[case] stdout: &str,
    #[case] stderr: &str,
) {
    let mut context = context_with_cleanable_task();
    let (runner, execution) = run_drop(
        &mut context,
        worktree_removal_failure_outputs(stdout, stderr),
    );
    let error = execution.unwrap_err();
    let CommandError::CommandRun(run_error) = error else {
        panic!("expected command run error, got {error:?}");
    };
    let message = run_error.to_string();

    assert!(message.contains("remove worktree"), "{message}");
    assert!(
        message.contains("error: failed to remove worktree: permission denied"),
        "{message}"
    );
    let task = teardown_incomplete_task(&context);
    assert_eq!(
        drop_metadata(task, "drop_failed_step"),
        Some("remove worktree")
    );
    assert!(drop_metadata(task, "drop_failed_detail")
        .is_some_and(|detail| detail.contains("permission denied")));
    assert!(context
        .registry
        .events_for_task(&TaskId::new("web/fix-login"))
        .iter()
        .any(|event| event.message.contains("drop step failed: remove worktree")));
    assert!(task.tmux_status.as_ref().unwrap().exists);
    assert!(!ran_any(&runner, "tmux", &["kill-session"]));
}

#[test]
fn drop_retry_resumes_from_completed_step_receipts() {
    let mut context = context_with_cleanable_task();
    let worktree = "/repo/web__worktrees/ajax-fix-login";
    record_drop_receipt(&mut context, "worktree_absent", worktree);
    let (runner, execution) = run_drop(&mut context, present_drop_observation_outputs());
    let (command_outputs, completion) = execution.unwrap();

    assert_eq!(command_outputs.len(), 2);
    assert_eq!(completion, DropTaskCompletion::Removed);
    assert!(!ran_any(&runner, "git", &["worktree", "remove"]));
    assert!(ran_any(&runner, "tmux", &["kill-session"]));
}

#[test]
fn drop_retry_repeats_receipted_step_when_fresh_observation_finds_resource_present() {
    let mut context = context_with_cleanable_task();
    let task_id = TaskId::new("web/fix-login");
    let task = context.registry.get_task_mut(&task_id).unwrap();
    task.lifecycle_status = LifecycleStatus::TeardownIncomplete;
    task.metadata.insert(
        "drop_failed_step_key".to_string(),
        "branch_absent".to_string(),
    );
    record_drop_receipt(&mut context, "branch_absent", "ajax/fix-login");
    let mut outputs = absent_drop_observation_outputs();
    outputs[2] = output(0, "ajax/fix-login\n", "");
    outputs.push(output(0, "", ""));
    let (runner, execution) = run_drop(&mut context, outputs);
    let (_outputs, completion) = execution.unwrap();

    assert_eq!(completion, DropTaskCompletion::Removed);
    assert_eq!(
        script_command(&runner, "ajax-delete-branch").args[4],
        "ajax/fix-login"
    );
    assert!(task_is_removed(&context));
}

#[test]
fn remaining_resource_keeps_drop_incomplete_even_when_plan_is_empty() {
    let mut context = context_with_cleanable_task();
    let mut outputs = absent_drop_observation_outputs();
    outputs.extend([output(0, "", ""), output(0, "", "")]);
    outputs.push(output(0, "ajax/fix-login\n", ""));
    let (_runner, execution) = run_drop(&mut context, outputs);
    let (_outputs, completion) = execution.expect("drop operation should complete with incomplete");

    assert!(matches!(
        completion,
        DropTaskCompletion::TeardownIncomplete {
            failed_step: DropOp::EnsureBranchAbsent,
            ..
        }
    ));
    let task_id = TaskId::new("web/fix-login");
    let task = context.registry.get_task(&task_id).unwrap();
    assert_eq!(
        drop_metadata(task, "drop_failed_step"),
        Some("delete branch")
    );
}

#[rstest::rstest]
#[case::nothing_remains(ResourceState::Absent, None)]
#[case::branch_still_present(ResourceState::Present, Some("branch still present"))]
fn drop_completion_from_final_observation_removes_task_only_when_nothing_remains(
    #[case] branch: ResourceState,
    #[case] remaining_detail: Option<&str>,
) {
    let mut context = context_with_cleanable_task();
    let completion = complete_drop_task_operation(
        &mut context,
        "web/fix-login",
        &crate::commands::DropObservation {
            agent: ResourceState::Absent,
            tmux_session: ResourceState::Absent,
            worktree: ResourceState::Absent,
            branch,
        },
    )
    .unwrap();
    let Some(detail) = remaining_detail else {
        assert_eq!(completion, DropTaskCompletion::Removed);
        assert!(task_is_removed(&context));
        return;
    };

    assert!(matches!(
        completion,
        DropTaskCompletion::TeardownIncomplete {
            failed_step: DropOp::EnsureBranchAbsent,
            detail: reported,
        } if reported.contains(detail)
    ));
    let task = teardown_incomplete_task(&context);
    assert_eq!(
        drop_metadata(task, "drop_failed_step"),
        Some("delete branch")
    );
    assert!(drop_metadata(task, "drop_latest_observation")
        .is_some_and(|observation| observation.contains("branch=Present")));
}

#[test]
fn drop_operation_records_skipped_receipts_for_already_missing_resources() {
    let mut context = context_with_cleanable_task();
    let mut outputs = absent_drop_observation_outputs();
    outputs.extend(absent_drop_observation_outputs());
    let (_runner, execution) = run_drop(&mut context, outputs);
    execution.unwrap();

    assert!(step_receipts_are_empty(&context));
}

#[rstest::rstest]
#[case::invalid_branch_name(128, "fatal: 'ajax/fix-login' is not a valid branch name")]
#[case::remote_branch_not_found(
    1,
    "error: unable to delete 'ajax/fix-login': remote ref does not exist"
)]
fn drop_operation_treats_branch_delete_errors_as_already_absent(
    #[case] status_code: i32,
    #[case] stderr: &str,
) {
    let mut context = context_with_cleanable_task();
    let mut outputs = present_drop_observation_outputs();
    outputs.push(output(0, "", ""));
    outputs.push(output(status_code, "", stderr));
    outputs.push(output(0, "", ""));
    let (_runner, execution) = run_drop(&mut context, outputs);
    let (command_outputs, completion) = execution.unwrap();

    assert_eq!(command_outputs.len(), 3);
    assert_eq!(completion, DropTaskCompletion::Removed);
    assert!(task_is_removed(&context));
}

#[test]
fn tidy_keeps_task_recoverable_when_tmux_survives_cleanup() {
    let mut context = context_with_cleanable_task();
    let plan = crate::commands::clean_task_plan(&context, "web/fix-login").unwrap();
    let mut runner_outputs = crate::commands::sweep_trash_commands(&context)
        .iter()
        .map(|_| output(0, "", ""))
        .collect::<Vec<_>>();
    runner_outputs.push(output(0, "ajax-web-fix-login\n", ""));
    runner_outputs.extend(plan.commands.iter().map(|_| output(0, "", "")));
    runner_outputs.extend([output(0, "", ""), output(0, "", ""), output(0, "", "")]);
    runner_outputs.push(output(0, "ajax-web-fix-login\n", ""));
    let mut runner = RecordingQueuedRunner::new(runner_outputs);

    execute_sweep_cleanup_operation(&mut context, true, &mut runner, None).unwrap();

    let task = teardown_incomplete_task(&context);
    assert!(drop_metadata(task, "drop_failed_detail").is_some_and(|d| d.contains("tmux")));
}

#[test]
fn tidy_preserves_partial_cleanup_evidence_after_failure() {
    let mut context = context_with_cleanable_task();
    let task_id = TaskId::new("web/fix-login");
    context
        .registry
        .get_task_mut(&task_id)
        .unwrap()
        .agent_status = AgentRuntimeStatus::Running;
    let trash_sweeps = crate::commands::sweep_trash_commands(&context);
    let plan = crate::commands::clean_task_plan(&context, "web/fix-login").unwrap();
    let mut runner_outputs: Vec<CommandOutput> =
        trash_sweeps.iter().map(|_| output(0, "", "")).collect();
    runner_outputs.push(output(1, "", "boom"));
    runner_outputs.extend(plan.commands.iter().map(|_| output(0, "", "")));
    runner_outputs.push(output(1, "", "unexpected git command"));
    runner_outputs.push(output(1, "", "unexpected git command"));
    let mut runner = RecordingQueuedRunner::new(runner_outputs);

    let (_outputs, state_changed) =
        execute_sweep_cleanup_operation(&mut context, true, &mut runner, None).unwrap();

    let task = teardown_incomplete_task(&context);
    let git_status = task.git_status.as_ref().unwrap();
    let tmux_status = task.tmux_status.as_ref().unwrap();
    let window_status = task.task_window_status.as_ref().unwrap();
    assert!(state_changed);
    assert!(!git_status.worktree_exists && !git_status.branch_exists);
    assert!(!tmux_status.exists);
    assert!(!window_status.exists);
}

#[test]
fn adapter_contract_tidy_sweeps_stale_trash_entries() {
    let mut context = context_with_cleanable_task();
    let mut runner = RecordingQueuedRunner::new(sweep_success_runner_outputs(&context));

    execute_sweep_cleanup_operation(&mut context, true, &mut runner, None).unwrap();

    let trash_sweep = script_command(&runner, "ajax-trash-sweep");
    assert_eq!(
        trash_sweep.args[1],
        "if [ -d \"$1\" ]; then find \"$1\" -mindepth 1 -maxdepth 1 -mmin +60 -exec rm -rf {} +; fi"
    );
    assert_eq!(trash_sweep.args[3], "/repo/web__worktrees/.ajax-trash");
}

#[test]
fn adapter_contract_drop_uses_atomic_trash_rename() {
    let mut context = context_with_cleanable_task();
    let task_id = TaskId::new("web/fix-login");
    {
        let task = context.registry.get_task_mut(&task_id).unwrap();
        task.add_side_flag(SideFlag::Dirty);
        if let Some(git_status) = task.git_status.as_mut() {
            git_status.dirty = true;
        }
    }
    let mut outputs = present_drop_observation_outputs();
    outputs.extend([output(0, "", ""), output(0, "", ""), output(0, "", "")]);
    outputs.extend(absent_drop_observation_outputs());
    let mut runner = RecordingQueuedRunner::new(outputs);
    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();

    let (command_outputs, completion) =
        execute_drop_task_operation(&mut context, "web/fix-login", operation, true, &mut runner)
            .unwrap();

    let fast_remove = runner
        .commands
        .iter()
        .find(|command| {
            command.program == "sh"
                && command.args.first().map(String::as_str) == Some("-c")
                && command.args.get(2).map(String::as_str) == Some("ajax-fast-worktree-remove")
        })
        .expect("fast remove command");
    assert_eq!(
        fast_remove.args[1],
        "mkdir -p \"$(dirname \"$3\")\" && { [ ! -e \"$2\" ] || mv \"$2\" \"$3\"; } && { git -C \"$1\" worktree prune || git -C \"$1\" worktree remove --force \"$2\"; } && { rm -rf \"$3\" >/dev/null 2>&1 & }"
    );
    assert_eq!(fast_remove.args[3], "/repo/web");
    assert_eq!(fast_remove.args[4], "/repo/web__worktrees/ajax-fix-login");
    assert!(fast_remove.args[5].starts_with("/repo/web__worktrees/.ajax-trash/fix-login-"));
    assert!(!runner.commands.iter().any(|command| {
        command.program == "git"
            && command.args.iter().any(|arg| arg == "worktree")
            && command.args.iter().any(|arg| arg == "remove")
    }));
    assert_eq!(command_outputs.len(), 3);
    assert_eq!(completion, DropTaskCompletion::Removed);

    assert!(context.registry.get_task(&task_id).is_none());
}

#[test]
fn failed_trash_move_keeps_task_recoverable() {
    let mut context = context_with_cleanable_task();
    let task_id = TaskId::new("web/fix-login");
    {
        let task = context.registry.get_task_mut(&task_id).unwrap();
        task.add_side_flag(SideFlag::Dirty);
        if let Some(git_status) = task.git_status.as_mut() {
            git_status.dirty = true;
        }
    }
    let mut outputs = present_drop_observation_outputs();
    outputs.push(output(1, "", "mv: cannot move: No such file or directory"));
    outputs.extend([output(0, "", ""), output(0, "", "")]);
    outputs.extend([
        output(0, "", ""),
        output(0, "worktree /repo/web__worktrees/ajax-fix-login\n", ""),
        output(0, "", ""),
    ]);
    let mut runner = RecordingQueuedRunner::new(outputs);
    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();

    execute_drop_task_operation(&mut context, "web/fix-login", operation, true, &mut runner)
        .unwrap_err();

    let task = context.registry.get_task(&task_id).unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::TeardownIncomplete);
    assert_eq!(
        task.metadata
            .get("drop_failed_step_key")
            .map(String::as_str),
        Some("worktree_absent")
    );
    assert!(task
        .metadata
        .get("drop_failed_detail")
        .is_some_and(|detail| detail.contains("No such file or directory")));
}

#[test]
fn drop_operation_executes_teardown_and_completes_from_final_observation() {
    let mut context = context_with_cleanable_task();
    let mut outputs = present_drop_observation_outputs();
    outputs.extend([output(0, "", ""), output(0, "", ""), output(0, "", "")]);
    outputs.extend(absent_drop_observation_outputs());
    let mut runner = RecordingQueuedRunner::new(outputs);
    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();

    let (outputs, completion) =
        execute_drop_task_operation(&mut context, "web/fix-login", operation, true, &mut runner)
            .unwrap();

    assert_eq!(outputs.len(), 3);
    assert_eq!(completion, DropTaskCompletion::Removed);
    assert!(context
        .registry
        .get_task(&TaskId::new("web/fix-login"))
        .is_none());
    assert!(runner.commands.iter().any(|command| {
        command.program == "tmux" && command.args.iter().any(|arg| arg == "kill-session")
    }));
    assert!(runner.commands.iter().any(|command| {
        command.program == "git" && command.args.iter().any(|arg| arg == "worktree")
    }));
    assert!(runner.commands.iter().any(|command| {
        command.program == "sh" && command.args.get(2) == Some(&"ajax-delete-branch".to_string())
    }));

    assert!(context
        .registry
        .step_receipts_for_task(&TaskId::new("web/fix-login"))
        .is_empty());
}

fn missing_resource_output(status_code: i32, stderr: &str) -> CommandOutput {
    CommandOutput {
        status_code,
        stdout: String::new(),
        stderr: stderr.to_string(),
    }
}
fn repo_worktree_list_output() -> CommandOutput {
    output(
        0,
        "worktree /Users/matt/projects/web\nHEAD 1111111\nbranch refs/heads/main\n\n",
    )
}
fn task_worktree_list_output(branch: &str) -> CommandOutput {
    output(
        0,
        &format!(
            "worktree /Users/matt/projects/web\nHEAD 1111111\nbranch refs/heads/main\n\n\
             worktree /tmp/worktrees/web-fix-login\nHEAD 2222222\nbranch refs/heads/{branch}\n\n"
        ),
    )
}
fn risky_cleanable_context() -> CommandContext<InMemoryRegistry> {
    let mut context = cleanable_context();
    let git_status = task_mut(&mut context, "task-1")
        .git_status
        .as_mut()
        .unwrap();
    git_status.dirty = true;
    git_status.merged = false;
    git_status.unpushed_commits = 1;
    context
}
fn run_drop(
    args: impl IntoIterator<Item = &'static str>,
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut QueuedRunner,
) {
    run_with_context_and_runner(args, context, runner).unwrap();
}
#[test]
fn remove_execute_force_removes_task_resources() {
    let mut context = sample_context();
    let task = task_mut(&mut context, "task-1");
    task.tmux_status = Some(TmuxStatus::present("ajax-web-fix-login"));
    task.git_status = merged_git_status("ajax/fix-login");
    let mut runner = QueuedRunner::new(vec![
        output(0, "ajax-web-fix-login\n"),
        task_worktree_list_output("ajax/fix-login"),
        output(0, "main\najax/fix-login\n"),
        output(0, "origin/main\norigin/ajax/fix-login\n"),
        output(0, ""),
        output(0, ""),
        output(0, ""),
        output(0, ""),
        repo_worktree_list_output(),
        output(0, "main\n"),
        output(0, "origin/main\n"),
    ]);
    run_drop(
        ["ajax", "drop", "web/fix-login", "--execute", "--yes"],
        &mut context,
        &mut runner,
    );
    assert_eq!(runner.commands.len(), 11);
    assert_eq!(
        runner
            .commands
            .iter()
            .filter(|command| **command == git_list_remote_branches_command())
            .count(),
        2
    );
    assert_eq!(
        runner.commands[6],
        CommandSpec::new("tmux", ["kill-session", "-t", "=ajax-web-fix-login"])
    );
    assert!(runner.commands.iter().any(|command| {
        command.program == "sh" && command.args.get(2) == Some(&"ajax-delete-branch".to_string())
    }));
    assert!(context.registry.get_task(&TaskId::new("task-1")).is_none());
}
#[test]
fn clean_execute_requires_yes_for_risky_task_without_running() {
    let mut context = risky_cleanable_context();
    let mut runner = RecordingCommandRunner::default();
    let error = run_with_context_and_runner(
        ["ajax", "drop", "web/fix-login", "--execute"],
        &mut context,
        &mut runner,
    )
    .unwrap_err();
    assert_eq!(
        error,
        CliError::CommandFailed("confirmation required; pass --yes".to_string())
    );
    assert!(runner.commands().is_empty());
    let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::Cleanable);
}
#[test]
fn clean_execute_removes_risky_task_with_yes() {
    let mut context = risky_cleanable_context();
    let mut runner = QueuedRunner::new(present_cleanable_drop_outputs());
    run_drop(
        ["ajax", "drop", "web/fix-login", "--execute", "--yes"],
        &mut context,
        &mut runner,
    );
    assert_present_cleanable_force_drop_commands(&runner.commands);
    assert!(context.registry.get_task(&TaskId::new("task-1")).is_none());
}
#[test]
fn drop_execute_continues_when_tmux_session_is_already_missing() {
    let mut context = cleanable_context();
    let task = task_mut(&mut context, "task-1");
    task.tmux_status = Some(TmuxStatus::present("ajax-web-fix-login"));
    let task_window = TaskWindowStatus::present("task", "/tmp/worktrees/web-fix-login");
    task.task_window_status = Some(task_window);
    let mut runner = QueuedRunner::new(present_cleanable_drop_outputs());
    run_drop(
        ["ajax", "drop", "web/fix-login", "--execute"],
        &mut context,
        &mut runner,
    );
    assert_present_cleanable_force_drop_commands(&runner.commands);
    assert!(context.registry.get_task(&TaskId::new("task-1")).is_none());
}
#[test]
fn drop_execute_kills_live_tmux_when_registry_cache_says_absent() {
    let mut context = cleanable_context();
    let task_id = TaskId::new("task-1");
    let tmux_status = TmuxStatus {
        exists: false,
        ..TmuxStatus::present("ajax-web-fix-login")
    };
    context
        .registry
        .update_tmux_status(&task_id, Some(tmux_status))
        .unwrap();
    let git_status = GitStatus {
        worktree_exists: false,
        branch_exists: false,
        current_branch: None,
        ..merged_git_status("ajax/fix-login").unwrap()
    };
    context
        .registry
        .update_git_status(&task_id, git_status)
        .unwrap();
    let mut runner = QueuedRunner::new(vec![
        output(0, "ajax-web-fix-login\n"),
        repo_worktree_list_output(),
        output(0, "main\n"),
        output(0, "origin/main\n"),
        output(0, ""),
        output(0, ""),
        repo_worktree_list_output(),
        output(0, "main\n"),
        output(0, "origin/main\n"),
    ]);
    run_drop(
        ["ajax", "drop", "web/fix-login", "--execute", "--yes"],
        &mut context,
        &mut runner,
    );
    let mut expected = missing_drop_observation_commands();
    expected.insert(
        4,
        CommandSpec::new("tmux", ["kill-session", "-t", "=ajax-web-fix-login"]),
    );
    assert_eq!(runner.commands, expected);
    assert!(context.registry.get_task(&task_id).is_none());
}
#[test]
fn drop_execute_continues_when_worktree_is_already_missing() {
    let mut context = cleanable_context();
    let mut runner = QueuedRunner::new(vec![
        output(0, ""),
        repo_worktree_list_output(),
        output(0, "main\najax/fix-login\n"),
        output(0, "origin/main\norigin/ajax/fix-login\n"),
        output(0, ""),
        output(0, ""),
        repo_worktree_list_output(),
        output(0, "main\n"),
        output(0, "origin/main\n"),
    ]);
    run_drop(
        ["ajax", "drop", "web/fix-login", "--execute"],
        &mut context,
        &mut runner,
    );
    assert_eq!(runner.commands.len(), 9);
    assert_eq!(runner.commands[3], git_list_remote_branches_command());
    assert_eq!(runner.commands[4].program, "sh");
    assert_eq!(runner.commands[4].args[2], "ajax-delete-branch");
    assert_eq!(runner.commands[8], git_list_remote_branches_command());
    assert!(context.registry.get_task(&TaskId::new("task-1")).is_none());
}
#[test]
fn drop_execute_completes_when_branch_is_already_missing() {
    let mut context = cleanable_context();
    let mut runner = QueuedRunner::new(vec![
        output(0, ""),
        task_worktree_list_output("main"),
        output(0, "main\n"),
        output(0, "origin/main\n"),
        output(0, ""),
        output(0, ""),
        repo_worktree_list_output(),
        output(0, "main\n"),
        output(0, "origin/main\n"),
    ]);
    run_drop(
        ["ajax", "drop", "web/fix-login", "--execute"],
        &mut context,
        &mut runner,
    );
    assert_eq!(runner.commands.len(), 9);
    assert_eq!(runner.commands[4].program, "sh");
    assert_eq!(runner.commands[4].args[2], "ajax-fast-worktree-remove");
    assert!(!runner.commands.iter().any(|command| {
        command.program == "sh" && command.args.get(2) == Some(&"ajax-delete-branch".to_string())
    }));
    assert!(context.registry.get_task(&TaskId::new("task-1")).is_none());
}
#[test]
fn drop_execute_treats_missing_resource_stderr_variants_as_already_absent() {
    let mut context = cleanable_context();
    task_mut(&mut context, "task-1").tmux_status = Some(TmuxStatus::present("ajax-web-fix-login"));
    let mut runner = QueuedRunner::new(vec![
        output(0, "ajax-web-fix-login\n"),
        task_worktree_list_output("ajax/fix-login"),
        output(0, "main\najax/fix-login\n"),
        output(0, "origin/main\norigin/ajax/fix-login\n"),
        missing_resource_output(
            128,
            "fatal: '/tmp/worktrees/web-fix-login' is not a worktree",
        ),
        missing_resource_output(1, "error: branch 'ajax/fix-login' not found."),
        missing_resource_output(1, "no server running on /tmp/tmux-501/default"),
        output(0, ""),
        repo_worktree_list_output(),
        output(0, "main\n"),
        output(0, "origin/main\n"),
    ]);
    run_drop(
        ["ajax", "drop", "web/fix-login", "--execute"],
        &mut context,
        &mut runner,
    );
    assert!(context.registry.get_task(&TaskId::new("task-1")).is_none());
}
#[test]
fn drop_execute_treats_no_such_branch_as_already_absent() {
    let mut context = cleanable_context();
    let mut runner = QueuedRunner::new(vec![
        output(0, ""),
        task_worktree_list_output("ajax/fix-login"),
        output(0, "main\najax/fix-login\n"),
        output(0, "origin/main\norigin/ajax/fix-login\n"),
        output(0, ""),
        missing_resource_output(1, "error: no such branch 'ajax/fix-login'"),
        output(0, ""),
        repo_worktree_list_output(),
        output(0, "main\n"),
        output(0, "origin/main\n"),
    ]);
    run_drop(
        ["ajax", "drop", "web/fix-login", "--execute", "--yes"],
        &mut context,
        &mut runner,
    );
    assert!(context.registry.get_task(&TaskId::new("task-1")).is_none());
}

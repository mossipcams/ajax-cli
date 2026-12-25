const PRESENT_TMUX: &str = "ajax-web-fix-login\n";
const PRESENT_WORKTREES: &str = concat!(
    "worktree /Users/matt/projects/web\nHEAD 1111111\nbranch refs/heads/main\n\n",
    "worktree /tmp/worktrees/web-fix-login\nHEAD 2222222\nbranch refs/heads/ajax/fix-login\n\n"
);
fn failed_output(status_code: i32, stderr: &str) -> CommandOutput {
    CommandOutput {
        status_code,
        stdout: String::new(),
        stderr: stderr.to_string(),
    }
}
fn drop_observation(tmux: &str, worktrees: &str) -> Vec<CommandOutput> {
    vec![
        output(0, tmux),
        output(0, worktrees),
        output(0, "main\najax/fix-login\n"),
        output(0, "origin/main\norigin/ajax/fix-login\n"),
    ]
}
fn cleanable_context_with_present_tmux() -> CommandContext<InMemoryRegistry> {
    let mut context = cleanable_context();
    let task = context
        .registry
        .get_task_mut(&TaskId::new("task-1"))
        .unwrap();
    let window = TaskWindowStatus::present("task", "/tmp/worktrees/web-fix-login");
    task.tmux_status = Some(TmuxStatus::present("ajax-web-fix-login"));
    task.task_window_status = Some(window);
    context
}
fn command_kills_tmux_session(command: &CommandSpec) -> bool {
    command.program == "tmux" && command.args.iter().any(|arg| arg == "kill-session")
}
fn run_task_execute(
    command: &str,
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut impl CommandRunner,
) -> Result<String, CliError> {
    run_with_context_and_runner(
        ["ajax", command, "web/fix-login", "--execute"],
        context,
        runner,
    )
}
fn render_repair_execute(
    mode: OpenMode,
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut RecordingCommandRunner,
) {
    let matches = build_cli()
        .try_get_matches_from(["ajax", "repair", "web/fix-login", "--execute"])
        .unwrap();
    let (_, subcommand) = matches.subcommand().unwrap();
    render_task_command(TaskCommandKind::Repair, subcommand, context, runner, mode).unwrap();
}
#[test]
fn drop_execute_marks_teardown_incomplete_and_keeps_tmux_and_task_when_substrate_step_fails() {
    let cases = [
        (
            "remove worktree",
            None,
            failed_output(2, "error: failed to remove worktree: permission denied"),
            PRESENT_WORKTREES,
            true,
        ),
        (
            "delete branch",
            Some(output(0, "")),
            failed_output(2, "branch delete failed"),
            MAIN_WORKTREE_LIST,
            false,
        ),
    ];
    for (step, preceding_success, failure, worktrees_after, worktree_exists) in cases {
        let mut context = cleanable_context_with_present_tmux();
        let mut outputs = drop_observation(PRESENT_TMUX, PRESENT_WORKTREES);
        outputs.extend(preceding_success);
        let detail = format!("sh exited with status 2: {}", failure.stderr);
        outputs.push(failure);
        outputs.extend(drop_observation(PRESENT_TMUX, worktrees_after));
        let mut runner = QueuedRunner::new(outputs);
        let error = run_task_execute("drop", &mut context, &mut runner).unwrap_err();
        assert_eq!(
            error,
            CliError::CommandFailedAfterStateChange(format!(
                "drop incomplete for web/fix-login at {step}: {detail}; retry with `ajax drop web/fix-login --execute`"
            ))
        );
        let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
        assert_eq!(task.lifecycle_status, LifecycleStatus::TeardownIncomplete);
        assert_eq!(
            task.metadata.get("drop_failed_step").map(String::as_str),
            Some(step)
        );
        let failed_detail = task.metadata.get("drop_failed_detail").map(String::as_str);
        assert_eq!(failed_detail, Some(detail.as_str()));
        assert!(task
            .tmux_status
            .as_ref()
            .is_some_and(|status| status.exists));
        assert!(task.git_status.as_ref().is_some_and(|status| {
            status.worktree_exists == worktree_exists && status.branch_exists
        }));
        assert!(!runner.commands.iter().any(command_kills_tmux_session));
        let listed = ajax_core::commands::list_tasks(&context, None).tasks;
        assert!(!listed.is_empty());
    }
}
#[test]
fn drop_execute_second_run_after_partial_failure_resumes_and_removes_task() {
    let mut context = cleanable_context();
    let mut first_outputs = drop_observation("", PRESENT_WORKTREES);
    first_outputs.extend([output(0, ""), failed_output(2, "branch delete failed")]);
    first_outputs.extend(drop_observation(PRESENT_TMUX, MAIN_WORKTREE_LIST));
    let mut failing_runner = QueuedRunner::new(first_outputs);
    run_task_execute("drop", &mut context, &mut failing_runner).unwrap_err();
    let mut resume_outputs = drop_observation(PRESENT_TMUX, MAIN_WORKTREE_LIST);
    resume_outputs.extend([output(0, ""), output(0, "")]);
    resume_outputs.extend([
        output(0, MAIN_WORKTREE_LIST),
        output(0, "main\n"),
        output(0, "origin/main\n"),
    ]);
    let mut resume_runner = QueuedRunner::new(resume_outputs);
    run_task_execute("drop", &mut context, &mut resume_runner).unwrap();
    assert!(context.registry.get_task(&TaskId::new("task-1")).is_none());
}
#[test]
fn repair_execute_renders_task_window_plan_and_appends_configured_test_commands() {
    let cases = [
        (None, None),
        (
            Some("cargo test"),
            Some(
                CommandSpec::new("sh", ["-lc", "cargo test"])
                    .with_cwd("/tmp/worktrees/web-fix-login"),
            ),
        ),
    ];
    for (test_command, expected_test_command) in cases {
        let mut context = sample_context();
        if let Some(test_command) = test_command {
            context.config.test_commands =
                vec![ajax_core::config::TestCommand::new("web", test_command)];
        }
        let mut runner = RecordingCommandRunner::default();
        render_repair_execute(OpenMode::Attach, &mut context, &mut runner);
        let mut expected = vec![
            CommandSpec::new(
                "tmux",
                [
                    "new-session",
                    "-d",
                    "-s",
                    "ajax-web-fix-login",
                    "-n",
                    "task",
                    "-c",
                    "/tmp/worktrees/web-fix-login",
                ],
            ),
            CommandSpec::new("tmux", ["select-window", "-t", "=ajax-web-fix-login:=task"]),
            CommandSpec::new("tmux", ["attach-session", "-t", "=ajax-web-fix-login"])
                .with_mode(CommandMode::InheritStdio),
        ];
        expected.extend(expected_test_command);
        assert_eq!(runner.commands(), expected.as_slice());
    }
}
#[test]
fn repair_execute_switches_client_when_inside_tmux() {
    let mut context = sample_context();
    let mut runner = RecordingCommandRunner::default();
    render_repair_execute(OpenMode::SwitchClient, &mut context, &mut runner);
    let expected = CommandSpec::new("tmux", ["switch-client", "-t", "=ajax-web-fix-login"])
        .with_mode(CommandMode::InheritStdio);
    assert_eq!(runner.commands().last(), Some(&expected));
}
#[test]
fn repair_execute_clears_missing_tmux_and_task_flags() {
    let mut context = sample_context();
    let task = context
        .registry
        .get_task_mut(&TaskId::new("task-1"))
        .unwrap();
    task.add_side_flag(SideFlag::TmuxMissing);
    task.add_side_flag(SideFlag::TaskWindowMissing);
    task.tmux_status = Some(TmuxStatus {
        exists: false,
        session_name: "ajax-web-fix-login".to_string(),
    });
    task.task_window_status = Some(TaskWindowStatus {
        exists: false,
        window_name: "task".to_string(),
        current_path: "/tmp/worktrees/web-fix-login".into(),
        points_at_expected_path: false,
    });
    let mut runner = RecordingCommandRunner::default();
    run_task_execute("repair", &mut context, &mut runner).unwrap();
    let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
    assert!(!task.has_side_flag(SideFlag::TmuxMissing));
    assert!(!task.has_side_flag(SideFlag::TaskWindowMissing));
    assert_eq!(
        task.tmux_status,
        Some(TmuxStatus::present("ajax-web-fix-login"))
    );
    let window = TaskWindowStatus::present("task", "/tmp/worktrees/web-fix-login");
    assert_eq!(task.task_window_status, Some(window));
}
#[test]
fn repair_execute_recreated_worktree_is_marked_present() {
    let mut context = sample_context();
    let task = context
        .registry
        .get_task_mut(&TaskId::new("task-1"))
        .unwrap();
    let mut git_status = merged_git_status("ajax/fix-login").unwrap();
    git_status.worktree_exists = false;
    git_status.merged = false;
    task.git_status = Some(git_status);
    task.add_side_flag(SideFlag::WorktreeMissing);
    let mut runner = RecordingCommandRunner::default();
    run_task_execute("repair", &mut context, &mut runner).unwrap();
    let add_worktree = CommandSpec::new(
        "git",
        [
            "-C",
            "/Users/matt/projects/web",
            "worktree",
            "add",
            "/tmp/worktrees/web-fix-login",
            "ajax/fix-login",
        ],
    );
    assert!(runner.commands().contains(&add_worktree));
    let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
    assert!(task
        .git_status
        .as_ref()
        .is_some_and(|status| status.worktree_exists));
    assert!(!task.has_side_flag(SideFlag::WorktreeMissing));
}
#[test]
fn repair_execute_check_records_test_outcome_and_task_lifecycle() {
    let cases = [
        (None, None, LifecycleStatus::Reviewable, false, None),
        (
            Some(failed_output(42, "tests failed")),
            Some("command failed: sh exited with status 42 in /tmp/worktrees/web-fix-login: tests failed"),
            LifecycleStatus::Active,
            true,
            Some((LiveStatusKind::CiFailed, "check failed")),
        ),
    ];
    for (failure, expected_error, lifecycle, tests_failed, live_status) in cases {
        let mut context = sample_context();
        context.config.test_commands =
            vec![ajax_core::config::TestCommand::new("web", "cargo test")];
        let task = context
            .registry
            .get_task_mut(&TaskId::new("task-1"))
            .unwrap();
        task.lifecycle_status = LifecycleStatus::Active;
        if failure.is_none() {
            task.add_side_flag(SideFlag::TestsFailed);
        }
        let mut outputs = vec![output(0, ""), output(0, ""), output(0, "")];
        outputs.push(failure.unwrap_or_else(|| output(0, "")));
        let mut runner = QueuedRunner::new(outputs);
        let error = run_task_execute("repair", &mut context, &mut runner);
        if let Some(expected) = expected_error {
            assert!(
                matches!(error, Err(CliError::CommandFailedAfterStateChange(message)) if message == expected)
            );
        } else {
            error.unwrap();
        }
        let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
        assert_eq!(task.lifecycle_status, lifecycle);
        assert_eq!(task.has_side_flag(SideFlag::TestsFailed), tests_failed);
        let live = task
            .live_status
            .as_ref()
            .map(|status| (status.kind, status.summary.as_str()));
        assert_eq!(live, live_status);
    }
}
#[test]
fn diff_execute_uses_injected_runner() {
    let mut context = sample_context();
    let mut runner = RecordingCommandRunner::default();
    run_task_execute("review", &mut context, &mut runner).unwrap();
    let expected = CommandSpec::new("git", ["diff", "--stat", "origin/main...HEAD"])
        .with_cwd("/tmp/worktrees/web-fix-login");
    assert_eq!(runner.commands(), &[expected]);
}
#[test]
fn sweep_execute_uses_injected_runner_and_marks_safe_tasks_removed() {
    let mut context = cleanable_context();
    let mut runner = QueuedRunner::new(present_cleanable_drop_outputs());
    run_with_context_and_runner(["ajax", "tidy", "--execute"], &mut context, &mut runner).unwrap();
    assert!(context.registry.get_task(&TaskId::new("task-1")).is_none());
}
#[test]
fn sweep_execute_persists_completed_removals_when_later_command_fails() {
    let directory = scratch_directory("sweep-partial");
    std::fs::create_dir_all(&directory).unwrap();
    let config_file = directory.join("config.toml");
    let state_file = directory.join("state.db");
    std::fs::write(
        &config_file,
        r#"
            [[repos]]
            name = "web"
            path = "/Users/matt/projects/web"
            default_branch = "main"
            "#,
    )
    .unwrap();
    let plan_context = two_cleanable_tasks_context();
    SqliteRegistryStore::new(&state_file)
        .save(&plan_context.registry)
        .unwrap();
    let mut plan_command_counts = Vec::new();
    let mut total_plan_commands = 0;
    for candidate in ajax_core::commands::sweep_cleanup_candidates(&plan_context) {
        let command_count = ajax_core::commands::clean_task_plan(&plan_context, &candidate)
            .unwrap()
            .commands
            .len();
        total_plan_commands += command_count;
        plan_command_counts.push(command_count);
    }
    let first_candidate_command_count = plan_command_counts.first().copied().unwrap_or(0);
    let trash_sweeps = ajax_core::commands::sweep_trash_commands(&plan_context);
    let mut runner_outputs = vec![output(0, ""); trash_sweeps.len()];
    runner_outputs.push(output(0, PRESENT_TMUX));
    runner_outputs.extend((0..=total_plan_commands + 1).map(|_| output(0, "")));
    let last = runner_outputs
        .last_mut()
        .expect("sweep should queue commands");
    *last = failed_output(2, "worktree remove failed");
    let recheck_index = trash_sweeps.len() + 1 + first_candidate_command_count + 3;
    drop(runner_outputs.splice(
        recheck_index..recheck_index,
        [
            output(0, PRESENT_TMUX),
            output(0, ""),
            output(0, ""),
            output(0, ""),
        ],
    ));
    let mut runner = QueuedRunner::new(runner_outputs);
    let error = run_with_context_paths_and_runner(
        ["ajax", "tidy", "--execute"],
        &CliContextPaths::new(&config_file, &state_file),
        &mut runner,
    )
    .unwrap_err();
    let restored = SqliteRegistryStore::new(&state_file).load().unwrap();
    std::fs::remove_dir_all(Path::new(&directory)).unwrap();
    assert_eq!(
        error.to_string(),
        "command failed: git exited with status 2: worktree remove failed"
    );
    for (handle, expected) in [
        ("task-1", LifecycleStatus::TeardownIncomplete),
        ("task-2", LifecycleStatus::Cleanable),
    ] {
        let restored_task = restored.get_task(&TaskId::new(handle)).unwrap();
        assert_eq!(restored_task.lifecycle_status, expected);
    }
}
#[test]
fn cockpit_new_task_action_guides_operator_to_project_input() {
    let config = Config {
        repos: vec![
            ManagedRepo::new("web", "/Users/matt/projects/web", "main"),
            ManagedRepo::new("api", "/Users/matt/projects/api", "main"),
        ],
        ..Config::default()
    };
    let mut context = CommandContext::new(config, InMemoryRegistry::default());
    let item = ajax_core::models::CockpitActionItem {
        task_id: TaskId::new("__project_action__api__new_task"),
        task_handle: "api".to_string(),
        reason: "+ New task".to_string(),
        priority: 0,
        action: "start".to_string(),
    };
    let outcome = tui_cockpit_action(&item, &mut context).unwrap();
    let ajax_tui::ActionOutcome::Message(message) = outcome else {
        panic!("start task should remain inside Ajax cockpit");
    };
    assert_eq!(
        message,
        "select a project, then choose start task to enter a task name"
    );
    assert!(context.registry.list_tasks().is_empty());
}
#[test]
fn cockpit_actions_defer_to_executable_ajax_commands() {
    for (handle, action) in [("web/fix-login", "resume"), ("web/fix-login", "ship")] {
        let mut context = sample_context();
        let item = cockpit_item(handle, action);
        let outcome = tui_cockpit_action(&item, &mut context).unwrap();
        let ajax_tui::ActionOutcome::Defer(pending) = outcome else {
            panic!("{action} should defer for execution instead of another outcome");
        };
        assert_eq!(pending.task_handle, handle);
        assert_eq!(pending.action, action);
        assert!(pending.task_title.is_none());
    }
}

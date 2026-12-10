use super::*;

#[rstest::rstest]
#[case(true, 0, "", LifecycleStatus::Reviewable, false, None)]
#[case(
    false,
    42,
    "tests failed",
    LifecycleStatus::Active,
    true,
    Some((LiveStatusKind::CiFailed, "check failed"))
)]
fn repair_check_outcome_decides_task_lifecycle_and_attention(
    #[case] add_tests_failed: bool,
    #[case] status_code: i32,
    #[case] stderr: &str,
    #[case] lifecycle_status: LifecycleStatus,
    #[case] expect_tests_failed: bool,
    #[case] live_status: Option<(LiveStatusKind, &str)>,
) {
    let mut context = context_with_reviewable_task();
    let task = context
        .registry
        .get_task_mut(&TaskId::new("web/fix-login"))
        .unwrap();
    task.lifecycle_status = LifecycleStatus::Active;
    if add_tests_failed {
        task.add_side_flag(SideFlag::TestsFailed);
    }
    let repair_plan = plan_task_command_operation(
        &context,
        TaskCommandKind::Repair,
        "web/fix-login",
        OpenMode::Attach,
    )
    .unwrap();
    let mut runner = RecordingQueuedRunner::new(vec![output(status_code, "", stderr)]);

    let result = execute_task_command_operation(
        &mut context,
        TaskCommandKind::Repair,
        "web/fix-login",
        &repair_plan,
        true,
        &mut runner,
    );
    match result {
        Ok((outputs, state_changed)) => {
            assert_eq!(outputs.len(), repair_plan.commands.len());
            assert!(state_changed);
        }
        Err((
            CommandError::CommandRun(crate::adapters::CommandRunError::NonZeroExit {
                status_code: actual,
                ..
            }),
            _,
        )) => assert_eq!(actual, status_code),
        Err(error) => panic!("unexpected error: {error:?}"),
    }

    let task = context
        .registry
        .get_task(&TaskId::new("web/fix-login"))
        .unwrap();
    assert_eq!(task.lifecycle_status, lifecycle_status);
    assert_eq!(
        task.has_side_flag(SideFlag::TestsFailed),
        expect_tests_failed
    );
    assert_eq!(
        task.live_status
            .as_ref()
            .map(|status| (status.kind, status.summary.as_str())),
        live_status
    );
}

#[test]
fn drop_operation_plan_uses_fresh_observation_instead_of_cached_substrate() {
    let mut context = context_with_cleanable_task();
    let mut runner = QueuedRunner::new(absent_drop_observation_outputs());

    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();

    assert_eq!(operation.observation.tmux_session, ResourceState::Absent);
    assert_eq!(operation.observation.worktree, ResourceState::Absent);
    assert_eq!(operation.observation.branch, ResourceState::Absent);
}

#[test]
fn branch_sensitive_checkout_mismatch_drop_uses_remove_plan() {
    let mut context = context_with_cleanable_task();
    context
        .registry
        .get_task_mut(&TaskId::new("web/fix-login"))
        .unwrap()
        .git_status = Some(git_status("dependabot/pip/minor", true));
    let mut runner = RecordingQueuedRunner::new(present_drop_observation_outputs());

    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();

    let plan = &operation.confirmation_plan;
    assert!(plan.blocked_reasons.is_empty(), "drop must stay available");
    assert!(plan.title.starts_with("remove task:"), "drop falls through");
    assert_eq!(operation.observation.worktree, ResourceState::Present);
    assert_eq!(operation.observation.branch, ResourceState::Present);
    assert!(!runner.commands.is_empty());
}

#[test]
fn drop_execution_keeps_resource_specific_command_and_missing_rules() {
    let context = context_with_cleanable_task();

    assert!(matches!(
        drop_op_execution_decision(&context, "web/fix-login", DropOp::EnsureAgentStopped, false)
            .unwrap(),
        DropExecutionDecision::InProcess
    ));

    assert_eq!(
        drop_command(&context, DropOp::EnsureWorktreeAbsent, false),
        crate::adapters::GitAdapter::new("git")
            .remove_worktree("/repo/web", "/repo/web__worktrees/ajax-fix-login")
    );
    let worktree_forced = drop_command(&context, DropOp::EnsureWorktreeAbsent, true);
    assert_eq!(worktree_forced.program, "sh");
    assert_eq!(worktree_forced.args[2], "ajax-fast-worktree-remove");

    let branch_unforced = drop_command(&context, DropOp::EnsureBranchAbsent, false);
    assert_eq!(branch_unforced.program, "sh");
    assert_eq!(branch_unforced.args[2], "ajax-delete-branch");
    assert!(branch_unforced.args[1].contains("branch -d"));

    let branch_forced = drop_command(&context, DropOp::EnsureBranchAbsent, true);
    assert_eq!(branch_forced.program, "sh");
    assert_eq!(branch_forced.args[2], "ajax-delete-branch");
    assert!(branch_forced.args[1].contains("branch -D"));

    let tmux = drop_command(&context, DropOp::EnsureTmuxSessionAbsent, false);
    assert_eq!(tmux.program, "tmux");
    assert!(tmux.args.iter().any(|arg| arg == "kill-session"));
}

#[test]
fn drop_resource_catalog_preserves_receipt_policy_and_targets() {
    const WORKTREE: &str = "/repo/web__worktrees/ajax-fix-login";
    let task = registry_task(WORKTREE, LifecycleStatus::Cleanable);
    let agent = DropOp::EnsureAgentStopped;
    assert_eq!(agent.step_key(), "agent_stopped");
    assert_eq!(agent.receipt_target(&task), "ajax-web-fix-login");
    assert!(!agent.records_observed_absent_receipt());
    let worktree = DropOp::EnsureWorktreeAbsent;
    assert_eq!(worktree.step_key(), "worktree_absent");
    assert_eq!(worktree.receipt_target(&task), WORKTREE);
    assert!(worktree.records_observed_absent_receipt());
    let branch = DropOp::EnsureBranchAbsent;
    assert_eq!(branch.step_key(), "branch_absent");
    assert_eq!(branch.receipt_target(&task), "ajax/fix-login");
    assert!(branch.records_observed_absent_receipt());
    let tmux = DropOp::EnsureTmuxSessionAbsent;
    assert_eq!(tmux.step_key(), "tmux_session_absent");
    assert_eq!(tmux.receipt_target(&task), "ajax-web-fix-login");
    assert!(tmux.records_observed_absent_receipt());
}

#[test]
fn drop_operation_removes_failed_or_orphaned_tasks_when_resources_are_absent() {
    for lifecycle_status in [LifecycleStatus::Error, LifecycleStatus::Orphaned] {
        let mut context = context();
        let task = registry_task("/repo/web__worktrees/ajax-fix-login", lifecycle_status);
        context.registry.create_task(task).unwrap();
        let mut outputs = absent_drop_observation_outputs();
        outputs.extend(absent_drop_observation_outputs());
        let mut runner = QueuedRunner::new(outputs);

        drop_removes_task(&mut context, &mut runner);

        let removed = context.registry.get_task(&TaskId::new("web/fix-login"));
        assert!(removed.is_none(), "{lifecycle_status:?}");
    }
}

#[test]
fn drop_operation_delete_branch_forces_delete_and_prunes_origin_tracking_ref() {
    for merged in [true, false] {
        let mut context = context_with_cleanable_task();
        let task = context
            .registry
            .get_task_mut(&TaskId::new("web/fix-login"))
            .unwrap();
        task.git_status.as_mut().unwrap().merged = merged;
        let mut outputs = present_drop_observation_outputs();
        outputs.extend([output(0, "", ""), output(0, "", ""), output(0, "", "")]);
        outputs.extend(absent_drop_observation_outputs());
        let mut runner = RecordingQueuedRunner::new(outputs);

        drop_removes_task(&mut context, &mut runner);

        let command = runner
            .commands
            .iter()
            .find(|command| command.args.get(2).map(String::as_str) == Some("ajax-delete-branch"))
            .unwrap_or_else(|| panic!("no branch delete for merged={merged}"));
        assert_eq!(command.program, "sh");
        assert_eq!(command.args[4], "ajax/fix-login");
        assert!(command.args[1].contains("branch -D"), "merged={merged}");
        assert!(!command.args[1].contains("branch -d"), "merged={merged}");
        assert!(command.args[1].contains("update-ref -d"), "merged={merged}");
        assert!(command.args[1].contains("refs/remotes/origin/"), "{merged}");
    }
}

fn scratch_root(label: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("ajax-drop-{label}-{}-{nanos}", std::process::id()))
}

fn git_status(current_branch: &str, merged: bool) -> GitStatus {
    GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some(current_branch.to_string()),
        dirty: false,
        ahead: 0,
        behind: 0,
        merged,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: None,
    }
}

fn context_for_repo(repo: &str) -> CommandContext<InMemoryRegistry> {
    CommandContext::new(
        Config {
            repos: vec![ManagedRepo::new("web", repo, "main")],
            ..Config::default()
        },
        InMemoryRegistry::default(),
    )
}

fn registry_task(worktree_path: &str, lifecycle_status: LifecycleStatus) -> Task {
    let mut task = Task::new(
        TaskId::new("web/fix-login"),
        "web",
        "fix-login",
        "Fix login",
        "ajax/fix-login",
        "main",
        worktree_path,
        "ajax-web-fix-login",
        "task",
        AgentClient::Codex,
    );
    task.lifecycle_status = lifecycle_status;
    task
}

fn drop_command(
    context: &CommandContext<InMemoryRegistry>,
    op: DropOp,
    force: bool,
) -> CommandSpec {
    match drop_op_execution_decision(context, "web/fix-login", op, force).unwrap() {
        DropExecutionDecision::Command(command) => command,
        decision => panic!("expected command for {op:?}, got {decision:?}"),
    }
}

fn drop_removes_task<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
) {
    let operation = plan_drop_task_operation(context, "web/fix-login", runner).unwrap();
    let (_outputs, completion) =
        execute_drop_task_operation(context, "web/fix-login", operation, true, runner).unwrap();
    assert_eq!(completion, DropTaskCompletion::Removed);
}

#[test]
fn drop_operation_preserves_main_checkout_and_drops_task_only() {
    let root = scratch_root("1216");
    let repo_path = root.join("web");
    std::fs::create_dir_all(repo_path.join(".git")).unwrap();
    let repo_str = repo_path.to_str().unwrap();
    let mut context = context_for_repo(repo_str);
    let mut task = registry_task(repo_str, LifecycleStatus::Cleanable);
    task.git_status = Some(git_status("ajax/fix-login", true));
    context.registry.create_task(task).unwrap();
    let mut outputs = vec![output(0, "", "")];
    outputs.extend(absent_drop_observation_outputs());
    outputs.extend(absent_drop_observation_outputs());
    let mut runner = RecordingQueuedRunner::new(outputs);

    drop_removes_task(&mut context, &mut runner);

    let id = TaskId::new("web/fix-login");
    assert!(context.registry.get_task(&id).is_none());
    assert!(runner.commands.iter().any(|c| c.program == "sh"
        && c.args.get(2).map(String::as_str) == Some("ajax-verify-task-only-drop")));
    for forbidden in [".ajax-trash", "worktree remove", "branch -d"] {
        for command in runner.commands.iter().filter(|c| c.program == "sh") {
            let script = command.args.get(1).map(String::as_str).unwrap_or_default();
            assert!(!script.contains(forbidden), "{forbidden}: {script}");
        }
    }

    let _ = std::fs::remove_dir_all(&root);
}

fn git_with_cleared_env(args: &[&str]) -> std::process::Output {
    let mut command = std::process::Command::new("git");
    crate::adapters::process::clear_ambient_git_env(&mut command);
    command
        .args(args)
        .output()
        .expect("git command should spawn")
}

fn poison_repo_config_with_bare_and_worktree(repo_path: &std::path::Path, worktree: &str) {
    let config_path = repo_path.join(".git/config");
    let mut config = std::fs::read_to_string(&config_path).expect("repo config should exist");
    config.push_str(&format!("\n\tbare = true\n\tworktree = {worktree}\n"));
    std::fs::write(config_path, config).expect("repo config should update");
}

#[test]
fn failed_repair_check_keeps_task_active_and_needing_attention() {
    let mut context = context_with_reviewable_task();
    context
        .registry
        .get_task_mut(&TaskId::new("web/fix-login"))
        .unwrap()
        .lifecycle_status = LifecycleStatus::Active;
    let repair_plan = plan_task_command_operation(
        &context,
        TaskCommandKind::Repair,
        "web/fix-login",
        OpenMode::Attach,
    )
    .unwrap();
    let mut runner = RecordingQueuedRunner::new(vec![CommandOutput {
        status_code: 42,
        stdout: String::new(),
        stderr: "tests failed".to_string(),
    }]);

    let (error, _state_changed) = execute_task_command_operation(
        &mut context,
        TaskCommandKind::Repair,
        "web/fix-login",
        &repair_plan,
        true,
        &mut runner,
    )
    .unwrap_err();

    assert!(matches!(
        error,
        CommandError::CommandRun(crate::adapters::CommandRunError::NonZeroExit {
            status_code: 42,
            ..
        })
    ));
    let task = context
        .registry
        .get_task(&TaskId::new("web/fix-login"))
        .unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
    assert!(task.has_side_flag(SideFlag::TestsFailed));
    assert_eq!(
        task.live_status
            .as_ref()
            .map(|status| (status.kind, status.summary.as_str())),
        Some((LiveStatusKind::CiFailed, "check failed"))
    );
}

#[test]
fn drop_operation_force_deletes_unmerged_branch_on_confirmed_cleanup() {
    let mut context = context_with_cleanable_task();
    {
        let task = context
            .registry
            .get_task_mut(&TaskId::new("web/fix-login"))
            .unwrap();
        if let Some(git_status) = task.git_status.as_mut() {
            git_status.merged = false;
        }
    }
    let mut outputs = present_drop_observation_outputs();
    outputs.extend([output(0, "", ""), output(0, "", ""), output(0, "", "")]);
    outputs.extend(absent_drop_observation_outputs());
    let mut runner = RecordingQueuedRunner::new(outputs);
    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();

    let (_outputs, completion) =
        execute_drop_task_operation(&mut context, "web/fix-login", operation, true, &mut runner)
            .unwrap();

    assert_eq!(completion, DropTaskCompletion::Removed);
    assert!(runner.commands.iter().any(|command| {
        command.program == "sh"
            && command.args.get(2) == Some(&"ajax-delete-branch".to_string())
            && command.args[1].contains("branch -D")
            && command.args[4] == "ajax/fix-login"
    }));
    assert!(!runner.commands.iter().any(|command| {
        command.program == "sh"
            && command.args.get(2) == Some(&"ajax-delete-branch".to_string())
            && command.args[1].contains("branch -d")
            && command.args[4] == "ajax/fix-login"
    }));
}

#[test]
fn drop_force_worktree_teardown_succeeds_with_poisoned_repo_config_and_inherited_git_dir() {
    let root = std::env::temp_dir().join(format!(
        "ajax-drop-941-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let repo_path = root.join("web");
    let worktree_path = root.join("web__worktrees").join("ajax-fix-login");
    std::fs::create_dir_all(&repo_path).unwrap();
    let repo_str = repo_path.to_str().unwrap();
    let worktree_str = worktree_path.to_str().unwrap();

    assert!(
        git_with_cleared_env(&["-C", repo_str, "init"])
            .status
            .success(),
        "git init failed"
    );
    assert!(
        git_with_cleared_env(&["-C", repo_str, "config", "user.email", "test@example.com"])
            .status
            .success()
    );
    assert!(
        git_with_cleared_env(&["-C", repo_str, "config", "user.name", "test"])
            .status
            .success()
    );
    std::fs::write(repo_path.join("README.md"), "init\n").unwrap();
    assert!(git_with_cleared_env(&["-C", repo_str, "add", "README.md"])
        .status
        .success());
    assert!(
        git_with_cleared_env(&["-C", repo_str, "commit", "-m", "init"])
            .status
            .success(),
        "git commit failed"
    );
    assert!(
        git_with_cleared_env(&[
            "-C",
            repo_str,
            "worktree",
            "add",
            "-b",
            "ajax/fix-login",
            worktree_str,
            "HEAD",
        ])
        .status
        .success(),
        "git worktree add failed"
    );
    poison_repo_config_with_bare_and_worktree(&repo_path, "/tmp/ajax-fake-worktree");

    let mut context = CommandContext::new(
        Config {
            repos: vec![ManagedRepo::new("web", repo_str, "main")],
            ..Config::default()
        },
        InMemoryRegistry::default(),
    );
    let mut task = Task::new(
        TaskId::new("web/fix-login"),
        "web",
        "fix-login",
        "Fix login",
        "ajax/fix-login",
        "main",
        worktree_str,
        "ajax-web-fix-login",
        "task",
        AgentClient::Codex,
    );
    task.lifecycle_status = LifecycleStatus::Cleanable;
    context.registry.create_task(task).unwrap();

    let decision = drop_op_execution_decision(
        &context,
        "web/fix-login",
        DropOp::EnsureWorktreeAbsent,
        true,
    )
    .unwrap();
    let DropExecutionDecision::Command(command) = decision else {
        panic!("expected force worktree command, got {decision:?}");
    };

    let git_dir = repo_path.join(".git");
    unsafe {
        std::env::set_var("GIT_DIR", &git_dir);
        std::env::set_var("GIT_WORK_TREE", &repo_path);
    }

    let mut runner = crate::adapters::ProcessCommandRunner;
    let output = runner.run(&command).unwrap();

    unsafe {
        std::env::remove_var("GIT_DIR");
        std::env::remove_var("GIT_WORK_TREE");
    }
    let _ = std::fs::remove_dir_all(root);

    assert_eq!(output.status_code, 0, "stderr: {}", output.stderr);
    assert!(
        !output
            .stderr
            .contains("core.bare and core.worktree do not make sense"),
        "stderr: {}",
        output.stderr
    );
}

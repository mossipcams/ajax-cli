use super::super::*;
use super::*;

fn task_mut(context: &mut CommandContext<InMemoryRegistry>) -> &mut Task {
    context
        .registry
        .get_task_mut(&TaskId::new("task-1"))
        .unwrap()
}

fn task_of(context: &CommandContext<InMemoryRegistry>) -> &Task {
    context.registry.get_task(&TaskId::new("task-1")).unwrap()
}

fn git_status(merged: bool) -> GitStatus {
    GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some("ajax/fix-login".to_string()),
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

fn tmux_status(exists: bool) -> TmuxStatus {
    TmuxStatus {
        exists,
        session_name: "ajax-web-fix-login".to_string(),
    }
}

fn window_status(
    exists: bool,
    current_path: &str,
    points_at_expected_path: bool,
) -> TaskWindowStatus {
    TaskWindowStatus {
        exists,
        window_name: "task".to_string(),
        current_path: current_path.into(),
        points_at_expected_path,
    }
}

fn worktree_remove_command() -> CommandSpec {
    CommandSpec::new(
        "git",
        [
            "-C",
            "/Users/matt/projects/web",
            "worktree",
            "remove",
            "/tmp/worktrees/web-fix-login",
        ],
    )
}

fn cleanup_commands(force_delete_branch: bool) -> Vec<CommandSpec> {
    vec![
        worktree_remove_command(),
        GitAdapter::new("git").delete_branch_substrate(
            "/Users/matt/projects/web",
            "ajax/fix-login",
            force_delete_branch,
        ),
        CommandSpec::new("tmux", ["kill-session", "-t", "=ajax-web-fix-login"]),
    ]
}

fn trash_sweep_command() -> CommandSpec {
    CommandSpec::new(
        "sh",
        [
            "-c",
            "if [ -d \"$1\" ]; then find \"$1\" -mindepth 1 -maxdepth 1 -mmin +60 -exec rm -rf {} +; fi",
            "ajax-trash-sweep",
            "/tmp/worktrees/.ajax-trash",
        ],
    )
}

#[rstest]
#[case::worktree_cleanup(
    worktree_remove_command(),
    |task: &mut Task| {
        let git_status = task.git_status.as_mut().unwrap();
        git_status.dirty = true;
        git_status.conflicted = true;
        git_status.untracked_files = 2;
        task.add_side_flag(SideFlag::Dirty);
        task.add_side_flag(SideFlag::Conflicted);
    },
    GitStatus {
        worktree_exists: false,
        ..git_status(true)
    },
    &[SideFlag::NeedsInput, SideFlag::WorktreeMissing],
)]
#[case::branch_cleanup(
    GitAdapter::new("git").delete_branch_substrate(
        "/Users/matt/projects/web",
        "ajax/fix-login",
        false,
    ),
    |task: &mut Task| {
        let git_status = task.git_status.as_mut().unwrap();
        git_status.ahead = 2;
        git_status.behind = 1;
        git_status.unpushed_commits = 2;
        task.add_side_flag(SideFlag::Unpushed);
    },
    GitStatus {
        branch_exists: false,
        current_branch: None,
        ..git_status(true)
    },
    &[SideFlag::NeedsInput, SideFlag::BranchMissing],
)]
fn teardown_step_result_records_matching_cleanup(
    #[case] command: CommandSpec,
    #[case] arrange: fn(&mut Task),
    #[case] expected: GitStatus,
    #[case] expected_flags: &[SideFlag],
) {
    let mut context = context_with_cleanable_task();
    arrange(task_mut(&mut context));

    let changed =
        mark_task_cleanup_step_completed(&mut context, "web/fix-login", &command).unwrap();

    let task = task_of(&context);
    assert!(changed);
    assert_eq!(task.git_status.as_ref().unwrap(), &expected);
    assert_eq!(task.side_flags().collect::<Vec<_>>(), expected_flags);
}

fn no_check(_: &Task) {}

fn synced_runner() -> QueuedRunner {
    QueuedRunner::new(vec![output(
        0,
        "## ajax/fix-login...origin/ajax/fix-login\n",
    )])
}

#[rstest]
#[case::bookkeeping_updates_only_cleanup_evidence(
    |task: &mut Task| {
        task.lifecycle_status = LifecycleStatus::Merged;
        task.remove_side_flag(SideFlag::NeedsInput);
        task.git_status = None;
        task.tmux_status = None;
        task.task_window_status = None;
    },
    git_status(true),
    |task: &Task| {
        assert_eq!(task.lifecycle_status, LifecycleStatus::Merged);
        assert!(task.tmux_status.is_none());
        assert!(task.task_window_status.is_none());
        assert!(task.live_status.is_none());
        assert!(!task.has_side_flag(SideFlag::Dirty));
    },
)]
#[case::refreshes_even_when_cached_status_exists(
    |task: &mut Task| {
        task.git_status.as_mut().unwrap().dirty = true;
        task.add_side_flag(SideFlag::Dirty);
    },
    git_status(true),
    |task: &Task| assert!(!task.has_side_flag(SideFlag::Dirty)),
)]
#[case::active_unmerged_evidence_stays_unmerged(
    |task: &mut Task| {
        task.lifecycle_status = LifecycleStatus::Active;
        task.git_status = Some(git_status(false));
    },
    git_status(false),
    no_check,
)]
#[case::cleanable_task_ignores_missing_cached_merge(
    |task: &mut Task| {
        task.lifecycle_status = LifecycleStatus::Cleanable;
        task.git_status = Some(git_status(false));
    },
    git_status(true),
    no_check,
)]
fn cleanup_git_status_refreshes_evidence_without_touching_other_task_state(
    #[case] arrange: fn(&mut Task),
    #[case] expected: GitStatus,
    #[case] check: fn(&Task),
) {
    let mut context = context_with_cleanable_task();
    arrange(task_mut(&mut context));
    let mut runner = synced_runner();

    ensure_cleanup_git_status(&mut context, "web/fix-login", &mut runner).unwrap();

    assert_eq!(
        runner.commands,
        vec![CommandSpec::new(
            "git",
            [
                "-C",
                "/tmp/worktrees/web-fix-login",
                "status",
                "--porcelain=v1",
                "--branch"
            ]
        )]
    );
    let task = task_of(&context);
    assert_eq!(task.git_status.as_ref().unwrap(), &expected);
    check(task);
}

#[rstest]
#[case::parses_status_and_side_flags(
    |task: &mut Task| {
        task.git_status = None;
        task.remove_side_flag(SideFlag::NeedsInput);
    },
    "## ajax/fix-login...origin/ajax/fix-login [ahead 2]\nUU src/lib.rs\n?? notes.md\n",
    |task: &Task| {
        let git_status = task.git_status.as_ref().unwrap();
        assert!(git_status.worktree_exists);
        assert!(git_status.branch_exists);
        assert_eq!(git_status.current_branch.as_deref(), Some("ajax/fix-login"));
        assert!(git_status.dirty);
        assert!(git_status.conflicted);
        assert_eq!(git_status.untracked_files, 1);
        assert_eq!(git_status.unpushed_commits, 2);
        assert!(task.has_side_flag(SideFlag::Dirty));
        assert!(task.has_side_flag(SideFlag::Conflicted));
        assert!(task.has_side_flag(SideFlag::Unpushed));
    }
)]
#[case::clears_recovered_missing_flags(
    |task: &mut Task| {
        task.add_side_flag(SideFlag::WorktreeMissing);
        task.add_side_flag(SideFlag::BranchMissing);
    },
    "## ajax/fix-login...origin/ajax/fix-login\n",
    |task: &Task| {
        assert!(!task.has_side_flag(SideFlag::WorktreeMissing));
        assert!(!task.has_side_flag(SideFlag::BranchMissing));
    }
)]
#[case::preserves_unresolved_branch_flag(
    |task: &mut Task| task.add_side_flag(SideFlag::BranchMissing),
    "## HEAD (no branch)\n",
    |task: &Task| {
        assert!(!task.has_side_flag(SideFlag::WorktreeMissing));
        assert!(task.has_side_flag(SideFlag::BranchMissing));
    }
)]
fn git_evidence_refresh_updates_status_and_flags(
    #[case] arrange: fn(&mut Task),
    #[case] stdout: &str,
    #[case] check: fn(&Task),
) {
    let mut context = context_with_tasks();
    arrange(task_mut(&mut context));
    let mut runner = QueuedRunner::new(vec![output(0, stdout)]);

    refresh_git_evidence(&mut context, "web/fix-login", &mut runner, false).unwrap();

    check(task_of(&context));
}

#[test]
fn failed_git_evidence_refresh_preserves_existing_missing_flags() {
    let mut context = context_with_tasks();
    task_mut(&mut context).add_side_flag(SideFlag::WorktreeMissing);
    let mut runner = QueuedRunner::new(vec![CommandOutput {
        status_code: 128,
        stdout: String::new(),
        stderr: "not a git repository".to_string(),
    }]);

    let result = refresh_git_evidence(&mut context, "web/fix-login", &mut runner, false);

    assert!(result.is_err());
    assert!(task_of(&context).has_side_flag(SideFlag::WorktreeMissing));
}

#[test]
fn refresh_git_substrate_matches_worktree_whose_configured_path_goes_through_symlink() {
    let root = std::env::temp_dir().join(format!(
        "ajax-symlink-1462-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let real = root.join("real");
    let link = root.join("link");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let canonical = std::fs::canonicalize(&real).unwrap();

    let mut context = context_with_tasks();
    let task_id = TaskId::new("task-1");
    {
        let task = task_mut(&mut context);
        task.worktree_path = link;
        task.git_status = Some(git_status(false));
    }
    let mut runner = QueuedRunner::new(vec![
        output(
            0,
            &format!(
                "worktree {}\nHEAD 1111111\nbranch refs/heads/ajax/fix-login\n\n",
                canonical.display()
            ),
        ),
        output(0, "ajax/fix-login\n"),
    ]);

    let result = refresh_git_substrate_evidence(&mut context, &mut runner);
    let _ = std::fs::remove_dir_all(&root);
    result.unwrap();

    let task = context.registry.get_task(&task_id).unwrap();
    assert!(task.git_status.as_ref().unwrap().worktree_exists);
    assert!(!task.has_side_flag(SideFlag::WorktreeMissing));
}

#[test]
fn confirmed_cleanup_deletes_existing_unmerged_branch() {
    let mut context = context_with_cleanable_task();
    let task = task_mut(&mut context);
    task.git_status.as_mut().unwrap().merged = false;
    task.add_side_flag(SideFlag::NeedsInput);

    let plan = clean_task_plan(&context, "web/fix-login").unwrap();

    assert_eq!(plan.commands, cleanup_commands(true));
}

#[test]
fn sweep_cleanup_plans_only_safe_candidates() {
    let context = context_with_cleanable_task();
    let mut expected = cleanup_commands(false);
    expected.push(trash_sweep_command());

    assert_eq!(sweep_cleanup_candidates(&context), vec!["web/fix-login"]);
    assert_eq!(sweep_cleanup_plan(&context).commands, expected);
}

#[test]
fn sweep_cleanup_ignores_removed_tasks() {
    let mut context = context_with_cleanable_task();
    context
        .registry
        .update_lifecycle(&TaskId::new("task-1"), LifecycleStatus::Removed)
        .unwrap();

    assert_eq!(
        sweep_cleanup_plan(&context).commands,
        vec![trash_sweep_command()]
    );
    assert!(sweep_cleanup_candidates(&context).is_empty());
}

#[rstest]
#[case::missing_trunk_tmux_status(
    OpenMode::SwitchClient,
    |task: &mut Task| {
        task.add_side_flag(SideFlag::TmuxMissing);
        task.tmux_status = Some(tmux_status(false));
        task.git_status = Some(git_status(false));
    }
)]
#[case::missing_task_window_flag(OpenMode::Attach, |task: &mut Task| {
    task.add_side_flag(SideFlag::TaskWindowMissing);
})]
#[case::missing_tmux_status(OpenMode::Attach, |task: &mut Task| {
    task.tmux_status = Some(tmux_status(false));
})]
#[case::missing_task_window_status(OpenMode::Attach, |task: &mut Task| {
    task.tmux_status = Some(tmux_status(true));
    task.task_window_status = Some(window_status(false, "/tmp/worktrees/web-fix-login", true));
})]
#[case::task_window_wrong_path(OpenMode::Attach, |task: &mut Task| {
    task.tmux_status = Some(tmux_status(true));
    task.task_window_status = Some(window_status(true, "/tmp/other", false));
})]
#[case::missing_worktree_and_tmux_flags(OpenMode::Attach, |task: &mut Task| {
    task.add_side_flag(SideFlag::TmuxMissing);
    task.add_side_flag(SideFlag::WorktreeMissing);
})]
#[case::missing_git_worktree(OpenMode::Attach, |task: &mut Task| {
    task.add_side_flag(SideFlag::TmuxMissing);
    task.git_status = Some(GitStatus {
        worktree_exists: false,
        ..git_status(false)
    });
})]
#[case::missing_git_branch(OpenMode::Attach, |task: &mut Task| {
    task.add_side_flag(SideFlag::TmuxMissing);
    task.git_status = Some(GitStatus {
        branch_exists: false,
        ..git_status(false)
    });
})]
fn open_task_plan_blocks_missing_substrate(#[case] mode: OpenMode, #[case] arrange: fn(&mut Task)) {
    let mut context = context_with_tasks();
    let task = task_mut(&mut context);
    task.remove_side_flag(SideFlag::NeedsInput);
    arrange(task);

    let plan = open_task_plan(&context, "web/fix-login", mode).unwrap();

    assert_eq!(plan.title, "open task: web/fix-login");
    assert!(plan.commands.is_empty());
    assert_eq!(plan.blocked_reasons, vec!["task has missing substrate"]);
}

#[test]
fn mark_task_opened_reports_missing_task() {
    let mut context = context_with_tasks();

    let result = mark_task_opened(&mut context, "web/missing");

    assert!(matches!(result, Err(CommandError::TaskNotFound(handle)) if handle == "web/missing"));
}

#[test]
fn command_result_markers_update_visible_task_state() {
    let mut context = context_with_test_command();
    {
        let task = task_mut(&mut context);
        task.lifecycle_status = LifecycleStatus::Active;
        task.add_side_flag(SideFlag::TestsFailed);
    }

    mark_task_check_started(&mut context, "web/fix-login").unwrap();
    let task = task_of(&context);
    assert!(!task.has_side_flag(SideFlag::TestsFailed));
    assert!(task
        .live_status
        .as_ref()
        .is_some_and(|status| status.kind == LiveStatusKind::TestsRunning));

    mark_task_check_succeeded(&mut context, "web/fix-login").unwrap();
    let task = task_of(&context);
    assert_eq!(task.lifecycle_status, LifecycleStatus::Reviewable);
    assert!(task.live_status.is_none());

    mark_task_check_failed(&mut context, "web/fix-login").unwrap();
    let task = task_of(&context);
    assert!(task.has_side_flag(SideFlag::TestsFailed));
    assert!(task.live_status.as_ref().is_some_and(|status| {
        status.kind == LiveStatusKind::CiFailed && status.summary == "check failed"
    }));
}

#[test]
fn check_success_preserves_unrelated_live_status() {
    let mut context = context_with_tasks();
    let task = task_mut(&mut context);
    task.live_status = Some(LiveObservation::new(
        LiveStatusKind::CommandFailed,
        "agent failed",
    ));

    mark_task_check_succeeded(&mut context, "web/fix-login").unwrap();

    let task = task_of(&context);
    assert!(task.live_status.as_ref().is_some_and(|status| {
        status.kind == LiveStatusKind::CommandFailed && status.summary == "agent failed"
    }));
}

#[test]
fn merge_and_trunk_result_markers_update_recovery_state() {
    let mut context = context_with_tasks();

    mark_task_merge_failed(&mut context, "web/fix-login", true).unwrap();
    let task = task_of(&context);
    assert!(task.has_side_flag(SideFlag::Conflicted));
    assert!(task.live_status.as_ref().is_some_and(|status| {
        status.kind == LiveStatusKind::MergeConflict && status.summary == "merge failed"
    }));

    let task = task_mut(&mut context);
    task.live_status = Some(LiveObservation::new(
        LiveStatusKind::TmuxMissing,
        "tmux session missing",
    ));

    mark_task_window_repaired(&mut context, "web/fix-login").unwrap();

    let task = task_of(&context);
    assert!(task
        .tmux_status
        .as_ref()
        .is_some_and(|status| status.exists && status.session_name == "ajax-web-fix-login"));
    assert!(task.task_window_status.as_ref().is_some_and(|status| {
        status.exists
            && status.window_name == "task"
            && status.points_at_expected_path
            && status.current_path == task.worktree_path
    }));
    assert!(task.live_status.is_none());
}

#[test]
fn force_remove_marks_task_removed_and_records_recovery_event() {
    let mut context = context_with_tasks();
    task_mut(&mut context).add_side_flag(SideFlag::Stale);

    mark_task_force_removed(&mut context, "web/fix-login").unwrap();

    let task = task_of(&context);
    assert_eq!(task.lifecycle_status, LifecycleStatus::Removed);
    assert!(!task.has_side_flag(SideFlag::Stale));
    assert!(context
        .registry
        .events_for_task(&TaskId::new("task-1"))
        .iter()
        .any(|event| event.message == "lifecycle changed to Removed"));
}

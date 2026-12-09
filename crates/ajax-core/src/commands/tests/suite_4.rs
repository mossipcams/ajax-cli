use super::super::*;
use super::*;
use crate::models::TaskOperationKind;

const REPO: &str = "/Users/matt/projects/web";
const MERGE_DIRTY: &str = "merge requires clean worktree evidence";
const MERGE_BRANCH_MISSING: &str = "task branch is missing";

const GIT_SH_TMUX: &[&str] = &["git", "sh", "tmux"];
const GIT_SH: &[&str] = &["git", "sh"];
const SH_TMUX: &[&str] = &["sh", "tmux"];
const GIT_TMUX: &[&str] = &["git", "tmux"];

fn git_status(merged: bool) -> GitStatus {
    let context = context_with_cleanable_task();
    let task_id = TaskId::new("task-1");
    let task = context.registry.get_task(&task_id).unwrap();
    let mut status = task.git_status.clone().unwrap();
    status.merged = merged;
    status
}

fn git_status_with(fault: fn(&mut GitStatus)) -> GitStatus {
    let mut status = git_status(false);
    fault(&mut status);
    status
}

fn branch_missing(status: &mut GitStatus) {
    status.branch_exists = false;
    status.current_branch = None;
}

fn task_mut(context: &mut CommandContext<InMemoryRegistry>) -> &mut Task {
    let id = TaskId::new("task-1");
    context.registry.get_task_mut(&id).unwrap()
}

fn git_command(args: &[&str]) -> CommandSpec {
    let mut command = CommandSpec::new("git", ["-C", REPO]);
    command.args.extend(args.iter().map(|arg| arg.to_string()));
    command
}

fn cleanup_commands(force: bool) -> Vec<CommandSpec> {
    let mut remove = vec!["worktree", "remove"];
    if force {
        remove.push("--force");
    }
    remove.push("/tmp/worktrees/web-fix-login");
    vec![
        git_command(&remove),
        GitAdapter::new("git").delete_branch_substrate(REPO, "ajax/fix-login", force),
        CommandSpec::new("tmux", ["kill-session", "-t", "=ajax-web-fix-login"]),
    ]
}

fn drop_observation_commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("tmux", ["list-sessions", "-F", "#{session_name}"])
            .with_timeout(std::time::Duration::from_secs(8)),
        git_command(&["worktree", "list", "--porcelain"]),
        git_command(&["branch", "--format=%(refname:short)"]),
        git_command(&["branch", "-r", "--format=%(refname:short)"]),
    ]
}

fn active_task_for_remove(context: &mut CommandContext<InMemoryRegistry>) -> &mut Task {
    let task = task_mut(context);
    task.remove_side_flag(SideFlag::NeedsInput);
    task.lifecycle_status = LifecycleStatus::Active;
    task.git_status = Some(git_status(false));
    task.tmux_status = Some(TmuxStatus::present(task.tmux_session.clone()));
    let (window, path) = (task.task_window.clone(), task.worktree_path.clone());
    task.task_window_status = Some(TaskWindowStatus::present(window, path));
    task
}

fn drop_observation(tmux_session: ResourceState, worktree: ResourceState) -> DropObservation {
    DropObservation {
        agent: ResourceState::Present,
        tmux_session,
        worktree,
        branch: ResourceState::Present,
    }
}

fn observe_drop_resources_from_outputs(
    stale_tmux_cache: bool,
    outputs: [&str; 4],
) -> (DropObservation, (bool, bool, bool)) {
    let mut context = context_with_cleanable_task();
    let task_id = TaskId::new("task-1");
    if stale_tmux_cache {
        let stale = TmuxStatus {
            exists: false,
            session_name: "ajax-web-fix-login".to_string(),
        };
        context
            .registry
            .update_tmux_status(&task_id, Some(stale))
            .unwrap();
    }
    let task = context.registry.get_task(&task_id).unwrap().clone();
    let mut runner = QueuedRunner::new(outputs.map(|text| output(0, text)).to_vec());

    let observation = observe_drop_resources(&mut context, &task, &mut runner).unwrap();

    assert_eq!(runner.commands, drop_observation_commands());
    let task = context.registry.get_task(&task_id).unwrap();
    let tmux = task.tmux_status.as_ref().unwrap();
    let git = task.git_status.as_ref().unwrap();
    let persisted = (tmux.exists, git.worktree_exists, git.branch_exists);
    (observation, persisted)
}

#[test]
fn mark_task_check_failed_records_ci_failed_attention() {
    let mut context = context_with_tasks();
    mark_task_check_failed(&mut context, "web/fix-login").unwrap();
    let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
    assert!(task.has_side_flag(SideFlag::TestsFailed));
    assert!(task.live_status.as_ref().is_some_and(|status| {
        status.kind == LiveStatusKind::CiFailed && status.summary == "check failed"
    }));
}

#[rstest]
#[case(true, true, LiveStatusKind::MergeConflict)]
#[case(false, false, LiveStatusKind::CommandFailed)]
fn mark_task_merge_failed_records_conflict_or_command_failure_attention(
    #[case] conflicted: bool,
    #[case] expected_conflicted_flag: bool,
    #[case] expected_kind: LiveStatusKind,
) {
    let mut context = context_with_tasks();
    mark_task_merge_failed(&mut context, "web/fix-login", conflicted).unwrap();
    let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
    assert_eq!(
        task.has_side_flag(SideFlag::Conflicted),
        expected_conflicted_flag
    );
    assert!(task.live_status.as_ref().is_some_and(|status| {
        status.kind == expected_kind && status.summary == "merge failed"
    }));
}

#[test]
fn mark_task_merged_clears_conflicted_merge_failure_attention() {
    let mut context = context_with_tasks();
    let task = task_mut(&mut context);
    task.lifecycle_status = LifecycleStatus::Mergeable;
    task.add_side_flag(SideFlag::Conflicted);
    task.live_status = Some(LiveObservation::new(
        LiveStatusKind::MergeConflict,
        "merge failed",
    ));

    mark_task_merged(&mut context, "web/fix-login").unwrap();

    let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
    assert!(!task.has_side_flag(SideFlag::Conflicted));
    assert!(task.live_status.is_none());
}

#[rstest]
#[case(Some(git_status_with(|status| status.dirty = true)), None, MERGE_DIRTY)]
#[case(Some(git_status_with(|status| status.conflicted = true)), None, MERGE_DIRTY)]
#[case(Some(git_status_with(|status| status.untracked_files = 1)), None, MERGE_DIRTY)]
#[case(Some(git_status_with(branch_missing)), None, MERGE_BRANCH_MISSING)]
#[case(None, Some(SideFlag::Dirty), MERGE_DIRTY)]
#[case(None, Some(SideFlag::Conflicted), MERGE_DIRTY)]
#[case(None, Some(SideFlag::BranchMissing), MERGE_BRANCH_MISSING)]
fn merge_task_plan_blocks_risky_or_missing_branch_evidence(
    #[case] status: Option<GitStatus>,
    #[case] side_flag: Option<SideFlag>,
    #[case] expected_reason: &str,
) {
    let mut context = context_with_tasks();
    let task = task_mut(&mut context);
    task.remove_side_flag(SideFlag::NeedsInput);
    task.git_status = status;
    if let Some(side_flag) = side_flag {
        task.add_side_flag(side_flag);
    }

    let plan = merge_task_plan(&context, "web/fix-login").unwrap();

    assert!(plan.commands.is_empty());
    assert_eq!(plan.blocked_reasons, vec![expected_reason]);
}

#[rstest]
#[case(None, Some(cleanup_commands(false)), false)]
#[case(Some(SideFlag::Dirty), None, true)]
#[case(Some(SideFlag::Conflicted), None, true)]
fn clean_task_plan_reports_confirmation_and_native_cleanup(
    #[case] flag: Option<SideFlag>,
    #[case] expected_commands: Option<Vec<CommandSpec>>,
    #[case] requires_confirmation: bool,
) {
    let mut context = context_with_cleanable_task();
    let task = task_mut(&mut context);
    match flag {
        Some(SideFlag::Dirty) => task.git_status.as_mut().unwrap().dirty = true,
        Some(SideFlag::Conflicted) => task.git_status.as_mut().unwrap().conflicted = true,
        _ => {}
    }
    if let Some(flag) = flag {
        task.add_side_flag(flag);
    }

    let plan = clean_task_plan(&context, "web/fix-login").unwrap();

    assert_eq!(plan.requires_confirmation, requires_confirmation);
    assert!(plan.blocked_reasons.is_empty());
    match expected_commands {
        Some(commands) => assert_eq!(plan.commands, commands),
        None => assert!(!plan.commands.is_empty()),
    }
}

#[test]
fn clean_task_plan_blocks_non_cleanup_lifecycle() {
    let mut context = context_with_cleanable_task();
    task_mut(&mut context).lifecycle_status = LifecycleStatus::Active;

    let plan = clean_task_plan(&context, "web/fix-login").unwrap();

    assert!(plan.commands.is_empty());
    assert_eq!(
        plan.blocked_reasons,
        vec!["clean requires merged or cleanable lifecycle"]
    );
}

#[rstest]
#[case(|task: &mut Task| task.git_status.as_mut().unwrap().merged = true)]
#[case(|task: &mut Task| task.lifecycle_status = LifecycleStatus::Cleanable)]
fn remove_task_plan_force_removes_active_task_resources(#[case] arrange: fn(&mut Task)) {
    let mut context = context_with_tasks();
    arrange(active_task_for_remove(&mut context));

    let plan = remove_task_plan(&context, "web/fix-login").unwrap();

    assert!(plan.requires_confirmation);
    assert!(plan.blocked_reasons.is_empty());
    assert_eq!(plan.commands, cleanup_commands(true));
}

#[rstest]
#[case(|_: &mut Task| {}, GIT_SH_TMUX)]
#[case(|task: &mut Task| task.tmux_status.as_mut().unwrap().exists = false, GIT_SH)]
#[case(|task: &mut Task| task.git_status.as_mut().unwrap().worktree_exists = false, SH_TMUX)]
#[case(|task: &mut Task| task.git_status.as_mut().unwrap().branch_exists = false, GIT_TMUX)]
#[case(|task: &mut Task| {
    let window = task.task_window_status.as_mut().unwrap();
    window.exists = false;
    window.points_at_expected_path = false;
}, GIT_SH_TMUX)]
fn remove_task_plan_keeps_removing_remaining_resources_for_invalid_tasks(
    #[case] arrange: fn(&mut Task),
    #[case] expected_programs: &[&str],
) {
    let mut context = context_with_tasks();
    arrange(active_task_for_remove(&mut context));

    let plan = remove_task_plan(&context, "web/fix-login").unwrap();

    assert!(plan.requires_confirmation);
    assert!(plan.blocked_reasons.is_empty());
    let programs = plan.commands.iter().map(|command| command.program.as_str());
    assert_eq!(programs.collect::<Vec<_>>(), expected_programs);
}

#[rstest]
#[case(
    drop_observation(ResourceState::Absent, ResourceState::Unknown),
    vec![
        DropOp::EnsureAgentStopped,
        DropOp::EnsureWorktreeAbsent,
        DropOp::EnsureBranchAbsent,
    ],
)]
#[case(
    drop_observation(ResourceState::Present, ResourceState::Present),
    vec![
        DropOp::EnsureAgentStopped,
        DropOp::EnsureWorktreeAbsent,
        DropOp::EnsureBranchAbsent,
        DropOp::EnsureTmuxSessionAbsent,
    ],
)]
fn drop_plan_from_observation_resumes_from_live_state_and_tears_down_git_before_tmux(
    #[case] observation: DropObservation,
    #[case] expected_ops: Vec<DropOp>,
) {
    assert_eq!(plan_drop_from_observation(&observation), expected_ops);
}

#[test]
fn drop_plan_from_observation_for_task_skips_receipted_steps() {
    let observation = DropObservation {
        agent: ResourceState::Absent,
        ..drop_observation(ResourceState::Present, ResourceState::Present)
    };
    let receipt = |step: &str, target: &str| {
        StepReceipt::succeeded(
            TaskId::new("web/fix-login"),
            TaskOperationKind::Drop,
            step,
            target,
            "{}",
        )
    };
    let receipts = vec![
        receipt("worktree_absent", "/repo/web__worktrees/ajax-fix-login"),
        receipt("branch_absent", "ajax/fix-login"),
    ];

    let ops = plan_drop_from_observation_for_task(&observation, &receipts);

    assert_eq!(ops, vec![DropOp::EnsureTmuxSessionAbsent]);
}

#[test]
fn observe_drop_resources_prefers_live_tmux_and_git_state_over_registry_cache() {
    let (observation, persisted) = observe_drop_resources_from_outputs(
        true,
        [
            "ajax-web-fix-login\n",
            "worktree /Users/matt/projects/web\nHEAD 1111111\nbranch refs/heads/main\n\n",
            "main\najax/fix-login\n",
            "origin/main\norigin/ajax/fix-login\n",
        ],
    );

    assert_eq!(observation.tmux_session, ResourceState::Present);
    assert_eq!(observation.worktree, ResourceState::Absent);
    assert_eq!(observation.branch, ResourceState::Present);
    assert_eq!(persisted, (true, false, true));
}

#[test]
fn observe_drop_resources_marks_worktree_present_when_path_matches_even_if_branch_differs() {
    let (observation, persisted) = observe_drop_resources_from_outputs(
        false,
        [
            "ajax-web-fix-login\n",
            "worktree /tmp/worktrees/web-fix-login\nHEAD 1111111\nbranch refs/heads/docs/other\n\n",
            "main\najax/fix-login\n",
            "origin/main\n",
        ],
    );

    assert_eq!(observation.tmux_session, ResourceState::Present);
    assert_eq!(observation.worktree, ResourceState::Present);
    assert_eq!(observation.branch, ResourceState::Present);
    assert_eq!(persisted, (true, true, true));
}

#[test]
fn observe_drop_resources_marks_branch_present_when_only_remote_exists() {
    let (observation, persisted) = observe_drop_resources_from_outputs(
        false,
        [
            "\n",
            "worktree /Users/matt/projects/web\nHEAD 1111111\nbranch refs/heads/main\n\n",
            "main\n",
            "origin/main\norigin/ajax/fix-login\n",
        ],
    );

    assert_eq!(observation.tmux_session, ResourceState::Absent);
    assert_eq!(observation.worktree, ResourceState::Absent);
    assert_eq!(observation.branch, ResourceState::Present);
    assert_eq!(persisted, (false, false, true));
}

#[test]
fn teardown_step_result_ignores_unrelated_resource_commands_and_bare_session_names() {
    let unrelated_commands = [
        CommandSpec::new("tmux", ["kill-session", "-t", "=other-session"]),
        CommandSpec::new("tmux", ["kill-session", "-t", "ajax-web-fix-login"]),
        git_command(&["worktree", "remove", "/tmp/worktrees/other-task"]),
        git_command(&["branch", "-d", "ajax/other-task"]),
        git_command(&["remove", "/tmp/worktrees/web-fix-login"]),
        git_command(&["worktree", "prune", "/tmp/worktrees/web-fix-login"]),
        git_command(&["worktree", "-d", "ajax/fix-login"]),
        git_command(&["branch", "--list", "ajax/fix-login"]),
    ];

    for command in unrelated_commands {
        let mut context = context_with_cleanable_task();
        let changed =
            mark_task_cleanup_step_completed(&mut context, "web/fix-login", &command).unwrap();

        let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
        let tmux = task.tmux_status.as_ref().unwrap();
        let git = task.git_status.as_ref().unwrap();
        assert!(!changed);
        assert!(tmux.exists);
        assert!(git.worktree_exists && git.branch_exists);
        assert!(!task.has_side_flag(SideFlag::WorktreeMissing));
        assert!(!task.has_side_flag(SideFlag::BranchMissing));
    }
}

#[test]
fn teardown_step_result_records_matching_tmux_cleanup() {
    let mut context = context_with_cleanable_task();
    let task = task_mut(&mut context);
    task.add_side_flag(SideFlag::TmuxMissing);
    task.add_side_flag(SideFlag::TaskWindowMissing);
    let command = CommandSpec::new("tmux", ["kill-session", "-t", "=ajax-web-fix-login"]);

    let changed =
        mark_task_cleanup_step_completed(&mut context, "web/fix-login", &command).unwrap();

    let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
    let tmux = task.tmux_status.as_ref().unwrap();
    let window = task.task_window_status.as_ref().unwrap();
    assert!(changed);
    assert!(!tmux.exists);
    assert_eq!(tmux.session_name, "ajax-web-fix-login");
    assert!(!window.exists);
    assert_eq!(window.window_name, "task");
    assert!(!window.points_at_expected_path);
    assert_eq!(window.current_path, task.worktree_path);
    assert!(task.has_side_flag(SideFlag::TmuxMissing));
    assert!(task.has_side_flag(SideFlag::TaskWindowMissing));
}

#[test]
fn cleanup_and_remove_plans_are_distinct() {
    let mut context = context_with_cleanable_task();
    context
        .registry
        .get_task_mut(&TaskId::new("task-1"))
        .unwrap()
        .tmux_status = Some(TmuxStatus {
        exists: true,
        session_name: "ajax-web-fix-login".to_string(),
    });

    let cleanup = clean_task_plan(&context, "web/fix-login").unwrap();
    let remove = remove_task_plan(&context, "web/fix-login").unwrap();

    assert!(!cleanup.requires_confirmation);
    assert!(remove.requires_confirmation);
    assert_ne!(cleanup.commands, remove.commands);
    assert!(remove.commands.iter().any(|command| {
        command.program == "git"
            && command.args.iter().any(|arg| arg == "--force")
            && command.args.iter().any(|arg| arg == "worktree")
    }));
    assert!(remove.commands.iter().any(|command| {
        command.program == "sh" && command.args.get(2) == Some(&"ajax-delete-branch".to_string())
    }));
}

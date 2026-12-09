use super::super::*;
use super::*;
use crate::output::{DoctorCheck, DoctorResponse};

fn new_task_request(repo: &str, title: &str, agent: &str) -> NewTaskRequest {
    NewTaskRequest {
        repo: repo.to_string(),
        title: title.to_string(),
        agent: agent.to_string(),
        skip_interactive_agent: false,
        model: None,
    }
}

fn command_line(command: &CommandSpec) -> String {
    let state = (command.mode, &command.cwd, command.timeout);
    let args = command.args.join(" | ");
    format!("{state:?} {} {args}", command.program)
}

fn command_lines(commands: &[CommandSpec]) -> String {
    let lines: Vec<String> = commands.iter().map(command_line).collect();
    lines.join("\n")
}

fn plan_command(plan: &CommandPlan, predicate: fn(&CommandSpec) -> bool) -> &CommandSpec {
    plan.commands
        .iter()
        .find(|command| predicate(command))
        .expect("planned command")
}

fn repo_context(repo: &str, path: &str) -> CommandContext<InMemoryRegistry> {
    let config = Config {
        repos: vec![ManagedRepo::new(repo, path, "main")],
        ..Config::default()
    };
    CommandContext::new(config, InMemoryRegistry::default())
}

fn doctor_check<'a>(doctor: &'a DoctorResponse, name: &str) -> &'a DoctorCheck {
    doctor
        .checks
        .iter()
        .find(|check| check.name == name)
        .expect("doctor check")
}

fn missing_worktree_status() -> GitStatus {
    GitStatus {
        worktree_exists: false,
        branch_exists: true,
        current_branch: None,
        dirty: false,
        ahead: 0,
        behind: 0,
        merged: false,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: Some("abc123".to_string()),
    }
}

fn other_branch_substrate() -> (CommandContext<InMemoryRegistry>, QueuedRunner) {
    let mut context = context_with_tasks();
    context
        .registry
        .update_git_status(&TaskId::new("task-1"), missing_worktree_status())
        .unwrap();
    let runner = QueuedRunner::new(vec![
        output(
            0,
            "worktree /tmp/worktrees/web-fix-login\nHEAD 1111111\nbranch refs/heads/dependabot/pip/minor\n\n",
        ),
        output(0, "main\najax/fix-login\n"),
    ]);
    (context, runner)
}

fn complete_step(
    context: &mut CommandContext<InMemoryRegistry>,
    task_id: &TaskId,
    step: StartProvisioningStep,
) -> Task {
    mark_new_task_provisioning_step_completed(context, task_id, step).unwrap();
    context.registry.get_task(task_id).unwrap().clone()
}

#[test]
fn doctor_reports_repo_config_problems() {
    let config = Config {
        repos: vec![
            ManagedRepo::new("web", "/repos/web", "main"),
            ManagedRepo::new("web", "/missing/web-copy", "main"),
            ManagedRepo::new("api", "/missing/api", "main"),
        ],
        test_commands: vec![TestCommand::new("web", "cargo test")],
        ..Config::default()
    };
    let context = CommandContext::new(config, InMemoryRegistry::default());
    let environment = DoctorEnvironment::from_available_tools(["git", "tmux", "codex"])
        .with_existing_paths(["/repos/web"]);

    let doctor = doctor_with_environment(&context, &environment);

    let repo_names = doctor_check(&doctor, "config:repo-names");
    assert_eq!(
        (repo_names.ok, repo_names.message.as_str()),
        (false, "duplicate repo name: web")
    );
    assert!(!doctor_check(&doctor, "repo:api:path").ok);
    let test_command = doctor_check(&doctor, "repo:api:test-command");
    assert_eq!(
        (test_command.ok, test_command.message.as_str()),
        (false, "no test command configured")
    );
}

#[test]
fn refresh_git_substrate_evidence_updates_stale_missing_worktree_and_branch() {
    let path = "/Users/matt/projects/web";
    let mut context = context_with_tasks();
    let task_id = TaskId::new("task-1");
    let mut stale = missing_worktree_status();
    stale.worktree_exists = true;
    stale.current_branch = Some("ajax/fix-login".to_string());
    context.registry.update_git_status(&task_id, stale).unwrap();
    let mut runner = QueuedRunner::new(vec![
        output(
            0,
            "worktree /Users/matt/projects/web\nHEAD 1111111\nbranch refs/heads/main\n\n",
        ),
        output(0, "main\najax/other\n"),
    ]);

    let changed = refresh_git_substrate_evidence(&mut context, &mut runner).unwrap();

    let expected = format!(
        "(Capture, None, None) git -C | {path} | worktree | list | --porcelain\n\
         (Capture, None, None) git -C | {path} | branch | --format=%(refname:short)"
    );
    assert!(changed);
    assert_eq!(command_lines(&runner.commands), expected);
    let task = context.registry.get_task(&task_id).unwrap();
    let git_status = task.git_status.as_ref().unwrap();
    assert!(!git_status.worktree_exists);
    assert!(!git_status.branch_exists);
    assert_eq!(git_status.current_branch, None);
    assert!(!git_status.dirty);
    assert_eq!(git_status.untracked_files, 0);
    assert_eq!(git_status.unpushed_commits, 0);
    assert!(task.has_side_flag(SideFlag::WorktreeMissing));
    assert!(task.has_side_flag(SideFlag::BranchMissing));
}

#[test]
fn other_branch_at_expected_path_counts_as_present_and_skips_worktree_add() {
    let (mut context, mut runner) = other_branch_substrate();

    let changed = refresh_git_substrate_evidence(&mut context, &mut runner).unwrap();

    let task = context.registry.get_task(&TaskId::new("task-1")).unwrap();
    let git_status = task.git_status.as_ref().unwrap();
    assert!(changed);
    assert!(git_status.worktree_exists);
    assert!(git_status.branch_exists);
    assert_eq!(
        git_status.current_branch.as_deref(),
        Some("dependabot/pip/minor")
    );
    assert!(!task.has_side_flag(SideFlag::WorktreeMissing));
    assert!(!task.has_side_flag(SideFlag::BranchMissing));

    let plan = task_window_repair_plan(&context, "web/fix-login").unwrap();

    assert!(!plan
        .blocked_reasons
        .iter()
        .any(|reason| reason.contains("occupied")));
    assert!(!plan.commands.iter().any(is_git_worktree_add_command));
}

#[test]
fn refresh_git_substrate_evidence_ignores_empty_worktree_listing() {
    let mut context = context_with_tasks();
    let task_id = TaskId::new("task-1");
    let mut cached_status = missing_worktree_status();
    cached_status.worktree_exists = true;
    cached_status.current_branch = Some("ajax/fix-login".to_string());
    cached_status.dirty = true;
    cached_status.ahead = 2;
    cached_status.untracked_files = 1;
    cached_status.unpushed_commits = 2;
    cached_status.conflicted = true;
    context
        .registry
        .update_git_status(&task_id, cached_status.clone())
        .unwrap();
    let mut runner = QueuedRunner::new(vec![output(0, ""), output(0, "main\n")]);

    let changed = refresh_git_substrate_evidence(&mut context, &mut runner).unwrap();

    assert!(!changed);
    assert_eq!(
        context.registry.get_task(&task_id).unwrap().git_status,
        Some(cached_status)
    );
}

#[test]
fn new_task_plan_builds_native_commands_with_agent_launch() {
    let path = "/Users/matt/projects/web";
    let branch = "ajax/fix-logout";
    let worktree = "/Users/matt/projects/web__worktrees/ajax-fix-logout";
    let session = "ajax-web-fix-logout";
    let target = "=ajax-web-fix-logout:=task";
    let context = context_with_tasks();
    let plan = new_task_plan(&context, new_task_request("web", "fix logout", "codex")).unwrap();
    let script = format!(
        concat!(
            "if [ -f package.json ] && [ -f .husky/pre-commit ]; then npm exec --yes husky; fi; ",
            "ajax-cli __agent-runtime --task-id web/fix-logout --state-root ",
            ".cache/ajax/agent-runtime -- codex --cd {worktree}"
        ),
        worktree = worktree
    );
    let expected = format!(
        "(Capture, None, Some(60s)) git -C | {path} | fetch | origin | main\n\
         (Capture, None, None) git -C | {path} | worktree | add | -b | {branch} | {worktree} | \
         origin/main\n\
         (Capture, None, None) tmux new-session | -d | -s | {session} | -n | task | -c | {worktree}\n\
         (Capture, None, None) tmux send-keys | -t | {target} | {script} | Enter"
    );

    assert_eq!(plan.title, "create task: fix logout");
    assert!(!plan.requires_confirmation);
    assert_eq!(command_lines(&plan.commands), expected);
}

#[test]
fn new_task_plan_rejects_unknown_repo() {
    let context = context_with_tasks();

    let error =
        new_task_plan(&context, new_task_request("missing", "fix login", "codex")).unwrap_err();

    assert_eq!(error, CommandError::RepoNotFound("missing".to_string()));
}

#[test]
fn new_task_plan_allows_reusing_removed_task_handle() {
    let mut context = context_with_tasks();
    context
        .registry
        .get_task_mut(&TaskId::new("task-1"))
        .unwrap()
        .lifecycle_status = LifecycleStatus::Removed;
    let plan = new_task_plan(&context, new_task_request("web", "Fix login!", "codex")).unwrap();

    let removed_worktree = plan_command(&plan, is_git_worktree_add_command);
    let removed_session = plan_command(&plan, is_task_window_new_session_command);
    assert_eq!(removed_worktree.args[5], "ajax/fix-login");
    assert_eq!(removed_session.args[3], "ajax-web-fix-login");
}

#[test]
fn new_task_plan_quotes_worktree_path_with_space_in_agent_launch() {
    let path = "/Users/matt/projects/web app";
    let worktree = "/Users/matt/projects/web app__worktrees/ajax-fix-login";
    let context = repo_context("web", path);
    let plan = new_task_plan(&context, new_task_request("web", "fix login", "codex")).unwrap();
    let worktree_add = plan_command(&plan, is_git_worktree_add_command);
    let send_keys = plan_command(&plan, is_agent_send_keys_command);

    assert_eq!(plan.commands.len(), 4);
    assert_eq!(worktree_add.args[1], path);
    assert_eq!(worktree_add.args[5], "ajax/fix-login");
    assert_eq!(worktree_add.args[6], worktree);
    assert_eq!(plan.commands[2].args[3], "ajax-web-fix-login");
    assert_eq!(plan.commands[2].args[7], worktree);
    assert_eq!(send_keys.args[2], "=ajax-web-fix-login:=task");
    assert!(send_keys.args[3].ends_with(&format!("--cd '{worktree}'")));
}

#[rstest]
#[case("Fix login!", "codex", "fix-login", AgentClient::Codex)]
#[case("!!!", "claude", "task", AgentClient::Claude)]
fn task_from_new_request_creates_provisional_record_with_slugified_handle(
    #[case] title: &str,
    #[case] agent: &str,
    #[case] handle: &str,
    #[case] selected_agent: AgentClient,
) {
    let context = repo_context("web", "/Users/matt/projects/web");

    let task = task_from_new_request(&context, &new_task_request("web", title, agent)).unwrap();
    let worktree = format!("/Users/matt/projects/web__worktrees/ajax-{handle}");

    assert_eq!(task.id.as_str(), format!("web/{handle}"));
    assert_eq!(task.handle, handle);
    assert_eq!(task.branch, format!("ajax/{handle}"));
    assert_eq!(task.tmux_session, format!("ajax-web-{handle}"));
    assert_eq!(task.worktree_path.to_string_lossy(), worktree);
    assert_eq!(task.lifecycle_status, LifecycleStatus::Provisioning);
    assert_eq!(task.selected_agent, selected_agent);
}

#[test]
fn record_new_task_adds_provisional_task_to_registry() {
    let mut context = context_with_tasks();

    let task =
        record_new_task(&mut context, &new_task_request("api", "Add cache", "codex")).unwrap();
    let tasks = context.registry.list_tasks();

    assert_eq!(task.qualified_handle(), "api/add-cache");
    assert!(tasks
        .iter()
        .any(|task| task.qualified_handle() == "api/add-cache"));
}

#[test]
fn record_new_task_reuses_removed_task_handle() {
    let mut context = repo_context("web", "/Users/matt/projects/web");
    let request = new_task_request("web", "Fix login!", "codex");
    let mut removed = task_from_new_request(&context, &request).unwrap();
    removed.lifecycle_status = LifecycleStatus::Removed;
    context.registry.create_task(removed).unwrap();

    let task = record_new_task(&mut context, &request).unwrap();
    let tasks = context.registry.list_tasks();

    assert_eq!(task.qualified_handle(), "web/fix-login");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].lifecycle_status, LifecycleStatus::Provisioning);
}

#[test]
fn new_task_provisioning_state_updates_live_in_core() {
    let worktree = "/Users/matt/projects/web__worktrees/ajax-fix-login";
    let mut context = repo_context("web", "/Users/matt/projects/web");
    let request = new_task_request("web", "Fix login", "codex");
    let task_id = record_new_task(&mut context, &request).unwrap().id;
    let created = StartProvisioningStep::WorktreeCreated;
    let session_created = StartProvisioningStep::TaskSessionCreated;
    let command_sent = StartProvisioningStep::AgentCommandSent;

    let task = complete_step(&mut context, &task_id, created);
    let git_status = task.git_status.as_ref().unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::Provisioning);
    assert!(git_status.worktree_exists && git_status.branch_exists);
    assert!(!task.has_side_flag(SideFlag::WorktreeMissing));
    assert!(!task.has_side_flag(SideFlag::BranchMissing));
    let task = complete_step(&mut context, &task_id, session_created);
    assert_eq!(
        task.tmux_status,
        Some(TmuxStatus::present("ajax-web-fix-login"))
    );
    assert_eq!(
        task.task_window_status,
        Some(TaskWindowStatus::present("task", worktree))
    );
    assert!(!task.has_side_flag(SideFlag::TmuxMissing));
    assert!(!task.has_side_flag(SideFlag::TaskWindowMissing));
    let task = complete_step(&mut context, &task_id, command_sent);
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
    assert_eq!(task.agent_attempts.len(), 1);
    assert_eq!(task.agent_attempts[0].agent, AgentClient::Codex);
    assert_eq!(task.agent_attempts[0].launch_target, worktree);
    assert!(task.has_side_flag(SideFlag::AgentRunning));

    let mut failing_context = repo_context("web", "/Users/matt/projects/web");
    let failing_task = record_new_task(&mut failing_context, &request).unwrap();
    mark_new_task_provisioning_failed(&mut failing_context, &failing_task.id).unwrap();
    let failing_task = failing_context.registry.get_task(&failing_task.id).unwrap();
    assert_eq!(failing_task.lifecycle_status, LifecycleStatus::Error);
    assert!(failing_task.has_side_flag(SideFlag::NeedsInput));
}

#[rstest]
#[case(OpenMode::Attach, "attach-session")]
#[case(OpenMode::SwitchClient, "switch-client")]
fn open_task_plan_targets_task_directly(#[case] mode: OpenMode, #[case] verb: &str) {
    let context = context_with_tasks();

    let plan = open_task_plan(&context, "web/fix-login", mode).unwrap();
    let expected = format!(
        "(Capture, None, None) tmux select-window | -t | =ajax-web-fix-login:=task\n\
         (InheritStdio, None, None) tmux {verb} | -t | =ajax-web-fix-login"
    );

    assert_eq!(command_lines(&plan.commands), expected);
}

#[test]
fn new_task_plan_slugifies_title_into_branch_session_and_handle() {
    let context = context_with_tasks();

    let plan = new_task_plan(
        &context,
        NewTaskRequest {
            repo: "api".to_string(),
            title: "Ship oauth v2!".to_string(),
            agent: "codex".to_string(),
            skip_interactive_agent: false,
            model: None,
        },
    )
    .unwrap();
    assert_eq!(plan.title, "create task: Ship oauth v2!");
    let worktree_command = plan
        .commands
        .iter()
        .find(|command| is_git_worktree_add_command(command))
        .expect("worktree add command");
    let send_keys = plan
        .commands
        .iter()
        .find(|command| is_agent_send_keys_command(command))
        .expect("agent send-keys command");
    assert_eq!(plan.commands.len(), 4);
    assert_eq!(worktree_command.args[5], "ajax/ship-oauth-v2");
    assert_eq!(
        worktree_command.args[6],
        "/Users/matt/projects/api__worktrees/ajax-ship-oauth-v2"
    );
    assert_eq!(plan.commands[2].args[3], "ajax-api-ship-oauth-v2");
    assert_eq!(send_keys.args[2], "=ajax-api-ship-oauth-v2:=task");
    let launch_words = shell_words(&send_keys.args[3]);
    assert_eq!(
        &launch_words[launch_words.len() - 3..],
        &[
            "codex".to_string(),
            "--cd".to_string(),
            "/Users/matt/projects/api__worktrees/ajax-ship-oauth-v2".to_string(),
        ]
    );
}

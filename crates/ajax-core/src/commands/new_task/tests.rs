use super::{
    is_agent_send_keys_command, is_create_task_branch_command, is_git_worktree_add_command,
    is_router_symlinks_seed_command, is_task_window_new_session_command,
    mark_new_task_provisioning_step_completed, new_task_plan, new_task_plan_with_observation,
    record_new_task, router_symlinks_seed_command, start_provisioning_step_for_command,
    task_from_new_request, NewTaskRequest, StartPlanObservation, StartProvisioningStep,
    DEFAULT_TASK_WINDOW_NAME,
};
use crate::{
    adapters::{
        docker_sandbox::task_key,
        sbx::{sandbox_name, task as sbx_task},
        task_sandbox, CommandOutput, CommandRunError, CommandRunner, CommandSpec, GitAdapter,
    },
    commands::{
        create_sandbox_task_folder, execute_plan, CommandContext, CommandError, CommandPlan,
    },
    config::{Config, ManagedRepo, RuntimePathRequest, WorktreePlacement},
    models::{AgentClient, AgentRuntimeStatus, LifecycleStatus, SideFlag, Task, TaskId},
    registry::{InMemoryRegistry, Registry},
};
use rstest::rstest;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

fn context_config(bootstrap: Option<&str>) -> Config {
    let mut repo = ManagedRepo::new("web", "/repo/web", "main");
    repo.bootstrap = bootstrap.map(str::to_string);
    Config {
        repos: vec![repo],
        ..Config::default()
    }
}

fn context() -> CommandContext<InMemoryRegistry> {
    CommandContext::new(context_config(None), InMemoryRegistry::default())
}

fn context_with_bootstrap(bootstrap: &str) -> CommandContext<InMemoryRegistry> {
    CommandContext::new(context_config(Some(bootstrap)), InMemoryRegistry::default())
}

fn request(agent: &str) -> NewTaskRequest {
    NewTaskRequest {
        repo: "web".to_string(),
        title: "Fix login".to_string(),
        agent: agent.to_string(),
        skip_interactive_agent: false,
        model: None,
    }
}

fn provisioned_request(agent: &str) -> NewTaskRequest {
    NewTaskRequest {
        skip_interactive_agent: true,
        ..request(agent)
    }
}

fn blocked_messages(error: CommandError) -> Vec<String> {
    let CommandError::PlanBlocked(messages) = error else {
        panic!("expected PlanBlocked, got {error:?}");
    };
    messages
}

fn worktree_add_index(plan: &CommandPlan) -> usize {
    plan.commands
        .iter()
        .position(is_git_worktree_add_command)
        .expect("worktree add command")
}

fn agent_send_keys_line(plan: &CommandPlan) -> &str {
    plan.commands
        .iter()
        .find(|command| is_agent_send_keys_command(command))
        .map(|command| command.args[3].as_str())
        .expect("expected tmux send-keys command")
}

fn expected_worktree_add() -> CommandSpec {
    GitAdapter::new("git").add_worktree(
        "/repo/web",
        "/repo/web__worktrees/ajax-fix-login",
        "ajax/fix-login",
        "origin/main",
    )
}

fn expected_create_branch() -> CommandSpec {
    GitAdapter::new("git").create_branch("/repo/web", "ajax/fix-login", "origin/main")
}

fn scratch_home(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/new-task-sandbox-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sandbox_context(bootstrap: Option<&str>) -> CommandContext<InMemoryRegistry> {
    let mut context = CommandContext::new(context_config(bootstrap), InMemoryRegistry::default());
    context.sandbox_home = Some(scratch_home("context-home"));
    context.sandbox_new_tasks = true;
    context
}

fn sandbox_integration_context(
    bootstrap: Option<&str>,
    name: &str,
) -> (CommandContext<InMemoryRegistry>, PathBuf, PathBuf) {
    let root = scratch_home(name);
    let home = scratch_home(&format!("{name}-home"));
    let repo_path = root.join("web");
    fs::create_dir_all(&repo_path).unwrap();
    let mut repo = ManagedRepo::new("web", repo_path.display().to_string(), "main");
    repo.bootstrap = bootstrap.map(str::to_string);
    let mut context = CommandContext::new(
        Config {
            repos: vec![repo],
            ..Config::default()
        },
        InMemoryRegistry::default(),
    );
    context.sandbox_home = Some(home.clone());
    context.sandbox_new_tasks = true;
    (context, home, root)
}

fn plan_command_text(plan: &CommandPlan) -> String {
    plan.commands
        .iter()
        .flat_map(|command| {
            std::iter::once(command.program.as_str()).chain(command.args.iter().map(String::as_str))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn assert_plan_has_no_setup_leaks(plan: &CommandPlan) {
    let text = plan_command_text(plan);
    assert!(
        !text.contains("husky"),
        "plan must not run husky on mac: {text}"
    );
    assert!(
        !text.contains("npm install"),
        "plan must not run bootstrap on mac: {text}"
    );
    assert!(
        !text.contains("install-symlinks"),
        "plan must not seed router symlinks in sandbox mode: {text}"
    );
}

struct FailCreateBranchRunner;

impl CommandRunner for FailCreateBranchRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        if is_create_task_branch_command(command) {
            return Err(CommandRunError::NonZeroExit {
                program: command.program.clone(),
                status_code: 1,
                stderr: "branch failed".to_string(),
                cwd: command.cwd.clone(),
            });
        }
        Ok(CommandOutput {
            status_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

#[rstest]
#[case("codex")]
#[case("claude")]
#[case("cursor")]
#[case("pi")]
fn skip_interactive_acp_plan_skips_tmux_session_and_send_keys(#[case] agent: &str) {
    let plan = new_task_plan(&context(), provisioned_request(agent)).unwrap();

    assert!(
        !plan.commands.iter().any(is_task_window_new_session_command),
        "{agent} should not create tmux session when skip_interactive_agent"
    );
    assert!(
        !plan.commands.iter().any(is_agent_send_keys_command),
        "{agent} should not send keys when provisioned"
    );
}

#[test]
fn skip_interactive_agent_plan_still_sends_keys_without_acp() {
    let plan = new_task_plan(&context(), provisioned_request("aider")).unwrap();
    assert!(plan.commands.iter().any(is_agent_send_keys_command));
}

#[rstest]
#[case("codex", false, 5)]
#[case("cursor", true, 3)]
fn new_task_plan_seeds_router_links_after_worktree(
    #[case] agent: &str,
    #[case] provisioned: bool,
    #[case] expected_commands: usize,
) {
    let mut request = request(agent);
    request.skip_interactive_agent = provisioned;
    let plan = new_task_plan(
        &context_with_bootstrap("./scripts/task-bootstrap.sh"),
        request,
    )
    .unwrap();
    let seed_index = plan
        .commands
        .iter()
        .position(is_router_symlinks_seed_command)
        .expect("router seed command");
    let seed = &plan.commands[seed_index];

    assert_eq!(worktree_add_index(&plan) + 1, seed_index);
    assert_eq!(
        seed,
        &router_symlinks_seed_command("/repo/web__worktrees/ajax-fix-login")
    );
    assert_eq!(
        seed.cwd.as_ref().unwrap().display().to_string(),
        "/repo/web__worktrees/ajax-fix-login"
    );
    assert_eq!(plan.commands.len(), expected_commands);
    if provisioned {
        assert!(
            plan.commands
                .iter()
                .all(|command| command.program != "tmux"),
            "ACP skip_interactive_agent should have no tmux commands"
        );
    }
}

#[test]
fn new_task_plan_router_seed_is_not_provisioning_step() {
    let seed = router_symlinks_seed_command("/repo/web__worktrees/ajax-fix-login");
    assert_eq!(start_provisioning_step_for_command(&seed), None);
}

#[test]
fn new_task_plan_task_bootstrap_basename_match_accepts_any_path() {
    let context = context_with_bootstrap("/opt/ajax/scripts/task-bootstrap.sh");
    let plan = new_task_plan(&context, request("codex")).unwrap();

    assert!(plan.commands.iter().any(is_router_symlinks_seed_command));
}

#[rstest]
#[case(None)]
#[case(Some(120))]
fn new_task_plan_fetches_origin_before_worktree(#[case] origin_fetch_age: Option<u64>) {
    let observation = StartPlanObservation {
        origin_fetch_age: origin_fetch_age.map(Duration::from_secs),
        target_branch_exists: false,
    };
    let plan = new_task_plan_with_observation(&context(), request("codex"), &observation).unwrap();

    assert_eq!(plan.commands.len(), 4);
    assert_eq!(
        plan.commands[0],
        GitAdapter::new("git").fetch_origin_branch("/repo/web", "main")
    );
    assert_eq!(plan.commands[1], expected_worktree_add());
}

#[test]
fn new_task_plan_skips_fetch_when_origin_fetch_is_fresh() {
    let observation = StartPlanObservation {
        origin_fetch_age: Some(Duration::from_secs(30)),
        target_branch_exists: false,
    };
    let plan = new_task_plan_with_observation(&context(), request("codex"), &observation).unwrap();

    assert_eq!(plan.commands.len(), 3);
    assert_eq!(plan.commands[0], expected_worktree_add());
    assert!(plan
        .commands
        .iter()
        .all(|command| !command.args.iter().any(|arg| arg == "fetch")));
}

#[test]
fn default_new_task_plan_preserves_legacy_sibling_worktree_path() {
    let plan = new_task_plan(&context(), request("codex")).unwrap();

    let worktree_command = &plan.commands[worktree_add_index(&plan)];
    assert!(worktree_command
        .args
        .contains(&"/repo/web__worktrees/ajax-fix-login".to_string()));
}

#[test]
fn rooted_new_task_plan_and_recorded_task_use_runtime_worktree_root() {
    let runtime_paths = RuntimePathRequest::new("/Users/matt")
        .with_cli_profile("dev")
        .resolve();
    let worktree_root = match &runtime_paths.worktree_placement {
        WorktreePlacement::Root(root) => root.clone(),
        WorktreePlacement::LegacySibling => panic!("expected rooted placement"),
    };
    let context = CommandContext::with_runtime_paths(
        context_config(None),
        InMemoryRegistry::default(),
        runtime_paths,
    );
    let request = request("codex");

    let plan = new_task_plan(&context, request.clone()).unwrap();
    let task = task_from_new_request(&context, &request).unwrap();
    let worktree_command = &plan.commands[worktree_add_index(&plan)];
    let planned_worktree = worktree_command
        .args
        .iter()
        .find(|arg| arg.starts_with(worktree_root.to_str().unwrap()))
        .unwrap();

    assert!(task.worktree_path.starts_with(&worktree_root));
    assert_eq!(Path::new(planned_worktree), task.worktree_path);
    assert!(plan.commands.iter().any(|command| command
        .args
        .iter()
        .any(|arg| arg == task.worktree_path.to_str().unwrap())));
}

#[test]
fn new_task_plan_launches_codex_through_runtime_wrapper() {
    let context = CommandContext::with_runtime_paths(
        context_config(None),
        InMemoryRegistry::default(),
        RuntimePathRequest::new("/home/test").resolve(),
    );
    let plan = new_task_plan(&context, request("codex")).unwrap();

    assert_eq!(
        agent_send_keys_line(&plan),
        "if [ -f package.json ] && [ -f .husky/pre-commit ]; then npm exec --yes husky; fi; ajax-cli __agent-runtime --task-id web/fix-login --state-root /home/test/.cache/ajax/agent-runtime -- codex --cd /repo/web__worktrees/ajax-fix-login"
    );
}

#[rstest]
#[case("claude", "-- claude --dangerously-skip-permissions")]
#[case("cursor", "-- cursor agent --model cursor-grok-4.6-high")]
#[case("pi", "-- pi")]
fn new_task_plan_launches_each_agent_through_runtime_wrapper(
    #[case] agent: &str,
    #[case] expected_suffix: &str,
) {
    let plan = new_task_plan(&context(), request(agent)).unwrap();

    let launch = agent_send_keys_line(&plan);
    assert!(
        launch.contains("ajax-cli __agent-runtime --task-id web/fix-login"),
        "{agent} launch must use the runtime wrapper: {launch}"
    );
    assert!(
        launch.ends_with(expected_suffix),
        "{agent} launch must end with {expected_suffix}, got: {launch}"
    );
    assert!(
        !launch.contains("--cd"),
        "{agent} launch must omit the codex cd flag: {launch}"
    );
}

#[test]
fn new_task_plan_has_no_standalone_setup_command() {
    let plan = new_task_plan(&context(), request("codex")).unwrap();

    assert!(
        !plan.commands.iter().any(|command| command.program == "sh"),
        "expected no standalone setup command: {:?}",
        plan.commands
    );
}

#[test]
fn new_task_plan_folds_husky_into_agent_send_keys() {
    let plan = new_task_plan(&context(), request("codex")).unwrap();

    let launch = agent_send_keys_line(&plan);
    assert!(launch.contains("npm exec --yes husky"));
    assert!(launch.ends_with(
        "ajax-cli __agent-runtime --task-id web/fix-login --state-root .cache/ajax/agent-runtime -- codex --cd /repo/web__worktrees/ajax-fix-login"
    ));
}

#[test]
fn new_task_plan_chains_bootstrap_between_husky_and_agent() {
    let context = context_with_bootstrap("npm install");
    let plan = new_task_plan(&context, request("codex")).unwrap();

    let launch = agent_send_keys_line(&plan);
    assert!(launch.contains("npm exec --yes husky"));
    assert!(launch.contains("npm install && ajax-cli __agent-runtime"));
    assert!(
        !plan.commands.iter().any(|command| command.program == "sh"),
        "expected no standalone bootstrap command: {:?}",
        plan.commands
    );
}

#[rstest]
#[case("codex", true, true)]
#[case("claude", true, true)]
#[case("cursor", true, true)]
#[case("pi", true, true)]
#[case("cursor", false, false)]
#[case("aider", true, false)]
fn task_from_new_request_records_provisioning_flag(
    #[case] agent: &str,
    #[case] provisioned: bool,
    #[case] expected: bool,
) {
    let mut request = request(agent);
    request.skip_interactive_agent = provisioned;

    let task = task_from_new_request(&context(), &request).unwrap();
    assert_eq!(
        task.skip_interactive_agent(),
        expected,
        "{agent} provisioning"
    );
}

#[rstest]
#[case("codex", AgentClient::Codex)]
#[case("claude", AgentClient::Claude)]
#[case("cursor", AgentClient::Cursor)]
#[case("pi", AgentClient::Pi)]
#[case("custom-agent-cli", AgentClient::Other)]
fn task_from_new_request_classifies_selected_agent(
    #[case] agent: &str,
    #[case] expected: AgentClient,
) {
    let task = task_from_new_request(&context(), &request(agent)).unwrap();

    assert_eq!(task.selected_agent, expected, "{agent} client");
}

#[test]
fn unknown_agent_is_preserved_in_launch_command() {
    let plan = new_task_plan(&context(), request("custom-agent-cli")).unwrap();

    let launch = agent_send_keys_line(&plan);
    assert!(launch.ends_with("-- custom-agent-cli"));
}

#[test]
fn task_from_new_request_persists_none_for_auto_model() {
    let mut request = provisioned_request("cursor");
    request.model = Some("auto".to_string());

    let task = task_from_new_request(&context(), &request).unwrap();
    assert_eq!(task.session_model(), None);
}

#[test]
fn rooted_repo_dir_hash_is_stable_for_known_path() {
    let path = Path::new("/Users/matt/projects/web");
    let first = super::rooted_repo_dir("web", path);

    assert_eq!(first, "web-8ac1d219");
    assert_eq!(super::rooted_repo_dir("web", path), first);
}

#[rstest]
#[case("Fix login", "web/fix-login")]
#[case("Fix login!", "web/fix-login")]
#[case("!!!", "web/task")]
fn start_task_identity_uses_core_slug_rules(#[case] title: &str, #[case] expected: &str) {
    let first = super::start_task_identity("web", title);

    assert_eq!(first, crate::models::TaskId::new(expected));
    assert_eq!(super::start_task_identity("web", title), first);
}

#[rstest]
#[case("../escape")]
#[case("web/evil")]
#[case(r"web\evil")]
#[case("..")]
fn repo_name_cannot_escape_managed_namespace(#[case] repo: &str) {
    let request = NewTaskRequest {
        repo: repo.to_string(),
        ..request("codex")
    };

    let error = new_task_plan(&context(), request).unwrap_err();
    assert_eq!(
        blocked_messages(error),
        vec![format!("invalid repo name: {repo}")]
    );
}

#[test]
fn start_provisioning_named_steps_update_state_without_numeric_command_indexes() {
    let mut context = context();
    let request = request("codex");
    let task = record_new_task(&mut context, &request).unwrap();
    let task_id = task.id.clone();

    mark_new_task_provisioning_step_completed(
        &mut context,
        &task_id,
        StartProvisioningStep::WorktreeCreated,
    )
    .unwrap();
    let task = context.registry.get_task(&task_id).unwrap();
    let git = task.git_status.as_ref().unwrap();
    assert!(git.worktree_exists);
    assert!(git.branch_exists);
    assert_eq!(task.lifecycle_status, LifecycleStatus::Provisioning);

    mark_new_task_provisioning_step_completed(
        &mut context,
        &task_id,
        StartProvisioningStep::TaskSessionCreated,
    )
    .unwrap();
    let task = context.registry.get_task(&task_id).unwrap();
    assert!(task
        .tmux_status
        .as_ref()
        .is_some_and(|status| status.exists));
    assert!(task
        .task_window_status
        .as_ref()
        .is_some_and(|status| status.exists && status.points_at_expected_path));
    assert_eq!(task.lifecycle_status, LifecycleStatus::Provisioning);

    mark_new_task_provisioning_step_completed(
        &mut context,
        &task_id,
        StartProvisioningStep::AgentCommandSent,
    )
    .unwrap();
    let task = context.registry.get_task(&task_id).unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
    assert!(task.has_side_flag(SideFlag::AgentRunning));
    assert_eq!(task.agent_attempts.len(), 1);
    assert_eq!(task.agent_attempts[0].status, AgentRuntimeStatus::Running);
}

#[test]
fn provisioned_acp_agent_command_sent_does_not_claim_agent_working() {
    let mut context = context();
    let request = provisioned_request("cursor");
    let task = record_new_task(&mut context, &request).unwrap();
    let task_id = task.id.clone();

    mark_new_task_provisioning_step_completed(
        &mut context,
        &task_id,
        StartProvisioningStep::AgentCommandSent,
    )
    .unwrap();

    let task = context.registry.get_task(&task_id).unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
    assert!(
        !task.has_side_flag(SideFlag::AgentRunning),
        "provisioned ACP tasks must not read Agent working before the first turn (#1069)"
    );
}

fn start_collision_task(repo: &str, handle: &str, branch: &str, worktree_path: PathBuf) -> Task {
    let tmux_session = format!("ajax-{repo}-{handle}");
    Task::new(
        TaskId::new(format!("{repo}/{handle}")),
        repo.to_string(),
        handle.to_string(),
        handle.to_string(),
        branch.to_string(),
        "main".to_string(),
        worktree_path,
        tmux_session,
        DEFAULT_TASK_WINDOW_NAME.to_string(),
        AgentClient::Codex,
    )
}

#[test]
fn new_task_plan_blocks_when_worktree_path_already_exists() {
    let root = std::env::temp_dir().join(format!(
        "ajax-start-blocked-path-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let repo_path = root.join("web");
    let worktree_path = root.join("web__worktrees").join("ajax-fix-login");
    std::fs::create_dir_all(&worktree_path).unwrap();

    let context = CommandContext::new(
        Config {
            repos: vec![ManagedRepo::new(
                "web",
                repo_path.display().to_string(),
                "main",
            )],
            ..Config::default()
        },
        InMemoryRegistry::default(),
    );

    let error = new_task_plan(&context, request("codex")).unwrap_err();
    let message = blocked_messages(error).join("\n");
    assert!(
        message.contains(&worktree_path.display().to_string()),
        "expected message to mention worktree path: {message}"
    );
    assert!(message.contains("already exists"), "message: {message}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn new_task_plan_blocks_when_target_branch_already_exists() {
    let observation = StartPlanObservation {
        origin_fetch_age: None,
        target_branch_exists: true,
    };

    let error =
        new_task_plan_with_observation(&context(), request("codex"), &observation).unwrap_err();
    let message = blocked_messages(error).join("\n");
    assert!(message.contains("ajax/fix-login"), "message: {message}");
    assert!(message.contains("branch"), "message: {message}");
}

#[rstest]
#[case(
    "ajax/owasp",
    "/repo/web__worktrees/ajax-fix-login",
    "/repo/web__worktrees/ajax-fix-login"
)]
#[case("ajax/fix-login", "/repo/web__worktrees/ajax-owasp", "ajax/fix-login")]
fn new_task_plan_blocks_when_registry_claims_worktree_path_or_branch(
    #[case] branch: &str,
    #[case] worktree_path: &str,
    #[case] expected_claim: &str,
) {
    let mut context = context();
    context
        .registry
        .create_task(start_collision_task(
            "web",
            "owasp",
            branch,
            PathBuf::from(worktree_path),
        ))
        .unwrap();

    let error = new_task_plan(&context, request("codex")).unwrap_err();
    let message = blocked_messages(error).join("\n");
    assert!(
        message.contains("web/owasp"),
        "expected claiming handle: {message}"
    );
    assert!(message.contains(expected_claim), "message: {message}");
}

#[test]
fn sandbox_off_plan_is_unchanged_when_sandbox_new_tasks_is_false() {
    let legacy = new_task_plan(&context(), request("codex")).unwrap();
    let mut disabled = sandbox_context(None);
    disabled.sandbox_new_tasks = false;
    let plan = new_task_plan(&disabled, request("codex")).unwrap();
    assert_eq!(plan.commands, legacy.commands);
}

#[test]
fn sandbox_off_when_home_missing_even_if_flag_set() {
    let legacy = new_task_plan(&context(), request("codex")).unwrap();
    let mut disabled = context();
    disabled.sandbox_new_tasks = true;
    let plan = new_task_plan(&disabled, request("codex")).unwrap();
    assert_eq!(plan.commands, legacy.commands);
}

#[rstest]
#[case(None, false, 3)]
#[case(Some("npm install"), false, 3)]
#[case(None, true, 1)]
#[case(Some("npm install"), true, 1)]
fn sandbox_new_task_plan_commands(
    #[case] bootstrap: Option<&str>,
    #[case] provisioned: bool,
    #[case] expected_commands: usize,
) {
    let bootstrap_script = bootstrap.is_some().then_some("npm install");
    let context = sandbox_context(bootstrap_script);
    let mut req = request("codex");
    if provisioned {
        req = provisioned_request("codex");
    }
    let observation = StartPlanObservation {
        origin_fetch_age: Some(Duration::from_secs(30)),
        target_branch_exists: false,
    };
    let plan = new_task_plan_with_observation(&context, req, &observation).unwrap();

    assert_eq!(plan.commands.len(), expected_commands);
    assert!(plan.commands.iter().any(is_create_task_branch_command));
    assert!(!plan.commands.iter().any(is_git_worktree_add_command));
    assert!(!plan.commands.iter().any(is_router_symlinks_seed_command));
    assert_plan_has_no_setup_leaks(&plan);
    assert_eq!(plan.commands[0], expected_create_branch());
    if !provisioned {
        assert!(plan.commands.iter().any(is_task_window_new_session_command));
        let launch = agent_send_keys_line(&plan);
        assert!(!launch.contains("husky"));
        assert!(launch.starts_with("ajax-cli __agent-runtime --task-id web/fix-login"));
    }
}

#[test]
fn sandboxed_plan_uses_mac_shell_for_agent_window_and_exits_with_agent() {
    let observation = StartPlanObservation {
        origin_fetch_age: Some(Duration::from_secs(30)),
        target_branch_exists: false,
    };
    let plan =
        new_task_plan_with_observation(&sandbox_context(None), request("codex"), &observation)
            .unwrap();
    assert_eq!(plan.commands.len(), 3);
    assert_eq!(plan.commands[0], expected_create_branch());
    assert_eq!(
        plan.commands[1],
        CommandSpec::new(
            "tmux",
            [
                "new-session",
                "-d",
                "-s",
                "ajax-web-fix-login",
                "-n",
                DEFAULT_TASK_WINDOW_NAME,
                "-c",
                "/repo/web__worktrees/ajax-fix-login",
                "sh",
                "-c",
                "exec \"${SHELL:-/bin/sh}\" -l"
            ]
        )
    );
    let launch = agent_send_keys_line(&plan);
    assert!(launch.starts_with("ajax-cli __agent-runtime --task-id web/fix-login"));
    assert!(launch.ends_with("; exit"), "{launch}");
    assert!(is_task_window_new_session_command(&plan.commands[1]));
    assert!(is_agent_send_keys_command(&plan.commands[2]));
}

#[test]
fn sandbox_off_plan_has_no_mac_shell_command_or_exit_suffix() {
    let plan = new_task_plan(&context(), request("codex")).unwrap();
    let session = plan
        .commands
        .iter()
        .find(|command| is_task_window_new_session_command(command))
        .unwrap();
    assert_eq!(
        session.args,
        vec![
            "new-session",
            "-d",
            "-s",
            "ajax-web-fix-login",
            "-n",
            DEFAULT_TASK_WINDOW_NAME,
            "-c",
            "/repo/web__worktrees/ajax-fix-login"
        ]
    );
    assert!(!agent_send_keys_line(&plan).ends_with("; exit"));
}

#[test]
fn sandbox_new_task_plan_fetches_when_origin_is_stale() {
    let context = sandbox_context(None);
    let observation = StartPlanObservation {
        origin_fetch_age: None,
        target_branch_exists: false,
    };
    let plan = new_task_plan_with_observation(&context, request("codex"), &observation).unwrap();

    assert_eq!(plan.commands.len(), 4);
    assert_eq!(
        plan.commands[0],
        GitAdapter::new("git").fetch_origin_branch("/repo/web", "main")
    );
    assert_eq!(plan.commands[1], expected_create_branch());
    assert_plan_has_no_setup_leaks(&plan);
}

#[test]
fn sandbox_started_task_has_empty_folder_and_record() {
    let (mut context, home, root) =
        sandbox_integration_context(Some("npm install"), "started-record");
    let req = request("codex");
    let task = record_new_task(&mut context, &req).unwrap();
    create_sandbox_task_folder(&context, &task).unwrap();

    assert!(task.worktree_path.is_dir());
    assert_eq!(fs::read_dir(&task.worktree_path).unwrap().count(), 0);
    let record = sbx_task::load(&home, &task.worktree_path)
        .unwrap()
        .expect("sandbox record");
    assert_eq!(record.sandbox, sandbox_name(&task_key(&task.worktree_path)));
    assert_eq!(record.main_checkout, root.join("web"));
    assert_eq!(record.branch, "ajax/fix-login");
    assert_eq!(
        record.setup.as_deref(),
        Some(
            "if [ -f package.json ] && [ -f .husky/pre-commit ]; then npm exec --yes husky; fi; npm install"
        )
    );
}

#[test]
fn sandbox_start_removes_old_opt_out_marker() {
    let (mut context, home, _root) = sandbox_integration_context(None, "marker-removed");
    let req = request("codex");
    let task = record_new_task(&mut context, &req).unwrap();
    task_sandbox::set_task_sandbox_from(Some(&home), &task.worktree_path, false).unwrap();
    assert!(!task_sandbox::task_sandbox_from(Some(&home), None, &task.worktree_path).enabled);

    create_sandbox_task_folder(&context, &task).unwrap();

    assert!(task_sandbox::task_sandbox_from(Some(&home), None, &task.worktree_path).enabled);
}

#[test]
fn sandbox_failing_create_branch_leaves_no_folder_or_record() {
    let home = scratch_home("branch-failed");
    let context = CommandContext::new(context_config(None), InMemoryRegistry::default());
    let mut context = context;
    context.sandbox_home = Some(home.clone());
    context.sandbox_new_tasks = true;
    let req = request("codex");
    let task = task_from_new_request(&context, &req).unwrap();
    let worktree = task.worktree_path.clone();
    let observation = StartPlanObservation {
        origin_fetch_age: Some(Duration::from_secs(30)),
        target_branch_exists: false,
    };
    let plan = new_task_plan_with_observation(&context, req, &observation).unwrap();

    assert!(!worktree.exists());
    let error = execute_plan(&plan, true, &mut FailCreateBranchRunner).unwrap_err();
    assert!(matches!(error, CommandError::CommandRun(_)));
    assert!(!worktree.exists());
    assert_eq!(sbx_task::load(&home, &worktree).unwrap(), None);
}

#[test]
fn sandbox_failing_save_removes_folder_and_returns_error() {
    let (context, home, _root) = sandbox_integration_context(None, "save-failed");
    let blocker = home.join(".config/ajax/sbx");
    fs::create_dir_all(blocker.parent().unwrap()).unwrap();
    fs::write(&blocker, "not a directory").unwrap();

    let req = request("codex");
    let task = task_from_new_request(&context, &req).unwrap();
    let worktree = task.worktree_path.clone();

    let error = create_sandbox_task_folder(&context, &task).unwrap_err();
    let CommandError::CommandRun(CommandRunError::SpawnFailed(message)) = error else {
        panic!("expected spawn failed, got {error:?}");
    };
    assert!(
        message.contains("sandbox task could not be recorded:"),
        "{message}"
    );
    assert!(!worktree.exists());
    assert!(sbx_task::load(&home, &worktree).ok().flatten().is_none());
}

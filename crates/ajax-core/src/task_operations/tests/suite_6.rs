use super::*;
use crate::adapters::{trusted_git, CommandRunError};

fn obs() -> DropObservation {
    DropObservation {
        agent: ResourceState::Absent,
        tmux_session: ResourceState::Absent,
        worktree: ResourceState::Absent,
        branch: ResourceState::Absent,
    }
}

fn receipt_matches(key: &str, observation: &DropObservation) -> bool {
    receipt_matches_present_resource(key, observation)
}

fn assert_already_missing(command: &CommandSpec, status: i32, stderr: &str) {
    let outcome = output(status, "", stderr);
    assert!(drop_cleanup_resource_is_already_missing(command, &outcome));
}

fn assert_not_already_missing(command: &CommandSpec, status: i32, stderr: &str) {
    let outcome = output(status, "", stderr);
    assert!(!drop_cleanup_resource_is_already_missing(command, &outcome));
}

#[test]
fn drop_cleanup_resource_already_missing_per_command_and_error_text() {
    let tmux_kill = CommandSpec::new("tmux", ["kill-session", "ajax-web-fix-login"]);
    let tmux_list = CommandSpec::new("tmux", ["list-sessions"]);
    let tmux_push = CommandSpec::new("tmux", ["push", "--delete"]);
    let tmux_worktree = CommandSpec::new("tmux", ["worktree", "remove"]);
    let tmux_branch = CommandSpec::new("tmux", ["branch", "-d"]);
    let git_kill = CommandSpec::new("git", ["kill-session"]);
    let git_remove = CommandSpec::new("git", ["remove"]);
    let worktree_list = CommandSpec::new("git", ["worktree", "list"]);
    let worktree_remove = CommandSpec::new("git", ["worktree", "remove", "path"]);
    let push_delete = CommandSpec::new("git", ["push", "--delete", "origin", "ajax/fix-login"]);
    let push_plain = CommandSpec::new("git", ["push", "origin", "ajax/fix-login"]);
    let delete_flag = CommandSpec::new("git", ["--delete", "origin", "ajax/fix-login"]);
    let branch_delete = CommandSpec::new("git", ["branch", "-d", "ajax/fix-login"]);
    let branch_force = CommandSpec::new("git", ["branch", "-D", "ajax/fix-login"]);
    let branch_plain = CommandSpec::new("git", ["branch", "ajax/fix-login"]);
    let bare_delete = CommandSpec::new("git", ["-d", "ajax/fix-login"]);
    let delete_branch = CommandSpec::new("sh", ["-c", "script", "ajax-delete-branch"]);
    let delete_other = CommandSpec::new("sh", ["-c", "script", "ajax-delete-branch-other"]);
    let fast_remove = CommandSpec::new("sh", ["-c", "script", "ajax-fast-worktree-remove"]);
    assert_already_missing(&tmux_kill, 1, "can't find session: ajax-web-fix-login");
    assert_already_missing(&tmux_kill, 1, "no server running on /tmp/tmux");
    assert_already_missing(&tmux_kill, 1, "session not found");
    assert_not_already_missing(&tmux_kill, 1, "unrelated error text");
    assert_not_already_missing(&tmux_kill, 0, "can't find session");
    assert_not_already_missing(&tmux_list, 1, "can't find session");
    assert_not_already_missing(&git_kill, 1, "can't find session");
    assert_already_missing(&delete_branch, 1, "branch ajax/fix-login not found");
    assert_already_missing(&delete_branch, 1, "not a branch");
    assert_already_missing(&delete_branch, 1, "no such branch ajax/fix-login");
    assert_already_missing(&delete_branch, 1, "not a valid branch name");
    assert_already_missing(&delete_branch, 1, "remote ref does not exist");
    assert_already_missing(&delete_branch, 1, "does not exist");
    assert_already_missing(&delete_branch, 1, "matches no refs");
    assert_not_already_missing(&delete_branch, 1, "unrelated error text");
    assert_not_already_missing(&delete_other, 1, "not found");
    assert_already_missing(&push_delete, 1, "remote ref does not exist");
    assert_already_missing(&push_delete, 1, "does not exist");
    assert_already_missing(&push_delete, 1, "matches no refs");
    assert_not_already_missing(&push_delete, 1, "unrelated error text");
    assert_not_already_missing(&push_plain, 1, "matches no refs");
    assert_not_already_missing(&delete_flag, 1, "matches no refs");
    assert_not_already_missing(&tmux_push, 1, "matches no refs");
    assert_already_missing(&fast_remove, 1, "is not a working tree");
    assert_already_missing(&fast_remove, 1, "is not a worktree");
    assert_not_already_missing(&fast_remove, 1, "unrelated error text");
    assert_not_already_missing(&delete_branch, 1, "is not a working tree");
    assert_already_missing(&worktree_remove, 1, "no such file or directory");
    assert_already_missing(&worktree_remove, 1, "is not a working tree");
    assert_already_missing(&worktree_remove, 1, "is not a worktree");
    assert_already_missing(&worktree_remove, 1, "does not exist");
    assert_not_already_missing(&worktree_remove, 1, "unrelated error text");
    assert_not_already_missing(&worktree_list, 1, "no such file or directory");
    assert_not_already_missing(&git_remove, 1, "no such file or directory");
    assert_not_already_missing(&tmux_worktree, 1, "no such file or directory");
    assert_already_missing(&branch_delete, 1, "branch not found");
    assert_already_missing(&branch_delete, 1, "not a branch");
    assert_already_missing(&branch_delete, 1, "no such branch");
    assert_already_missing(&branch_delete, 1, "not a valid branch name");
    assert_already_missing(&branch_force, 1, "no such branch");
    assert_not_already_missing(&branch_delete, 1, "unrelated error text");
    assert_not_already_missing(&branch_plain, 1, "not found");
    assert_not_already_missing(&bare_delete, 1, "not found");
    assert_not_already_missing(&tmux_branch, 1, "not found");
}

#[test]
fn git_error_missing_predicates_per_pattern_and_unrelated_text() {
    let worktree: fn(&str) -> bool = git_error_says_worktree_missing;
    let branch: fn(&str) -> bool = git_error_says_branch_missing;
    let remote: fn(&str) -> bool = git_error_says_remote_branch_missing;
    let cases = [
        (worktree, "no such file or directory", true),
        (worktree, "is not a working tree", true),
        (worktree, "is not a worktree", true),
        (worktree, "does not exist", true),
        (worktree, "unrelated error text", false),
        (branch, "not found", true),
        (branch, "not a branch", true),
        (branch, "no such branch", true),
        (branch, "not a valid branch name", true),
        (branch, "unrelated error text", false),
        (remote, "remote ref does not exist", true),
        (remote, "does not exist", true),
        (remote, "matches no refs", true),
        (remote, "unrelated error text", false),
    ];
    for (predicate, text, expected) in cases {
        assert_eq!(predicate(text), expected, "{text:?}");
    }
}

#[test]
fn receipt_matches_present_resource_reflects_observation_state() {
    let mut observation = obs();
    assert!(!receipt_matches("worktree_absent", &observation));
    observation.worktree = ResourceState::Present;
    assert!(receipt_matches("worktree_absent", &observation));
    observation = obs();
    observation.branch = ResourceState::Present;
    assert!(receipt_matches("branch_absent", &observation));
    observation = obs();
    observation.tmux_session = ResourceState::Present;
    assert!(receipt_matches("tmux_session_absent", &observation));
    observation.agent = ResourceState::Present;
    assert!(receipt_matches("agent_stopped", &observation));
    observation.tmux_session = ResourceState::Absent;
    assert!(!receipt_matches("tmux_session_absent", &observation));
    assert!(!receipt_matches("unknown_step_key", &observation));
}

struct HomeGuard(Option<std::ffi::OsString>);

impl Drop for HomeGuard {
    fn drop(&mut self) {
        match &self.0 {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }
    }
}

fn temp_root(label: &str) -> std::path::PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    let stamp = format!("{}-{unique}", std::process::id());
    let root = std::env::temp_dir().join(format!("drop-{label}-{stamp}"));
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn context_with_task(
    repo: &std::path::Path,
    worktree: &std::path::Path,
) -> CommandContext<InMemoryRegistry> {
    let mut context = CommandContext::new(
        Config {
            repos: vec![ManagedRepo::new("web", repo.display().to_string(), "main")],
            ..Config::default()
        },
        InMemoryRegistry::default(),
    );
    let task = Task::new(
        TaskId::new("web/fix-login"),
        "web",
        "fix-login",
        "Fix login",
        "ajax/fix-login",
        "main",
        worktree.display().to_string(),
        "ajax-web-fix-login",
        "task",
        AgentClient::Codex,
    );
    context.registry.create_task(task).unwrap();
    context
}

struct WorktreeDropRunner {
    worktree_list_calls_left: usize,
    failure_stderr: Option<String>,
    failure_stdout: Option<String>,
    worktree_path: std::path::PathBuf,
}

impl WorktreeDropRunner {
    fn new(worktree_path: std::path::PathBuf, worktree_list_calls_left: usize) -> Self {
        Self {
            worktree_list_calls_left,
            failure_stderr: None,
            failure_stdout: None,
            worktree_path,
        }
    }
}

impl CommandRunner for WorktreeDropRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        let args = &command.args;
        let is_worktree_list =
            args.iter().any(|arg| arg == "worktree") && args.iter().any(|arg| arg == "list");
        if is_worktree_list && self.worktree_list_calls_left > 0 {
            self.worktree_list_calls_left -= 1;
            let path = self.worktree_path.display();
            let listing =
                format!("worktree {path}\nHEAD abc123\nbranch refs/heads/ajax/fix-login\n");
            return Ok(output(0, listing, ""));
        }
        let is_fast_remove = command.program == "sh"
            && args.get(2).map(String::as_str) == Some("ajax-fast-worktree-remove");
        if is_fast_remove && (self.failure_stderr.is_some() || self.failure_stdout.is_some()) {
            let stdout = self.failure_stdout.clone().unwrap_or_default();
            let stderr = self.failure_stderr.clone().unwrap_or_default();
            return Ok(output(1, stdout, stderr));
        }
        Ok(output(0, "", ""))
    }
}

fn run_failure_flow(
    context: &mut CommandContext<InMemoryRegistry>,
    worktree: &std::path::Path,
    stderr: &str,
    stdout: &str,
) -> (CommandError, String) {
    let mut runner = WorktreeDropRunner {
        failure_stderr: Some(stderr.to_string()),
        failure_stdout: (!stdout.is_empty()).then(|| stdout.to_string()),
        ..WorktreeDropRunner::new(worktree.to_path_buf(), 1)
    };
    let operation = plan_drop_task_operation(context, "web/fix-login", &mut runner).unwrap();
    let error = execute_drop_task_operation(context, "web/fix-login", operation, true, &mut runner)
        .map(|(_, completion)| completion)
        .expect_err("drop must fail for an unrecognized worktree error");
    assert!(
        matches!(
            error,
            CommandError::CommandRun(CommandRunError::NonZeroExit { .. })
        ),
        "got {error:?}"
    );
    let task = TaskId::new("web/fix-login");
    let events = context.registry.events_for_task(&task);
    let failed_event = events
        .iter()
        .find(|event| {
            event.kind == RegistryEventKind::LifecycleChanged
                && event.message.contains("drop step failed")
        })
        .expect("a drop step failed event must be recorded")
        .message
        .clone();
    (error, failed_event)
}

fn assert_failure_text(label: &str, text: &str, marker: &str, suffix: bool) {
    let suffix_text = "(stdout; stderr was empty)";
    assert!(text.contains(marker), "{label} missing {marker}: {text}");
    assert_eq!(text.contains(suffix_text), suffix, "{label}: {text}");
}

#[test]
fn successful_worktree_drop_records_step_event_and_forgets_trusted_worktree() {
    let root = temp_root("forget");
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git_dir = repo.join(".git");
    std::fs::create_dir_all(&git_dir).unwrap();
    let worktree = root.join("worktrees").join("ajax-fix-login");
    std::fs::create_dir_all(&worktree).unwrap();
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let store = home.join(".config/ajax/trusted-worktrees");
    let trusted = trusted_git::TrustedGit {
        git_dir: git_dir.clone(),
        common_dir: git_dir.clone(),
        work_tree: worktree.clone(),
    };
    trusted_git::record(&store, &trusted).unwrap();
    assert!(trusted_git::lookup(&store, &worktree).is_some());
    let _home = HomeGuard(std::env::var_os("HOME"));
    std::env::set_var("HOME", &home);
    let mut context = context_with_task(&repo, &worktree);
    let mut runner = WorktreeDropRunner::new(worktree.clone(), 2);
    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();
    let completion =
        execute_drop_task_operation(&mut context, "web/fix-login", operation, true, &mut runner)
            .map(|(_, completion)| completion)
            .unwrap();
    assert!(trusted_git::lookup(&store, &worktree).is_none());
    let task = TaskId::new("web/fix-login");
    let events = context.registry.events_for_task(&task);
    assert!(
        events.iter().any(|event| {
            event.kind == RegistryEventKind::SubstrateChanged
                && event.message == "drop step completed: remove worktree"
        }),
        "events: {events:?}"
    );
    assert!(
        matches!(completion, DropTaskCompletion::TeardownIncomplete { .. }),
        "events: {events:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn failure_with_both_stderr_and_stdout_records_stderr_text() {
    let root = temp_root("failure-both");
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let worktree = root.join("worktrees").join("ajax-fix-login");
    let mut context = context_with_task(&repo, &worktree);
    let (error, event) = run_failure_flow(&mut context, &worktree, "stderr text", "stdout text");
    let error_text = format!("{error:?}");
    assert_failure_text("error", &error_text, "stderr text", false);
    assert_failure_text("failed event", &event, "stderr text", false);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn failure_with_stdout_only_records_stdout_text_and_suffix() {
    let root = temp_root("failure-stdout");
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let worktree = root.join("worktrees").join("ajax-fix-login");
    let mut context = context_with_task(&repo, &worktree);
    let (error, event) = run_failure_flow(&mut context, &worktree, "", "stdout text");
    let error_text = format!("{error:?}");
    assert_failure_text("error", &error_text, "stdout text", true);
    assert_failure_text("failed event", &event, "stdout text", true);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn unrecognized_nonzero_worktree_error_fails_drop() {
    let root = temp_root("fail");
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let worktree = root.join("worktrees").join("ajax-fix-login");
    let mut context = context_with_task(&repo, &worktree);
    let mut runner = WorktreeDropRunner {
        worktree_list_calls_left: 1,
        failure_stderr: Some("boom unrecognized stderr".to_string()),
        failure_stdout: None,
        worktree_path: worktree.clone(),
    };
    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();
    let result =
        execute_drop_task_operation(&mut context, "web/fix-login", operation, true, &mut runner)
            .map(|(_, completion)| completion);
    let error = result.expect_err("drop must fail for an unrecognized worktree error");
    assert!(
        matches!(
            error,
            CommandError::CommandRun(crate::adapters::CommandRunError::NonZeroExit { .. })
        ),
        "got {error:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

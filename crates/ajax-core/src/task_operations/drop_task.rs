use crate::{
    adapters::{
        docker_sandbox, task_sandbox, trusted_git, CommandOutput, CommandRunError, CommandRunner,
        CommandSpec, GitAdapter, TmuxAdapter,
    },
    commands::{
        self, CommandContext, CommandError, CommandPlan, DropObservation, DropOp, ResourceState,
    },
    models::{StepReceipt, StepReceiptStatus, Task, TaskOperationKind},
    registry::{Registry, RegistryEventKind},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DropTaskOperationPlan {
    pub confirmation_plan: CommandPlan,
    pub observation: DropObservation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum DropExecutionDecision {
    InProcess,
    Command(CommandSpec),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DropTaskCompletion {
    Removed,
    TeardownIncomplete { failed_step: DropOp, detail: String },
}

pub fn plan_drop_task_operation<R: Registry>(
    context: &mut CommandContext<R>,
    qualified_handle: &str,
    runner: &mut impl crate::adapters::CommandRunner,
) -> Result<DropTaskOperationPlan, CommandError> {
    let confirmation_plan = plan_drop_confirmation(context, qualified_handle)?;
    let task = task(context, qualified_handle)?.clone();
    let observation = if confirmation_plan.blocked_reasons.is_empty() {
        commands::observe_drop_resources(context, &task, runner)?
    } else {
        unknown_observation()
    };

    Ok(DropTaskOperationPlan {
        confirmation_plan,
        observation,
    })
}

pub fn plan_drop_confirmation<R: Registry>(
    context: &CommandContext<R>,
    qualified_handle: &str,
) -> Result<CommandPlan, CommandError> {
    let clean_plan = commands::clean_task_plan(context, qualified_handle)?;
    if clean_plan.blocked_reasons.is_empty() {
        return Ok(clean_plan);
    }
    commands::remove_task_plan(context, qualified_handle)
}

pub fn complete_drop_task_operation<R: Registry>(
    context: &mut CommandContext<R>,
    qualified_handle: &str,
    final_observation: &DropObservation,
) -> Result<DropTaskCompletion, CommandError> {
    let final_task = task(context, qualified_handle)?;
    let mut final_observation = final_observation.clone();
    if context.task_worktree_is_preserved_checkout(final_task) {
        final_observation.worktree = ResourceState::Absent;
        final_observation.branch = ResourceState::Absent;
    }

    let Some(incomplete_step) = commands::plan_drop_from_observation(&final_observation)
        .into_iter()
        .next()
    else {
        context
            .registry
            .delete_task(&final_task.id.clone())
            .map_err(CommandError::Registry)?;
        return Ok(DropTaskCompletion::Removed);
    };

    commands::mark_task_removing(context, qualified_handle)?;
    let detail = commands::format_drop_remaining_resources_detail(&final_observation);
    commands::mark_task_teardown_incomplete(
        context,
        qualified_handle,
        incomplete_step,
        &final_observation,
        Some(&detail),
    )?;
    Ok(DropTaskCompletion::TeardownIncomplete {
        failed_step: incomplete_step,
        detail,
    })
}

pub fn execute_drop_task_operation<R: Registry>(
    context: &mut CommandContext<R>,
    qualified_handle: &str,
    operation: DropTaskOperationPlan,
    confirmed: bool,
    runner: &mut impl CommandRunner,
) -> Result<(Vec<CommandOutput>, DropTaskCompletion), CommandError> {
    if !operation.confirmation_plan.blocked_reasons.is_empty() {
        return Err(CommandError::PlanBlocked(
            operation.confirmation_plan.blocked_reasons,
        ));
    }
    if operation.confirmation_plan.requires_confirmation && !confirmed {
        return Err(CommandError::ConfirmationRequired);
    }

    let task_snapshot = task(context, qualified_handle)?.clone();
    let preserve_main_checkout = match context.task_only_drop_verification(&task_snapshot)? {
        Some(verification) => {
            let output = runner
                .run(&verification)
                .map_err(CommandError::CommandRun)?;
            if output.status_code != 0 {
                return Err(CommandError::CommandRun(CommandRunError::NonZeroExit {
                    program: verification.program.clone(),
                    status_code: output.status_code,
                    stderr: output.stderr,
                    cwd: verification.cwd.clone(),
                }));
            }
            true
        }
        None => false,
    };
    if !preserve_main_checkout {
        super::drop_sandbox::remove_task_sandbox(
            context.sandbox_home.as_deref(),
            &task_snapshot.worktree_path,
            runner,
        )?;
    }
    commands::mark_task_removing(context, qualified_handle)?;
    record_observed_absent_drop_receipts(context, qualified_handle, &operation.observation)?;
    let mut outputs = Vec::new();
    let drop_ops = planned_drop_ops(context, qualified_handle, &operation.observation)?;

    for op in drop_ops {
        if preserve_main_checkout
            && matches!(
                op,
                DropOp::EnsureWorktreeAbsent | DropOp::EnsureBranchAbsent
            )
        {
            continue;
        }
        let mut status = StepReceiptStatus::Succeeded;
        match drop_op_execution_decision(context, qualified_handle, op, true)? {
            DropExecutionDecision::InProcess => {
                commands::mark_drop_agent_stopped(context, qualified_handle)?;
            }
            DropExecutionDecision::Command(command) => {
                let output = runner.run(&command).map_err(CommandError::CommandRun)?;
                let already_missing = drop_cleanup_resource_is_already_missing(&command, &output);
                if output.status_code != 0 && !already_missing {
                    let failure_text =
                        if output.stderr.trim().is_empty() && !output.stdout.trim().is_empty() {
                            format!("{} (stdout; stderr was empty)", output.stdout.trim_end())
                        } else {
                            output.stderr.clone()
                        };
                    let failure_detail = format!(
                        "{} exited with status {}: {failure_text}",
                        command.program, output.status_code
                    );
                    record_drop_step_failed_event(context, qualified_handle, op, &failure_detail)?;
                    let drop_error = CommandError::CommandRun(CommandRunError::NonZeroExit {
                        program: command.program.clone(),
                        status_code: output.status_code,
                        stderr: format!(
                            "drop step failed: {}: {failure_text}",
                            commands::drop_op_label(op)
                        ),
                        cwd: command.cwd.clone(),
                    });
                    mark_observed_drop_failure(
                        context,
                        qualified_handle,
                        op,
                        Some(&failure_detail),
                        runner,
                    )?;
                    return Err(drop_error);
                }
                outputs.push(output);
                if matches!(op, DropOp::EnsureWorktreeAbsent) {
                    forget_trusted_worktree(context, qualified_handle);
                }
                commands::mark_task_cleanup_step_completed(context, qualified_handle, &command)?;
                if already_missing {
                    status = StepReceiptStatus::SkippedObserved;
                }
            }
        }
        record_drop_step_event(context, qualified_handle, op)?;
        record_drop_step_receipt(context, qualified_handle, op, status)?;
    }

    if preserve_main_checkout {
        let final_task = task(context, qualified_handle)?.clone();
        if let Some(task) = context.registry.get_task_mut(&final_task.id) {
            if let Some(git_status) = task.git_status.as_mut() {
                git_status.worktree_exists = false;
                git_status.branch_exists = false;
            }
        } else {
            return Err(CommandError::TaskNotFound(qualified_handle.to_string()));
        }
    } else {
        remove_sandbox_task_resources(context, qualified_handle);
    }
    let final_task = task(context, qualified_handle)?.clone();
    let final_observation = commands::observe_drop_resources(context, &final_task, runner)?;
    let completion = complete_drop_task_operation(context, qualified_handle, &final_observation)?;

    Ok((outputs, completion))
}

pub(super) fn drop_op_execution_decision<R: Registry>(
    context: &CommandContext<R>,
    qualified_handle: &str,
    op: DropOp,
    force: bool,
) -> Result<DropExecutionDecision, CommandError> {
    Ok(match op {
        DropOp::EnsureAgentStopped => DropExecutionDecision::InProcess,
        DropOp::EnsureTmuxSessionAbsent
        | DropOp::EnsureWorktreeAbsent
        | DropOp::EnsureBranchAbsent => {
            DropExecutionDecision::Command(drop_op_command(context, qualified_handle, op, force)?)
        }
    })
}

fn forget_trusted_worktree<R: Registry>(context: &CommandContext<R>, qualified_handle: &str) {
    let Some(store) = trusted_git::default_store() else {
        return;
    };
    if let Ok(task) = task(context, qualified_handle) {
        let _ = trusted_git::forget(&store, &task.worktree_path);
    }
}

#[cfg(test)]
thread_local! {
    static TEST_SANDBOX_REMOVALS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn remove_sandbox_task_resources<R: Registry>(context: &CommandContext<R>, qualified_handle: &str) {
    if let Ok(task) = task(context, qualified_handle) {
        let key = docker_sandbox::task_key(&task.worktree_path);
        #[cfg(test)]
        TEST_SANDBOX_REMOVALS.with(|recorded| recorded.borrow_mut().push(key.clone()));
        docker_sandbox::remove_task_resources(&key);
        task_sandbox::remove_task_sandbox_marker(&task.worktree_path);
    }
}

fn unknown_observation() -> DropObservation {
    DropObservation {
        agent: ResourceState::Unknown,
        tmux_session: ResourceState::Unknown,
        worktree: ResourceState::Unknown,
        branch: ResourceState::Unknown,
    }
}

fn task<'a, R: Registry>(
    context: &'a CommandContext<R>,
    qualified_handle: &str,
) -> Result<&'a Task, CommandError> {
    context
        .registry
        .list_tasks()
        .into_iter()
        .find(|task| task.qualified_handle() == qualified_handle)
        .ok_or_else(|| CommandError::TaskNotFound(qualified_handle.to_string()))
}

fn drop_op_command<R: Registry>(
    context: &CommandContext<R>,
    qualified_handle: &str,
    op: DropOp,
    force: bool,
) -> Result<CommandSpec, CommandError> {
    let task = task(context, qualified_handle)?;
    let repo_path = context
        .config
        .repos
        .iter()
        .find(|repo| repo.name == task.repo)
        .map(|repo| repo.path.display().to_string())
        .ok_or_else(|| CommandError::RepoNotFound(task.repo.clone()))?;
    let git = GitAdapter::new("git");
    let tmux = TmuxAdapter::new("tmux");
    let command = match op {
        DropOp::EnsureTmuxSessionAbsent => tmux.kill_session(&task.tmux_session),
        DropOp::EnsureWorktreeAbsent if force => {
            context.ensure_task_worktree_removable(task)?;
            fast_remove_worktree(&repo_path, task)?
        }
        DropOp::EnsureWorktreeAbsent => {
            context.ensure_task_worktree_removable(task)?;
            git.remove_worktree(&repo_path, &task.worktree_path.display().to_string())
        }
        DropOp::EnsureBranchAbsent => git.delete_branch_substrate(&repo_path, &task.branch, force),
        DropOp::EnsureAgentStopped => {
            return Err(CommandError::PlanBlocked(vec![format!(
                "drop op {op:?} does not have an external command"
            )]));
        }
    };
    Ok(command)
}

fn fast_remove_worktree(repo_path: &str, task: &Task) -> Result<CommandSpec, CommandError> {
    let worktree_path = task.worktree_path.display().to_string();
    let trash_path = fast_remove_trash_path(task)?;
    Ok(CommandSpec::new(
        "sh",
        [
            "-c",
            "mkdir -p \"$(dirname \"$3\")\" && { [ ! -e \"$2\" ] || mv \"$2\" \"$3\"; } && { git -C \"$1\" worktree prune || git -C \"$1\" worktree remove --force \"$2\"; } && { rm -rf \"$3\" >/dev/null 2>&1 & }",
            "ajax-fast-worktree-remove",
            repo_path,
            &worktree_path,
            &trash_path,
        ],
    ))
}

fn fast_remove_trash_path(task: &Task) -> Result<String, CommandError> {
    let parent = task
        .worktree_path
        .parent()
        .ok_or_else(|| CommandError::TaskNotFound(task.qualified_handle()))?;
    let nanos = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .map_err(|error| CommandError::CommandRun(CommandRunError::SpawnFailed(error.to_string())))?
        .as_nanos();
    Ok(parent
        .join(".ajax-trash")
        .join(format!("{}-{nanos}", task.handle))
        .display()
        .to_string())
}

fn record_drop_step_event<R: Registry>(
    context: &mut CommandContext<R>,
    qualified_handle: &str,
    op: DropOp,
) -> Result<(), CommandError> {
    let task_id = task(context, qualified_handle)?.id.clone();
    context
        .registry
        .record_event(
            task_id,
            RegistryEventKind::SubstrateChanged,
            format!("drop step completed: {}", commands::drop_op_label(op)),
        )
        .map_err(CommandError::Registry)
}

fn record_drop_step_failed_event<R: Registry>(
    context: &mut CommandContext<R>,
    qualified_handle: &str,
    op: DropOp,
    detail: &str,
) -> Result<(), CommandError> {
    let task_id = task(context, qualified_handle)?.id.clone();
    context
        .registry
        .record_event(
            task_id,
            RegistryEventKind::LifecycleChanged,
            format!(
                "drop step failed: {}: {detail}",
                commands::drop_op_label(op)
            ),
        )
        .map_err(CommandError::Registry)
}

fn record_observed_absent_drop_receipts<R: Registry>(
    context: &mut CommandContext<R>,
    qualified_handle: &str,
    observation: &DropObservation,
) -> Result<(), CommandError> {
    for op in commands::DROP_TEARDOWN_ORDER {
        if op.records_observed_absent_receipt()
            && op.observed_state(observation) == ResourceState::Absent
        {
            record_drop_step_receipt(
                context,
                qualified_handle,
                op,
                StepReceiptStatus::SkippedObserved,
            )?;
        }
    }

    Ok(())
}

fn record_drop_step_receipt<R: Registry>(
    context: &mut CommandContext<R>,
    qualified_handle: &str,
    op: DropOp,
    status: StepReceiptStatus,
) -> Result<(), CommandError> {
    let task = task(context, qualified_handle)?.clone();
    context
        .registry
        .record_step_receipt(drop_step_receipt(&task, op, status))
        .map_err(CommandError::Registry)
}

fn drop_step_receipt(task: &Task, op: DropOp, status: StepReceiptStatus) -> StepReceipt {
    let step_key = op.step_key();

    StepReceipt::new(
        task.id.clone(),
        TaskOperationKind::Drop,
        step_key,
        op.receipt_target(task),
        status,
        serde_json::json!({
            "source": "command_result",
            "step": step_key,
        })
        .to_string(),
    )
}

fn planned_drop_ops<R: Registry>(
    context: &CommandContext<R>,
    qualified_handle: &str,
    observation: &DropObservation,
) -> Result<Vec<DropOp>, CommandError> {
    let task = task(context, qualified_handle)?;
    let mut receipts = context
        .registry
        .step_receipts_for_task(&task.id)
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    if let Some(failed_step_key) = task.metadata.get("drop_failed_step_key") {
        receipts.retain(|receipt| {
            receipt.step_key != *failed_step_key
                || !receipt_matches_present_resource(receipt.step_key.as_str(), observation)
        });
    }
    Ok(commands::plan_drop_from_observation_for_task(
        observation,
        &receipts,
    ))
}

pub(super) fn receipt_matches_present_resource(
    step_key: &str,
    observation: &DropObservation,
) -> bool {
    commands::DROP_TEARDOWN_ORDER
        .into_iter()
        .find(|op| op.step_key() == step_key)
        .is_some_and(|op| op.observed_state(observation) == ResourceState::Present)
}

fn mark_observed_drop_failure<R: Registry>(
    context: &mut CommandContext<R>,
    qualified_handle: &str,
    failed_step: DropOp,
    failure_detail: Option<&str>,
    runner: &mut impl CommandRunner,
) -> Result<(), CommandError> {
    let task = task(context, qualified_handle)?.clone();
    let observation =
        commands::observe_drop_resources(context, &task, runner).unwrap_or(unknown_observation());
    commands::mark_task_teardown_incomplete(
        context,
        qualified_handle,
        failed_step,
        &observation,
        failure_detail,
    )
}

pub(super) fn drop_cleanup_resource_is_already_missing(
    command: &CommandSpec,
    output: &CommandOutput,
) -> bool {
    if output.status_code == 0 {
        return false;
    }

    let stderr = output.stderr.to_ascii_lowercase();
    if command.program == "tmux"
        && command
            .args
            .first()
            .is_some_and(|arg| arg == "kill-session")
    {
        return stderr.contains("can't find session")
            || stderr.contains("no server running")
            || stderr.contains("session not found");
    }

    if commands::is_delete_branch_substrate_command(command) {
        return git_error_says_branch_missing(&stderr)
            || git_error_says_remote_branch_missing(&stderr);
    }

    if command.program == "git"
        && command.args.iter().any(|arg| arg == "push")
        && command.args.iter().any(|arg| arg == "--delete")
    {
        return git_error_says_remote_branch_missing(&stderr);
    }

    if commands::is_fast_worktree_remove_command(command) {
        return stderr.contains("is not a working tree") || stderr.contains("is not a worktree");
    }

    if command.program == "git"
        && command.args.iter().any(|arg| arg == "worktree")
        && command.args.iter().any(|arg| arg == "remove")
    {
        return git_error_says_worktree_missing(&stderr);
    }

    command.program == "git"
        && command.args.iter().any(|arg| arg == "branch")
        && (command.args.iter().any(|arg| arg == "-d")
            || command.args.iter().any(|arg| arg == "-D"))
        && git_error_says_branch_missing(&stderr)
}

pub(super) fn git_error_says_worktree_missing(stderr: &str) -> bool {
    stderr.contains("no such file or directory")
        || stderr.contains("is not a working tree")
        || stderr.contains("is not a worktree")
        || stderr.contains("does not exist")
}

pub(super) fn git_error_says_branch_missing(stderr: &str) -> bool {
    stderr.contains("not found")
        || stderr.contains("not a branch")
        || stderr.contains("no such branch")
        || stderr.contains("not a valid branch name")
}

pub(super) fn git_error_says_remote_branch_missing(stderr: &str) -> bool {
    stderr.contains("remote ref does not exist")
        || stderr.contains("does not exist")
        || stderr.contains("matches no refs")
}

#[cfg(test)]
mod worktree_guard_tests {
    use super::*;
    use crate::config::{Config, ManagedRepo};
    use crate::models::{AgentClient, TaskId};
    use crate::registry::InMemoryRegistry;

    struct RecordingDropRunner {
        commands: Vec<CommandSpec>,
        worktree_list_output: String,
    }

    impl CommandRunner for RecordingDropRunner {
        fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
            self.commands.push(command.clone());
            let is_worktree_list = command.args.iter().any(|arg| arg == "worktree")
                && command.args.iter().any(|arg| arg == "list");
            Ok(CommandOutput {
                status_code: 0,
                stdout: if is_worktree_list {
                    self.worktree_list_output.clone()
                } else {
                    String::new()
                },
                stderr: String::new(),
            })
        }
    }

    #[test]
    fn force_drop_refuses_worktree_path_equal_to_repo_root() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time before epoch")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("ajax-drop-guard-{}-{nanos}", std::process::id()));
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();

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
            repo.display().to_string(),
            "ajax-web-fix-login",
            "task",
            AgentClient::Codex,
        );
        context.registry.create_task(task).unwrap();

        let mut runner = RecordingDropRunner {
            commands: Vec::new(),
            worktree_list_output: format!(
                "worktree {}\nHEAD abc123\nbranch refs/heads/ajax/fix-login\n",
                repo.display()
            ),
        };

        let result = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner);
        let error = result.expect_err("plan must be blocked for a non-worktree path");
        assert!(
            matches!(error, CommandError::PlanBlocked(_)),
            "expected PlanBlocked, got {error:?}"
        );

        let commands = std::mem::take(&mut runner.commands);
        assert!(
            !commands.iter().any(|command| command.program == "sh"),
            "no sh/mv trash command may run, got {:?}",
            commands
                .iter()
                .filter(|command| command.program == "sh")
                .collect::<Vec<_>>()
        );
        assert!(
            !commands.iter().any(|command| {
                command.program == "git"
                    && command.args.iter().any(|arg| arg == "worktree")
                    && (command.args.iter().any(|arg| arg == "remove")
                        || command.args.iter().any(|arg| arg == "--force")
                        || command.args.iter().any(|arg| arg == "prune"))
            }),
            "no git worktree remove/prune/--force command may run, got {:?}",
            commands
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn drop_requests_sandbox_removal_when_worktree_already_absent() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time before epoch")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("ajax-drop-sandbox-{}-{nanos}", std::process::id()));
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();

        let mut context = CommandContext::new(
            Config {
                repos: vec![ManagedRepo::new("web", repo.display().to_string(), "main")],
                ..Config::default()
            },
            InMemoryRegistry::default(),
        );
        let worktree_path = root.join("worktrees").join("ajax-fix-login");
        let task = Task::new(
            TaskId::new("web/fix-login"),
            "web",
            "fix-login",
            "Fix login",
            "ajax/fix-login",
            "main",
            worktree_path.display().to_string(),
            "ajax-web-fix-login",
            "task",
            AgentClient::Codex,
        );
        context.registry.create_task(task).unwrap();

        let mut runner = RecordingDropRunner {
            commands: Vec::new(),
            worktree_list_output: format!(
                "worktree {}\nHEAD abc123\nbranch refs/heads/main\n",
                repo.display()
            ),
        };

        let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner)
            .expect("plan must succeed for an observed-absent worktree");
        let (_, completion) = execute_drop_task_operation(
            &mut context,
            "web/fix-login",
            operation,
            true,
            &mut runner,
        )
        .expect("drop must complete when all resources are absent");

        assert!(matches!(completion, DropTaskCompletion::Removed));

        let commands = std::mem::take(&mut runner.commands);
        assert!(
            !commands.iter().any(|command| {
                command.program == "git"
                    && command.args.iter().any(|arg| arg == "worktree")
                    && (command.args.iter().any(|arg| arg == "remove")
                        || command.args.iter().any(|arg| arg == "--force")
                        || command.args.iter().any(|arg| arg == "prune"))
            }),
            "EnsureWorktreeAbsent must not run for an observed-absent worktree, got {:?}",
            commands
        );

        let expected_key = docker_sandbox::task_key(&worktree_path);
        let removals = TEST_SANDBOX_REMOVALS.with(|recorded| recorded.borrow().clone());
        assert_eq!(
            removals.iter().filter(|key| **key == expected_key).count(),
            1,
            "sandbox task resources must be removed exactly once, got {removals:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
pub(super) mod drop_sandbox_harness {
    use super::super::drop_sandbox::{reset_test_sbx_path_asked, set_test_sbx_path_override};
    use crate::adapters::{CommandOutput, CommandRunError, CommandRunner, CommandSpec};
    use crate::config::SandboxConfig;
    use crate::{
        adapters::sbx::task::SbxTask,
        commands::CommandContext,
        config::{Config, ManagedRepo},
        models::{AgentClient, GitStatus, LifecycleStatus, Task},
        registry::{InMemoryRegistry, Registry},
    };
    use std::collections::{HashMap, VecDeque};
    use std::fs;
    use std::path::{Path, PathBuf};

    pub const FAKE_SBX: &str = "/fake/bin/sbx";
    pub const DIRTY_INSPECT: &str = "dirty\tlocal.txt\nend\n";
    pub const CLEAN_INSPECT: &str = "end\n";

    pub fn ok(stdout: &str) -> CommandOutput {
        CommandOutput {
            status_code: 0,
            stdout: stdout.to_string(),
            stderr: String::new(),
        }
    }

    pub fn scratch_dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/task-operations-sbx-drop-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub fn sbx_record(sandbox: &str) -> SbxTask {
        SbxTask {
            sandbox: sandbox.to_string(),
            main_checkout: PathBuf::from("/repo/web"),
            branch: "ajax/fix-login".to_string(),
            resources: SandboxConfig {
                cpus: 2,
                memory: "4g".to_string(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        }
    }

    pub fn cleanable(
        id: &str,
        handle: &str,
        title: &str,
        branch: &str,
        worktree: PathBuf,
        tmux: &str,
    ) -> Task {
        let mut t = Task::new(
            crate::models::TaskId::new(id),
            "web",
            handle,
            title,
            branch,
            "main",
            worktree.display().to_string(),
            tmux,
            "task",
            AgentClient::Codex,
        );
        t.lifecycle_status = LifecycleStatus::Cleanable;
        t.git_status = Some(GitStatus {
            worktree_exists: true,
            branch_exists: true,
            current_branch: Some(branch.to_string()),
            dirty: false,
            ahead: 0,
            behind: 0,
            merged: true,
            untracked_files: 0,
            unpushed_commits: 0,
            conflicted: false,
            last_commit: None,
        });
        t
    }

    pub fn context(home: PathBuf, worktree: PathBuf) -> CommandContext<InMemoryRegistry> {
        let mut ctx = CommandContext::new(
            Config {
                repos: vec![ManagedRepo::new("web", "/repo/web", "main")],
                ..Config::default()
            },
            InMemoryRegistry::default(),
        );
        ctx.sandbox_home = Some(home);
        ctx.registry
            .create_task(cleanable(
                "web/fix-login",
                "fix-login",
                "Fix login",
                "ajax/fix-login",
                worktree,
                "ajax-web-fix-login",
            ))
            .unwrap();
        ctx
    }

    pub fn present_observation() -> Vec<CommandOutput> {
        vec![
            ok("ajax-web-fix-login\n"),
            ok("worktree /repo/web__worktrees/ajax-fix-login\nbranch refs/heads/ajax/fix-login\n\n"),
            ok("ajax/fix-login\n"),
            ok("origin/ajax/fix-login\n"),
        ]
    }

    fn sandbox_argv_name(args: &[String]) -> Option<String> {
        let i = args.iter().position(|a| a == "exec")?;
        let mut it = args.iter().skip(i + 1);
        while let Some(a) = it.next() {
            match a.as_str() {
                "-i" | "-t" | "-w" | "--no-input" => {}
                "-e" | "--env-file" => {
                    let _ = it.next();
                }
                _ if a.starts_with('-') => {}
                n => return Some(n.to_string()),
            }
        }
        None
    }

    pub fn sandbox_cmd(c: &CommandSpec) -> bool {
        c.program == FAKE_SBX
            || c.program.ends_with("git")
                && c.args.iter().any(|a| a == "for-each-ref" || a == "fetch")
    }

    pub struct Harness {
        pub commands: Vec<CommandSpec>,
        names: Vec<String>,
        inspect: HashMap<String, &'static str>,
        queue: VecDeque<CommandOutput>,
    }

    impl Harness {
        pub fn new(names: Vec<String>, inspect: HashMap<String, &'static str>) -> Self {
            Self {
                commands: Vec::new(),
                names,
                inspect,
                queue: VecDeque::new(),
            }
        }
        pub fn queue(&mut self, outs: impl IntoIterator<Item = CommandOutput>) {
            self.queue.extend(outs);
        }
    }

    impl CommandRunner for Harness {
        fn run(&mut self, c: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
            self.commands.push(c.clone());
            if c.program == FAKE_SBX {
                if c.args.iter().any(|a| a == "ls") {
                    let json = self
                        .names
                        .iter()
                        .map(|n| format!(r#"{{"name":"{n}"}}"#))
                        .collect::<Vec<_>>()
                        .join(",");
                    return Ok(ok(&format!("[{json}]")));
                }
                if c.args.iter().any(|a| a == "exec") {
                    let name = sandbox_argv_name(&c.args).unwrap_or_default();
                    return Ok(ok(self
                        .inspect
                        .get(&name)
                        .copied()
                        .unwrap_or(CLEAN_INSPECT)));
                }
                if c.args.iter().any(|a| a == "rm") {
                    return Ok(ok(""));
                }
            }
            if sandbox_cmd(c) {
                return Ok(ok(""));
            }
            Ok(self.queue.pop_front().unwrap_or_else(|| ok("")))
        }
    }

    pub fn with_fake_sbx(f: impl FnOnce()) {
        reset_test_sbx_path_asked();
        set_test_sbx_path_override(Some(PathBuf::from(FAKE_SBX)));
        f();
        set_test_sbx_path_override(None);
    }
}

use ajax_core::{
    adapters::CommandRunner,
    commands::{self, CommandContext, CommandError, DROP_TEARDOWN_ORDER},
    models::{LifecycleStatus, SideFlag, Task},
    registry::{InMemoryRegistry, Registry},
    task_operations::drop_task::{
        execute_drop_task_operation, plan_drop_confirmation, plan_drop_task_operation,
        DropTaskCompletion,
    },
    task_operations::operator_dispatch::{
        execute_task_command_operation, plan_task_command_operation, TaskCommandKind,
    },
};
use clap::ArgMatches;

use crate::{
    command_error,
    render::{render_execution_outputs, render_plan},
    task_arg, CliError, RenderedCommand,
};

pub(crate) fn render_task_command<R: CommandRunner>(
    kind: TaskCommandKind,
    subcommand: &ArgMatches,
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut R,
    open_mode: commands::OpenMode,
) -> Result<RenderedCommand, CliError> {
    let task = task_arg(subcommand)?;
    let state_changed = matches!(
        kind,
        TaskCommandKind::Resume | TaskCommandKind::Review | TaskCommandKind::Repair
    ) && commands::refresh_git_substrate_evidence(context, runner)
        .unwrap_or(false);
    let plan =
        plan_task_command_operation(context, kind, task, open_mode).map_err(command_error)?;
    if !subcommand.get_flag("execute") {
        return Ok(RenderedCommand {
            output: render_plan(plan, subcommand.get_flag("json"))?,
            state_changed,
        });
    }
    let (outputs, operation_state_changed) = execute_task_command_operation(
        context,
        kind,
        task,
        &plan,
        subcommand.get_flag("yes"),
        runner,
    )
    .map_err(|(error, error_state_changed)| {
        let cli_error = command_error(error);
        if error_state_changed {
            cli_error.after_state_change()
        } else {
            cli_error
        }
    })?;
    Ok(RenderedCommand {
        output: render_execution_outputs(&outputs, None),
        state_changed: state_changed || operation_state_changed,
    })
}

pub(crate) fn render_drop_command<R: CommandRunner>(
    subcommand: &ArgMatches,
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut R,
) -> Result<RenderedCommand, CliError> {
    let task = task_arg(subcommand)?;
    if subcommand.get_flag("execute") {
        return execute_observed_drop(context, task, subcommand.get_flag("yes"), runner);
    }
    let state_changed = !find_task(context, task).is_some_and(|candidate| {
        matches!(
            candidate.lifecycle_status,
            LifecycleStatus::Merged | LifecycleStatus::Cleanable
        )
    }) && commands::refresh_git_substrate_evidence(context, runner)
        .or_else(|_| commands::mark_task_git_substrate_missing(context, task))
        .map_err(command_error)?;
    let plan = plan_drop_confirmation(context, task).map_err(command_error)?;
    Ok(RenderedCommand {
        output: render_plan(plan, subcommand.get_flag("json"))?,
        state_changed,
    })
}

pub(crate) fn execute_observed_drop<R: CommandRunner>(
    context: &mut CommandContext<InMemoryRegistry>,
    task_handle: &str,
    confirmed: bool,
    runner: &mut R,
) -> Result<RenderedCommand, CliError> {
    let confirmation_plan = plan_drop_confirmation(context, task_handle).map_err(command_error)?;
    if !confirmation_plan.blocked_reasons.is_empty() {
        return Err(command_error(CommandError::PlanBlocked(
            confirmation_plan.blocked_reasons,
        )));
    }
    let task_before_drop = find_task(context, task_handle)
        .ok_or_else(|| command_error(CommandError::TaskNotFound(task_handle.to_string())))?;
    let resuming_incomplete =
        task_before_drop.lifecycle_status == LifecycleStatus::TeardownIncomplete;
    let can_observe_before_confirmation = matches!(
        task_before_drop.lifecycle_status,
        LifecycleStatus::Merged | LifecycleStatus::Cleanable
    ) && !task_before_drop.side_flags().any(|flag| {
        matches!(
            flag,
            SideFlag::Dirty | SideFlag::Conflicted | SideFlag::Unpushed
        )
    }) && task_before_drop
        .git_status
        .as_ref()
        .is_none_or(|status| !status.dirty && !status.conflicted && status.unpushed_commits == 0);
    let operation_confirmed = confirmed || resuming_incomplete || can_observe_before_confirmation;
    if confirmation_plan.requires_confirmation && !operation_confirmed {
        return Err(command_error(CommandError::ConfirmationRequired));
    }

    let operation =
        plan_drop_task_operation(context, task_handle, runner).map_err(command_error)?;
    let (outputs, completion) =
        execute_drop_task_operation(context, task_handle, operation, operation_confirmed, runner)
            .map_err(|error| match error {
            CommandError::ConfirmationRequired | CommandError::PlanBlocked(_) => {
                command_error(error)
            }
            error => enrich_drop_failure_message(context, task_handle, command_error(error))
                .after_state_change(),
        })?;
    match completion {
        DropTaskCompletion::Removed => Ok(RenderedCommand {
            output: if outputs.is_empty() {
                format!("removed task: {task_handle}")
            } else {
                render_execution_outputs(&outputs, None)
            },
            state_changed: true,
        }),
        DropTaskCompletion::TeardownIncomplete {
            failed_step,
            detail,
        } => Err(CliError::CommandFailedAfterStateChange(
            ajax_core::commands::format_drop_teardown_incomplete_message(
                task_handle,
                failed_step,
                &detail,
            ),
        )),
    }
}

fn enrich_drop_failure_message<R: Registry>(
    context: &CommandContext<R>,
    task_handle: &str,
    error: CliError,
) -> CliError {
    let CliError::CommandFailed(message) = error else {
        return error;
    };
    let Some(task) = find_task(context, task_handle)
        .filter(|task| task.lifecycle_status == LifecycleStatus::TeardownIncomplete)
    else {
        return CliError::CommandFailed(message);
    };
    let Some(failed_step) = task
        .metadata
        .get("drop_failed_step_key")
        .and_then(|step_key| {
            DROP_TEARDOWN_ORDER
                .into_iter()
                .find(|op| op.step_key() == step_key.as_str())
        })
    else {
        return CliError::CommandFailed(message);
    };
    CliError::CommandFailed(
        ajax_core::commands::format_drop_teardown_incomplete_message(
            task_handle,
            failed_step,
            task.metadata
                .get("drop_failed_detail")
                .map(String::as_str)
                .unwrap_or(message.as_str()),
        ),
    )
}

fn find_task<'a, R: Registry>(context: &'a CommandContext<R>, handle: &str) -> Option<&'a Task> {
    context
        .registry
        .list_tasks()
        .into_iter()
        .find(|task| task.qualified_handle() == handle)
}

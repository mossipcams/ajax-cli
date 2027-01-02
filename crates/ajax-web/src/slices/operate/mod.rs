use ajax_core::{
    adapters::{
        environment::{local_branch_exists, origin_fetch_age},
        CommandOutput, CommandRunError, CommandRunner,
    },
    commands::{self, CommandContext, CommandError, NewTaskRequest, OpenMode},
    models::{LifecycleStatus, OperatorAction, SideFlag, Task, TaskId},
    registry::{InMemoryRegistry, Registry},
    remediation::{self, RemediationError},
    task_operations::{
        drop_task::{
            execute_drop_task_operation, plan_drop_confirmation, plan_drop_task_operation,
            DropTaskCompletion,
        },
        merge_pr::{execute_merge_pr_operation, plan_merge_pr_operation},
        operator_dispatch::{
            execute_task_command_operation, plan_task_command_operation, TaskCommandKind,
        },
        start::plan_start_task_operation_with_observation,
    },
};

use crate::adapters::skills::resolve_skill_path;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperateRequest {
    pub task_handle: String,
    pub action: String,
    pub confirmed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct StartTaskRequest {
    pub repo: String,
    pub title: String,
    pub agent: String,
    #[serde(default)]
    pub request_id: String,
    #[serde(default)]
    pub orchestration_chat: bool,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperateOutcome {
    pub state_changed: bool,
    pub output: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OperateError {
    UnknownAction(String),
    UnsupportedCapability(&'static str),
    Command(CommandError, bool),
}

pub fn operate<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    request: OperateRequest,
) -> Result<OperateOutcome, OperateError> {
    let action = request.action.clone();
    let task = request.task_handle.clone();
    tracing::info!(
        target: "ajax_web",
        action = %action,
        task = %task,
        "operate"
    );

    let result = operate_inner(context, runner, request);

    match &result {
        Ok(_) => tracing::info!(
            target: "ajax_web",
            action = %action,
            task = %task,
            outcome = "ok",
            "operate"
        ),
        Err(error) => tracing::warn!(
            target: "ajax_web",
            action = %action,
            task = %task,
            outcome = "err",
            error = %format_operate_error(error),
            "operate"
        ),
    }

    result
}

fn operate_inner<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    request: OperateRequest,
) -> Result<OperateOutcome, OperateError> {
    if request.action == remediation::MERGE_PR {
        return execute_merge_pr(context, runner, &request.task_handle, request.confirmed);
    }
    if remediation::is_remediation_action(&request.action) {
        return run_remediation(context, runner, &request.task_handle, &request.action);
    }

    let Some(action) = OperatorAction::from_label(&request.action) else {
        return Err(OperateError::UnknownAction(request.action));
    };

    match action {
        OperatorAction::Drop => execute_drop(context, runner, &request.task_handle, true),
        OperatorAction::Start => Err(OperateError::UnsupportedCapability(
            "start uses the dedicated Web Cockpit new-task operation",
        )),
        OperatorAction::Repair => Err(OperateError::UnsupportedCapability(
            "repair is not supported in Web Cockpit; use Drop or CLI repair",
        )),
        OperatorAction::Review | OperatorAction::Ship | OperatorAction::Resume => {
            let kind = task_command_kind(action)?;
            execute_task_command(context, runner, kind, &request)
        }
    }
}

#[cfg(test)]
pub fn start_task<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    request: StartTaskRequest,
) -> Result<OperateOutcome, OperateError> {
    start_task_with_checkpoint(context, runner, request, |_| Ok(()))
}

pub fn start_task_with_checkpoint<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    request: StartTaskRequest,
    checkpoint: impl FnMut(&CommandContext<R>) -> Result<(), ajax_core::commands::CommandError>,
) -> Result<OperateOutcome, OperateError> {
    let repo = request.repo.clone();
    let agent = request.agent.clone();
    tracing::info!(
        target: "ajax_web",
        repo = %repo,
        agent = %agent,
        request_id = %request.request_id,
        "start task"
    );

    let result = start_task_with_checkpoint_inner(context, runner, request, checkpoint);

    match &result {
        Ok(_) => tracing::info!(
            target: "ajax_web",
            repo = %repo,
            agent = %agent,
            outcome = "ok",
            "start task"
        ),
        Err(error) => tracing::warn!(
            target: "ajax_web",
            repo = %repo,
            agent = %agent,
            outcome = "err",
            error = %format_operate_error(error),
            "start task"
        ),
    }

    result
}

fn start_task_with_checkpoint_inner<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    request: StartTaskRequest,
    checkpoint: impl FnMut(&CommandContext<R>) -> Result<(), ajax_core::commands::CommandError>,
) -> Result<OperateOutcome, OperateError> {
    if request.title.trim().is_empty() {
        return Err(OperateError::UnsupportedCapability(
            "start requires a non-empty task title",
        ));
    }
    if !supported_start_agent(&request.agent) {
        return Err(OperateError::UnsupportedCapability("unsupported agent"));
    }
    if request.orchestration_chat && !supports_acp_session(&request.agent) {
        return Err(OperateError::UnsupportedCapability(
            "orchestration chat requires an agent Ajax can start over ACP",
        ));
    }

    context.sandbox_new_tasks = crate::adapters::program::sandbox_on();

    let model = match request
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
    {
        None | Some("auto") => None,
        Some(raw) => {
            if !supports_acp_session(&request.agent) {
                return Err(OperateError::UnsupportedCapability(
                    "model selection requires an agent Ajax can start over ACP",
                ));
            }
            if ajax_core::adapters::parse_model_selection(raw).is_none() {
                return Err(OperateError::UnsupportedCapability("unsupported model"));
            }
            Some(raw.to_string())
        }
    };

    let core_request = NewTaskRequest {
        repo: request.repo,
        title: request.title,
        agent: request.agent,
        skip_interactive_agent: request.orchestration_chat,
        model,
    };
    let observation = start_plan_observation(context, &core_request);
    let (_intent, plan) =
        plan_start_task_operation_with_observation(context, core_request.clone(), observation)
            .map_err(|error| OperateError::Command(error, false))?;
    let confirmed = !plan.requires_confirmation;
    ajax_core::task_operations::start::execute_start_task_operation_with_checkpoint(
        context,
        runner,
        &core_request,
        &plan,
        confirmed,
        OpenMode::NoAttach,
        checkpoint,
    )
    .map_err(|error| OperateError::Command(error, true))?;

    Ok(OperateOutcome {
        state_changed: true,
        output: format!("started task: {}", core_request.title),
    })
}

#[derive(Clone, Debug)]
pub(crate) struct StartTaskDelta {
    task_id: TaskId,
    applied_task: Option<Task>,
    applied_events: usize,
}

impl StartTaskDelta {
    pub(crate) fn new(task_id: TaskId, base: &CommandContext<InMemoryRegistry>) -> Self {
        Self {
            applied_task: base.registry.get_task(&task_id).cloned(),
            applied_events: base.registry.events_for_task(&task_id).len(),
            task_id,
        }
    }
}

/// Copies only the new task's own state from a start's working context into the
/// shared context: its record, its lifecycle events and its step receipts. The start
/// owns the task id, so a refresh's edits to a live record yield to the working copy;
/// only the record appearing or vanishing under the start is a conflict. Returns
/// whether the shared context changed.
pub(crate) fn apply_start_task_delta(
    shared: &mut CommandContext<InMemoryRegistry>,
    working: &CommandContext<InMemoryRegistry>,
    delta: &mut StartTaskDelta,
) -> Result<bool, CommandError> {
    let task_id = delta.task_id.clone();
    let mut changed = false;
    let is_live = |row: Option<&Task>| {
        row.is_some_and(|existing| existing.lifecycle_status != LifecycleStatus::Removed)
    };
    if let Some(task) = working.registry.get_task(&task_id).cloned() {
        if delta.applied_task.as_ref() != Some(&task) {
            let live_now = is_live(shared.registry.get_task(&task_id));
            if live_now != is_live(delta.applied_task.as_ref()) {
                return Err(CommandError::PlanBlocked(vec![format!(
                    "{} changed while it was starting",
                    task_id.as_str()
                )]));
            }
            if live_now {
                if let Some(slot) = shared.registry.get_task_mut(&task_id) {
                    *slot = task;
                }
            } else {
                shared
                    .registry
                    .create_task(task)
                    .map_err(CommandError::Registry)?;
                delta.applied_events = working.registry.events_for_task(&task_id).len();
            }
            changed = true;
            delta.applied_task = shared.registry.get_task(&task_id).cloned();
        }
    }

    let events = working.registry.events_for_task(&task_id);
    for event in events.iter().skip(delta.applied_events) {
        shared
            .registry
            .record_event(task_id.clone(), event.kind, event.message.clone())
            .map_err(CommandError::Registry)?;
        changed = true;
    }
    delta.applied_events = events.len();

    for receipt in working.registry.step_receipts_for_task(&task_id) {
        let present = shared
            .registry
            .step_receipts_for_task(&task_id)
            .into_iter()
            .any(|existing| existing == receipt);
        if !present {
            shared
                .registry
                .record_step_receipt(receipt.clone())
                .map_err(CommandError::Registry)?;
            changed = true;
        }
    }

    Ok(changed)
}

fn start_plan_observation<R: Registry>(
    context: &CommandContext<R>,
    request: &NewTaskRequest,
) -> commands::StartPlanObservation {
    let repo = context
        .config
        .repos
        .iter()
        .find(|repo| repo.name == request.repo);
    let origin_fetch_age = repo.and_then(|repo| origin_fetch_age(&repo.path));
    let branch = format!(
        "ajax/{}",
        commands::start_task_identity(&request.repo, &request.title)
            .as_str()
            .split_once('/')
            .map(|(_, handle)| handle)
            .unwrap_or_default()
    );
    let target_branch_exists = repo.is_some_and(|repo| local_branch_exists(&repo.path, &branch));

    commands::StartPlanObservation {
        origin_fetch_age,
        target_branch_exists,
    }
}

pub fn supported_start_agent(agent: &str) -> bool {
    matches!(agent, "codex" | "claude" | "cursor" | "pi")
}

pub fn swap_task_agent<R: Registry>(
    context: &mut CommandContext<R>,
    handle: &str,
    agent: &str,
    model: Option<&str>,
) -> Result<OperateOutcome, OperateError> {
    if !supported_start_agent(agent) {
        return Err(OperateError::UnsupportedCapability("unsupported agent"));
    }
    let model = match model.map(str::trim).filter(|model| !model.is_empty()) {
        Some(model) if !ajax_core::adapters::valid_cursor_model_id(model) => {
            return Err(OperateError::UnsupportedCapability("unsupported model"));
        }
        other => other,
    };

    commands::swap_task_agent(context, handle, agent_client_from_name(agent), model)
        .map_err(|error| OperateError::Command(error, false))?;

    Ok(OperateOutcome {
        state_changed: true,
        output: format!("moved {handle} to {agent}"),
    })
}

pub fn set_task_session_model<R: Registry>(
    context: &mut CommandContext<R>,
    handle: &str,
    model: &str,
) -> Result<OperateOutcome, OperateError> {
    let trimmed = model.trim();
    if !trimmed.is_empty()
        && trimmed != "auto"
        && ajax_core::adapters::parse_model_selection(trimmed).is_none()
    {
        return Err(OperateError::UnsupportedCapability("unsupported model"));
    }

    let stored = match trimmed {
        "" | "auto" => None,
        other => Some(other),
    };
    commands::set_task_session_model(context, handle, stored)
        .map_err(|error| OperateError::Command(error, false))?;

    Ok(OperateOutcome {
        state_changed: true,
        output: format!("updated session model for {handle}"),
    })
}

pub fn supports_acp_session(agent: &str) -> bool {
    ajax_core::adapters::acp_launch_for_agent(agent_client_from_name(agent)).is_some()
}

fn agent_client_from_name(agent: &str) -> ajax_core::models::AgentClient {
    use ajax_core::models::AgentClient;
    match agent.trim().to_ascii_lowercase().as_str() {
        "codex" => AgentClient::Codex,
        "claude" => AgentClient::Claude,
        "cursor" => AgentClient::Cursor,
        "pi" => AgentClient::Pi,
        _ => AgentClient::Other,
    }
}

fn execute_task_command<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    kind: TaskCommandKind,
    request: &OperateRequest,
) -> Result<OperateOutcome, OperateError> {
    let task_handle = &request.task_handle;
    if matches!(kind, TaskCommandKind::Review | TaskCommandKind::Repair) {
        refresh_git_evidence_for_task(context, runner, task_handle)?;
    }

    let open_mode = if matches!(kind, TaskCommandKind::Resume | TaskCommandKind::Repair) {
        OpenMode::NoAttach
    } else {
        OpenMode::Attach
    };
    let plan = plan_task_command_operation(context, kind, task_handle, open_mode)
        .map_err(|error| OperateError::Command(error, false))?;
    let confirmed = !plan.requires_confirmation || request.confirmed;
    let (outputs, state_changed) =
        execute_task_command_operation(context, kind, task_handle, &plan, confirmed, runner)
            .map_err(|(error, state_changed)| OperateError::Command(error, state_changed))?;

    Ok(OperateOutcome {
        state_changed,
        output: format_execution_outputs(&outputs),
    })
}

fn refresh_git_evidence_for_task<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    task_handle: &str,
) -> Result<(), OperateError> {
    let mut unobserved = Vec::new();
    let changed =
        commands::refresh_observable_git_substrate_evidence(context, runner, &mut unobserved)
            .map_err(|error| OperateError::Command(error, false))?;
    let repo = context
        .registry
        .get_task(&ajax_core::models::TaskId::new(task_handle))
        .map(|task| task.repo.clone());
    if let Some(repo) = &repo {
        if !context
            .config
            .repos
            .iter()
            .any(|configured| &configured.name == repo)
        {
            return Err(OperateError::Command(
                CommandError::PlanBlocked(vec![format!(
                    "repository {repo} is not configured; cannot verify the checkout"
                )]),
                changed,
            ));
        }
    }
    match unobserved
        .into_iter()
        .find(|(name, _)| Some(name) == repo.as_ref())
    {
        Some((_, error)) => Err(OperateError::Command(error, changed)),
        None => Ok(()),
    }
}

fn execute_merge_pr<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    task_handle: &str,
    confirmed: bool,
) -> Result<OperateOutcome, OperateError> {
    let plan = plan_merge_pr_operation(context, task_handle)
        .map_err(|error| OperateError::Command(error, false))?;
    if !confirmed {
        return Err(OperateError::Command(
            CommandError::ConfirmationRequired,
            false,
        ));
    }
    execute_merge_pr_operation(context, task_handle, &plan, runner)
        .map_err(|error| OperateError::Command(error, false))?;
    Ok(OperateOutcome {
        state_changed: true,
        output: format!("merged PR #{} for {task_handle}", plan.pull_request.number),
    })
}

fn execute_drop<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    task_handle: &str,
    confirmed: bool,
) -> Result<OperateOutcome, OperateError> {
    let confirmation_plan = plan_drop_confirmation(context, task_handle)
        .map_err(|error| OperateError::Command(error, false))?;
    if !confirmation_plan.blocked_reasons.is_empty() {
        return Err(OperateError::Command(
            CommandError::PlanBlocked(confirmation_plan.blocked_reasons),
            false,
        ));
    }

    let task = context
        .registry
        .list_tasks()
        .into_iter()
        .find(|task| task.qualified_handle() == task_handle)
        .ok_or_else(|| {
            OperateError::Command(CommandError::TaskNotFound(task_handle.to_string()), false)
        })?;

    let resuming_incomplete = task.lifecycle_status == LifecycleStatus::TeardownIncomplete;
    let can_observe_before_confirmation = matches!(
        task.lifecycle_status,
        LifecycleStatus::Merged | LifecycleStatus::Cleanable
    ) && !task.has_side_flag(SideFlag::Dirty)
        && !task.has_side_flag(SideFlag::Conflicted)
        && !task.has_side_flag(SideFlag::Unpushed)
        && task.git_status.as_ref().is_none_or(|status| {
            !status.dirty && !status.conflicted && status.unpushed_commits == 0
        });

    if confirmation_plan.requires_confirmation
        && !confirmed
        && !resuming_incomplete
        && !can_observe_before_confirmation
    {
        return Err(OperateError::Command(
            CommandError::ConfirmationRequired,
            false,
        ));
    }

    let operation = plan_drop_task_operation(context, task_handle, runner)
        .map_err(|error| OperateError::Command(error, false))?;
    let operation_confirmed = confirmed || resuming_incomplete || can_observe_before_confirmation;
    let (outputs, completion) =
        execute_drop_task_operation(context, task_handle, operation, operation_confirmed, runner)
            .map_err(|error| OperateError::Command(error, true))?;

    let output = match completion {
        DropTaskCompletion::Removed => {
            if outputs.is_empty() {
                format!("removed task: {task_handle}")
            } else {
                format_execution_outputs(&outputs)
            }
        }
        DropTaskCompletion::TeardownIncomplete {
            failed_step,
            detail,
        } => {
            return Err(OperateError::Command(
                CommandError::CommandRun(CommandRunError::NonZeroExit {
                    program: "drop".to_string(),
                    status_code: 1,
                    stderr: ajax_core::commands::format_drop_teardown_incomplete_message(
                        task_handle,
                        failed_step,
                        &detail,
                    ),
                    cwd: None,
                }),
                true,
            ));
        }
    };

    Ok(OperateOutcome {
        state_changed: true,
        output,
    })
}

fn task_command_kind(action: OperatorAction) -> Result<TaskCommandKind, OperateError> {
    match action {
        OperatorAction::Review => Ok(TaskCommandKind::Review),
        OperatorAction::Ship => Ok(TaskCommandKind::Ship),
        OperatorAction::Repair => Ok(TaskCommandKind::Repair),
        OperatorAction::Resume => Ok(TaskCommandKind::Resume),
        OperatorAction::Start | OperatorAction::Drop => Err(OperateError::UnsupportedCapability(
            "action is handled by a dedicated web operation",
        )),
    }
}

pub fn format_execution_outputs(outputs: &[CommandOutput]) -> String {
    outputs
        .iter()
        .filter_map(|output| {
            let stdout = output.stdout.trim();
            let stderr = output.stderr.trim();
            match (stdout.is_empty(), stderr.is_empty()) {
                (true, true) => None,
                (false, true) => Some(stdout.to_string()),
                (true, false) => Some(stderr.to_string()),
                (false, false) => Some(format!("{stdout}\n{stderr}")),
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn run_remediation<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    task_handle: &str,
    remediation_id: &str,
) -> Result<OperateOutcome, OperateError> {
    let skill_name = match remediation_id {
        remediation::FIX_CI => "gh-fix-ci",
        remediation::RESOLVE_MERGE_CONFLICTS => "resolve-merge-conflicts",
        _ => return Err(OperateError::UnknownAction(remediation_id.to_string())),
    };
    let skill_path = resolve_skill_path(skill_name).ok_or(OperateError::UnsupportedCapability(
        "required agent skill is not installed on the companion host",
    ))?;
    let outcome = remediation::execute_remediation(
        context,
        runner,
        task_handle,
        remediation_id,
        &skill_path.display().to_string(),
    )
    .map_err(remediation_error_to_operate)?;
    Ok(OperateOutcome {
        state_changed: outcome.state_changed,
        output: outcome.output,
    })
}

fn remediation_error_to_operate(error: RemediationError) -> OperateError {
    match error {
        RemediationError::UnknownRemediation(id) => OperateError::UnknownAction(id),
        RemediationError::TaskNotFound(handle) => {
            OperateError::Command(CommandError::TaskNotFound(handle), false)
        }
        RemediationError::UnsupportedCapability(message) => {
            OperateError::UnsupportedCapability(message)
        }
        RemediationError::CommandRun(message) => OperateError::Command(
            CommandError::CommandRun(ajax_core::adapters::CommandRunError::SpawnFailed(message)),
            false,
        ),
    }
}

pub fn format_operate_error(error: &OperateError) -> String {
    match error {
        OperateError::UnknownAction(action) => format!("unknown action: {action}"),
        OperateError::UnsupportedCapability(message) => (*message).to_string(),
        OperateError::Command(error, _) => format_command_error(error),
    }
}

pub fn operate_error_code(error: &OperateError) -> &'static str {
    match error {
        OperateError::UnknownAction(_) => "unknown_action",
        OperateError::UnsupportedCapability(message) => {
            if message.to_ascii_lowercase().contains("terminal") {
                "needs_terminal"
            } else {
                "unsupported_action"
            }
        }
        OperateError::Command(command_error, _) => match command_error {
            CommandError::TaskNotFound(_) => "task_not_found",
            CommandError::ConfirmationRequired => "confirmation_required",
            CommandError::PlanBlocked(_) => "conflict",
            _ => "command_failed",
        },
    }
}

fn format_command_error(error: &CommandError) -> String {
    match error {
        CommandError::ConfirmationRequired => {
            "confirmation required — confirm the action to continue".to_string()
        }
        CommandError::PlanBlocked(reasons) => reasons.join("; "),
        CommandError::TaskNotFound(handle) => format!("task not found: {handle}"),
        CommandError::RepoNotFound(repo) => format!("repo not found: {repo}"),
        CommandError::Registry(error) => error.to_string(),
        CommandError::CommandRun(error) => error.to_string(),
    }
}

#[cfg(test)]
mod tests;

use super::*;

type CommandOutcome = Result<(Vec<CommandOutput>, bool), (CommandError, bool)>;

fn planned_start(
    context: &CommandContext<InMemoryRegistry>,
) -> (NewTaskRequest, crate::models::TaskIntent, CommandPlan) {
    let request = NewTaskRequest {
        repo: "web".to_string(),
        title: "Fix login".to_string(),
        agent: "codex".to_string(),
        skip_interactive_agent: false,
        model: None,
    };
    let observation = StartPlanObservation {
        origin_fetch_age: None,
        target_branch_exists: false,
    };
    let (intent, plan) =
        plan_start_task_operation_with_observation(context, request.clone(), observation).unwrap();
    (request, intent, plan)
}

fn execute_planned_start(
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut impl CommandRunner,
    request: &NewTaskRequest,
    plan: &CommandPlan,
) -> Result<(Vec<CommandOutput>, Task), CommandError> {
    execute_start_task_operation(context, runner, request, plan, true, OpenMode::Attach)
}

fn plan_reviewable_command(
    context: &CommandContext<InMemoryRegistry>,
    kind: TaskCommandKind,
) -> CommandPlan {
    plan_task_command_operation(context, kind, "web/fix-login", OpenMode::Attach).unwrap()
}

fn success_outputs(plan: &CommandPlan) -> Vec<CommandOutput> {
    vec![output(0, "", ""); plan.commands.len()]
}

fn plan_and_execute(
    context: &mut CommandContext<InMemoryRegistry>,
    kind: TaskCommandKind,
    outputs: impl FnOnce(&CommandPlan) -> Vec<CommandOutput>,
) -> (RecordingQueuedRunner, CommandOutcome) {
    let plan = plan_reviewable_command(context, kind);
    let mut runner = RecordingQueuedRunner::new(outputs(&plan));
    let result =
        execute_task_command_operation(context, kind, "web/fix-login", &plan, true, &mut runner);
    (runner, result)
}

fn task<'a>(context: &'a CommandContext<InMemoryRegistry>, handle: &str) -> &'a Task {
    context.registry.get_task(&TaskId::new(handle)).unwrap()
}

fn lifecycle(context: &CommandContext<InMemoryRegistry>) -> LifecycleStatus {
    task(context, "web/fix-login").lifecycle_status
}

fn assert_command_nonzero_exit(error: CommandError, expected: i32) {
    assert!(matches!(
        error,
        CommandError::CommandRun(crate::adapters::CommandRunError::NonZeroExit {
            status_code,
            ..
        }) if status_code == expected
    ));
}

fn assert_start_failed(context: &CommandContext<InMemoryRegistry>, intent_id: &TaskId, step: &str) {
    let task = context.registry.get_task(intent_id).unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::Error);
    assert!(task.has_side_flag(SideFlag::NeedsInput));
    assert_eq!(
        task.metadata.get("start_failed_step").map(String::as_str),
        Some(step)
    );
}

#[test]
fn operation_kernel_refuses_blocked_and_unconfirmed_plans_without_running_commands() {
    let mut blocked_plan = CommandPlan::new("blocked");
    blocked_plan.blocked_reasons = vec!["not ready".to_string()];
    let mut confirmation_plan = CommandPlan::new("confirm");
    confirmation_plan.requires_confirmation = true;
    let cases = [
        (
            blocked_plan,
            true,
            CommandError::PlanBlocked(vec!["not ready".to_string()]),
        ),
        (confirmation_plan, false, CommandError::ConfirmationRequired),
    ];
    for (plan, confirmed, expected) in cases {
        let mut runner = RecordingQueuedRunner::default();
        let outcome = execute_external_plan(&plan, confirmed, &mut runner);
        assert_eq!(outcome, Err(expected));
        assert!(runner.commands.is_empty());
    }
}

#[test]
fn operation_kernel_surfaces_nonzero_exit_after_running_the_failing_command() {
    let mut failing_plan = CommandPlan::new("failing");
    failing_plan
        .commands
        .push(CommandSpec::new("git", ["status"]));
    let mut runner = RecordingQueuedRunner::new(vec![output(128, "", "fatal")]);
    assert_eq!(
        execute_external_plan(&failing_plan, true, &mut runner),
        Err(CommandError::CommandRun(
            crate::adapters::CommandRunError::NonZeroExit {
                program: "git".to_string(),
                status_code: 128,
                stderr: "fatal".to_string(),
                cwd: None,
            }
        ))
    );
    assert_eq!(runner.commands.len(), 1);
}

#[test]
fn operation_kernel_returns_outputs_for_successful_plan() {
    let mut success_plan = CommandPlan::new("success");
    success_plan
        .commands
        .push(CommandSpec::new("git", ["status"]));
    success_plan.commands.push(CommandSpec::new("tmux", ["ls"]));
    let mut runner =
        RecordingQueuedRunner::new(vec![output(0, "ok", ""), output(0, "session", "")]);
    assert_eq!(
        execute_external_plan(&success_plan, true, &mut runner).unwrap(),
        vec![output(0, "ok", ""), output(0, "session", "")]
    );
    assert_eq!(runner.commands.len(), 2);
}

#[test]
fn start_operation_plan_returns_task_intent_and_commands_without_mutating_registry() {
    let context = context();
    let (_, intent, plan) = planned_start(&context);
    let expected_worktree = std::path::Path::new("/repo/web__worktrees/ajax-fix-login");

    assert_eq!(context.registry.list_tasks().len(), 0);
    assert_eq!(context.registry.list_events().len(), 0);
    assert_eq!(intent.id, TaskId::new("web/fix-login"));
    assert_eq!(intent.repo, "web");
    assert_eq!(intent.handle, "fix-login");
    assert_eq!(intent.title, "Fix login");
    assert_eq!(intent.branch, "ajax/fix-login");
    assert_eq!(intent.base_branch, "main");
    assert_eq!(intent.worktree_path, expected_worktree);
    assert_eq!(intent.tmux_session, "ajax-web-fix-login");
    assert_eq!(intent.task_window, "task");
    assert_eq!(intent.selected_agent, AgentClient::Codex);
    assert_eq!(plan.title, "create task: Fix login");
    assert_eq!(plan.commands.len(), 4);
    assert!(crate::commands::is_git_worktree_add_command(
        &plan.commands[1]
    ));
    assert!(crate::commands::is_task_window_new_session_command(
        &plan.commands[2]
    ));
    assert!(crate::commands::is_agent_send_keys_command(
        &plan.commands[3]
    ));
}

#[test]
fn start_failure_keeps_task_discoverable_with_recovery_metadata() {
    let mut context = context();
    let (request, intent, plan) = planned_start(&context);
    let mut runner = FirstCommandFailsRunner::default();
    let error = execute_planned_start(&mut context, &mut runner, &request, &plan).unwrap_err();

    assert_command_nonzero_exit(error, 1);
    assert!(context
        .registry
        .list_tasks()
        .iter()
        .any(|task| task.id == intent.id));
    let task = task(&context, "web/fix-login");
    assert_eq!(task.intent(), intent);
    assert_start_failed(&context, &intent.id, "worktree_created");
    assert_eq!(
        task.metadata
            .get("operator_recommendation")
            .map(String::as_str),
        Some("retry ajax start after checking the failed provisioning step")
    );
    let failure_message = task
        .metadata
        .get(crate::models::START_FAILED_MESSAGE_KEY)
        .map(String::as_str);
    assert!(
        failure_message.is_some_and(|message| message.contains("boom")),
        "expected start failure stderr in metadata, got {failure_message:?}"
    );
    let status = crate::ui_state::derive_operator_status(task);
    assert!(
        status
            .explanation
            .as_ref()
            .is_some_and(|explanation| explanation.contains("boom")),
        "expected operator status to surface start failure, got {:?}",
        status.explanation
    );
    assert_eq!(runner.commands.len(), 1);
}

#[test]
fn interrupted_start_preserves_completed_steps_for_recovery() {
    let mut context = context();
    let (request, intent, plan) = planned_start(&context);
    let mut outputs = vec![output(0, "", ""); 2];
    outputs.push(output(1, "", "tmux failed"));
    let mut runner = RecordingQueuedRunner::new(outputs);
    execute_planned_start(&mut context, &mut runner, &request, &plan).unwrap_err();

    assert_start_failed(&context, &intent.id, "task_session_created");
    assert_eq!(
        context
            .registry
            .step_receipts_for_task(&intent.id)
            .iter()
            .map(|receipt| receipt.step_key.as_str())
            .collect::<Vec<_>>(),
        vec!["worktree_created"]
    );
}

#[test]
fn start_checkpoint_failure_after_record_marks_task_provisioning_failed_1550() {
    let mut context = context();
    let (request, intent, plan) = planned_start(&context);
    let mut runner = RecordingQueuedRunner::new(vec![]);
    let mut checkpoint_calls = 0;

    let error = execute_start_task_operation_with_checkpoint(
        &mut context,
        &mut runner,
        &request,
        &plan,
        true,
        OpenMode::Attach,
        |_| {
            checkpoint_calls += 1;
            if checkpoint_calls == 1 {
                Err(CommandError::TaskNotFound("checkpoint".to_string()))
            } else {
                Ok(())
            }
        },
    )
    .unwrap_err();

    assert_eq!(error, CommandError::TaskNotFound("checkpoint".to_string()));
    assert!(runner.commands.is_empty());
    assert_start_failed(&context, &intent.id, "worktree_created");
}

#[test]
fn successful_start_creates_active_task_with_provisioning_receipts() {
    let mut context = context();
    let (request, intent, plan) = planned_start(&context);
    let mut runner = RecordingQueuedRunner::default();
    execute_planned_start(&mut context, &mut runner, &request, &plan).unwrap();

    let keys = context
        .registry
        .step_receipts_for_task(&intent.id)
        .iter()
        .map(|receipt| {
            (
                receipt.operation,
                receipt.step_key.as_str(),
                receipt.target.as_str(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(
        keys,
        vec![
            (
                TaskOperationKind::Start,
                "worktree_created",
                "/repo/web__worktrees/ajax-fix-login",
            ),
            (
                TaskOperationKind::Start,
                "task_session_created",
                "ajax-web-fix-login",
            ),
            (
                TaskOperationKind::Start,
                "agent_command_sent",
                "ajax-web-fix-login:task",
            ),
        ]
    );
    assert!(context
        .registry
        .list_tasks()
        .iter()
        .any(|task| { task.id == intent.id && task.lifecycle_status == LifecycleStatus::Active }));
}

#[test]
fn task_command_operation_plans_use_operator_titles() {
    let context = context_with_reviewable_task();
    let cases = [
        (TaskCommandKind::Resume, "open task: web/fix-login"),
        (TaskCommandKind::Review, "diff task: web/fix-login"),
        (TaskCommandKind::Repair, "repair task: web/fix-login"),
        (TaskCommandKind::Ship, "merge task: web/fix-login"),
    ];

    for (kind, title) in cases {
        let plan = plan_reviewable_command(&context, kind);
        assert_eq!(plan.title, title);
        assert!(
            !plan.commands.is_empty(),
            "{kind:?} should carry executable commands"
        );
    }
}

#[test]
fn resume_opens_existing_task_without_changing_reviewability() {
    let mut context = context_with_reviewable_task();
    let (runner, result) = plan_and_execute(&mut context, TaskCommandKind::Resume, success_outputs);

    let (outputs, state_changed) = result.unwrap();
    assert_eq!(runner.commands.len(), 2);
    assert_eq!(outputs.len(), 2);
    assert!(state_changed);
    assert_eq!(lifecycle(&context), LifecycleStatus::Reviewable);
}

#[test]
fn review_returns_operator_visible_diff_without_mutating_task() {
    let mut context = context_with_reviewable_task();
    let (runner, result) = plan_and_execute(&mut context, TaskCommandKind::Review, |_| {
        vec![output(0, "diff stat", "")]
    });

    let (outputs, state_changed) = result.unwrap();
    assert_eq!(runner.commands.len(), 1);
    assert_eq!(outputs[0].stdout, "diff stat");
    assert!(!state_changed);
}

fn claude_waiting_context() -> CommandContext<InMemoryRegistry> {
    let mut context = context_with_reviewable_task();
    let task = context
        .registry
        .get_task_mut(&TaskId::new("web/fix-login"))
        .unwrap();
    task.selected_agent = AgentClient::Claude;
    task.lifecycle_status = LifecycleStatus::Active;
    task.agent_status = AgentRuntimeStatus::Waiting;
    task.add_side_flag(SideFlag::NeedsInput);
    task.live_status = Some(LiveObservation::new(
        LiveStatusKind::WaitingForInput,
        "waiting for input",
    ));
    context
}

#[test]
fn successful_resume_records_attention_acknowledgment() {
    let mut context = claude_waiting_context();
    let (_, result) = plan_and_execute(&mut context, TaskCommandKind::Resume, success_outputs);
    result.unwrap();

    let task = task(&context, "web/fix-login");
    assert!(task.attention_acknowledged_at.is_some());
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
    assert!(task.has_side_flag(SideFlag::NeedsInput));
    assert_eq!(task.agent_status, AgentRuntimeStatus::Waiting);
}

#[test]
fn failed_resume_does_not_acknowledge_attention() {
    let mut context = claude_waiting_context();
    let (_, result) = plan_and_execute(&mut context, TaskCommandKind::Resume, |_| {
        vec![output(1, "", "resume failed")]
    });

    let (_error, state_changed) = result.unwrap_err();
    assert!(!state_changed);
    let task = task(&context, "web/fix-login");
    assert_eq!(task.attention_acknowledged_at, None);
    assert_eq!(task.agent_status, AgentRuntimeStatus::Waiting);
    assert!(task.has_side_flag(SideFlag::NeedsInput));
    assert_eq!(
        task.live_status.as_ref().map(|status| status.kind),
        Some(LiveStatusKind::WaitingForInput)
    );
}

#[test]
fn review_operation_does_not_acknowledge_attention() {
    let mut context = claude_waiting_context();
    let (_, result) = plan_and_execute(&mut context, TaskCommandKind::Review, success_outputs);
    result.unwrap();

    let task = task(&context, "web/fix-login");
    assert_eq!(task.attention_acknowledged_at, None);
    assert_eq!(task.agent_status, AgentRuntimeStatus::Waiting);
    assert!(task.has_side_flag(SideFlag::NeedsInput));
}

#[test]
fn ship_task_operation_refreshes_git_evidence_before_merge_commands() {
    let mut context = context_with_reviewable_task();
    let (runner, result) = plan_and_execute(&mut context, TaskCommandKind::Ship, |_| {
        vec![output(0, "## ajax/fix-login\n M src/lib.rs\n", "")]
    });

    let (error, state_changed) = result.unwrap_err();
    assert!(!state_changed);
    assert!(matches!(error, CommandError::PlanBlocked(_)));
    assert_eq!(runner.commands.len(), 1);
    assert_eq!(runner.commands[0].program, "git");
    assert!(runner.commands[0].args.contains(&"status".to_string()));
}

#[test]
fn ship_moves_reviewable_task_to_merged_on_success() {
    let mut context = context_with_reviewable_task();
    let (_, result) = plan_and_execute(&mut context, TaskCommandKind::Ship, success_outputs);

    let (outputs, state_changed) = result.unwrap();
    assert_eq!(outputs.len(), 2);
    assert!(state_changed);
    assert_eq!(lifecycle(&context), LifecycleStatus::Merged);
}

#[test]
fn ship_failure_surfaces_merge_conflict_attention() {
    let mut context = context_with_reviewable_task();
    let (_, result) = plan_and_execute(&mut context, TaskCommandKind::Ship, |_| {
        let mut outputs = vec![output(0, "", ""); 2];
        outputs.push(output(
            1,
            "",
            "Automatic merge failed; fix conflicts and then commit.",
        ));
        outputs
    });

    let (error, _state_changed) = result.unwrap_err();
    assert_command_nonzero_exit(error, 1);
    let task = task(&context, "web/fix-login");
    assert!(task.has_side_flag(SideFlag::Conflicted));
    assert_eq!(
        task.live_status
            .as_ref()
            .map(|status| (status.kind, status.summary.as_str())),
        Some((LiveStatusKind::MergeConflict, "merge failed"))
    );
}

#[test]
fn checkout_mismatch_repair_blocks_detached_worktree() {
    let mut context = context_with_reviewable_task();
    let task = context
        .registry
        .get_task_mut(&TaskId::new("web/fix-login"))
        .unwrap();
    task.git_status.as_mut().unwrap().current_branch = None;
    task.refresh_runtime_projection();
    let plan = plan_reviewable_command(&context, TaskCommandKind::Repair);

    assert!(plan.commands.is_empty());
    assert_eq!(
        plan.blocked_reasons,
        vec!["Worktree detached; expected ajax/fix-login; check out a task branch and refresh"]
    );
}

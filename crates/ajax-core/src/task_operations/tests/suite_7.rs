use super::*;

const ORPHAN_WORKTREE_LISTING: &str =
    "worktree /repo/web__worktrees/ajax-orphan\nbranch refs/heads/ajax/orphan\n";

fn skip_agent_start_receipt_count(context: &mut CommandContext<InMemoryRegistry>) -> usize {
    let request = NewTaskRequest {
        repo: "web".to_string(),
        title: "Fix login".to_string(),
        agent: "codex".to_string(),
        skip_interactive_agent: true,
        model: None,
    };
    let observation = StartPlanObservation {
        origin_fetch_age: None,
        target_branch_exists: false,
    };
    let (intent, plan) =
        plan_start_task_operation_with_observation(context, request.clone(), observation).unwrap();
    let mut queue = RecordingQueuedRunner::default();
    execute_start_task_operation(context, &mut queue, &request, &plan, true, OpenMode::Attach)
        .unwrap();
    let receipts = context.registry.step_receipts_for_task(&intent.id);
    receipts
        .iter()
        .filter(|receipt| receipt.step_key == "agent_command_sent")
        .count()
}

#[test]
fn skip_agent_records_agent_receipt_when_none_exists() {
    let mut context = context();

    assert_eq!(skip_agent_start_receipt_count(&mut context), 1);
}

#[test]
fn sweep_proceeds_with_safe_plan_even_when_not_confirmed() {
    let mut context = context_with_cleanable_task();
    let task_id = TaskId::new("web/fix-login");
    let mut runner = RecordingQueuedRunner::new(sweep_success_runner_outputs(&context));

    let (_outputs, state_changed) =
        execute_sweep_cleanup_operation(&mut context, false, &mut runner, None).unwrap();

    assert!(state_changed);
    assert!(context.registry.get_task(&task_id).is_none());
}

fn sweep_orphans(confirmed: bool, outputs: Vec<CommandOutput>) -> (Option<CommandError>, usize) {
    let mut context = context();
    let mut runner = RecordingQueuedRunner::new(outputs);
    let result = execute_sweep_cleanup_operation(
        &mut context,
        confirmed,
        &mut runner,
        Some(crate::commands::OrphanGcMode::AjaxShaped),
    );
    let error = result.err().map(|(error, _state_changed)| error);

    (error, removal_command_count(&runner))
}

fn removal_command_count(runner: &RecordingQueuedRunner) -> usize {
    let is_removal = |arg: &String| arg == "remove" || arg == "delete";
    runner
        .commands
        .iter()
        .filter(|command| command.program == "git" && command.args.iter().any(is_removal))
        .count()
}

#[test]
fn sweep_orphan_mode_requires_confirmation_before_removing_orphans() {
    let orphan_listing = vec![output(0, "", ""), output(0, ORPHAN_WORKTREE_LISTING, "")];
    let (error, removals) = sweep_orphans(false, orphan_listing);

    assert_eq!(error, Some(CommandError::ConfirmationRequired));
    assert_eq!(removals, 0);
}

#[test]
fn sweep_orphan_mode_without_orphans_proceeds_even_without_confirmation() {
    let (error, removals) = sweep_orphans(false, Vec::new());

    assert_eq!(error, None);
    assert_eq!(removals, 0);
}

#[test]
fn sweep_orphan_mode_fails_on_failing_orphan_command() {
    let mut outputs = vec![output(0, "", ""), output(0, ORPHAN_WORKTREE_LISTING, "")];
    outputs.push(output(0, "", ""));
    outputs.push(output(0, "", ""));
    outputs.push(output(1, "", "git broke"));
    let (error, _) = sweep_orphans(true, outputs);

    match error.unwrap() {
        CommandError::CommandRun(crate::adapters::CommandRunError::NonZeroExit {
            status_code: 1,
            stderr,
            ..
        }) => assert_eq!(stderr, "git broke"),
        other => panic!("expected NonZeroExit, got {other:?}"),
    }
}

fn skip_agent_request() -> NewTaskRequest {
    NewTaskRequest {
        repo: "web".to_string(),
        title: "Fix login".to_string(),
        agent: "codex".to_string(),
        skip_interactive_agent: true,
        model: None,
    }
}

fn agent_receipt_count(context: &CommandContext<InMemoryRegistry>, task_id: &TaskId) -> usize {
    context
        .registry
        .step_receipts_for_task(task_id)
        .iter()
        .filter(|receipt| receipt.step_key == "agent_command_sent")
        .count()
}

#[test]
fn skip_agent_keeps_existing_agent_receipt_without_duplicating_it() {
    let mut context = context();
    let mut removed = Task::new(
        TaskId::new("web/fix-login"),
        "web",
        "fix-login",
        "Fix login",
        "ajax/fix-login",
        "main",
        "/repo/web__worktrees/ajax-fix-login",
        "ajax-web-fix-login",
        "task",
        AgentClient::Codex,
    );
    removed.lifecycle_status = LifecycleStatus::Removed;
    context.registry.create_task(removed).unwrap();
    let receipt = StepReceipt::succeeded(
        TaskId::new("web/fix-login"),
        TaskOperationKind::Start,
        "agent_command_sent",
        "ajax-web-fix-login:stale-target",
        "{}",
    );
    context.registry.record_step_receipt(receipt).unwrap();

    let request = skip_agent_request();
    let (intent, plan) = plan_start_task_operation_with_observation(
        &context,
        request.clone(),
        StartPlanObservation {
            origin_fetch_age: None,
            target_branch_exists: false,
        },
    )
    .unwrap();
    let mut runner = RecordingQueuedRunner::default();

    execute_start_task_operation(
        &mut context,
        &mut runner,
        &request,
        &plan,
        true,
        OpenMode::Attach,
    )
    .unwrap();

    assert_eq!(agent_receipt_count(&context, &intent.id), 1);
}

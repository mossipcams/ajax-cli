use super::*;
fn review_with_runner(
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut impl CommandRunner,
) -> OperateError {
    let task_id = TaskId::new("web/fix-login");
    let before = context.registry.get_task(&task_id).unwrap().clone();
    let request = OperateRequest {
        task_handle: "web/fix-login".to_string(),
        action: "review".to_string(),
        confirmed: true,
    };
    let error = operate(context, runner, request).unwrap_err();
    assert_eq!(context.registry.get_task(&task_id).unwrap(), &before);
    error
}

#[test]
fn issue_1229_repair_stops_when_git_evidence_cannot_be_refreshed() {
    let mut context = context_with_named_checkout_mismatch();
    let mut runner = QueuedRefreshRunner::new(vec![CommandOutput {
        status_code: 128,
        stdout: String::new(),
        stderr: "fatal: cannot change to '/repo/web': No such file or directory".to_string(),
    }]);
    let error = review_with_runner(&mut context, &mut runner);
    assert!(
        matches!(
            error,
            OperateError::Command(CommandError::CommandRun(_), false)
        ),
        "expected the Git observation failure, got {error:?}"
    );
    assert_eq!(runner.commands.len(), 1, "nothing may run afterwards");
}

#[test]
fn review_is_refused_when_task_repository_is_not_configured() {
    let mut context = context_with_renamed_branch();
    context.config.repos.clear();
    let mut runner = RecordingCommandRunner::default();
    let error = review_with_runner(&mut context, &mut runner);
    assert!(
        matches!(
            error,
            OperateError::Command(CommandError::PlanBlocked(_), false)
        ),
        "expected the unconfigured repository to block review, got {error:?}"
    );
    assert!(runner.commands().is_empty());
}

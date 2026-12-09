use super::super::*;
use super::*;

fn temp_store(name: &str) -> (std::path::PathBuf, SqliteRegistryStore) {
    let file = format!("ajax-registry-store-{}-{name}.db", std::process::id());
    let path = std::env::temp_dir().join(file);
    let store = SqliteRegistryStore::new(&path);
    (path, store)
}

fn round_trip(registry: &InMemoryRegistry, name: &str) -> InMemoryRegistry {
    let (path, store) = temp_store(name);
    store.save(registry).unwrap();
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();
    restored
}

fn count_task_rows(path: &std::path::Path, table: &str, task_id: &str) -> i64 {
    let conn = rusqlite::Connection::open(path).unwrap();
    let sql = format!("SELECT count(*) FROM {table} WHERE task_id = '{task_id}'");
    conn.query_row(&sql, [], |row| row.get(0)).unwrap()
}

fn registry_with_task(task: Task) -> InMemoryRegistry {
    let mut registry = InMemoryRegistry::default();
    registry.create_task(task).unwrap();
    registry
}

fn state_task(id: &str, handle: &str, status: LifecycleStatus, flags: &[SideFlag]) -> Task {
    let mut task = task(id, "web", handle);
    task.lifecycle_status = status;
    for flag in flags {
        task.add_side_flag(*flag);
    }
    task
}

fn note(registry: &mut InMemoryRegistry, task_id: &str, message: &str) {
    registry
        .record_event(TaskId::new(task_id), RegistryEventKind::UserNote, message)
        .unwrap();
}

fn drop_receipt(id: &str, step_key: &str, target: &str) -> StepReceipt {
    let id = TaskId::new(id);
    StepReceipt::succeeded(id, TaskOperationKind::Drop, step_key, target, "{}")
}

fn set_projection(registry: &mut InMemoryRegistry, id: &str, projection: RuntimeProjection) {
    let id = TaskId::new(id);
    registry.get_task_mut(&id).unwrap().runtime_projection = projection;
}

fn ts(secs: u64, nanos: u32) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::new(secs, nanos)
}

#[rstest]
#[case("Claude", AgentClient::Claude)]
#[case("Codex", AgentClient::Codex)]
#[case("Cursor", AgentClient::Cursor)]
#[case("Pi", AgentClient::Pi)]
#[case("Other", AgentClient::Other)]
fn parses_agent_client_names(#[case] name: &str, #[case] expected: AgentClient) {
    assert_eq!(parse_agent_client(name).unwrap(), expected);
}

#[rstest]
#[case("Created", LifecycleStatus::Created)]
#[case("Provisioning", LifecycleStatus::Provisioning)]
#[case("Active", LifecycleStatus::Active)]
#[case("Waiting", LifecycleStatus::Waiting)]
#[case("Reviewable", LifecycleStatus::Reviewable)]
#[case("Mergeable", LifecycleStatus::Mergeable)]
#[case("Merged", LifecycleStatus::Merged)]
#[case("Cleanable", LifecycleStatus::Cleanable)]
#[case("Removing", LifecycleStatus::Removing)]
#[case("TeardownIncomplete", LifecycleStatus::TeardownIncomplete)]
#[case("Removed", LifecycleStatus::Removed)]
#[case("Orphaned", LifecycleStatus::Orphaned)]
#[case("Error", LifecycleStatus::Error)]
fn parses_lifecycle_status_names(#[case] name: &str, #[case] expected: LifecycleStatus) {
    assert_eq!(parse_lifecycle_status(name).unwrap(), expected);
}

#[rstest]
#[case("NotStarted", AgentRuntimeStatus::NotStarted)]
#[case("Running", AgentRuntimeStatus::Running)]
#[case("Waiting", AgentRuntimeStatus::Waiting)]
#[case("Blocked", AgentRuntimeStatus::Blocked)]
#[case("Dead", AgentRuntimeStatus::Dead)]
#[case("Done", AgentRuntimeStatus::Done)]
#[case("Unknown", AgentRuntimeStatus::Unknown)]
fn parses_agent_runtime_status_names(#[case] name: &str, #[case] expected: AgentRuntimeStatus) {
    assert_eq!(parse_agent_runtime_status(name).unwrap(), expected);
}

#[rstest]
#[case("Dirty", SideFlag::Dirty)]
#[case("AgentRunning", SideFlag::AgentRunning)]
#[case("AgentDead", SideFlag::AgentDead)]
#[case("NeedsInput", SideFlag::NeedsInput)]
#[case("TestsFailed", SideFlag::TestsFailed)]
#[case("TmuxMissing", SideFlag::TmuxMissing)]
#[case("WorktreeMissing", SideFlag::WorktreeMissing)]
#[case("TaskWindowMissing", SideFlag::TaskWindowMissing)]
#[case("BranchMissing", SideFlag::BranchMissing)]
#[case("Stale", SideFlag::Stale)]
#[case("Conflicted", SideFlag::Conflicted)]
#[case("Unpushed", SideFlag::Unpushed)]
fn parses_side_flag_names(#[case] name: &str, #[case] expected: SideFlag) {
    assert_eq!(parse_side_flag(name).unwrap(), expected);
}

#[rstest]
#[case("WorktreeMissing", LiveStatusKind::WorktreeMissing)]
#[case("TmuxMissing", LiveStatusKind::TmuxMissing)]
#[case("TaskWindowMissing", LiveStatusKind::TaskWindowMissing)]
#[case("ShellIdle", LiveStatusKind::ShellIdle)]
#[case("CommandRunning", LiveStatusKind::CommandRunning)]
#[case("TestsRunning", LiveStatusKind::TestsRunning)]
#[case("AgentRunning", LiveStatusKind::AgentRunning)]
#[case("WaitingForApproval", LiveStatusKind::WaitingForApproval)]
#[case("WaitingForInput", LiveStatusKind::WaitingForInput)]
#[case("Blocked", LiveStatusKind::Blocked)]
#[case("RateLimited", LiveStatusKind::RateLimited)]
#[case("AuthRequired", LiveStatusKind::AuthRequired)]
#[case("MergeConflict", LiveStatusKind::MergeConflict)]
#[case("CiFailed", LiveStatusKind::CiFailed)]
#[case("ContextLimit", LiveStatusKind::ContextLimit)]
#[case("CommandFailed", LiveStatusKind::CommandFailed)]
#[case("Done", LiveStatusKind::Done)]
#[case("Unknown", LiveStatusKind::Unknown)]
fn parses_live_status_kind_names(#[case] name: &str, #[case] expected: LiveStatusKind) {
    assert_eq!(parse_live_status_kind(name).unwrap(), expected);
}

#[rstest]
#[case("TaskCreated", RegistryEventKind::TaskCreated)]
#[case("LifecycleChanged", RegistryEventKind::LifecycleChanged)]
#[case("SubstrateChanged", RegistryEventKind::SubstrateChanged)]
#[case("UserNote", RegistryEventKind::UserNote)]
fn parses_registry_event_kind_names(#[case] name: &str, #[case] expected: RegistryEventKind) {
    assert_eq!(parse_registry_event_kind(name).unwrap(), expected);
}

#[test]
fn sqlite_registry_store_saves_and_loads_registry_state_with_idempotent_receipts() {
    let mut registry = registry_with_task(task("task-1", "web", "fix-login"));
    note(&mut registry, "task-1", "ready");
    let receipt = StepReceipt::succeeded(
        TaskId::new("task-1"),
        TaskOperationKind::Drop,
        "tmux_session_absent",
        "ajax-web-fix-login",
        r#"{"program":"tmux"}"#,
    );
    registry.record_step_receipt(receipt.clone()).unwrap();
    registry.record_step_receipt(receipt).unwrap();
    let restored = round_trip(&registry, "save-load");

    assert_eq!(restored.list_tasks().len(), 1);
    assert_eq!(restored.list_tasks()[0].qualified_handle(), "web/fix-login");
    assert_eq!(restored.events_for_task(&TaskId::new("task-1")).len(), 2);
    let receipts = restored.step_receipts_for_task(&TaskId::new("task-1"));
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].operation, TaskOperationKind::Drop);
    assert_eq!(receipts[0].step_key, "tmux_session_absent");
    assert_eq!(receipts[0].target, "ajax-web-fix-login");
}

#[test]
fn sqlite_registry_store_persists_hard_deleted_tasks() {
    let deleted_id = TaskId::new("task-1");
    let mut registry = registry_with_task(task("task-1", "web", "fix-login"));
    registry.create_task(task("task-2", "web", "keep")).unwrap();
    note(&mut registry, "task-1", "ready");
    let receipt = drop_receipt("task-1", "worktree_absent", "worktree");
    registry.record_step_receipt(receipt).unwrap();
    let (path, store) = temp_store("hard-delete");
    store.save(&registry).unwrap();

    registry.delete_task(&deleted_id).unwrap();
    store.save(&registry).unwrap();

    assert_eq!(count_task_rows(&path, "registry_tasks", "task-1"), 0);
    assert_eq!(count_task_rows(&path, "registry_events", "task-1"), 0);
    assert_eq!(count_task_rows(&path, "step_receipts", "task-1"), 0);
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(restored.get_task(&deleted_id).is_none());
    assert!(restored.get_task(&TaskId::new("task-2")).is_some());
}

#[test]
fn sqlite_registry_store_rejects_accidental_empty_rewrite_of_non_empty_disk() {
    let registry = registry_with_task(task("task-1", "web", "fix-login"));
    let (path, store) = temp_store("empty-rewrite");
    store.save(&registry).unwrap();

    let error = store.save(&InMemoryRegistry::default()).unwrap_err();

    assert!(error
        .to_string()
        .contains("refusing to save empty registry"));
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(restored.get_task(&TaskId::new("task-1")).is_some());
}

#[rstest]
#[case("prune-removed", LifecycleStatus::Removed, &[SideFlag::NeedsInput])]
#[case(
    "prune-stale",
    LifecycleStatus::Active,
    &[SideFlag::Stale, SideFlag::WorktreeMissing, SideFlag::BranchMissing]
)]
fn sqlite_registry_store_prunes_removed_task_ghosts(
    #[case] name: &str,
    #[case] status: LifecycleStatus,
    #[case] flags: &[SideFlag],
) {
    let ghost = state_task("task-ghost", "old-task", status, flags);
    let mut registry = registry_with_task(task("task-live", "web", "fix-login"));
    registry.create_task(ghost).unwrap();
    note(&mut registry, "task-ghost", "ghost note");
    let restored = round_trip(&registry, name);

    assert!(restored.get_task(&TaskId::new("task-ghost")).is_none());
    let ghost_events = restored.events_for_task(&TaskId::new("task-ghost"));
    assert!(ghost_events.is_empty());
    assert!(restored.get_task(&TaskId::new("task-live")).is_some());
    assert_eq!(restored.list_tasks().len(), 1);
}

#[rstest]
#[case(
    "active-missing-substrate",
    LifecycleStatus::Active,
    &[SideFlag::TmuxMissing, SideFlag::WorktreeMissing]
)]
#[case(
    "teardown-incomplete-retry",
    LifecycleStatus::TeardownIncomplete,
    &[SideFlag::WorktreeMissing]
)]
#[case(
    "cleanable-missing-substrate",
    LifecycleStatus::Cleanable,
    &[SideFlag::WorktreeMissing]
)]
fn sqlite_registry_store_round_trips_persisted_task_state_and_history(
    #[case] name: &str,
    #[case] status: LifecycleStatus,
    #[case] flags: &[SideFlag],
) {
    let persisted = state_task("task-1", "fix-login", status, flags);
    let mut registry = registry_with_task(persisted);
    registry
        .create_task(task("task-live", "web", "keep"))
        .unwrap();
    note(&mut registry, "task-1", "operator context");
    let receipt = drop_receipt("task-1", "tmux_session_absent", "ajax-web");
    registry.record_step_receipt(receipt).unwrap();
    let (path, store) = temp_store(name);
    store.save(&registry).unwrap();

    assert_eq!(count_task_rows(&path, "registry_tasks", "task-1"), 1);
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();

    assert!(restored.get_task(&TaskId::new("task-live")).is_some());
    let restored_task = restored
        .get_task(&TaskId::new("task-1"))
        .expect("persisted task state should survive save/load");
    assert_eq!(restored_task.lifecycle_status, status);
    for flag in flags {
        assert!(restored_task.has_side_flag(*flag));
    }
    let events = restored.events_for_task(&TaskId::new("task-1"));
    assert!(
        events
            .iter()
            .any(|event| event.message == "operator context"),
        "events persist"
    );
    let receipts = restored.step_receipts_for_task(&TaskId::new("task-1"));
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].step_key, "tmux_session_absent");
}

#[test]
fn sqlite_registry_store_round_trips_full_task_state_from_normalized_tables() {
    let mut task = task("task-1", "web", "fix-login");
    task.lifecycle_status = LifecycleStatus::Waiting;
    task.agent_status = AgentRuntimeStatus::Blocked;
    task.created_at = ts(1_700_000_000, 123);
    task.last_activity_at = ts(1_700_000_100, 456);
    task.attention_acknowledged_at = Some(ts(1_700_000_200, 789));
    task.add_side_flag(SideFlag::NeedsInput);
    task.add_side_flag(SideFlag::Conflicted);
    task.metadata.insert("review".into(), "requested".into());
    task.agent_attempts.push(AgentAttempt {
        agent: AgentClient::Claude,
        launch_target: "tmux:%1".to_string(),
        started_at: ts(1_700_000_010, 789),
        finished_at: Some(ts(1_700_000_020, 987)),
        status: AgentRuntimeStatus::Dead,
    });
    task.git_status = Some(GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some("ajax/fix-login".to_string()),
        dirty: true,
        ahead: 2,
        behind: 1,
        merged: false,
        untracked_files: 3,
        unpushed_commits: 4,
        conflicted: true,
        last_commit: Some("abc123 Fix login".to_string()),
    });
    task.tmux_status = Some(TmuxStatus::present("ajax-web-fix-login"));
    task.task_window_status = Some(TaskWindowStatus::present("task", "/tmp/web"));
    task.live_status = Some(LiveObservation::new(
        LiveStatusKind::WaitingForInput,
        "waiting for input",
    ));
    let expected_runtime_projection = RuntimeProjection::new(
        RuntimeHealth::Healthy,
        ts(1_700_000_110, 654),
        RuntimeObservationSource::CommandResult,
    );
    let mut registry = registry_with_task(task);
    set_projection(&mut registry, "task-1", expected_runtime_projection.clone());
    let (path, store) = temp_store("full-task-round-trip");
    store.save(&registry).unwrap();

    assert_eq!(count_task_rows(&path, "registry_tasks", "task-1"), 1);
    let workflow_rows = count_task_rows(&path, "registry_task_workflow", "task-1");
    assert_eq!(workflow_rows, 1);
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();
    let restored_task = restored.get_task(&TaskId::new("task-1")).unwrap();
    let saved_task = registry.get_task(&TaskId::new("task-1")).unwrap();

    assert_eq!(restored_task.repo, "web");
    assert_eq!(restored_task.handle, "fix-login");
    assert_eq!(restored_task.lifecycle_status, LifecycleStatus::Active);
    assert_eq!(restored_task.agent_status, AgentRuntimeStatus::Blocked);
    assert_eq!(restored_task.created_at, ts(1_700_000_000, 123));
    assert_eq!(restored_task.last_activity_at, ts(1_700_000_100, 456));
    assert_eq!(
        restored_task.attention_acknowledged_at,
        Some(ts(1_700_000_200, 789))
    );
    assert!(restored_task.has_side_flag(SideFlag::NeedsInput));
    assert!(restored_task.has_side_flag(SideFlag::Conflicted));
    let review = restored_task.metadata.get("review").map(String::as_str);
    assert_eq!(review, Some("requested"));
    assert_eq!(restored_task.agent_attempts.len(), 1);
    assert_eq!(restored_task.agent_attempts[0].agent, AgentClient::Claude);
    assert_eq!(
        restored_task.agent_attempts[0].started_at,
        ts(1_700_000_010, 789)
    );
    assert_eq!(restored_task.git_status, saved_task.git_status);
    assert_eq!(restored_task.tmux_status, saved_task.tmux_status);
    assert_eq!(
        restored_task.task_window_status,
        saved_task.task_window_status
    );
    assert_eq!(restored_task.live_status, saved_task.live_status);
    assert_eq!(
        restored_task.runtime_projection,
        expected_runtime_projection
    );
}

#[rstest]
#[case(
    "runtime-probe-error",
    RuntimeProjection::with_observation_error(
        RuntimeHealth::Healthy,
        ts(1_700_000_110, 654),
        RuntimeObservationSource::TmuxProbe,
        "tmux server unavailable",
    )
)]
#[case(
    "runtime-checkout-mismatch",
    RuntimeProjection::new(
        RuntimeHealth::CheckoutMismatch,
        ts(1_700_000_120, 0),
        RuntimeObservationSource::TmuxProbe,
    )
)]
fn sqlite_registry_store_round_trips_runtime_projection(
    #[case] name: &str,
    #[case] expected: RuntimeProjection,
) {
    let mut registry = registry_with_task(task("task-1", "web", "fix-login"));
    set_projection(&mut registry, "task-1", expected.clone());
    let restored = round_trip(&registry, name);

    assert_eq!(
        restored
            .get_task(&TaskId::new("task-1"))
            .unwrap()
            .runtime_projection,
        expected
    );
}

#[test]
fn sqlite_registry_store_normalizes_legacy_waiting_to_active_runtime_condition() {
    let mut legacy_task = task("task-1", "web", "fix-login");
    legacy_task.lifecycle_status = LifecycleStatus::Waiting;
    legacy_task.agent_status = AgentRuntimeStatus::Waiting;
    let restored = round_trip(&registry_with_task(legacy_task), "legacy-waiting");
    let restored_task = restored
        .get_task(&TaskId::new("task-1"))
        .expect("legacy waiting task should survive save/load");

    assert_eq!(restored_task.lifecycle_status, LifecycleStatus::Active);
    assert_eq!(
        restored_task.live_status.as_ref().map(|status| status.kind),
        Some(LiveStatusKind::WaitingForInput)
    );
}

#[test]
fn sqlite_registry_store_persists_teardown_incomplete_for_cleanup_retry() {
    let mut registry = InMemoryRegistry::default();
    let mut incomplete = task("task-incomplete", "web", "fix-login");
    incomplete.lifecycle_status = LifecycleStatus::TeardownIncomplete;
    incomplete.tmux_status = Some(TmuxStatus {
        exists: false,
        session_name: "ajax-web-fix-login".to_string(),
    });
    incomplete.git_status = Some(GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some("ajax/fix-login".to_string()),
        dirty: false,
        ahead: 0,
        behind: 0,
        merged: false,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: None,
    });
    registry.create_task(incomplete).unwrap();
    let path = std::env::temp_dir().join(format!(
        "ajax-registry-store-{}-{}.db",
        std::process::id(),
        "sqlite-teardown-incomplete-retry"
    ));
    let store = SqliteRegistryStore::new(&path);

    store.save(&registry).unwrap();
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();

    let task = restored
        .get_task(&TaskId::new("task-incomplete"))
        .expect("teardown-incomplete task with remaining worktree should persist");
    assert_eq!(task.lifecycle_status, LifecycleStatus::TeardownIncomplete);
}

#[test]
fn sqlite_registry_store_prunes_abandoned_provisioning_ghosts() {
    let mut registry = InMemoryRegistry::default();
    let mut ghost = task("task-ghost", "web", "fix-login");
    ghost.lifecycle_status = LifecycleStatus::Provisioning;
    ghost.add_side_flag(SideFlag::WorktreeMissing);
    ghost.add_side_flag(SideFlag::BranchMissing);
    ghost.add_side_flag(SideFlag::TmuxMissing);
    registry.create_task(ghost).unwrap();
    let path = std::env::temp_dir().join(format!(
        "ajax-registry-store-{}-{}.db",
        std::process::id(),
        "sqlite-abandoned-provisioning"
    ));
    let store = SqliteRegistryStore::new(&path);

    store.save(&registry).unwrap();
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();

    assert!(restored.get_task(&TaskId::new("task-ghost")).is_none());
}

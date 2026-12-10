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

fn registry_with_task(task: Task) -> InMemoryRegistry {
    let mut registry = InMemoryRegistry::default();
    registry.create_task(task).unwrap();
    registry
}

fn scalar_i64(path: &std::path::Path, sql: &str) -> i64 {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn count_task_rows(path: &std::path::Path, table: &str, task_id: &str) -> i64 {
    let sql = format!("SELECT count(*) FROM {table} WHERE task_id = '{task_id}'");
    scalar_i64(path, &sql)
}

fn ts(secs: u64, nanos: u32) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::new(secs, nanos)
}

fn dirty_git_status() -> GitStatus {
    GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some("ajax/fix-login".to_string()),
        dirty: true,
        ahead: 1,
        behind: 0,
        merged: false,
        untracked_files: 1,
        unpushed_commits: 1,
        conflicted: false,
        last_commit: Some("abc123".to_string()),
    }
}

fn codex_attempt(finished_at: Option<SystemTime>, status: AgentRuntimeStatus) -> AgentAttempt {
    AgentAttempt {
        agent: AgentClient::Codex,
        launch_target: "tmux:%1".to_string(),
        started_at: ts(1_700_000_010, 789),
        finished_at,
        status,
    }
}

#[test]
fn sqlite_registry_store_normalizes_legacy_unknown_to_not_observed() {
    let mut legacy_task = task("task-1", "web", "fix-login");
    legacy_task.agent_status = AgentRuntimeStatus::Unknown;
    legacy_task.live_status = Some(LiveObservation::new(LiveStatusKind::Unknown, "unknown"));
    let restored = round_trip(&registry_with_task(legacy_task), "legacy-unknown");
    let restored_task = restored.get_task(&TaskId::new("task-1")).unwrap();

    assert_eq!(restored_task.agent_status, AgentRuntimeStatus::NotStarted);
    assert!(restored_task.live_status.is_none());
    assert_eq!(
        restored_task
            .runtime_projection
            .observation_error
            .as_deref(),
        Some("agent status not observed")
    );
}

#[test]
fn sqlite_registry_store_rejects_incomplete_agent_attempt_finished_timestamp() {
    let mut stored = task("task-1", "web", "fix-login");
    stored.agent_attempts.push(codex_attempt(
        Some(ts(1_700_000_020, 987)),
        AgentRuntimeStatus::Dead,
    ));
    let registry = registry_with_task(stored);
    let (path, store) = temp_store("incomplete-agent-attempt");
    store.save(&registry).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE registry_agent_attempts SET finished_at_subsec_nanos = NULL \
             WHERE task_id = ?1",
            ["task-1"],
        )
        .unwrap();
    drop(connection);

    let error = store.load().unwrap_err();
    std::fs::remove_file(&path).unwrap();

    assert_eq!(
        error,
        RegistrySnapshotError::Decode("agent attempt finished timestamp is incomplete".to_string())
    );
}

#[test]
fn sqlite_registry_store_round_trips_unfinished_agent_attempt() {
    let mut stored = task("task-1", "web", "fix-login");
    stored
        .agent_attempts
        .push(codex_attempt(None, AgentRuntimeStatus::Running));
    let restored = round_trip(&registry_with_task(stored), "unfinished-agent-attempt");
    let restored_task = restored.get_task(&TaskId::new("task-1")).unwrap();

    assert_eq!(restored_task.agent_attempts.len(), 1);
    assert_eq!(restored_task.agent_attempts[0].finished_at, None);
    assert_eq!(
        restored_task.agent_attempts[0].status,
        AgentRuntimeStatus::Running
    );
}

#[test]
fn sqlite_registry_store_round_trips_typed_event_rows_in_order() {
    let mut registry = registry_with_task(task("task-1", "web", "fix-login"));
    registry.events.clear();
    registry.events.push(RegistryEvent {
        task_id: TaskId::new("task-1"),
        kind: RegistryEventKind::UserNote,
        message: "first".to_string(),
        occurred_at: ts(1_700_000_030, 111),
    });
    registry.events.push(RegistryEvent {
        task_id: TaskId::new("task-1"),
        kind: RegistryEventKind::LifecycleChanged,
        message: "second".to_string(),
        occurred_at: ts(1_700_000_040, 222),
    });
    let (path, store) = temp_store("event-round-trip");
    store.save(&registry).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    let payload_columns = table_columns(&connection, "registry_events")
        .into_iter()
        .filter(|column| column == "payload")
        .count();
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();
    let events = restored.events_for_task(&TaskId::new("task-1"));

    assert_eq!(payload_columns, 0);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, RegistryEventKind::UserNote);
    assert_eq!(events[0].message, "first");
    assert_eq!(events[0].occurred_at, ts(1_700_000_030, 111));
    assert_eq!(events[1].kind, RegistryEventKind::LifecycleChanged);
    assert_eq!(events[1].message, "second");
    assert_eq!(events[1].occurred_at, ts(1_700_000_040, 222));
}

#[test]
fn sqlite_registry_store_round_trips_substrate_events_and_evidence() {
    let mut registry = registry_with_task(task("task-1", "web", "fix-login"));
    registry
        .update_git_status(&TaskId::new("task-1"), dirty_git_status())
        .unwrap();
    let restored = round_trip(&registry, "substrate-event-round-trip");
    let restored_task = restored.get_task(&TaskId::new("task-1")).unwrap();
    let events = restored.events_for_task(&TaskId::new("task-1"));

    assert_eq!(
        restored_task
            .git_status
            .as_ref()
            .and_then(|status| status.last_commit.as_deref()),
        Some("abc123")
    );
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].kind, RegistryEventKind::SubstrateChanged);
    assert_eq!(events[1].message, "git evidence changed");
}

#[test]
fn sqlite_registry_store_round_trips_substrate_evidence_tables() {
    let mut seeded = task("task-1", "web", "fix-login");
    seeded.lifecycle_status = LifecycleStatus::Active;
    seeded.git_status = Some(dirty_git_status());
    seeded.tmux_status = Some(TmuxStatus::present("ajax-web-fix-login"));
    seeded.task_window_status = Some(TaskWindowStatus::present("task", "/tmp/web"));
    let mut registry = registry_with_task(seeded);
    let mut absent = task("task-2", "web", "no-evidence");
    absent.lifecycle_status = LifecycleStatus::Active;
    registry.create_task(absent).unwrap();
    let (path, store) = temp_store("substrate-evidence-tables");
    store.save(&registry).unwrap();

    for table in [
        "registry_task_git_evidence",
        "registry_task_tmux_evidence",
        "registry_task_window_evidence",
    ] {
        assert_eq!(count_task_rows(&path, table, "task-1"), 1, "{table}");
        assert_eq!(count_task_rows(&path, table, "task-2"), 0, "{table}");
    }
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();
    let saved_task = registry.get_task(&TaskId::new("task-1")).unwrap();
    let restored_task = restored.get_task(&TaskId::new("task-1")).unwrap();
    let absent_task = restored.get_task(&TaskId::new("task-2")).unwrap();

    assert_eq!(restored_task.git_status, saved_task.git_status);
    assert_eq!(restored_task.tmux_status, saved_task.tmux_status);
    assert_eq!(
        restored_task.task_window_status,
        saved_task.task_window_status
    );
    assert!(absent_task.git_status.is_none());
    assert!(absent_task.tmux_status.is_none());
    assert!(absent_task.task_window_status.is_none());
}

#[test]
fn sqlite_registry_store_creates_normalized_task_tables_at_current_schema_version() {
    let (path, store) = temp_store("sqlite-normalized-schema");
    store.save(&InMemoryRegistry::default()).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    let task_columns = table_columns(&connection, "registry_tasks");

    assert_eq!(scalar_i64(&path, "PRAGMA user_version"), 10);
    for required in [
        "task_id",
        "repo",
        "handle",
        "title",
        "branch",
        "base_branch",
        "worktree_path",
        "tmux_session",
        "task_window",
        "selected_agent",
    ] {
        assert!(task_columns.contains(&required.to_string()), "{required}");
    }
    for (table, column) in [
        ("registry_task_workflow", "lifecycle_status"),
        ("registry_task_workflow", "agent_status"),
        ("registry_task_live_status", "live_status_kind"),
        ("registry_task_runtime_projection", "runtime_health"),
        ("registry_task_git_evidence", "git_worktree_exists"),
        ("registry_task_tmux_evidence", "tmux_exists"),
        ("registry_task_window_evidence", "task_window_exists"),
    ] {
        assert!(!task_columns.contains(&column.to_string()), "{column}");
        let columns = table_columns(&connection, table);
        assert!(columns.contains(&column.to_string()), "{column}");
    }
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn sqlite_registry_store_ignores_existing_removed_task_tombstones_on_load() {
    let (path, store) = temp_store("sqlite-load-skips-removed");
    let mut live = task("task-1", "web", "fix-login");
    live.lifecycle_status = LifecycleStatus::Active;
    let mut registry = registry_with_task(live);
    let mut removed = task("task-2", "web", "old-task");
    removed.lifecycle_status = LifecycleStatus::Removed;
    registry.create_task(removed).unwrap();
    store.save(&registry).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE registry_task_workflow SET lifecycle_status = 'Removed' WHERE task_id = 'task-1'",
            [],
        )
        .unwrap();
    drop(connection);

    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();

    assert!(restored.get_task(&TaskId::new("task-1")).is_none());
    assert!(restored.get_task(&TaskId::new("task-2")).is_none());
}

#[test]
fn sqlite_registry_store_round_trips_removed_tasks_with_remaining_git_substrate() {
    let mut removed = task("task-1", "web", "fix-login");
    removed.lifecycle_status = LifecycleStatus::Removed;
    removed.git_status = Some(GitStatus {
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
    let restored = round_trip(&registry_with_task(removed), "removed-with-substrate");

    let restored_task = restored
        .get_task(&TaskId::new("task-1"))
        .expect("Removed tasks with remaining git substrate must survive SQLite reload");
    assert_eq!(restored_task.lifecycle_status, LifecycleStatus::Removed);
    assert_eq!(
        restored_task
            .git_status
            .as_ref()
            .map(|status| status.worktree_exists),
        Some(true)
    );
}

#[test]
fn sqlite_registry_store_preserves_side_tables_with_normalized_schema() {
    let mut kept = task("task-1", "web", "fix-login");
    kept.lifecycle_status = LifecycleStatus::Active;
    kept.add_side_flag(SideFlag::NeedsInput);
    kept.metadata
        .insert("review".to_string(), "requested".to_string());
    kept.agent_attempts
        .push(codex_attempt(None, AgentRuntimeStatus::Running));
    let mut registry = registry_with_task(kept);
    registry
        .record_event(TaskId::new("task-1"), RegistryEventKind::UserNote, "ready")
        .unwrap();
    registry
        .record_step_receipt(StepReceipt::succeeded(
            TaskId::new("task-1"),
            TaskOperationKind::Drop,
            "tmux_session_absent",
            "ajax-web-fix-login",
            r#"{"program":"tmux"}"#,
        ))
        .unwrap();
    let mut pruned = task("task-2", "web", "old-task");
    pruned.lifecycle_status = LifecycleStatus::Removed;
    pruned.add_side_flag(SideFlag::Stale);
    registry.create_task(pruned).unwrap();
    let (path, store) = temp_store("sqlite-side-table-cleanup");

    store.save(&registry).unwrap();
    for table in [
        "registry_tasks",
        "registry_task_workflow",
        "registry_task_side_flags",
        "registry_task_metadata",
        "registry_agent_attempts",
        "registry_events",
        "step_receipts",
    ] {
        assert_eq!(count_task_rows(&path, table, "task-2"), 0, "{table}");
    }
    let revision_sql = "SELECT value FROM registry_meta WHERE key = 'revision'";
    assert_eq!(scalar_i64(&path, revision_sql), 1);
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();

    assert!(restored.get_task(&TaskId::new("task-1")).is_some());
    assert!(restored.get_task(&TaskId::new("task-2")).is_none());
}

#[test]
fn sqlite_registry_store_does_not_persist_removed_task_tombstones() {
    let path = std::env::temp_dir().join(format!(
        "ajax-registry-store-{}-{}.db",
        std::process::id(),
        "sqlite-purges-removed"
    ));
    let mut registry = InMemoryRegistry::default();
    let mut kept = task("task-1", "web", "fix-login");
    kept.lifecycle_status = LifecycleStatus::Active;
    registry.create_task(kept).unwrap();
    let mut removed = task("task-2", "web", "old-task");
    removed.lifecycle_status = LifecycleStatus::Removed;
    registry.create_task(removed).unwrap();
    registry
        .get_task_mut(&TaskId::new("task-2"))
        .unwrap()
        .lifecycle_status = LifecycleStatus::Removed;
    let store = SqliteRegistryStore::new(&path);

    store.save(&registry).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    let removed_count: i64 = connection
        .query_row(
            "SELECT count(*) FROM registry_tasks WHERE task_id = 'task-2'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let removed_event_count: i64 = connection
        .query_row(
            "SELECT count(*) FROM registry_events WHERE task_id = 'task-2'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();

    assert_eq!(removed_count, 0);
    assert_eq!(removed_event_count, 0);
    assert!(restored.get_task(&TaskId::new("task-1")).is_some());
    assert!(restored.get_task(&TaskId::new("task-2")).is_none());
}

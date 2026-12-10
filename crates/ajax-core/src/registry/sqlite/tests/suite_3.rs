use super::super::*;
use super::*;

fn temp_db(fixture_name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "ajax-registry-store-{}-{}.db",
        std::process::id(),
        fixture_name
    ))
}

fn waiting_for_input() -> LiveObservation {
    LiveObservation::new(LiveStatusKind::WaitingForInput, "waiting for input")
}

fn registry_with_live_status(observed_at: SystemTime) -> InMemoryRegistry {
    let mut registry = InMemoryRegistry::default();
    let mut seeded = task("task-1", "web", "fix-login");
    seeded.lifecycle_status = LifecycleStatus::Active;
    seeded.live_status = Some(waiting_for_input());
    seeded.live_status_observed_at = Some(observed_at);
    registry.create_task(seeded).unwrap();
    let stored = registry.get_task_mut(&TaskId::new("task-1")).unwrap();
    stored.live_status = Some(waiting_for_input());
    stored.live_status_observed_at = Some(observed_at);
    registry
}

fn task_row_count(connection: &rusqlite::Connection, table: &str) -> i64 {
    let sql = format!("SELECT count(*) FROM {table} WHERE task_id = 'task-1'");
    connection.query_row(&sql, [], |row| row.get(0)).unwrap()
}

fn half_present_update(table: &str, timestamp: &str) -> String {
    format!(
        "UPDATE {table} SET {timestamp}_unix_seconds = 1700000000, \
         {timestamp}_subsec_nanos = NULL WHERE task_id = 'task-1'"
    )
}

fn legacy_payload_schema(tasks_payload: bool, events_payload: bool) -> String {
    let mut schema = String::from("CREATE TABLE registry_tasks (task_id TEXT PRIMARY KEY NOT NULL");
    let payload = ", payload TEXT NOT NULL";
    schema.push_str(if tasks_payload { payload } else { "" });
    schema.push_str("); CREATE TABLE registry_events (sequence INTEGER PRIMARY KEY NOT NULL,");
    schema.push_str(" task_id TEXT NOT NULL, kind TEXT NOT NULL, message TEXT NOT NULL");
    schema.push_str(if events_payload { payload } else { "" });
    schema.push_str("); PRAGMA user_version = 1;");
    schema
}

#[test]
fn sqlite_registry_store_uses_typed_columns_not_json_payloads() {
    let path = temp_db("typed-columns");
    let store = SqliteRegistryStore::new(&path);

    store.save(&InMemoryRegistry::default()).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    let task_columns = table_columns(&connection, "registry_tasks");
    let workflow_columns = table_columns(&connection, "registry_task_workflow");
    let live_columns = table_columns(&connection, "registry_task_live_status");
    let event_columns = table_columns(&connection, "registry_events");
    std::fs::remove_file(&path).unwrap();

    assert!(!task_columns.contains(&"payload".to_string()));
    assert!(!event_columns.contains(&"payload".to_string()));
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
    for required in [
        "lifecycle_status",
        "agent_status",
        "created_at_unix_seconds",
        "last_activity_at_unix_seconds",
        "attention_acknowledged_at_unix_seconds",
        "attention_acknowledged_at_subsec_nanos",
    ] {
        assert!(
            workflow_columns.contains(&required.to_string()),
            "{required}"
        );
    }
    for required in [
        "live_status_kind",
        "live_status_summary",
        "live_status_observed_at_unix_seconds",
        "live_status_observed_at_subsec_nanos",
    ] {
        assert!(live_columns.contains(&required.to_string()), "{required}");
    }
    for required in [
        "sequence",
        "task_id",
        "kind",
        "message",
        "occurred_at_unix_seconds",
    ] {
        assert!(event_columns.contains(&required.to_string()), "{required}");
    }
}

#[test]
fn sqlite_registry_round_trips_attention_acknowledged_at() {
    let path = temp_db("ack-round-trip");
    let mut registry = InMemoryRegistry::default();
    let mut seeded = task("task-1", "web", "fix-login");
    let acknowledged_at = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_500, 123_456_789);
    seeded.attention_acknowledged_at = Some(acknowledged_at);
    registry.create_task(seeded).unwrap();
    let store = SqliteRegistryStore::new(&path);

    store.save(&registry).unwrap();
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();
    let restored_task = restored.get_task(&TaskId::new("task-1")).unwrap();

    assert_eq!(
        restored_task.attention_acknowledged_at,
        Some(acknowledged_at)
    );
}

#[test]
fn sqlite_registry_store_round_trips_live_and_runtime_tables() {
    let path = temp_db("live-runtime-tables");
    let live_observed_at = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_400, 987_654_321);
    let runtime_observed_at = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_500, 123_456_789);
    let mut registry = registry_with_live_status(live_observed_at);
    let runtime_projection = RuntimeProjection::with_observation_error(
        RuntimeHealth::Healthy,
        runtime_observed_at,
        RuntimeObservationSource::TmuxProbe,
        "tmux server unavailable",
    );
    let stored = registry.get_task_mut(&TaskId::new("task-1")).unwrap();
    stored.runtime_projection = runtime_projection.clone();
    let store = SqliteRegistryStore::new(&path);

    store.save(&registry).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    let live_rows = task_row_count(&connection, "registry_task_live_status");
    let runtime_rows = task_row_count(&connection, "registry_task_runtime_projection");
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();
    let restored_task = restored.get_task(&TaskId::new("task-1")).unwrap();

    assert_eq!(live_rows, 1);
    assert_eq!(runtime_rows, 1);
    assert_eq!(
        restored_task.live_status.as_ref().map(|status| status.kind),
        Some(LiveStatusKind::WaitingForInput)
    );
    assert_eq!(
        restored_task.live_status_observed_at,
        Some(live_observed_at)
    );
    assert_eq!(restored_task.runtime_projection, runtime_projection);
}

#[rstest]
#[case::live_status("registry_task_live_status", "live_status_observed_at")]
#[case::acknowledgment("registry_task_workflow", "attention_acknowledged_at")]
fn sqlite_registry_rejects_half_present_timestamp(#[case] table: &str, #[case] timestamp: &str) {
    let path = temp_db(table);
    let observed_at = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_400, 987_654_321);
    let registry = registry_with_live_status(observed_at);
    let store = SqliteRegistryStore::new(&path);

    store.save(&registry).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    let live_rows = task_row_count(&connection, "registry_task_live_status");
    connection
        .execute(&half_present_update(table, timestamp), [])
        .unwrap();
    drop(connection);

    let result = store.load();
    std::fs::remove_file(&path).unwrap();

    assert_eq!(live_rows, 1);
    assert!(
        matches!(result, Err(RegistrySnapshotError::Decode(_))),
        "{result:?}"
    );
}

#[rstest]
#[case::future_schema("future-schema", 999, "")]
#[case::below_minimum_schema("below-minimum-schema", 7, "; upgrade through ajax-cli v0.59.0 first")]
fn sqlite_registry_store_rejects_unsupported_schema_version_without_touching_it(
    #[case] fixture_name: &str,
    #[case] version: i64,
    #[case] upgrade_hint: &str,
) {
    let path = temp_db(fixture_name);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(&format!("PRAGMA user_version = {version};"))
        .unwrap();
    drop(connection);
    let store = SqliteRegistryStore::new(&path);

    let error = store.load().unwrap_err();
    let connection = rusqlite::Connection::open(&path).unwrap();
    let stored_version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    std::fs::remove_file(&path).unwrap();

    let supported = crate::registry::sqlite::migrations::SQLITE_SCHEMA_VERSION;
    assert_eq!(
        error,
        RegistrySnapshotError::IncompatibleSchema {
            found: version,
            supported
        }
    );
    assert_eq!(
        error.to_string(),
        format!("incompatible state schema: found {version}, supported {supported}{upgrade_hint}")
    );
    assert_eq!(stored_version, version);
}

#[rstest]
#[case::tasks_payload(true, false)]
#[case::events_payload(false, true)]
#[case::both_payloads(true, true)]
fn sqlite_registry_store_rejects_legacy_payload_schema(
    #[case] tasks_payload: bool,
    #[case] events_payload: bool,
) {
    let path = temp_db(&format!("legacy-payload-{tasks_payload}-{events_payload}"));
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(&legacy_payload_schema(tasks_payload, events_payload))
        .unwrap();
    drop(connection);
    let store = SqliteRegistryStore::new(&path);

    let error = store.load().unwrap_err();
    std::fs::remove_file(&path).unwrap();

    assert_eq!(error, RegistrySnapshotError::LegacySqlitePayloadSchema);
    assert_eq!(
        error.to_string(),
        "legacy SQLite payload schema is unsupported after the typed state rewrite; \
         remove the state database to start fresh"
    );
}

#[test]
fn sqlite_registry_round_trips_live_status_observed_at() {
    let path = std::env::temp_dir().join(format!(
        "ajax-registry-store-{}-{}.db",
        std::process::id(),
        "live-observed-round-trip"
    ));
    let mut registry = InMemoryRegistry::default();
    let mut seeded = task("task-1", "web", "fix-login");
    let observed_at = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_400, 987_654_321);
    seeded.live_status = Some(LiveObservation::new(
        LiveStatusKind::WaitingForInput,
        "waiting for input",
    ));
    seeded.live_status_observed_at = Some(observed_at);
    registry.create_task(seeded).unwrap();
    let store = SqliteRegistryStore::new(&path);

    store.save(&registry).unwrap();
    let restored = store.load().unwrap();
    std::fs::remove_file(&path).unwrap();

    assert_eq!(
        restored
            .get_task(&TaskId::new("task-1"))
            .unwrap()
            .live_status_observed_at,
        Some(observed_at)
    );
}

#[test]
fn sqlite_registry_rejects_half_present_acknowledgment_timestamp() {
    let path = std::env::temp_dir().join(format!(
        "ajax-registry-store-{}-{}.db",
        std::process::id(),
        "ack-half-present"
    ));
    let mut registry = InMemoryRegistry::default();
    registry
        .create_task(task("task-1", "web", "fix-login"))
        .unwrap();
    let store = SqliteRegistryStore::new(&path);
    store.save(&registry).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE registry_task_workflow \
             SET attention_acknowledged_at_unix_seconds = 1700000000, \
                 attention_acknowledged_at_subsec_nanos = NULL \
             WHERE task_id = 'task-1'",
            [],
        )
        .unwrap();
    drop(connection);

    let result = store.load();
    std::fs::remove_file(&path).unwrap();

    assert!(matches!(result, Err(RegistrySnapshotError::Decode(_))));
}

use super::super::connection_pool::{fresh_opens, idle_count};
use super::super::migrations::SQLITE_SCHEMA_VERSION;
use super::super::*;
use super::*;

fn registry_with(task_ids: &[(&str, &str)]) -> InMemoryRegistry {
    let mut registry = InMemoryRegistry::default();
    for (id, handle) in task_ids {
        registry.create_task(task(id, "web", handle)).unwrap();
    }
    registry
}

fn reuse_path(tag: &str) -> std::path::PathBuf {
    let file = format!("ajax-registry-reuse-{}-{tag}.db", std::process::id());
    std::env::temp_dir().join(file)
}

fn persisted_task_ids(path: &std::path::Path) -> Vec<String> {
    let connection = rusqlite::Connection::open(path).unwrap();
    let mut statement = connection
        .prepare("SELECT task_id FROM registry_tasks ORDER BY task_id")
        .unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

fn with_store(tag: &str, body: impl FnOnce(&std::path::Path, &SqliteRegistryStore)) {
    let path = reuse_path(tag);
    body(&path, &SqliteRegistryStore::new(&path));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn consecutive_store_calls_reuse_one_connection_and_migrate_once() {
    with_store("reuse", |path, store| {
        let registry = registry_with(&[("task-a", "alpha")]);
        store.save(&registry).unwrap();
        for _ in 0..10 {
            store.load().unwrap();
            store.current_revision().unwrap();
            store.save(&registry).unwrap();
        }
        assert_eq!(fresh_opens(path), 1);
        assert_eq!(idle_count(path), 1);
    });
}

#[test]
fn deleted_database_file_is_reopened_and_new_writes_land_in_the_new_file() {
    with_store("deleted", |path, store| {
        store.save(&registry_with(&[("task-old", "old")])).unwrap();
        assert_eq!(fresh_opens(path), 1);
        std::fs::remove_file(path).unwrap();
        store.save(&registry_with(&[("task-new", "new")])).unwrap();
        assert_eq!(fresh_opens(path), 2);
        assert_eq!(persisted_task_ids(path), vec!["task-new"]);
    });
}

#[test]
fn replaced_database_file_is_reopened_and_new_writes_land_in_the_replacement() {
    with_store("replaced", |path, store| {
        let replacement = reuse_path("replacement");
        store.save(&registry_with(&[("task-old", "old")])).unwrap();
        SqliteRegistryStore::new(&replacement)
            .save(&registry_with(&[("task-replacement", "replacement")]))
            .unwrap();
        std::fs::rename(&replacement, path).unwrap();
        let loaded = store.load().unwrap();
        let after = registry_with(&[("task-after", "after")]);
        store.save(&after).unwrap();
        assert_eq!(fresh_opens(path), 2);
        assert!(loaded.get_task(&TaskId::new("task-replacement")).is_some());
        assert!(loaded.get_task(&TaskId::new("task-old")).is_none());
        assert_eq!(persisted_task_ids(path), vec!["task-after"]);
    });
}

#[test]
fn connection_with_open_transaction_is_not_returned_to_the_pool() {
    with_store("open-transaction", |path, store| {
        store.current_revision().unwrap();
        assert_eq!(idle_count(path), 1);
        store.open().unwrap().execute_batch("BEGIN").unwrap();
        assert_eq!(idle_count(path), 0);
        store.current_revision().unwrap();
        assert_eq!(fresh_opens(path), 2);
    });
}

#[test]
fn changed_user_version_on_disk_surfaces_incompatible_schema_and_drops_pool() {
    with_store("user-version", |path, store| {
        store.current_revision().unwrap();
        assert_eq!(idle_count(path), 1);
        rusqlite::Connection::open(path)
            .unwrap()
            .execute_batch("PRAGMA user_version = 99;")
            .unwrap();
        let expected = RegistrySnapshotError::IncompatibleSchema {
            found: 99,
            supported: SQLITE_SCHEMA_VERSION,
        };
        assert_eq!(store.current_revision().unwrap_err(), expected);
        assert_eq!(idle_count(path), 0);
        assert_eq!(fresh_opens(path), 1);
        assert_eq!(store.current_revision().unwrap_err(), expected);
        assert_eq!(fresh_opens(path), 2);
    });
}

#[test]
fn concurrent_store_calls_complete_without_deadlock_or_busy_errors() {
    with_store("concurrent", |path, store| {
        let registry = registry_with(&[("task-a", "alpha"), ("task-b", "beta")]);
        store.save(&registry).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..50 {
                        store.save(&registry).unwrap();
                        assert_eq!(store.load().unwrap().tasks.len(), 2);
                    }
                });
            }
        });
        assert!(idle_count(path) <= 4);
    });
}

use super::super::*;
use super::*;

#[test]
fn sqlite_store_rejects_stale_expected_revision_without_overwriting_newer_state() {
    let path = std::env::temp_dir().join(format!("ajax-store-{}-stale.db", std::process::id()));
    let store = SqliteRegistryStore::new(&path);
    let seeded = task("task-1", "web", "fix-login");
    let id = TaskId::new("task-1");
    let mut first = InMemoryRegistry::default();
    first.create_task(seeded).unwrap();
    store.save(&first).unwrap();
    let revision = store.current_revision().unwrap();
    let mut newer = first.clone();
    newer.get_task_mut(&id).unwrap().title = "newer".to_string();
    store.save_if_revision(&newer, revision).unwrap();
    let stale = RegistrySnapshotError::RevisionConflict {
        expected: revision,
        actual: revision + 1,
    };
    assert_eq!(store.save_if_revision(&first, revision).unwrap_err(), stale);
    assert_eq!(store.load().unwrap().get_task(&id).unwrap().title, "newer");
    std::fs::remove_file(path).unwrap();
}

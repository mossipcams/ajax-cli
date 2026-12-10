use super::{
    refresh_cockpit_snapshot_with_paths, save_cockpit_state_to_sqlite, InteractiveCockpitHandler,
};
use crate::context::{load_context, load_tracked_context, state_file_mtime, ContextSaveState};
use crate::{CliContextPaths, CliError};
use ajax_core::{
    adapters::RecordingCommandRunner,
    commands::CommandContext,
    config::Config,
    models::{AgentClient, LifecycleStatus, Task, TaskId},
    registry::{InMemoryRegistry, Registry as _, SqliteRegistryStore},
};
use ajax_tui::{CockpitEventHandler, CockpitSnapshot};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn sample_active_task(handle: &str) -> Task {
    let mut task = Task::new(
        TaskId::new(format!("web/{handle}")),
        "web",
        handle,
        handle,
        format!("ajax/{handle}"),
        "main",
        format!("/tmp/worktrees/web-{handle}"),
        format!("ajax-web-{handle}"),
        "task",
        AgentClient::Codex,
    );
    task.lifecycle_status = LifecycleStatus::Active;
    task
}

fn seeded_paths(label: &str) -> CliContextPaths {
    let started = SystemTime::now();
    let nanos = started.duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("ajax-cockpit-{label}-{nanos}"));
    std::fs::create_dir_all(&root).unwrap();
    let paths = CliContextPaths::new(root.join("config.toml"), root.join("state.db"));
    write_registry(&paths, &["a"]);
    paths
}

fn write_registry(paths: &CliContextPaths, handles: &[&str]) {
    let mut registry = InMemoryRegistry::default();
    for handle in handles {
        registry.create_task(sample_active_task(handle)).unwrap();
    }
    let store = SqliteRegistryStore::new(&paths.state_file);
    store.save(&registry).unwrap();
}

fn stored_registry(paths: &CliContextPaths) -> InMemoryRegistry {
    let store = SqliteRegistryStore::new(&paths.state_file);
    store.load_tasks_only().expect("reload SQLite")
}

fn set_metadata(registry: &mut InMemoryRegistry, handle: &str, key: &str, value: &str) {
    let task = registry.get_task_mut(&TaskId::new(format!("web/{handle}")));
    task.expect("seeded task")
        .metadata
        .insert(key.to_string(), value.to_string());
}

fn assert_handles(snapshot: &CockpitSnapshot, expected: &[&str]) {
    let mut handles = Vec::new();
    for card in &snapshot.cards {
        handles.push(card.qualified_handle.as_str());
    }
    for handle in expected {
        assert!(handles.contains(handle), "missing {handle}");
    }
}

struct Persistence {
    paths: CliContextPaths,
    context: CommandContext<InMemoryRegistry>,
    save_state: Option<ContextSaveState>,
    last_loaded_mtime: Option<SystemTime>,
    cached_snapshot: Option<CockpitSnapshot>,
}

impl Persistence {
    fn new(label: &str) -> Self {
        let paths = seeded_paths(label);
        let tracked = load_tracked_context(&paths).unwrap();
        let last_loaded_mtime = state_file_mtime(&paths);
        Self {
            paths,
            context: tracked.context,
            save_state: Some(tracked.save_state),
            last_loaded_mtime,
            cached_snapshot: None,
        }
    }

    fn untracked(mut self) -> Self {
        self.save_state = None;
        self
    }

    fn saved_state(&self) -> &ContextSaveState {
        self.save_state.as_ref().expect("tracked save state")
    }

    fn refresh(&mut self) -> CockpitSnapshot {
        let mut runner = RecordingCommandRunner::default();
        let mut state_changed = false;
        refresh_cockpit_snapshot_with_paths(
            &mut self.context,
            &mut runner,
            &mut state_changed,
            &mut self.cached_snapshot,
            Some(&self.paths),
            &mut self.last_loaded_mtime,
            self.save_state.as_mut(),
        )
        .expect("refresh cockpit snapshot")
    }

    fn handler_refresh(&mut self) -> CockpitSnapshot {
        let mut runner = RecordingCommandRunner::default();
        let mut state_changed = false;
        let mut retained_repair_plan = None;
        InteractiveCockpitHandler {
            context: &mut self.context,
            runner: &mut runner,
            state_changed: &mut state_changed,
            cached_snapshot: &mut self.cached_snapshot,
            paths: Some(&self.paths),
            last_loaded_mtime: &mut self.last_loaded_mtime,
            save_state: self.save_state.as_mut(),
            retained_repair_plan: &mut retained_repair_plan,
        }
        .on_refresh()
        .expect("refresh handler")
        .expect("handler snapshot")
    }

    fn save(&mut self) -> Result<(), CliError> {
        save_cockpit_state_to_sqlite(
            &self.paths,
            &self.context,
            self.save_state.as_mut().expect("tracked save state"),
            &mut self.last_loaded_mtime,
        )
    }
}

impl Drop for Persistence {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.paths.state_file.parent().unwrap());
    }
}

#[test]
fn refresh_cockpit_snapshot_with_paths_reloads_sqlite_when_mtime_advances() {
    let mut persistence = Persistence::new("reload-on-mtime").untracked();
    let first = persistence.refresh();
    assert_eq!(first.cards.len(), 1);
    assert_handles(&first, &["web/a"]);

    thread::sleep(Duration::from_millis(50));
    write_registry(&persistence.paths, &["a", "b"]);

    let mtime_before_reload = persistence.last_loaded_mtime;
    let second = persistence.refresh();
    assert_handles(&second, &["web/a", "web/b"]);
    assert_eq!(second.cards.len(), 2);
    assert_ne!(mtime_before_reload, persistence.last_loaded_mtime);
}

#[test]
fn cockpit_save_reloads_sqlite_and_uses_it_as_the_baseline_even_when_mtime_is_unchanged() {
    for track_mtime_before_concurrent_write in [true, false] {
        let mut persistence = Persistence::new("reload-save");
        if track_mtime_before_concurrent_write {
            thread::sleep(Duration::from_millis(50));
        }

        let mut concurrent = InMemoryRegistry::default();
        concurrent.create_task(sample_active_task("a")).unwrap();
        set_metadata(&mut concurrent, "a", "web", "persisted");
        let store = SqliteRegistryStore::new(&persistence.paths.state_file);
        store.save(&concurrent).unwrap();
        if !track_mtime_before_concurrent_write {
            persistence.last_loaded_mtime = state_file_mtime(&persistence.paths);
        }

        persistence.refresh();
        let registry = &mut persistence.context.registry;
        set_metadata(registry, "a", "native", "persisted");
        persistence.save().expect("save");

        let reloaded = load_context(&persistence.paths).expect("reload saved state");
        let id = TaskId::new("web/a");
        let task = reloaded.registry.get_task(&id).expect("saved task");
        assert_eq!(task.metadata["web"], "persisted");
        assert_eq!(task.metadata["native"], "persisted");
    }
}

#[test]
fn interactive_cockpit_handler_on_refresh_reloads_sqlite_via_paths() {
    let mut persistence = Persistence::new("handler-on-refresh").untracked();
    assert_eq!(persistence.handler_refresh().cards.len(), 1);

    thread::sleep(Duration::from_millis(50));
    write_registry(&persistence.paths, &["a", "b"]);

    let second = persistence.handler_refresh();
    assert_handles(&second, &["web/a", "web/b"]);
}

#[test]
fn save_cockpit_state_to_sqlite_persists_in_memory_mutations() {
    let mut persistence = Persistence::new("save-during-loop");
    let id = TaskId::new("web/a");
    let registry = &mut persistence.context.registry;
    let task = registry.get_task_mut(&id).expect("seeded task");
    task.title = "Renamed by native cockpit".to_string();
    persistence.save().expect("save");

    let stored = stored_registry(&persistence.paths);
    let task = stored.get_task(&id).expect("persisted task").clone();
    assert_eq!(task.title, "Renamed by native cockpit");
    assert!(persistence.last_loaded_mtime.is_some());
}

#[test]
fn cockpit_save_guard_error_returns_to_cockpit() {
    let mut persistence = Persistence::new("save-guard-recovery");
    let store = SqliteRegistryStore::new(&persistence.paths.state_file);
    let id = TaskId::new("web/a");
    persistence.context.registry = InMemoryRegistry::default();

    let error = persistence.save().unwrap_err();
    assert!(matches!(error, CliError::ContextSave(_)), "{error:?}");

    let flash = super::recover_cockpit_save_error(
        &persistence.paths,
        &mut persistence.context,
        persistence.save_state.as_mut().expect("tracked save state"),
        &mut persistence.last_loaded_mtime,
        error,
    )
    .expect("recoverable save error should not re-raise")
    .expect("recovered save error should produce a flash message");
    assert!(flash.contains("refusing to save empty registry"));

    let reloaded = persistence.context.registry.get_task(&id).expect("task");
    assert_eq!(reloaded.lifecycle_status, LifecycleStatus::Active);
    let state = persistence.saved_state();
    assert_eq!(state.loaded_revision, store.current_revision().unwrap());
    assert!(state.loaded_registry.get_task(&id).is_some());
    assert!(stored_registry(&persistence.paths).get_task(&id).is_some());
}

fn temp_state_paths(label: &str) -> CliContextPaths {
    let root = std::env::temp_dir().join(format!(
        "ajax-cockpit-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    CliContextPaths::new(root.join("config.toml"), root.join("state.db"))
}

#[test]
fn save_cockpit_state_to_sqlite_rejects_empty_save_over_non_empty_disk() {
    let paths = temp_state_paths("empty-save-guard");
    let mut initial = InMemoryRegistry::default();
    initial.create_task(sample_active_task("a")).unwrap();
    let store = SqliteRegistryStore::new(&paths.state_file);
    store.save(&initial).unwrap();
    let context = CommandContext::new(Config::default(), InMemoryRegistry::default());
    let mut save_state = ContextSaveState {
        loaded_registry: InMemoryRegistry::default(),
        loaded_revision: store.current_revision().unwrap(),
        allow_empty_registry_once: false,
    };
    let mut last_loaded_mtime = state_file_mtime(&paths);

    let error =
        save_cockpit_state_to_sqlite(&paths, &context, &mut save_state, &mut last_loaded_mtime)
            .unwrap_err();

    assert!(error
        .to_string()
        .contains("refusing to save empty registry"));
    let on_disk = SqliteRegistryStore::new(&paths.state_file)
        .load_tasks_only()
        .expect("reload SQLite after rejected cockpit save");
    assert!(on_disk.get_task(&TaskId::new("web/a")).is_some());

    let _ = std::fs::remove_dir_all(paths.state_file.parent().unwrap());
}

use super::{
    context_paths_from_matches_and_env, load_context, load_tracked_context,
    save_context_with_state, save_tracked_context, CliContextPaths, ContextSaveState,
    TrackedContext,
};
use crate::{build_cli, CliError};
use ajax_core::{
    commands::CommandContext,
    config::{Config, RuntimePathRequest, WorktreePlacement},
    models::{AgentClient, LifecycleStatus, Task, TaskId},
    registry::{InMemoryRegistry, Registry, RegistryEventKind, SqliteRegistryStore},
};
use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn sample_task(id: &str, handle: &str, title: &str) -> Task {
    Task::new(
        TaskId::new(id),
        "web",
        handle,
        title,
        format!("ajax/{handle}"),
        "main",
        format!("/tmp/worktrees/web-{handle}"),
        format!("ajax-web-{handle}"),
        "task",
        AgentClient::Codex,
    )
}

fn login_task() -> Task {
    sample_task("web/fix-login", "fix-login", "Fix login")
}

fn sidebar_task() -> Task {
    sample_task("web/fix-sidebar", "fix-sidebar", "Fix sidebar")
}

fn new_task() -> Task {
    sample_task("web/new-task", "new-task", "New task")
}

fn other_task() -> Task {
    sample_task("web/other", "other", "Other")
}

fn login_lifecycle_task(lifecycle_status: LifecycleStatus) -> Task {
    let mut task = login_task();
    task.lifecycle_status = lifecycle_status;
    task
}

fn scratch_root(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ajax-context-{name}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn scratch_paths(name: &str) -> (PathBuf, CliContextPaths) {
    let root = scratch_root(name);
    let paths = CliContextPaths::new(root.join("config.toml"), root.join("state.db"));
    (root, paths)
}

fn write_registry(paths: &CliContextPaths, registry: &InMemoryRegistry) {
    SqliteRegistryStore::new(&paths.state_file)
        .save(registry)
        .unwrap();
}

fn baseline_registry(paths: &CliContextPaths, tasks: Vec<Task>) -> InMemoryRegistry {
    let mut registry = InMemoryRegistry::default();
    for task in tasks {
        registry.create_task(task).unwrap();
    }
    write_registry(paths, &registry);
    registry
}

fn write_concurrent_update(paths: &CliContextPaths, registry: &InMemoryRegistry) {
    write_registry(paths, registry);
    thread::sleep(Duration::from_millis(20));
}

fn task<'a>(registry: &'a InMemoryRegistry, id: &str) -> &'a Task {
    registry.get_task(&TaskId::new(id)).expect("task")
}

fn task_mut<'a>(registry: &'a mut InMemoryRegistry, id: &str) -> &'a mut Task {
    registry.get_task_mut(&TaskId::new(id)).expect("task")
}

fn has_task(registry: &InMemoryRegistry, id: &str) -> bool {
    registry.get_task(&TaskId::new(id)).is_some()
}

fn delete_task(registry: &mut InMemoryRegistry, id: &str) {
    registry.delete_task(&TaskId::new(id)).unwrap();
}

fn metadata_value<'a>(task: &'a Task, key: &str) -> Option<&'a str> {
    task.metadata.get(key).map(String::as_str)
}

fn set_live_status(task: &mut Task, observed_at: SystemTime) {
    task.live_status = Some(ajax_core::models::LiveObservation::new(
        ajax_core::models::LiveStatusKind::AgentRunning,
        "agent running",
    ));
    task.live_status_observed_at = Some(observed_at);
}

fn assert_agent_running(task: &Task) {
    assert_eq!(
        task.live_status.as_ref().map(|status| status.kind),
        Some(ajax_core::models::LiveStatusKind::AgentRunning)
    );
}

fn empty_context(paths: &CliContextPaths) -> CommandContext<InMemoryRegistry> {
    CommandContext::with_runtime_paths(
        Config::default(),
        InMemoryRegistry::default(),
        paths.runtime_paths.clone(),
    )
}

struct MergeFixture {
    root: PathBuf,
    paths: CliContextPaths,
    baseline: InMemoryRegistry,
    tracked: TrackedContext,
}

impl MergeFixture {
    fn new(name: &str, tasks: Vec<Task>) -> Self {
        let (root, paths) = scratch_paths(name);
        let baseline = baseline_registry(&paths, tasks);
        let tracked = load_tracked_context(&paths).unwrap();
        Self {
            root,
            paths,
            baseline,
            tracked,
        }
    }

    fn memory_task_mut(&mut self, id: &str) -> &mut Task {
        task_mut(&mut self.tracked.context.registry, id)
    }

    fn delete_memory_task(&mut self, id: &str) {
        delete_task(&mut self.tracked.context.registry, id);
    }

    fn allow_empty_registry_once(&mut self) {
        self.tracked.save_state.allow_empty_registry_once();
    }

    fn disk(&self, mutate: impl FnOnce(&mut InMemoryRegistry)) {
        let mut registry = self.baseline.clone();
        mutate(&mut registry);
        write_concurrent_update(&self.paths, &registry);
    }

    fn save_and_reload(&mut self, message: &str) -> InMemoryRegistry {
        save_tracked_context(&self.paths, &mut self.tracked).expect(message);
        load_context(&self.paths).expect("reload").registry
    }

    fn save(&mut self) -> Result<(), CliError> {
        save_tracked_context(&self.paths, &mut self.tracked)
    }
}

impl Drop for MergeFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn login_fixture(name: &str) -> MergeFixture {
    MergeFixture::new(name, vec![login_task()])
}

fn two_task_fixture(name: &str) -> MergeFixture {
    MergeFixture::new(name, vec![login_task(), sidebar_task()])
}

fn lifecycle_fixture(name: &str, lifecycle_status: LifecycleStatus) -> MergeFixture {
    MergeFixture::new(name, vec![login_lifecycle_task(lifecycle_status)])
}

#[test]
fn ordinary_context_load_skips_registry_event_history() {
    let (root, paths) = scratch_paths("events");
    let mut registry = InMemoryRegistry::default();
    registry.create_task(login_task()).unwrap();
    registry
        .record_event(
            TaskId::new("web/fix-login"),
            RegistryEventKind::UserNote,
            "ready",
        )
        .unwrap();
    write_registry(&paths, &registry);

    let context = load_context(&paths).unwrap();

    assert_eq!(context.registry.list_tasks().len(), 1);
    assert!(context.registry.list_events().is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn load_context_preserves_resolved_runtime_paths() {
    let root = scratch_root("runtime-paths");
    let runtime_paths = RuntimePathRequest::new(&root)
        .with_cli_profile("dev")
        .resolve();
    let paths = CliContextPaths::from_runtime_paths(runtime_paths.clone());

    let context = load_context(&paths).unwrap();

    assert_eq!(paths.config_file, runtime_paths.config_file);
    assert_eq!(paths.state_file, runtime_paths.state_db);
    assert_eq!(context.runtime_paths, runtime_paths);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn dev_profile_selection_resolves_dev_profile_and_state_path() {
    for (args, request) in [
        (
            vec!["ajax-cli", "status"],
            RuntimePathRequest::new("/Users/matt").with_env_profile("dev"),
        ),
        (
            vec!["ajax-cli", "dev"],
            RuntimePathRequest::new("/Users/matt"),
        ),
    ] {
        let matches = build_cli().try_get_matches_from(args).unwrap();
        let paths = context_paths_from_matches_and_env(&matches, request).unwrap();

        assert_eq!(paths.runtime_paths.profile, "dev");
        assert_eq!(
            paths.runtime_paths.state_db,
            Path::new("/Users/matt/.ajax-dev/ajax.db")
        );
    }
}

#[test]
fn ajax_home_env_derives_self_contained_runtime() {
    let matches = build_cli()
        .try_get_matches_from(["ajax-cli", "runtime"])
        .unwrap();
    let paths = context_paths_from_matches_and_env(
        &matches,
        RuntimePathRequest::new("/Users/matt").with_env_home("/tmp/ajax-home"),
    )
    .unwrap();

    assert_eq!(
        paths.runtime_paths.config_file,
        Path::new("/tmp/ajax-home/config.toml")
    );
    assert_eq!(
        paths.runtime_paths.state_db,
        Path::new("/tmp/ajax-home/ajax.db")
    );
}

#[test]
fn ajax_config_state_and_worktree_root_env_override_profile_paths() {
    let matches = build_cli()
        .try_get_matches_from(["ajax-cli", "--profile", "dev", "runtime"])
        .unwrap();
    let paths = context_paths_from_matches_and_env(
        &matches,
        RuntimePathRequest::new("/Users/matt")
            .with_env_config("/tmp/config.toml")
            .with_env_state("/tmp/state.db")
            .with_env_worktree_root("/tmp/worktrees"),
    )
    .unwrap();

    assert_eq!(paths.runtime_paths.profile, "dev");
    assert_eq!(
        paths.runtime_paths.config_file,
        Path::new("/tmp/config.toml")
    );
    assert_eq!(paths.runtime_paths.state_db, Path::new("/tmp/state.db"));
    assert_eq!(
        paths.runtime_paths.worktree_placement,
        WorktreePlacement::Root(Path::new("/tmp/worktrees").to_path_buf())
    );
}

#[test]
fn save_context_merges_web_companion_task_additions() {
    let mut fixture = login_fixture("merge");
    fixture.memory_task_mut("web/fix-login").title = "Updated by native".to_string();
    fixture.disk(|registry| registry.create_task(sidebar_task()).unwrap());
    let reloaded = fixture.save_and_reload("merge save");

    assert_eq!(reloaded.list_tasks().len(), 2);
    assert_eq!(task(&reloaded, "web/fix-login").title, "Updated by native");
    assert!(has_task(&reloaded, "web/fix-sidebar"));
}

#[test]
fn save_context_accepts_concurrent_task_deletion_without_conflict() {
    let mut fixture = two_task_fixture("deletion");
    fixture.memory_task_mut("web/fix-login").title = "Refreshed by web".to_string();
    fixture.disk(|registry| delete_task(registry, "web/fix-sidebar"));
    let reloaded = fixture.save_and_reload("deletion merges cleanly");

    assert!(!has_task(&reloaded, "web/fix-sidebar"));
    assert_eq!(task(&reloaded, "web/fix-login").title, "Refreshed by web");
}

#[test]
fn save_context_keeps_memory_deletion_when_disk_revision_moved_issue_1398() {
    let mut fixture = two_task_fixture("memory-deletion");
    fixture.delete_memory_task("web/fix-sidebar");
    fixture.disk(|registry| {
        task_mut(registry, "web/fix-sidebar").title = "Refreshed by web".to_string();
    });
    let reloaded = fixture.save_and_reload("memory deletion persists");

    assert!(!has_task(&reloaded, "web/fix-sidebar"));
    assert!(has_task(&reloaded, "web/fix-login"));
}

#[test]
fn save_context_keeps_concurrent_task_addition_when_memory_deleted_another() {
    let mut fixture = two_task_fixture("addition-deletion");
    fixture.delete_memory_task("web/fix-sidebar");
    fixture.disk(|registry| registry.create_task(new_task()).unwrap());
    let reloaded = fixture.save_and_reload("addition and deletion merge");

    assert!(has_task(&reloaded, "web/new-task"));
    assert!(!has_task(&reloaded, "web/fix-sidebar"));
}

#[test]
fn save_context_keeps_disk_task_when_memory_task_is_unchanged_from_baseline() {
    let mut fixture = login_fixture("unchanged-memory");
    let observed_at = UNIX_EPOCH + Duration::from_secs(10);
    fixture.disk(|registry| set_live_status(task_mut(registry, "web/fix-login"), observed_at));
    let reloaded = fixture.save_and_reload("unchanged task keeps disk facts");

    assert_agent_running(task(&reloaded, "web/fix-login"));
}

#[test]
fn save_context_merges_independent_same_task_fact_updates() {
    let mut fixture = login_fixture("same-task-merge");
    fixture.memory_task_mut("web/fix-login").title = "Updated by native".to_string();
    let observed_at = UNIX_EPOCH + Duration::from_secs(10);
    fixture.disk(|registry| set_live_status(task_mut(registry, "web/fix-login"), observed_at));
    let reloaded = fixture.save_and_reload("independent updates merge");
    let reloaded_task = task(&reloaded, "web/fix-login");

    assert_eq!(reloaded_task.title, "Updated by native");
    assert_agent_running(reloaded_task);
    assert_eq!(reloaded_task.live_status_observed_at, Some(observed_at));
}

#[test]
fn save_context_merges_concurrent_metadata_key_updates_issue_1649() {
    let mut fixture = login_fixture("metadata-merge");
    fixture
        .memory_task_mut("web/fix-login")
        .set_session_model(Some("gpt-5.6-sol"));
    fixture.disk(|registry| {
        task_mut(registry, "web/fix-login")
            .metadata
            .insert("ajax_ci_monitor".to_string(), "watching".to_string());
    });
    let reloaded = fixture.save_and_reload("metadata key updates merge");
    let reloaded_task = task(&reloaded, "web/fix-login");
    let monitor_metadata = metadata_value(reloaded_task, "ajax_ci_monitor");

    assert_eq!(reloaded_task.session_model(), Some("gpt-5.6-sol"));
    assert_eq!(monitor_metadata, Some("watching"));
}

#[test]
fn save_context_surfaces_conflict_when_same_metadata_key_diverges_issue_1649() {
    let mut fixture = login_fixture("metadata-conflict");
    fixture
        .memory_task_mut("web/fix-login")
        .set_session_model(Some("model-a"));
    fixture.disk(|registry| {
        task_mut(registry, "web/fix-login").set_session_model(Some("model-b"));
    });
    let error = fixture
        .save()
        .expect_err("divergent same-key writes must conflict");

    assert!(
        error.to_string().contains("state conflict"),
        "unexpected error: {error}"
    );
}

#[test]
fn save_context_keeps_memory_lifecycle_advance_when_disk_still_at_baseline() {
    let mut fixture = lifecycle_fixture("lifecycle-baseline", LifecycleStatus::Provisioning);
    fixture.memory_task_mut("web/fix-login").lifecycle_status = LifecycleStatus::Active;
    fixture.disk(|registry| registry.create_task(other_task()).unwrap());
    let reloaded = fixture.save_and_reload("memory lifecycle advance merges");

    assert_eq!(
        task(&reloaded, "web/fix-login").lifecycle_status,
        LifecycleStatus::Active
    );
    assert!(has_task(&reloaded, "web/other"));
}

#[test]
fn save_context_rejects_empty_registry_that_never_loaded_disk_tasks() {
    let (root, paths) = scratch_paths("empty-overwrite");
    baseline_registry(&paths, vec![login_task()]);
    let store = SqliteRegistryStore::new(&paths.state_file);
    let context = empty_context(&paths);
    let mut save_state = ContextSaveState {
        loaded_revision: store.current_revision().unwrap(),
        ..Default::default()
    };

    let error = save_context_with_state(&paths, &context, &mut save_state).unwrap_err();

    assert!(error
        .to_string()
        .contains("refusing to save empty registry"));
    let reloaded = load_context(&paths).expect("reload");
    assert!(has_task(&reloaded.registry, "web/fix-login"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn save_context_rejects_accidental_empty_after_non_empty_load() {
    let (root, paths) = scratch_paths("empty-after-load");
    baseline_registry(&paths, vec![login_task()]);
    let mut tracked = load_tracked_context(&paths).unwrap();

    tracked.context.registry = InMemoryRegistry::default();
    let error = save_tracked_context(&paths, &mut tracked).unwrap_err();

    assert!(error
        .to_string()
        .contains("refusing to save empty registry"));
    let reloaded = load_context(&paths).expect("reload");
    assert!(has_task(&reloaded.registry, "web/fix-login"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn save_context_allows_empty_registry_when_disk_was_empty_at_load() {
    let (root, paths) = scratch_paths("empty-init");
    let context = empty_context(&paths);
    let mut save_state = ContextSaveState::default();

    save_context_with_state(&paths, &context, &mut save_state)
        .expect("empty registry initializes state");

    let reloaded = load_context(&paths).expect("reload");
    assert!(reloaded.registry.list_tasks().is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn save_context_allows_intentional_all_task_deletion_from_loaded_baseline() {
    let mut fixture = login_fixture("intentional-delete");
    fixture.delete_memory_task("web/fix-login");
    fixture.allow_empty_registry_once();
    let reloaded = fixture.save_and_reload("intentional deletion persists");

    assert!(reloaded.list_tasks().is_empty());
}

#[test]
fn save_context_surfaces_conflict_when_same_task_diverges() {
    let mut fixture = lifecycle_fixture("conflict", LifecycleStatus::Reviewable);
    fixture.memory_task_mut("web/fix-login").lifecycle_status = LifecycleStatus::Cleanable;
    fixture.disk(|registry| {
        task_mut(registry, "web/fix-login").lifecycle_status = LifecycleStatus::Merged;
    });
    let error = fixture.save().unwrap_err();

    assert!(error.to_string().contains("state conflict"));
    assert!(error.to_string().contains("web/fix-login"));
}

#[test]
fn save_context_keeps_disk_lifecycle_when_memory_only_changes_metadata_issue_1553() {
    let mut fixture = lifecycle_fixture("1553", LifecycleStatus::Reviewable);
    fixture
        .memory_task_mut("web/fix-login")
        .metadata
        .insert("ajax_notified".to_string(), "1".to_string());
    fixture.disk(|registry| {
        task_mut(registry, "web/fix-login").lifecycle_status = LifecycleStatus::Merged;
    });
    let reloaded = fixture.save_and_reload("metadata-only save merges");
    let reloaded_task = task(&reloaded, "web/fix-login");

    assert_eq!(reloaded_task.lifecycle_status, LifecycleStatus::Merged);
    assert_eq!(metadata_value(reloaded_task, "ajax_notified"), Some("1"));
}

#[test]
fn save_context_merges_concurrent_ack_and_live_status_change() {
    let mut fixture = lifecycle_fixture("ack-merge", LifecycleStatus::Active);
    let observed_at = UNIX_EPOCH + Duration::from_secs(1_700_000_800);
    set_live_status(fixture.memory_task_mut("web/fix-login"), observed_at);
    let acknowledged_at = UNIX_EPOCH + Duration::from_secs(1_700_000_900);
    fixture.disk(|registry| {
        task_mut(registry, "web/fix-login").record_attention_acknowledgment(acknowledged_at);
    });
    let reloaded = fixture.save_and_reload("concurrent ack and live status merge");
    let reloaded_task = task(&reloaded, "web/fix-login");

    assert_eq!(
        reloaded_task.attention_acknowledged_at,
        Some(acknowledged_at)
    );
    assert_agent_running(reloaded_task);
}

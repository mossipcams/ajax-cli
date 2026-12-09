use super::{InMemoryRegistry, Registry, RegistryError, RegistryEventKind, RegistrySnapshotError};
use crate::models::projection::task_fixture;
use crate::models::{
    AnnotationKind, GitStatus, LifecycleStatus, LiveObservation, RuntimeHealth, SideFlag,
    StepReceipt, TaskId, TaskOperationKind, TaskWindowStatus, TmuxStatus,
};

#[derive(Clone, Copy)]
enum Evidence {
    Healthy,
    Broken,
}

fn registry_with_status(status: LifecycleStatus) -> InMemoryRegistry {
    let mut task = task_fixture("fix-login");
    task.lifecycle_status = status;
    let mut registry = InMemoryRegistry::default();
    registry.create_task(task).unwrap();
    registry
}

fn git_status(evidence: Evidence) -> GitStatus {
    let broken = matches!(evidence, Evidence::Broken);
    GitStatus {
        worktree_exists: !broken,
        branch_exists: !broken,
        current_branch: (!broken).then(|| "ajax/fix-login".to_string()),
        dirty: broken,
        ahead: u32::from(broken),
        behind: 0,
        merged: false,
        untracked_files: if broken { 2 } else { 0 },
        unpushed_commits: u32::from(broken),
        conflicted: broken,
        last_commit: None,
    }
}

fn apply_substrate(registry: &mut InMemoryRegistry, evidence: Evidence) {
    let healthy = matches!(evidence, Evidence::Healthy);
    let id = TaskId::new("task-fix-login");
    let tmux = Some(if healthy {
        TmuxStatus::present("ajax-web-fix-login")
    } else {
        TmuxStatus {
            exists: false,
            session_name: "ajax-web-fix-login".to_string(),
        }
    });
    let window = Some(if healthy {
        TaskWindowStatus::present("task", "/tmp/web")
    } else {
        TaskWindowStatus {
            exists: false,
            window_name: "task".to_string(),
            current_path: "/tmp/web".into(),
            points_at_expected_path: false,
        }
    });
    registry
        .update_git_status(&id, git_status(evidence))
        .unwrap();
    registry.update_tmux_status(&id, tmux).unwrap();
    registry.update_task_window_status(&id, window).unwrap();
}

#[test]
fn creates_and_lists_tasks_in_stable_order() {
    let mut registry = InMemoryRegistry::default();
    for handle in ["b-task", "a-task"] {
        registry.create_task(task_fixture(handle)).unwrap();
    }
    let tasks = registry.list_tasks();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].id.as_str(), "task-a-task");
    assert_eq!(tasks[1].id.as_str(), "task-b-task");
}

#[test]
fn rejects_duplicate_task_ids() {
    let mut registry = registry_with_status(LifecycleStatus::Created);
    let error = registry.create_task(task_fixture("fix-login")).unwrap_err();
    assert_eq!(
        error,
        RegistryError::DuplicateTask(TaskId::new("task-fix-login"))
    );
}

#[test]
fn create_task_replaces_removed_task_tombstone() {
    let mut registry = registry_with_status(LifecycleStatus::Removed);
    registry.create_task(task_fixture("fix-login")).unwrap();
    let id = TaskId::new("task-fix-login");
    let task = registry.get_task(&id).unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::Created);
    assert_eq!(registry.events_for_task(&id).len(), 1);
}

#[test]
fn registry_and_snapshot_errors_have_operator_facing_display() {
    let duplicate = RegistryError::DuplicateTask(TaskId::new("task-1"));
    let missing = RegistryError::TaskNotFound(TaskId::new("missing"));
    let database = RegistrySnapshotError::Database("file is not a database".to_string());
    let schema = RegistrySnapshotError::IncompatibleSchema {
        found: 4,
        supported: 3,
    };
    let cases: [(&dyn std::fmt::Display, &str); 4] = [
        (&duplicate, "duplicate task: task-1"),
        (&missing, "task not found: missing"),
        (&database, "database error: file is not a database"),
        (&schema, "incompatible state schema: found 4, supported 3"),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn lifecycle_updates_set_status_annotations_and_events() {
    let target = LifecycleStatus::Reviewable;
    let annotation = Some(AnnotationKind::Reviewable);
    let reviewable = (target, annotation, "lifecycle changed to Reviewable");
    let active = (LifecycleStatus::Active, None, "lifecycle changed to Active");
    for (target, annotation, message) in [reviewable, active] {
        let mut registry = registry_with_status(LifecycleStatus::Created);
        let id = TaskId::new("task-fix-login");
        registry.update_lifecycle(&id, target).unwrap();
        let updated = registry.get_task(&id).unwrap();
        assert_eq!(updated.lifecycle_status, target);
        let listed = registry.list_tasks();
        let annotations = &listed[0].annotations;
        assert_eq!(annotations.first().map(|entry| entry.kind), annotation);
        assert_eq!(annotations.len(), usize::from(annotation.is_some()));
        let events = registry.events_for_task(&id);
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].kind, RegistryEventKind::LifecycleChanged);
        assert_eq!(events[1].message, message);
    }
}

#[test]
fn lifecycle_updates_clear_stale_attention() {
    let mut registry = registry_with_status(LifecycleStatus::Created);
    let id = TaskId::new("task-fix-login");
    let task = registry.get_task_mut(&id).unwrap();
    task.add_side_flag(SideFlag::Stale);
    let applied = registry.update_lifecycle(&id, LifecycleStatus::Active);
    applied.unwrap();
    let updated = registry.get_task(&id).unwrap();
    assert!(!updated.has_side_flag(SideFlag::Stale));
}

#[test]
fn invalid_lifecycle_update_is_rejected_without_mutating_task() {
    let mut registry = registry_with_status(LifecycleStatus::Merged);
    let id = TaskId::new("task-fix-login");
    let result = registry.update_lifecycle(&id, LifecycleStatus::Active);
    assert!(result.is_err());
    let updated = registry.get_task(&id).unwrap();
    assert_eq!(updated.lifecycle_status, LifecycleStatus::Merged);
}

#[test]
fn records_event_history_for_task_changes() {
    let mut registry = registry_with_status(LifecycleStatus::Created);
    let id = TaskId::new("task-fix-login");
    let recorded =
        registry.record_event(id.clone(), RegistryEventKind::UserNote, "ready for review");
    recorded.unwrap();
    let events = registry.events_for_task(&id);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, RegistryEventKind::TaskCreated);
    assert_eq!(events[1].kind, RegistryEventKind::UserNote);
    assert_eq!(events[1].message, "ready for review");
}

#[test]
fn records_step_receipts_idempotently_by_logical_identity() {
    let mut registry = registry_with_status(LifecycleStatus::Created);
    let id = TaskId::new("task-fix-login");
    let receipt = StepReceipt::succeeded(
        id.clone(),
        TaskOperationKind::Start,
        "worktree_created",
        "/tmp/worktrees/fix-login",
        r#"{"attempt":1}"#,
    );
    registry.record_step_receipt(receipt.clone()).unwrap();
    registry.record_step_receipt(receipt).unwrap();
    let receipts = registry.step_receipts_for_task(&id);
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].step_key, "worktree_created");
}

#[test]
fn substrate_evidence_updates_record_central_registry_events() {
    let mut registry = registry_with_status(LifecycleStatus::Created);
    apply_substrate(&mut registry, Evidence::Healthy);
    let events = registry.events_for_task(&TaskId::new("task-fix-login"));
    assert_eq!(events.len(), 4);
    assert_eq!(events[1].kind, RegistryEventKind::SubstrateChanged);
    assert_eq!(events[1].message, "git evidence changed");
    assert_eq!(events[2].message, "tmux evidence changed");
    assert_eq!(events[3].message, "task evidence changed");
}

#[test]
fn substrate_evidence_updates_maintain_side_flags() {
    let mut registry = registry_with_status(LifecycleStatus::Created);
    let id = TaskId::new("task-fix-login");
    let flags = [
        SideFlag::WorktreeMissing,
        SideFlag::BranchMissing,
        SideFlag::Dirty,
        SideFlag::Conflicted,
        SideFlag::Unpushed,
        SideFlag::TmuxMissing,
        SideFlag::TaskWindowMissing,
    ];
    apply_substrate(&mut registry, Evidence::Broken);
    let task = registry.get_task(&id).unwrap();
    for flag in flags {
        assert!(task.has_side_flag(flag), "missing side flag: {flag:?}");
    }
    apply_substrate(&mut registry, Evidence::Healthy);
    let task = registry.get_task(&id).unwrap();
    for flag in flags {
        assert!(!task.has_side_flag(flag), "unexpected side flag: {flag:?}");
    }
}

#[test]
fn registry_creation_refreshes_runtime_projection_from_hydrated_evidence() {
    let mut task = task_fixture("fix-login");
    task.git_status = Some(git_status(Evidence::Healthy));
    task.tmux_status = Some(TmuxStatus::present("ajax-web-fix-login"));
    task.task_window_status = Some(TaskWindowStatus::present("task", "/tmp/web"));
    let mut registry = InMemoryRegistry::default();
    registry.create_task(task).unwrap();
    let created = registry.get_task(&TaskId::new("task-fix-login")).unwrap();
    assert_eq!(created.runtime_projection.health, RuntimeHealth::Healthy);
}

#[test]
fn live_observation_updates_runtime_without_lifecycle_event() {
    let mut registry = registry_with_status(LifecycleStatus::Active);
    let id = TaskId::new("task-fix-login");
    let kind = crate::live::LiveStatusKind::WaitingForInput;
    let observation = LiveObservation::new(kind, "waiting");
    registry.apply_live_observation(&id, observation).unwrap();
    let task = registry.get_task(&id).unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
    let live = task.live_status.as_ref().map(|status| status.kind);
    assert_eq!(live, Some(kind));
    let events = registry.events_for_task(&id);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, RegistryEventKind::TaskCreated);
}

#[test]
fn missing_task_updates_return_explicit_error() {
    let mut registry = InMemoryRegistry::default();
    let missing = TaskId::new("missing");
    let error = registry
        .update_lifecycle(&missing, LifecycleStatus::Removed)
        .unwrap_err();
    assert_eq!(error, RegistryError::TaskNotFound(TaskId::new("missing")));
}

#[test]
fn delete_task_removes_task_events_and_receipts() {
    let mut registry = registry_with_status(LifecycleStatus::Created);
    let task_id = TaskId::new("task-fix-login");
    let recorded = registry.record_event(task_id.clone(), RegistryEventKind::UserNote, "ready");
    recorded.unwrap();
    let receipt = StepReceipt::succeeded(
        task_id.clone(),
        TaskOperationKind::Drop,
        "worktree_absent",
        "/tmp/web",
        "{}",
    );
    registry.record_step_receipt(receipt).unwrap();
    registry.delete_task(&task_id).unwrap();
    assert!(registry.get_task(&task_id).is_none());
    assert!(registry.events_for_task(&task_id).is_empty());
    assert!(registry.step_receipts_for_task(&task_id).is_empty());
}

#[test]
fn registry_exposes_typed_snapshot_parts_for_output_boundary() {
    let mut registry = registry_with_status(LifecycleStatus::Created);
    let id = TaskId::new("task-fix-login");
    let recorded = registry.record_event(id, RegistryEventKind::UserNote, "ready");
    recorded.unwrap();
    let tasks = registry.list_tasks();
    let events = registry.list_events();
    assert_eq!(tasks[0].repo, "web");
    assert_eq!(tasks[0].handle, "fix-login");
    assert_eq!(events[1].message, "ready");
}

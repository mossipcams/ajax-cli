#[cfg(test)]
pub(crate) use super::super::delegate_run_store::cleanup_handle_worktrees;
#[cfg(test)]
pub(super) use super::super::delegate_run_store::REMOVED_KEYS;
use super::super::delegate_run_store::{is_worktree, remove_all, worktree_paths};
pub(crate) use super::super::delegate_run_store::{SANDBOX, WORKTREE};
use super::super::SessionStorage;
use super::{store_error, unix_ms, TaskSessionDirectory};
use ajax_core::{
    commands::child_worktree::{self, ApplyOutcome},
    registry::DelegateRun,
};
use std::path::{Path, PathBuf};

pub(crate) const SHARED: &str = "shared";
pub(crate) fn parse(requested: &str) -> Option<&'static str> {
    match requested {
        SHARED => Some(SHARED),
        WORKTREE => Some(WORKTREE),
        SANDBOX => Some(SANDBOX),
        _ => None,
    }
}

pub(crate) async fn prepare(
    directory: &TaskSessionDirectory,
    parent_worktree: &Path,
    run: &DelegateRun,
) -> Result<PathBuf, String> {
    if !is_worktree(run) {
        return Ok(parent_worktree.to_path_buf());
    }
    if let Some(existing) = run.worktree_path.as_deref() {
        let path = PathBuf::from(existing);
        if path.is_dir() {
            return Ok(path);
        }
    }
    let storage = directory.storage.clone();
    let parent_worktree = parent_worktree.to_path_buf();
    let run = run.clone();
    tokio::task::spawn_blocking(move || create_child_worktree(&storage, &parent_worktree, &run))
        .await
        .map_err(|error| format!("delegate child worktree task failed: {error}"))?
}

fn create_child_worktree(
    storage: &SessionStorage,
    parent_worktree: &Path,
    run: &DelegateRun,
) -> Result<PathBuf, String> {
    let run = storage
        .registry_store()
        .delegate_run(&run.run_id)
        .map_err(store_error)?
        .ok_or_else(|| format!("delegate run {} not found", run.run_id))?;
    let run_id = run.run_id.as_str();
    let child_path = child_path(parent_worktree, run_id)?;
    let branch = format!("{}{run_id}", child_worktree::BRANCH_PREFIX);
    let mut native = super::native::Native::from_routing(&run.routing_json);
    let base = if native.kind().is_some() {
        let seeded = child_worktree::seeded_base_commit(parent_worktree)
            .map_err(|error| error.to_string())?;
        native.not_seeded = seeded.skipped.clone();
        seeded.commit
    } else {
        child_worktree::base_commit(parent_worktree)
            .map_err(|error| error.to_string())?
            .as_str()
            .to_string()
    };
    let create_result = if run.isolation == SANDBOX {
        child_worktree::create_separate(parent_worktree, &child_path, &branch, base.as_str())
    } else {
        child_worktree::create(parent_worktree, &child_path, &branch, base.as_str())
    };
    if let Err(error) = create_result {
        return Err(error.to_string());
    }
    if let Err(error) = apply_previous_result(storage, parent_worktree, &child_path, &run) {
        let _ = child_worktree::remove(&child_path);
        return Err(error);
    }
    let recorded = storage.registry_store().set_delegate_run_worktree(
        run_id,
        base.as_str(),
        &child_path,
        unix_ms(),
    );
    if let Err(error) = recorded {
        if let Err(removal) = child_worktree::remove(&child_path) {
            tracing::warn!(
                target: "ajax_web",
                path = %child_path.display(),
                error = %removal,
                "failed to remove orphaned delegate child worktree"
            );
        }
        return Err(store_error(error));
    }
    if native.kind().is_some() {
        let routing = native.store(&run.routing_json);
        if let Err(error) = storage.registry_store().set_delegate_run_base(
            run_id,
            base.as_str(),
            &routing,
            unix_ms(),
        ) {
            if let Err(removal) = child_worktree::remove(&child_path) {
                tracing::warn!(
                    target: "ajax_web",
                    path = %child_path.display(),
                    error = %removal,
                    "failed to remove delegate child worktree after base update failed"
                );
            }
            return Err(store_error(error));
        }
    }
    Ok(child_path)
}

fn apply_previous_result(
    storage: &SessionStorage,
    parent_worktree: &Path,
    child_path: &Path,
    run: &DelegateRun,
) -> Result<(), String> {
    let Some(previous_id) = run.parent_run_id.as_deref() else {
        return Ok(());
    };
    let previous = match storage.registry_store().delegate_run(previous_id) {
        Ok(Some(previous)) => previous,
        Ok(None) => return Ok(()),
        Err(error) => return Err(store_error(error)),
    };
    if previous.task_handle != run.task_handle {
        return Ok(());
    }
    let Some(base) = previous.base_commit.as_deref() else {
        return Ok(());
    };
    if !child_worktree::has_result(parent_worktree, previous_id)
        .map_err(|error| error.to_string())?
    {
        return Err(format!("the earlier result of {previous_id} is gone"));
    }
    let patch = child_worktree::diff_result(parent_worktree, base, previous_id)
        .map_err(|error| error.to_string())?;
    match child_worktree::apply(child_path, &patch).map_err(|error| error.to_string())? {
        ApplyOutcome::Conflict { files } => Err(format!(
            "the earlier result no longer applies: {}",
            files.join(", ")
        )),
        ApplyOutcome::Applied { .. } => Ok(()),
    }
}

pub(crate) fn active_worktree_keys(
    store: &ajax_core::registry::SqliteRegistryStore,
) -> Result<Vec<String>, String> {
    let runs = store
        .delegate_runs_for_cockpit(i64::MAX)
        .map_err(store_error)?;
    Ok(worktree_paths(runs.iter().filter(|run| {
        matches!(
            run.state,
            ajax_core::registry::DelegateRunState::Queued
                | ajax_core::registry::DelegateRunState::Running
        )
    }))
    .into_iter()
    .map(|path| ajax_core::adapters::docker_sandbox::task_key(&path))
    .collect())
}

fn child_path(parent_worktree: &Path, run_id: &str) -> Result<PathBuf, String> {
    let name = parent_worktree.file_name().ok_or_else(|| {
        format!(
            "parent worktree has no directory name: {:?}",
            parent_worktree
        )
    })?;
    let parent_dir = parent_worktree.parent().ok_or_else(|| {
        format!(
            "parent worktree has no parent directory: {:?}",
            parent_worktree
        )
    })?;
    let mut child_name = name.to_os_string();
    child_name.push(format!("{}{run_id}", child_worktree::DIR_SUFFIX));
    Ok(parent_dir.join(child_name))
}

pub(super) async fn save_ended(
    directory: &TaskSessionDirectory,
    parent_worktree: &Path,
    run_id: &str,
) -> Option<PathBuf> {
    let run = match directory.storage.registry_store().delegate_run(run_id) {
        Ok(Some(run)) => run,
        Ok(None) => return None,
        Err(error) => {
            tracing::warn!(
                target: "ajax_web",
                run_id,
                error = %error,
                "failed to read delegate run before saving its result"
            );
            return None;
        }
    };
    if !run.state.is_terminal() {
        return None;
    }
    if !is_worktree(&run) {
        if let Some(base) = run.base_commit.clone() {
            let not_seeded = super::native::Native::from_routing(&run.routing_json).not_seeded;
            let parent_worktree = parent_worktree.to_path_buf();
            let run_id_owned = run_id.to_string();
            let saved = tokio::task::spawn_blocking(move || {
                child_worktree::save_shared_result(
                    &parent_worktree,
                    &base,
                    &not_seeded,
                    &run_id_owned,
                )
            })
            .await;
            match saved {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(
                        target: "ajax_web",
                        run_id,
                        error = %error,
                        "failed to save shared delegate run result"
                    );
                }
                Err(error) => {
                    tracing::warn!(
                        target: "ajax_web",
                        run_id,
                        error = %error,
                        "delegate run shared result save task failed"
                    );
                }
            }
        }
        return None;
    }
    let worktree_path = run.worktree_path.as_deref()?;
    let child_path = PathBuf::from(worktree_path);
    if !child_path.is_dir() {
        return None;
    }
    if run.apply_state.as_deref() == Some("applied") {
        return Some(child_path);
    }
    let base_commit = run.base_commit.clone();
    let parent_worktree = parent_worktree.to_path_buf();
    let run_id_owned = run_id.to_string();
    let result = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
        if child_worktree::has_result(&parent_worktree, &run_id_owned)
            .map_err(|error| error.to_string())?
        {
            return Ok(child_path.clone());
        }
        let Some(base) = base_commit.as_deref() else {
            return Err(format!("delegate run {run_id_owned} has no base_commit"));
        };
        child_worktree::save_result(&child_path, base, &run_id_owned)
            .map_err(|error| error.to_string())?;
        Ok(child_path)
    })
    .await;
    match result {
        Ok(Ok(path)) => Some(path),
        Ok(Err(error)) => {
            tracing::warn!(
                target: "ajax_web",
                run_id,
                error = %error,
                "failed to save delegate run result; keeping worktree"
            );
            None
        }
        Err(error) => {
            tracing::warn!(
                target: "ajax_web",
                run_id,
                error = %error,
                "delegate run result save task failed; keeping worktree"
            );
            None
        }
    }
}

pub(super) fn teardown(parent_handle: &str, child_path: PathBuf) {
    let parent_handle = parent_handle.to_string();
    tokio::spawn(async move {
        let queue = super::apply_work::queue_for(&parent_handle);
        let _guard = queue.lock().await;
        let _ = tokio::task::spawn_blocking(move || remove_all(vec![child_path])).await;
    });
}

pub(super) fn sweep_dropped_results(storage: &SessionStorage, parents: &[super::ParentTask]) {
    for parent in parents {
        let ids = match child_worktree::result_run_ids(&parent.worktree_path) {
            Ok(ids) => ids,
            Err(error) => {
                tracing::warn!(
                    target: "ajax_web",
                    task = %parent.handle,
                    error = %error,
                    "failed to list saved delegate run results"
                );
                continue;
            }
        };
        for id in ids {
            let run = match storage.registry_store().delegate_run(&id) {
                Ok(run) => run,
                Err(error) => {
                    tracing::warn!(
                        target: "ajax_web",
                        task = %parent.handle,
                        run_id = %id,
                        error = %error,
                        "failed to read delegate run while sweeping saved results; keeping result"
                    );
                    continue;
                }
            };
            let Some(run) = run else {
                continue;
            };
            if parents
                .iter()
                .any(|candidate| candidate.handle == run.task_handle)
            {
                continue;
            }
            if let Err(error) = child_worktree::delete_result(&parent.worktree_path, &id) {
                tracing::warn!(
                    target: "ajax_web",
                    task = %parent.handle,
                    run_id = %id,
                    error = %error,
                    "failed to delete saved result of dropped delegate run"
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "isolation_tests.rs"]
mod isolation_tests;

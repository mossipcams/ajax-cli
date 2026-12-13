use super::super::SessionStorage;
use super::{store_error, unix_ms, TaskSessionDirectory};
use crate::adapters::delegate_channel::CHILD_SEPARATOR;
use ajax_core::{commands::child_worktree, registry::DelegateRun};
use std::path::{Path, PathBuf};

pub(crate) const SHARED: &str = "shared";
pub(crate) const WORKTREE: &str = "worktree";
const BRANCH_PREFIX: &str = "ajax/delegate-";
const CHILD_SUFFIX: &str = "__delegate-";

pub(crate) fn parse(requested: &str) -> Option<&'static str> {
    match requested {
        SHARED => Some(SHARED),
        WORKTREE => Some(WORKTREE),
        _ => None,
    }
}

pub(crate) fn is_worktree(run: &DelegateRun) -> bool {
    run.isolation == WORKTREE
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
    let run_id = run.run_id.clone();
    tokio::task::spawn_blocking(move || create_child_worktree(&storage, &parent_worktree, &run_id))
        .await
        .map_err(|error| format!("delegate child worktree task failed: {error}"))?
}

fn create_child_worktree(
    storage: &SessionStorage,
    parent_worktree: &Path,
    run_id: &str,
) -> Result<PathBuf, String> {
    let child_path = child_path(parent_worktree, run_id)?;
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = child_worktree::base_commit(parent_worktree).map_err(|error| error.to_string())?;
    child_worktree::create(parent_worktree, &child_path, &branch, base.as_str())
        .map_err(|error| error.to_string())?;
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
    Ok(child_path)
}

pub(crate) async fn cleanup_task_worktrees(storage: &SessionStorage, task_handle: &str) {
    let runs = match storage.registry_store().delegate_runs_for_task(task_handle) {
        Ok(runs) => runs,
        Err(error) => {
            tracing::warn!(
                target: "ajax_web",
                task = %task_handle,
                error = %error,
                "failed to read delegate runs for child worktree cleanup"
            );
            return;
        }
    };
    let paths = worktree_paths(runs.iter());
    if paths.is_empty() {
        return;
    }
    let removed = tokio::task::spawn_blocking(move || remove_all(paths)).await;
    if let Err(error) = removed {
        tracing::warn!(
            target: "ajax_web",
            task = %task_handle,
            error = %error,
            "delegate child worktree cleanup task failed"
        );
    }
}

pub(crate) fn cleanup_handle_worktrees(storage: &SessionStorage, handles: &[String]) {
    let mut paths = Vec::new();
    for handle in handles {
        let Some((task_handle, _)) = handle.rsplit_once(CHILD_SEPARATOR) else {
            continue;
        };
        let Ok(runs) = storage.registry_store().delegate_runs_for_task(task_handle) else {
            continue;
        };
        let matched: Vec<DelegateRun> = runs
            .into_iter()
            .filter(|run| run.session_handle == *handle)
            .collect();
        paths.extend(worktree_paths(matched.iter()));
    }
    remove_all(paths);
}

fn worktree_paths<'a>(runs: impl Iterator<Item = &'a DelegateRun>) -> Vec<PathBuf> {
    runs.filter(|run| is_worktree(run))
        .filter_map(|run| run.worktree_path.as_deref())
        .map(PathBuf::from)
        .collect()
}

fn remove_all(paths: Vec<PathBuf>) {
    for path in paths {
        if let Err(error) = child_worktree::remove(&path) {
            tracing::warn!(
                target: "ajax_web",
                path = %path.display(),
                error = %error,
                "failed to remove delegate child worktree"
            );
        }
    }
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
    child_name.push(format!("{CHILD_SUFFIX}{run_id}"));
    Ok(parent_dir.join(child_name))
}

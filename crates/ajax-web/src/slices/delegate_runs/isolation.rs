use super::super::SessionStorage;
use super::{store_error, unix_ms, TaskSessionDirectory};
use crate::adapters::delegate_channel::CHILD_SEPARATOR;
use ajax_core::{commands::child_worktree, registry::DelegateRun};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Mutex;

pub(crate) const SHARED: &str = "shared";
pub(crate) const WORKTREE: &str = "worktree";
pub(crate) fn parse(requested: &str) -> Option<&'static str> {
    match requested {
        SHARED => Some(SHARED),
        WORKTREE => Some(WORKTREE),
        _ => None,
    }
}

fn is_worktree(run: &DelegateRun) -> bool {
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
    let branch = format!("{}{run_id}", child_worktree::BRANCH_PREFIX);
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

#[cfg(test)]
pub(crate) static REMOVED_KEYS: Mutex<Vec<String>> = Mutex::new(Vec::new());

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

fn remove_child_resources(path: &Path) {
    let key = ajax_core::adapters::docker_sandbox::task_key(path);
    #[cfg(test)]
    {
        if let Ok(mut keys) = REMOVED_KEYS.lock() {
            keys.push(key);
        }
    }
    #[cfg(not(test))]
    ajax_core::adapters::docker_sandbox::remove_task_resources(&key);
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
        remove_child_resources(&path);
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
    if !is_worktree(&run) || !run.state.is_terminal() {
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

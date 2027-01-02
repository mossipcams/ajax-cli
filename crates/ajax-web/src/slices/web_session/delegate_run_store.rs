use super::SessionStorage;
use crate::adapters::delegate_channel::CHILD_SEPARATOR;
use ajax_core::{
    commands::child_worktree,
    registry::{DelegateAccess, DelegateRun, DelegateRunState},
};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Mutex;

pub(super) fn read_only_child(storage: &SessionStorage, handle: &str) -> Result<bool, String> {
    let (_, run_id) = match handle.split_once(CHILD_SEPARATOR) {
        Some(pair) if !pair.0.is_empty() => pair,
        _ => return Ok(false),
    };
    let run = match storage.registry_store().delegate_run(run_id) {
        Ok(run) => run,
        Err(error) => return Err(format!("delegate run access unreadable: {error}")),
    };
    Ok(run
        .is_some_and(|run| run.session_handle == handle && run.access == DelegateAccess::ReadOnly))
}

pub(super) fn has_active_runs(storage: &SessionStorage, parent_handle: &str) -> bool {
    storage
        .registry_store()
        .delegate_runs_for_task(parent_handle)
        .is_ok_and(|runs| {
            runs.iter().any(|run| {
                run.state == DelegateRunState::Queued || run.state == DelegateRunState::Running
            })
        })
}

pub(crate) const WORKTREE: &str = "worktree";
pub(crate) const SANDBOX: &str = "sandbox";

pub(crate) fn has_own_worktree(isolation: &str) -> bool {
    isolation == WORKTREE || isolation == SANDBOX
}

pub(super) fn is_worktree(run: &DelegateRun) -> bool {
    has_own_worktree(&run.isolation)
}

pub(super) async fn cleanup_task_worktrees(storage: &SessionStorage, task_handle: &str) {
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

pub(super) fn worktree_paths<'a>(runs: impl Iterator<Item = &'a DelegateRun>) -> Vec<PathBuf> {
    runs.filter(|run| is_worktree(run))
        .filter_map(|run| run.worktree_path.as_deref())
        .map(PathBuf::from)
        .collect()
}

#[cfg(test)]
pub(super) static REMOVED_KEYS: Mutex<Vec<String>> = Mutex::new(Vec::new());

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

pub(super) fn remove_all(paths: Vec<PathBuf>) {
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

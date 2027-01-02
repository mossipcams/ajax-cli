use super::{
    native::Native, report, status, store_error, unix_ms, ParentTask, TaskSessionDirectory,
};
use crate::slices::push::{notify, PushMessage};
use crate::slices::web_session::delegate_run_store::has_own_worktree;
use ajax_core::commands::child_worktree::{self, ApplyOutcome};
use ajax_core::registry::{DelegateRun, DelegateRunState};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use tokio::sync::Mutex as AsyncMutex;

const APPLY_PENDING: &str = "pending";
const APPLY_APPLIED: &str = "applied";
const APPLY_CONFLICT: &str = "conflict";

static APPLY_QUEUES: OnceLock<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>> = OnceLock::new();

#[cfg(test)]
type ApplyProbe = Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
static APPLY_PROBE: Mutex<Option<ApplyProbe>> = Mutex::new(None);

#[cfg(test)]
fn set_apply_probe(probe: Option<ApplyProbe>) {
    let mut guard = APPLY_PROBE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = probe;
}

#[cfg(test)]
fn run_apply_probe() {
    let probe = APPLY_PROBE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(probe) = probe {
        probe();
    }
}

pub(crate) async fn apply_checked(
    directory: &TaskSessionDirectory,
    parent: &ParentTask,
    run_id: &str,
    allow_out_of_scope: bool,
) -> Result<DelegateRun, String> {
    eligible(&existing(directory, parent, run_id)?)?;
    let queue = queue_for(&parent.handle);
    let _guard = queue.lock().await;
    #[cfg(test)]
    run_apply_probe();
    let run = existing(directory, parent, run_id)?;
    let (child_path, base) = eligible(&run)?;
    if !allow_out_of_scope {
        let native = Native::from_routing(&run.routing_json);
        if native.kind().is_some_and(|kind| kind.writes()) {
            let scope: Vec<String> = serde_json::from_str(&run.scope_json).unwrap_or_default();
            let parent_worktree = parent.worktree_path.clone();
            let child_path_owned = child_path.clone();
            let base_owned = base.clone();
            let run_id_owned = run_id.to_string();
            let outside = tokio::task::spawn_blocking(move || {
                scope_refusal(
                    &parent_worktree,
                    &child_path_owned,
                    &base_owned,
                    &run_id_owned,
                    &scope,
                )
            })
            .await
            .map_err(|error| format!("delegate run {run_id} apply scope task failed: {error}"))??;
            if let Some(outside) = outside {
                return Err(outside);
            }
        }
    }
    let parent_worktree = parent.worktree_path.clone();
    let run_id_owned = run_id.to_string();
    let applied = tokio::task::spawn_blocking(move || {
        apply_in_parent(&parent_worktree, &child_path, &base, &run_id_owned)
    })
    .await
    .map_err(|error| format!("delegate run {run_id} apply task failed: {error}"))?;
    let (apply_state, apply_json) = applied?;
    let conflict =
        (apply_state == APPLY_CONFLICT).then(|| apply_conflict_push(run_id, &apply_json));
    let artifacts = artifacts_with_apply(&run, apply_json);
    let recorded = directory
        .storage
        .registry_store()
        .update_delegate_run_apply_state(run_id, apply_state, &artifacts, unix_ms())
        .map_err(store_error)?;
    if !recorded {
        return Err(format!(
            "delegate run {run_id} could not record its apply outcome"
        ));
    }
    if apply_state == APPLY_APPLIED {
        let parent_worktree = parent.worktree_path.clone();
        let run_id_owned = run_id.to_string();
        let deleted = tokio::task::spawn_blocking(move || {
            child_worktree::delete_result(&parent_worktree, &run_id_owned)
        })
        .await;
        match deleted {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::warn!(target: "ajax_web", "failed to delete saved result for delegate run {run_id}: {error}")
            }
            Err(error) => {
                tracing::warn!(target: "ajax_web", "saved result deletion task failed for delegate run {run_id}: {error}")
            }
        }
    }
    if let Some(conflict) = conflict {
        notify(conflict);
    }
    existing(directory, parent, run_id)
}

fn scope_refusal(
    parent_worktree: &Path,
    child_path: &Path,
    base: &str,
    run_id: &str,
    scope: &[String],
) -> Result<Option<String>, String> {
    let files = if child_worktree::has_result(parent_worktree, run_id)
        .map_err(|error| error.to_string())?
    {
        child_worktree::result_files(parent_worktree, base, run_id)
    } else {
        child_worktree::changed_files(child_path, base)
    }
    .map_err(|error| error.to_string())?;
    let outside = report::out_of_scope(&files, scope);
    if outside.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "outside scope: {}; apply again with --allow-out-of-scope to accept",
        outside.join(", ")
    )))
}

fn load_patch(
    parent_worktree: &Path,
    child_path: &Path,
    base: &str,
    run_id: &str,
) -> Result<Vec<u8>, String> {
    if child_worktree::has_result(parent_worktree, run_id).map_err(|error| error.to_string())? {
        child_worktree::diff_result(parent_worktree, base, run_id)
    } else {
        child_worktree::diff(child_path, base)
    }
    .map_err(|error| error.to_string())
}

fn apply_in_parent(
    parent_worktree: &Path,
    child_path: &Path,
    base: &str,
    run_id: &str,
) -> Result<(&'static str, serde_json::Value), String> {
    let patch = load_patch(parent_worktree, child_path, base, run_id)?;
    let outcome =
        child_worktree::apply(parent_worktree, &patch).map_err(|error| error.to_string())?;
    match outcome {
        ApplyOutcome::Applied { files } => {
            Ok((APPLY_APPLIED, serde_json::json!({ "files": files })))
        }
        ApplyOutcome::Conflict { files } => Ok((
            APPLY_CONFLICT,
            serde_json::json!({ "conflict_files": files }),
        )),
    }
}

fn apply_conflict_push(run_id: &str, apply_json: &serde_json::Value) -> PushMessage {
    let body = apply_json
        .get("conflict_files")
        .and_then(|files| files.as_array())
        .map(|files| {
            files
                .iter()
                .filter_map(|file| file.as_str())
                .take(3)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    PushMessage {
        title: "Delegate apply conflict".to_string(),
        body,
        tag: format!("apply-conflict:{run_id}"),
    }
}

fn existing(
    directory: &TaskSessionDirectory,
    parent: &ParentTask,
    run_id: &str,
) -> Result<DelegateRun, String> {
    status(directory, &parent.handle, run_id)?
        .ok_or_else(|| format!("delegate run not found: {run_id}"))
}

fn eligible(run: &DelegateRun) -> Result<(PathBuf, String), String> {
    if run.state != DelegateRunState::Completed {
        return Err(format!(
            "delegate run {} is {}; apply needs a completed run",
            run.run_id,
            run.state.as_str()
        ));
    }
    if !has_own_worktree(&run.isolation) {
        return Err(format!(
            "delegate run {} uses {} isolation; apply needs a worktree run",
            run.run_id, run.isolation
        ));
    }
    match run.apply_state.as_deref() {
        None | Some(APPLY_PENDING) => {}
        Some(state) => {
            return Err(format!(
                "delegate run {} already recorded an apply outcome: {state}",
                run.run_id
            ))
        }
    }
    let child_path = run.worktree_path.clone().ok_or_else(|| {
        format!(
            "delegate run {} has no worktree_path; apply needs its child worktree",
            run.run_id
        )
    })?;
    let base = run.base_commit.clone().ok_or_else(|| {
        format!(
            "delegate run {} has no base_commit; apply cannot diff the child worktree",
            run.run_id
        )
    })?;
    Ok((PathBuf::from(child_path), base))
}

pub(super) fn queue_for(parent_handle: &str) -> Arc<AsyncMutex<()>> {
    let queues = APPLY_QUEUES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = queues
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(guard.entry(parent_handle.to_string()).or_default())
}

fn artifacts_with_apply(run: &DelegateRun, apply: serde_json::Value) -> String {
    let mut artifacts = serde_json::from_str::<serde_json::Value>(&run.artifacts_json)
        .unwrap_or_else(|_| serde_json::json!({}));
    if !artifacts.is_object() {
        artifacts = serde_json::json!({});
    }
    artifacts["apply"] = apply;
    artifacts.to_string()
}

#[cfg(test)]
#[path = "apply_tests.rs"]
mod tests;

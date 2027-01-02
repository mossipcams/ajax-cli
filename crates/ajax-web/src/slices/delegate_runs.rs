use ajax_core::{
    models::AgentClient,
    registry::{DelegateRun, DelegateRunState},
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) use super::model_change;
use super::{SessionActivity, SessionEventEnvelope, SessionServerEvent, TaskSessionDirectory};
use crate::adapters::delegate_channel::CHILD_SEPARATOR;

static QUEUE: Mutex<()> = Mutex::new(());

#[path = "delegate_runs/plan.rs"]
mod plan;

#[path = "delegate_runs/activity.rs"]
mod activity;
pub(crate) use activity::activity_target;

#[path = "delegate_runs/execute.rs"]
mod execute;
use execute::{drive, running_deadline_unix_ms, start_next, stop_child};

#[path = "delegate_runs/settle.rs"]
mod settle;

#[path = "delegate_runs/request.rs"]
mod request;
pub(crate) use request::{parse_spawn, SpawnRequest};

#[path = "delegate_runs/native.rs"]
mod native;

#[path = "delegate_runs/route_health.rs"]
mod route_health;

#[path = "delegate_runs/attempts.rs"]
mod attempts;

#[cfg(test)]
#[path = "delegate_runs/fixtures.rs"]
pub(crate) mod fixtures;

#[path = "delegate_runs/fan_in.rs"]
mod fan_in;

#[path = "delegate_runs/apply.rs"]
mod apply_work;
pub(crate) use apply_work::apply_checked;
#[path = "delegate_runs/followup.rs"]
mod followup;
pub(crate) use followup::{discard, retry, routes as delegate_routes};
#[path = "delegate_runs/deliver.rs"]
mod deliver;
#[path = "delegate_runs/groups.rs"]
mod groups;
#[path = "delegate_runs/isolation.rs"]
pub(crate) mod isolation;
pub(crate) use super::delegate_run_store::has_own_worktree;
#[path = "delegate_runs/report.rs"]
mod report;
#[path = "delegate_runs/routes.rs"]
mod routes;
#[path = "delegate_runs/work_order.rs"]
mod work_order;
#[cfg(test)]
pub(super) use super::delegate_run_store::{has_active_runs, read_only_child};

#[path = "delegate_runs/cockpit.rs"]
pub(crate) mod cockpit;
pub(crate) use cockpit::{attach_delegates_to_cockpit, runs_for_details};

#[derive(Clone)]
pub(crate) struct ParentTask {
    pub handle: String,
    pub worktree_path: PathBuf,
}

pub(crate) async fn spawn(
    directory: &Arc<TaskSessionDirectory>,
    parent: &ParentTask,
    request: SpawnRequest,
) -> Result<DelegateRun, String> {
    if request.prompt.trim().is_empty() {
        return Err("delegate run prompt is empty".to_string());
    }
    if parent.handle.contains(CHILD_SEPARATOR) {
        return Err(format!(
            "parent handle contains child separator: {}",
            parent.handle
        ));
    }
    let harness = harness_name(request.harness)?;
    let run_id = new_run_id()?;
    let session_handle = format!("{}{}{}", parent.handle, CHILD_SEPARATOR, run_id);
    let _guard = QUEUE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let runs = directory
        .storage
        .registry_store()
        .delegate_runs_for_task(&parent.handle)
        .map_err(store_error)?;
    if let Some(group_id) = request.group_id.as_deref() {
        groups::open_for_spawn(directory, &parent.handle, group_id)?;
    }
    let now = unix_ms();
    let mut run = DelegateRun {
        run_id: run_id.clone(),
        task_handle: parent.handle.clone(),
        parent_run_id: native::Native::from_routing(&request.routing.to_string()).retry_of,
        session_handle: session_handle.clone(),
        harness: harness.to_string(),
        model: request.model.clone(),
        scope_json: serde_json::to_string(&request.scope).map_err(|error| error.to_string())?,
        routing_json: request.routing.to_string(),
        isolation: request.isolation.to_string(),
        base_commit: None,
        worktree_path: None,
        apply_state: None,
        access: request.access,
        group_id: request.group_id.clone(),
        state: DelegateRunState::Queued,
        report_path: request.report_path.clone(),
        artifacts_json: artifacts_json(&request.prompt),
        deadline_unix_ms: None,
        budget_seconds: request
            .budget_seconds
            .map(|seconds| u32::try_from(seconds).unwrap_or(u32::MAX)),
        created_unix_ms: now,
        updated_unix_ms: now,
    };
    let mut planned = runs;
    planned.push(run.clone());
    if plan::plan_starts(&planned, plan::cap_for(&parent.worktree_path))
        .iter()
        .any(|id| id == &run.run_id)
    {
        run.state = DelegateRunState::Running;
        run.deadline_unix_ms = running_deadline_unix_ms(run.budget_seconds, now);
    }
    directory
        .storage
        .registry_store()
        .create_delegate_run(&run)
        .map_err(store_error)?;
    groups::mark_running(directory, run.group_id.as_deref());
    drop(_guard);
    if run.state == DelegateRunState::Running {
        tokio::spawn(drive(Arc::clone(directory), parent.clone(), run.clone()));
    }
    Ok(run)
}

pub(crate) fn status(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    run_id: &str,
) -> Result<Option<DelegateRun>, String> {
    let run = directory
        .storage
        .registry_store()
        .delegate_run(run_id)
        .map_err(store_error)?;
    Ok(run.filter(|run| run.task_handle == task_handle))
}

fn artifacts_json(prompt: &str) -> String {
    serde_json::json!({ "prompt": prompt }).to_string()
}

pub(crate) fn list(
    directory: &TaskSessionDirectory,
    task_handle: &str,
) -> Result<Vec<DelegateRun>, String> {
    directory
        .storage
        .registry_store()
        .delegate_runs_for_task(task_handle)
        .map_err(store_error)
}

pub(crate) async fn wait(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    run_id: &str,
    max_wait: Duration,
) -> Result<Option<DelegateRun>, String> {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let latest = status(directory, task_handle, run_id)?;
        match &latest {
            Some(run) if run.state.is_terminal() => return Ok(latest),
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(latest);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

pub(crate) async fn cancel(
    directory: &Arc<TaskSessionDirectory>,
    task_handle: &str,
    run_id: &str,
) -> Result<Option<DelegateRun>, String> {
    let run = match status(directory, task_handle, run_id)? {
        None => return Ok(None),
        Some(run) if run.state.is_terminal() => return Ok(Some(run)),
        Some(run) => run,
    };
    cancel_run(directory, &run).await?;
    fan_in::notify_group_done(directory, task_handle, run.group_id.as_deref()).await;
    status(directory, task_handle, run_id)
}

async fn cancel_run(
    directory: &Arc<TaskSessionDirectory>,
    run: &DelegateRun,
) -> Result<(), String> {
    if run.state == DelegateRunState::Running {
        stop_child(directory, run).await;
    }
    directory
        .storage
        .registry_store()
        .update_delegate_run_state(
            &run.run_id,
            DelegateRunState::Cancelled,
            None,
            unix_ms(),
            None,
        )
        .map_err(store_error)?;
    Ok(())
}

pub(crate) async fn send(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    run_id: &str,
    text: String,
) -> Result<(), String> {
    match status(directory, task_handle, run_id)? {
        Some(run) if run.state == DelegateRunState::Running => {
            directory
                .submit_prompt_with_id(
                    &run.session_handle,
                    format!("{run_id}-{}", new_run_id()?),
                    text,
                    Vec::new(),
                )
                .await
        }
        _ => Err("run is not running".to_string()),
    }
}

pub(crate) fn resume(directory: &Arc<TaskSessionDirectory>, parents: Vec<ParentTask>) {
    {
        let storage = directory.storage.clone();
        let sweep_parents = parents.clone();
        tokio::spawn(async move {
            let _ = tokio::task::spawn_blocking(move || {
                isolation::sweep_dropped_results(&storage, &sweep_parents)
            })
            .await;
        });
    }
    for parent in parents {
        let runs = match directory
            .storage
            .registry_store()
            .delegate_runs_for_task(&parent.handle)
        {
            Ok(runs) => runs,
            Err(error) => {
                tracing::warn!(
                    target: "ajax_web",
                    task = %parent.handle,
                    error = %error,
                    "failed to read delegate runs for resume"
                );
                continue;
            }
        };
        for run in &runs {
            if run.state == DelegateRunState::Running {
                tokio::spawn(drive(Arc::clone(directory), parent.clone(), run.clone()));
            }
        }
        start_next(directory, &parent);
        let ended_ids: Vec<String> = runs
            .iter()
            .filter(|run| run.state.is_terminal() && has_own_worktree(&run.isolation))
            .map(|run| run.run_id.clone())
            .collect();
        if !ended_ids.is_empty() {
            let directory = Arc::clone(directory);
            let parent = parent.clone();
            tokio::spawn(async move {
                for run_id in ended_ids {
                    if let Some(child_path) =
                        isolation::save_ended(&directory, &parent.worktree_path, &run_id).await
                    {
                        isolation::teardown(&parent.handle, child_path);
                    }
                }
            });
        }
    }
}

#[cfg(test)]
fn insert_for_test(directory: &TaskSessionDirectory, run: &DelegateRun) {
    let _ = directory.storage.registry_store().create_delegate_run(run);
}

fn harness_name(client: AgentClient) -> Result<&'static str, String> {
    match client {
        AgentClient::Other => Err("unsupported delegate harness".to_string()),
        _ => Ok(super::task_session::agent_client_name(client)),
    }
}

fn new_run_id() -> Result<String, String> {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).map_err(|_| "could not generate delegate run id".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn store_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn native_api_fields(run: &DelegateRun) -> serde_json::Map<String, serde_json::Value> {
    let native = native::Native::from_routing(&run.routing_json);
    let mut map = serde_json::Map::new();
    if let Some(kind) = native.kind.as_ref() {
        map.insert("kind".to_string(), serde_json::json!(kind));
    }
    if !native.reason.is_empty() {
        map.insert("route_reason".to_string(), serde_json::json!(native.reason));
    }
    if !native.attempts.is_empty() {
        map.insert(
            "attempts".to_string(),
            serde_json::to_value(&native.attempts).unwrap_or(serde_json::json!([])),
        );
    }
    if let Some(retry_of) = native.retry_of.as_ref() {
        map.insert("retry_of".to_string(), serde_json::json!(retry_of));
    }
    map
}

#[cfg(test)]
#[path = "delegate_runs/tests.rs"]
mod tests;

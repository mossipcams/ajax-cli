use super::super::ci_agent_delivery;
use super::TaskSessionDirectory;
use ajax_core::{
    agent_notification::{AgentNotification, GroupNodeSummary},
    models::{LifecycleStatus, Task},
    registry::{DelegateRun, Registry},
};
use std::sync::{Arc, Mutex};

static DELIVERED: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(super) async fn notify_group_done(
    directory: &Arc<TaskSessionDirectory>,
    task_handle: &str,
    group_id: Option<&str>,
) {
    let Some(group_id) = group_id else {
        return;
    };
    let runs = match directory
        .storage
        .registry_store()
        .delegate_runs_for_task(task_handle)
    {
        Ok(runs) => runs,
        Err(error) => {
            tracing::warn!(
                target: "ajax_web",
                task = task_handle,
                group = group_id,
                error = %error,
                "failed to read delegate runs for group fan-in",
            );
            return;
        }
    };
    let group = runs
        .iter()
        .filter(|run| run.group_id.as_deref() == Some(group_id))
        .collect::<Vec<_>>();
    if group.is_empty() || group.iter().any(|run| !run.state.is_terminal()) {
        return;
    }
    let Some(task) = parent_task(directory, task_handle) else {
        tracing::warn!(
            target: "ajax_web",
            task = task_handle,
            group = group_id,
            "failed to resolve the parent task for group fan-in",
        );
        return;
    };
    let episode_id = format!("group:{}:{group_id}:{}", task.id.as_str(), group.len());
    if !claim(&episode_id) {
        return;
    }
    let notification = AgentNotification::GroupDone {
        episode_id,
        task_id: task.id.clone(),
        group_id: group_id.to_string(),
        nodes: latest_nodes(&group),
    };
    if let Err(error) = ci_agent_delivery::deliver(directory, &task, &notification).await {
        tracing::warn!(
            target: "ajax_web",
            task = task_handle,
            group = group_id,
            error = %error,
            "failed to deliver group fan-in follow-up",
        );
    }
}

fn claim(episode_id: &str) -> bool {
    let mut delivered = DELIVERED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if delivered.iter().any(|id| id == episode_id) {
        return false;
    }
    delivered.push(episode_id.to_string());
    true
}

fn parent_task(directory: &Arc<TaskSessionDirectory>, handle: &str) -> Option<Task> {
    let registry = directory.storage.registry_store().load_tasks_only().ok()?;
    registry
        .list_tasks()
        .into_iter()
        .find(|task| {
            task.qualified_handle() == handle && task.lifecycle_status != LifecycleStatus::Removed
        })
        .cloned()
}

fn latest_nodes(group: &[&DelegateRun]) -> Vec<GroupNodeSummary> {
    let mut latest: Vec<&DelegateRun> = Vec::new();
    for run in group {
        match run.node_key.as_deref() {
            Some(node_key) => {
                match latest
                    .iter_mut()
                    .find(|kept| kept.node_key.as_deref() == Some(node_key))
                {
                    Some(kept) => {
                        if attempt_order(run) > attempt_order(kept) {
                            *kept = run;
                        }
                    }
                    None => latest.push(run),
                }
            }
            None => latest.push(run),
        }
    }
    latest.sort_by(|left, right| {
        left.node_key
            .cmp(&right.node_key)
            .then_with(|| left.run_id.cmp(&right.run_id))
    });
    latest.into_iter().map(summary).collect()
}

fn attempt_order(run: &DelegateRun) -> (i64, &str) {
    (run.updated_unix_ms, run.run_id.as_str())
}

fn summary(run: &DelegateRun) -> GroupNodeSummary {
    GroupNodeSummary {
        node_key: run.node_key.clone(),
        run_id: run.run_id.clone(),
        state: run.state.as_str().to_string(),
        verify_exit: verify_exit(&run.artifacts_json),
        report_path: run.report_path.clone(),
    }
}

fn verify_exit(artifacts_json: &str) -> Option<i32> {
    let artifacts = serde_json::from_str::<serde_json::Value>(artifacts_json).ok()?;
    let exit = artifacts.get("verify")?.get("exit")?.as_i64()?;
    i32::try_from(exit).ok()
}

#[cfg(test)]
#[path = "fan_in_tests.rs"]
mod tests;

use super::super::ci_agent_delivery;
use super::TaskSessionDirectory;
use crate::slices::push::{notify, PushMessage};
use ajax_core::{
    agent_notification::{AgentNotification, GroupNodeSummary},
    models::{LifecycleStatus, Task},
    registry::{DelegateRun, Registry},
};
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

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
    let group: Vec<&DelegateRun> = runs
        .iter()
        .filter(|run| run.group_id.as_deref() == Some(group_id))
        .collect();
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
    let nodes = group_summaries(&group);
    let push = group_done_push(&episode_id, &nodes);
    let notification = group_done_notification(
        &task,
        group_id,
        directory.group_titles(task_handle).get(group_id),
        episode_id.clone(),
        nodes,
    );
    if let Err(error) = ci_agent_delivery::deliver(directory, &task, &notification).await {
        tracing::warn!(
            target: "ajax_web",
            task = task_handle,
            group = group_id,
            error = %error,
            "failed to deliver group fan-in follow-up",
        );
        let retry_directory = Arc::clone(directory);
        let retry_task_handle = task_handle.to_string();
        let retry_group_id = group_id.to_string();
        let retry_notification = notification.clone();
        tokio::spawn(async move {
            let log_task_handle = retry_task_handle.clone();
            let attempt = move || {
                let directory = Arc::clone(&retry_directory);
                let task_handle = retry_task_handle.clone();
                let notification = retry_notification.clone();
                async move {
                    let Some(task) = parent_task(&directory, &task_handle) else {
                        return Ok(false);
                    };
                    ci_agent_delivery::deliver(&directory, &task, &notification)
                        .await
                        .map(|_| true)
                }
            };
            let delivered = retry_delivery(
                &[
                    Duration::from_secs(5),
                    Duration::from_secs(30),
                    Duration::from_secs(120),
                    Duration::from_secs(300),
                ],
                attempt,
            )
            .await;
            if !delivered {
                tracing::warn!(
                    target: "ajax_web",
                    task = %log_task_handle,
                    group = %retry_group_id,
                    "failed to deliver group fan-in follow-up after retries",
                );
                release_claim(&episode_id);
            }
        });
    }
    notify(push);
}

fn group_done_notification(
    task: &Task,
    group_id: &str,
    stored_title: Option<&String>,
    episode_id: String,
    nodes: Vec<GroupNodeSummary>,
) -> AgentNotification {
    let title = stored_title.filter(|title| !title.is_empty()).cloned();
    AgentNotification::GroupDone {
        episode_id,
        task_id: task.id.clone(),
        group_id: group_id.to_string(),
        title,
        nodes,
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

fn release_claim(episode_id: &str) {
    let mut delivered = DELIVERED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    delivered.retain(|id| id != episode_id);
}

async fn retry_delivery<F, Fut>(delays: &[Duration], mut attempt: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<bool, String>>,
{
    for delay in delays {
        tokio::time::sleep(*delay).await;
        match attempt().await {
            Ok(true) => return true,
            Ok(false) => return false,
            Err(_) => {}
        }
    }
    false
}

fn group_done_push(episode_id: &str, nodes: &[GroupNodeSummary]) -> PushMessage {
    let total = nodes.len();
    let completed = nodes
        .iter()
        .filter(|node| node.state == "completed")
        .count();
    let failed = nodes.iter().filter(|node| node.state == "failed").count();
    let mut body = format!("{completed} of {total} done");
    if failed > 0 {
        body.push_str(&format!(", {failed} failed"));
    }
    PushMessage {
        title: "Delegate group done".to_string(),
        body,
        tag: episode_id.to_string(),
    }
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

fn group_summaries(group: &[&DelegateRun]) -> Vec<GroupNodeSummary> {
    let mut runs: Vec<&DelegateRun> = group.to_vec();
    runs.sort_by(|left, right| left.run_id.cmp(&right.run_id));
    runs.into_iter().map(summary).collect()
}

fn summary(run: &DelegateRun) -> GroupNodeSummary {
    GroupNodeSummary {
        run_id: run.run_id.clone(),
        state: run.state.as_str().to_string(),
        report_path: run.report_path.clone(),
    }
}

#[cfg(test)]
#[path = "fan_in_tests.rs"]
mod tests;

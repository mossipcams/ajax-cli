use super::{
    deadlines, fan_in, plan, store_error, unix_ms, DelegateRun, DelegateRunState,
    TaskSessionDirectory,
};
use ajax_core::registry::{DelegateGroup, DelegateGroupState, GroupApproval};
use std::{collections::HashMap, sync::Arc};

const GROUP_NOT_FOUND: &str = "group not found";
const GROUP_CLOSED: &str = "group closed";
const MAX_ATTEMPTS_REACHED: &str = "max attempts reached";
const DEFAULT_MAX_ATTEMPTS: u32 = 3;
const MAX_ATTEMPTS_LIMIT: i64 = 10;
const MAX_BUDGET_SECONDS: i64 = 86_400;

type GroupResult<T> = Result<T, (u16, String)>;

fn failure(status: u16, message: &str) -> (u16, String) {
    (status, message.to_string())
}

fn store_failure(error: impl std::fmt::Display) -> (u16, String) {
    (409, store_error(error))
}

fn valid_key(text: &str) -> bool {
    (1..=64).contains(&text.len())
}

fn active(run: &DelegateRun) -> bool {
    run.state == DelegateRunState::Queued || run.state == DelegateRunState::Running
}

fn group_for_task(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    group_id: &str,
) -> GroupResult<DelegateGroup> {
    let group = directory
        .storage
        .registry_store()
        .delegate_group(group_id)
        .map_err(store_failure)?;
    match group {
        Some(group) if group.task_handle != task_handle => Err(failure(404, GROUP_NOT_FOUND)),
        Some(group) => Ok(group),
        None => Err(failure(404, GROUP_NOT_FOUND)),
    }
}

fn group_runs(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    group_id: &str,
) -> GroupResult<Vec<DelegateRun>> {
    let runs = directory
        .storage
        .registry_store()
        .delegate_runs_for_task(task_handle)
        .map_err(store_failure)?;
    Ok(runs
        .into_iter()
        .filter(|run| run.group_id.as_deref() == Some(group_id))
        .collect())
}

fn new_group(
    task_handle: &str,
    group_id: &str,
    title: &str,
    deadline_unix_ms: Option<i64>,
    max_attempts: u32,
) -> DelegateGroup {
    let now = unix_ms();
    DelegateGroup {
        group_id: group_id.to_string(),
        task_handle: task_handle.to_string(),
        title: title.to_string(),
        state: DelegateGroupState::Open,
        deadline_unix_ms,
        max_attempts,
        approval: GroupApproval::None,
        created_unix_ms: now,
        updated_unix_ms: now,
    }
}

fn deadline_for(budget_seconds: Option<i64>, now: i64) -> GroupResult<Option<i64>> {
    match budget_seconds {
        None => Ok(None),
        Some(seconds) if (1..=MAX_BUDGET_SECONDS).contains(&seconds) => {
            Ok(Some(now.saturating_add(seconds.saturating_mul(1_000))))
        }
        Some(_) => Err(failure(400, "invalid budget_seconds")),
    }
}

fn attempts_for(max_attempts: Option<i64>) -> GroupResult<u32> {
    match max_attempts {
        None => Ok(DEFAULT_MAX_ATTEMPTS),
        Some(attempts) if (1..=MAX_ATTEMPTS_LIMIT).contains(&attempts) => Ok(attempts as u32),
        Some(_) => Err(failure(400, "invalid max_attempts")),
    }
}

fn open_for_spawn(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    group_id: &str,
) -> Result<DelegateGroup, String> {
    let store = directory.storage.registry_store();
    let existing = store.delegate_group(group_id).map_err(store_error)?;
    match existing {
        Some(group) if group.task_handle != task_handle => Err(GROUP_NOT_FOUND.to_string()),
        Some(group)
            if matches!(
                group.state,
                DelegateGroupState::Done | DelegateGroupState::Cancelled
            ) =>
        {
            Err(GROUP_CLOSED.to_string())
        }
        Some(group) => Ok(group),
        None => {
            let group = new_group(task_handle, group_id, "", None, DEFAULT_MAX_ATTEMPTS);
            store.create_delegate_group(&group).map_err(store_error)?;
            Ok(group)
        }
    }
}

pub(super) fn ensure_attempt_allowed(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    group_id: &str,
    node_key: Option<&str>,
) -> Result<(), String> {
    let group = open_for_spawn(directory, task_handle, group_id)?;
    let Some(node_key) = node_key else {
        return Ok(());
    };
    let attempts = group_runs(directory, task_handle, group_id)
        .map_err(|(_, error)| error)?
        .iter()
        .filter(|run| run.node_key.as_deref() == Some(node_key))
        .count();
    if attempts >= group.max_attempts as usize {
        return Err(MAX_ATTEMPTS_REACHED.to_string());
    }
    Ok(())
}

pub(super) fn mark_running(directory: &TaskSessionDirectory, group_id: Option<&str>) {
    let Some(group_id) = group_id else {
        return;
    };
    let store = directory.storage.registry_store();
    let Ok(Some(group)) = store.delegate_group(group_id) else {
        return;
    };
    if group.state != DelegateGroupState::Open {
        return;
    }
    let _ = store.update_delegate_group_state(group_id, DelegateGroupState::Running, unix_ms());
}

impl TaskSessionDirectory {
    pub(crate) fn group_open(
        self: &Arc<Self>,
        task_handle: &str,
        group_id: Option<&str>,
        title: Option<&str>,
        budget_seconds: Option<i64>,
        max_attempts: Option<i64>,
    ) -> GroupResult<DelegateGroup> {
        let group_id = match group_id {
            Some(group_id) if valid_key(group_id) => group_id.to_string(),
            Some(_) => return Err(failure(400, "invalid group id")),
            None => format!(
                "grp-{}",
                super::new_run_id().map_err(|_| failure(409, "could not generate group id"))?
            ),
        };
        let deadline_unix_ms = deadline_for(budget_seconds, unix_ms())?;
        let max_attempts = attempts_for(max_attempts)?;
        if let Some(existing) = self
            .storage
            .registry_store()
            .delegate_group(&group_id)
            .map_err(store_failure)?
        {
            if existing.task_handle != task_handle {
                return Err(failure(404, GROUP_NOT_FOUND));
            }
            deadlines::arm(self, &existing);
            return Ok(existing);
        }
        let group = new_group(
            task_handle,
            &group_id,
            title.unwrap_or(""),
            deadline_unix_ms,
            max_attempts,
        );
        self.storage
            .registry_store()
            .create_delegate_group(&group)
            .map_err(store_failure)?;
        deadlines::arm(self, &group);
        Ok(group)
    }

    pub(crate) fn group_status(
        &self,
        task_handle: &str,
        group_id: &str,
    ) -> GroupResult<(DelegateGroup, Vec<DelegateRun>)> {
        let group = group_for_task(self, task_handle, group_id)?;
        let runs = group_runs(self, task_handle, group_id)?;
        Ok((group, runs))
    }

    pub(crate) fn group_titles(&self, task_handle: &str) -> HashMap<String, String> {
        self.storage
            .registry_store()
            .delegate_groups_for_task(task_handle)
            .map(|groups| {
                groups
                    .into_iter()
                    .filter(|group| !group.title.trim().is_empty())
                    .map(|group| (group.group_id, group.title))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn group_spawn_gate(
        &self,
        task_handle: &str,
        group_id: &str,
        node_key: Option<&str>,
    ) -> GroupResult<()> {
        ensure_attempt_allowed(self, task_handle, group_id, node_key).map_err(|error| {
            if error == GROUP_CLOSED || error == MAX_ATTEMPTS_REACHED {
                failure(400, &error)
            } else if error == GROUP_NOT_FOUND {
                failure(404, &error)
            } else {
                failure(409, &error)
            }
        })
    }

    pub(crate) async fn group_cancel(
        self: &Arc<Self>,
        task_handle: &str,
        group_id: &str,
    ) -> GroupResult<(DelegateGroup, Vec<DelegateRun>)> {
        group_for_task(self, task_handle, group_id)?;
        let active_runs: Vec<DelegateRun> = group_runs(self, task_handle, group_id)?
            .into_iter()
            .filter(active)
            .collect();
        for run in &active_runs {
            super::cancel(self, task_handle, &run.run_id)
                .await
                .map_err(|error| failure(409, &error))?;
        }
        self.storage
            .registry_store()
            .update_delegate_group_state(group_id, DelegateGroupState::Cancelled, unix_ms())
            .map_err(store_failure)?;
        let group = group_for_task(self, task_handle, group_id)?;
        let runs = group_runs(self, task_handle, group_id)?;
        Ok((group, runs))
    }

    pub(crate) async fn group_deadline(
        self: &Arc<Self>,
        task_handle: &str,
        group_id: &str,
    ) -> GroupResult<()> {
        let group = group_for_task(self, task_handle, group_id)?;
        if !matches!(
            group.state,
            DelegateGroupState::Open | DelegateGroupState::Running
        ) {
            return Ok(());
        }
        self.group_cancel(task_handle, group_id).await?;
        fan_in::notify_group_done(self, task_handle, Some(group_id)).await;
        Ok(())
    }

    pub(crate) fn group_close(
        &self,
        task_handle: &str,
        group_id: &str,
    ) -> GroupResult<(DelegateGroup, Vec<DelegateRun>)> {
        group_for_task(self, task_handle, group_id)?;
        let runs = group_runs(self, task_handle, group_id)?;
        if runs.iter().any(active) {
            return Err(failure(400, "group has active runs"));
        }
        self.storage
            .registry_store()
            .update_delegate_group_state(group_id, DelegateGroupState::Done, unix_ms())
            .map_err(store_failure)?;
        let group = group_for_task(self, task_handle, group_id)?;
        Ok((group, runs))
    }

    pub(crate) async fn group_fail_node(
        self: &Arc<Self>,
        task_handle: &str,
        group_id: &str,
        node_key: &str,
    ) -> GroupResult<(DelegateGroup, Vec<DelegateRun>, Vec<String>)> {
        group_for_task(self, task_handle, group_id)?;
        let runs = group_runs(self, task_handle, group_id)?;
        if !runs
            .iter()
            .any(|run| run.node_key.as_deref() == Some(node_key))
        {
            return Err(failure(404, "node not found"));
        }
        let mut cancelled = Vec::new();
        for run in runs
            .iter()
            .filter(|run| run.node_key.as_deref() == Some(node_key) && active(run))
        {
            super::cancel_run(self, run)
                .await
                .map_err(|error| failure(409, &error))?;
            cancelled.push(run.run_id.clone());
        }
        let failed_nodes = [(
            task_handle.to_string(),
            group_id.to_string(),
            node_key.to_string(),
        )];
        for run_id in plan::plan_cancels(&runs, &failed_nodes) {
            let Some(run) = runs.iter().find(|run| run.run_id == run_id) else {
                continue;
            };
            super::cancel_run(self, run)
                .await
                .map_err(|error| failure(409, &error))?;
            cancelled.push(run_id);
        }
        fan_in::notify_group_done(self, task_handle, Some(group_id)).await;
        let group = group_for_task(self, task_handle, group_id)?;
        let runs = group_runs(self, task_handle, group_id)?;
        Ok((group, runs, cancelled))
    }
}

#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;

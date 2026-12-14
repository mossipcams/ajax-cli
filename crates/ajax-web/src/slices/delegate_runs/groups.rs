use super::{store_error, unix_ms, DelegateRun, DelegateRunState, TaskSessionDirectory};
use ajax_core::registry::{DelegateGroup, DelegateGroupState};
use std::{collections::HashMap, sync::Arc};

const GROUP_NOT_FOUND: &str = "group not found";
const GROUP_CLOSED: &str = "group closed";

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

fn new_group(task_handle: &str, group_id: &str, title: &str) -> DelegateGroup {
    let now = unix_ms();
    DelegateGroup {
        group_id: group_id.to_string(),
        task_handle: task_handle.to_string(),
        title: title.to_string(),
        state: DelegateGroupState::Open,
        created_unix_ms: now,
        updated_unix_ms: now,
    }
}

pub(super) fn open_for_spawn(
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
            let group = new_group(task_handle, group_id, "");
            store.create_delegate_group(&group).map_err(store_error)?;
            Ok(group)
        }
    }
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
    ) -> GroupResult<DelegateGroup> {
        let group_id = match group_id {
            Some(group_id) if valid_key(group_id) => group_id.to_string(),
            Some(_) => return Err(failure(400, "invalid group id")),
            None => format!(
                "grp-{}",
                super::new_run_id().map_err(|_| failure(409, "could not generate group id"))?
            ),
        };
        if let Some(existing) = self
            .storage
            .registry_store()
            .delegate_group(&group_id)
            .map_err(store_failure)?
        {
            if existing.task_handle != task_handle {
                return Err(failure(404, GROUP_NOT_FOUND));
            }
            return Ok(existing);
        }
        let group = new_group(task_handle, &group_id, title.unwrap_or(""));
        self.storage
            .registry_store()
            .create_delegate_group(&group)
            .map_err(store_failure)?;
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

    pub(crate) fn group_spawn_gate(&self, task_handle: &str, group_id: &str) -> GroupResult<()> {
        open_for_spawn(self, task_handle, group_id)
            .map_err(|error| {
                if error == GROUP_CLOSED {
                    failure(400, &error)
                } else if error == GROUP_NOT_FOUND {
                    failure(404, &error)
                } else {
                    failure(409, &error)
                }
            })
            .map(|_| ())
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
}

#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;

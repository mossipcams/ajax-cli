use super::{unix_ms, TaskSessionDirectory};
use ajax_core::registry::{DelegateGroup, DelegateGroupState};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};

static ARMED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub(super) fn arm(directory: &Arc<TaskSessionDirectory>, group: &DelegateGroup) {
    let Some(deadline_unix_ms) = group.deadline_unix_ms else {
        return;
    };
    if !matches!(
        group.state,
        DelegateGroupState::Open | DelegateGroupState::Running
    ) {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if !claim(&group.task_handle, &group.group_id) {
        return;
    }
    let directory = Arc::clone(directory);
    let task_handle = group.task_handle.clone();
    let group_id = group.group_id.clone();
    runtime.spawn(async move {
        let remaining_ms = deadline_unix_ms.saturating_sub(unix_ms()).max(0) as u64;
        tokio::time::sleep(Duration::from_millis(remaining_ms)).await;
        if let Err((status, error)) = directory.group_deadline(&task_handle, &group_id).await {
            tracing::warn!(
                target: "ajax_web",
                task = task_handle,
                group = group_id,
                status,
                error = %error,
                "failed to enforce the delegate group deadline",
            );
        }
    });
}

pub(super) fn arm_for_task(directory: &Arc<TaskSessionDirectory>, task_handle: &str) {
    let Ok(groups) = directory
        .storage
        .registry_store()
        .delegate_groups_for_task(task_handle)
    else {
        return;
    };
    for group in groups {
        arm(directory, &group);
    }
}

fn claim(task_handle: &str, group_id: &str) -> bool {
    let key = format!("{task_handle}:{group_id}");
    let Ok(mut armed) = ARMED.lock() else {
        return false;
    };
    armed.insert(key)
}

#[cfg(test)]
#[path = "deadlines_tests.rs"]
mod tests;

use crate::registry::{DelegateRun, DelegateRunState, SqliteRegistryStore};
use std::path::Path;

pub(super) struct OpenDelegateGroups {
    store: Option<SqliteRegistryStore>,
}

impl OpenDelegateGroups {
    pub(super) fn load(state_db: &Path) -> Self {
        Self {
            store: state_db
                .is_file()
                .then(|| SqliteRegistryStore::new(state_db)),
        }
    }

    pub(super) fn open_for(&self, task_handle: &str) -> bool {
        let Some(store) = self.store.as_ref() else {
            return false;
        };
        store
            .delegate_runs_for_task(task_handle)
            .is_ok_and(|runs| runs.iter().any(is_open_group_member))
    }
}

fn is_open_group_member(run: &DelegateRun) -> bool {
    run.group_id.is_some()
        && matches!(
            run.state,
            DelegateRunState::Queued | DelegateRunState::Running
        )
}

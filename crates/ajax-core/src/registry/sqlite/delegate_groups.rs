use rusqlite::{params, Row};

use super::row_codec::database_error;
use super::SqliteRegistryStore;
use crate::registry::RegistrySnapshotError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegateGroupState {
    Open,
    Running,
    Done,
    Cancelled,
}

impl DelegateGroupState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Running => "running",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "open" => Some(Self::Open),
            "running" => Some(Self::Running),
            "done" => Some(Self::Done),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupApproval {
    None,
    Pending,
    Approved,
}

impl GroupApproval {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pending => "pending",
            Self::Approved => "approved",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "none" => Some(Self::None),
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelegateGroup {
    pub group_id: String,
    pub task_handle: String,
    pub title: String,
    pub state: DelegateGroupState,
    pub deadline_unix_ms: Option<i64>,
    pub max_attempts: u32,
    pub approval: GroupApproval,
    pub created_unix_ms: i64,
    pub updated_unix_ms: i64,
}

fn delegate_group_from_row(row: &Row<'_>) -> Result<DelegateGroup, RegistrySnapshotError> {
    let state_text: String = row.get("state").map_err(database_error)?;
    let state = DelegateGroupState::parse(&state_text).ok_or_else(|| {
        RegistrySnapshotError::Decode(format!("unknown delegate group state: {state_text}"))
    })?;
    let approval_text: String = row.get("approval").map_err(database_error)?;
    let approval = GroupApproval::parse(&approval_text).ok_or_else(|| {
        RegistrySnapshotError::Decode(format!("unknown delegate group approval: {approval_text}"))
    })?;
    Ok(DelegateGroup {
        group_id: row.get("group_id").map_err(database_error)?,
        task_handle: row.get("task_handle").map_err(database_error)?,
        title: row.get("title").map_err(database_error)?,
        state,
        deadline_unix_ms: row.get("deadline_unix_ms").map_err(database_error)?,
        max_attempts: row.get("max_attempts").map_err(database_error)?,
        approval,
        created_unix_ms: row.get("created_unix_ms").map_err(database_error)?,
        updated_unix_ms: row.get("updated_unix_ms").map_err(database_error)?,
    })
}

const DELEGATE_GROUP_COLUMNS: &str = "group_id, task_handle, title, state, deadline_unix_ms, \
     max_attempts, approval, created_unix_ms, updated_unix_ms";

impl SqliteRegistryStore {
    pub fn create_delegate_group(
        &self,
        group: &DelegateGroup,
    ) -> Result<(), RegistrySnapshotError> {
        let connection = self.open()?;
        connection
            .execute(
                "INSERT INTO delegate_groups (group_id, task_handle, title, state, \
                 deadline_unix_ms, max_attempts, approval, created_unix_ms, updated_unix_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    group.group_id,
                    group.task_handle,
                    group.title,
                    group.state.as_str(),
                    group.deadline_unix_ms,
                    group.max_attempts,
                    group.approval.as_str(),
                    group.created_unix_ms,
                    group.updated_unix_ms
                ],
            )
            .map_err(database_error)?;
        Ok(())
    }

    pub fn delegate_group(
        &self,
        group_id: &str,
    ) -> Result<Option<DelegateGroup>, RegistrySnapshotError> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare(&format!(
                "SELECT {DELEGATE_GROUP_COLUMNS} FROM delegate_groups WHERE group_id = ?1"
            ))
            .map_err(database_error)?;
        let mut rows = statement.query(params![group_id]).map_err(database_error)?;
        match rows.next().map_err(database_error)? {
            Some(row) => delegate_group_from_row(row).map(Some),
            None => Ok(None),
        }
    }

    pub fn delegate_groups_for_task(
        &self,
        task_handle: &str,
    ) -> Result<Vec<DelegateGroup>, RegistrySnapshotError> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare(&format!(
                "SELECT {DELEGATE_GROUP_COLUMNS} FROM delegate_groups WHERE task_handle = ?1 \
                 ORDER BY created_unix_ms ASC, group_id ASC"
            ))
            .map_err(database_error)?;
        let mut rows = statement
            .query(params![task_handle])
            .map_err(database_error)?;
        let mut groups = Vec::new();
        while let Some(row) = rows.next().map_err(database_error)? {
            groups.push(delegate_group_from_row(row)?);
        }
        Ok(groups)
    }

    pub fn update_delegate_group_state(
        &self,
        group_id: &str,
        state: DelegateGroupState,
        updated_unix_ms: i64,
    ) -> Result<bool, RegistrySnapshotError> {
        let connection = self.open()?;
        let changed = connection
            .execute(
                "UPDATE delegate_groups SET state = ?1, updated_unix_ms = ?2 \
                 WHERE group_id = ?3 AND state IN ('open', 'running')",
                params![state.as_str(), updated_unix_ms, group_id],
            )
            .map_err(database_error)?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::{DelegateGroup, DelegateGroupState, GroupApproval, SqliteRegistryStore};

    fn store() -> SqliteRegistryStore {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        SqliteRegistryStore::new(std::env::temp_dir().join(format!(
            "ajax-delegate-groups-{}-{nonce}.sqlite",
            std::process::id()
        )))
    }

    fn sample_group(group_id: &str, task_handle: &str, created_unix_ms: i64) -> DelegateGroup {
        DelegateGroup {
            group_id: group_id.to_string(),
            task_handle: task_handle.to_string(),
            title: "review sweep".to_string(),
            state: DelegateGroupState::Open,
            deadline_unix_ms: Some(1_700_000_000_000),
            max_attempts: 3,
            approval: GroupApproval::Pending,
            created_unix_ms,
            updated_unix_ms: created_unix_ms,
        }
    }

    #[test]
    fn create_and_read_round_trips_every_field() {
        let store = store();
        let group = sample_group("grp-1", "task-alpha", 100);
        store.create_delegate_group(&group).expect("create");

        let loaded = store
            .delegate_group("grp-1")
            .expect("read")
            .expect("present");
        assert_eq!(loaded, group);
        assert_eq!(loaded.title, "review sweep");
        assert_eq!(loaded.deadline_unix_ms, Some(1_700_000_000_000));
        assert_eq!(loaded.max_attempts, 3);
        assert_eq!(loaded.approval, GroupApproval::Pending);
        assert_eq!(loaded.state, DelegateGroupState::Open);

        let mut defaults = sample_group("grp-2", "task-alpha", 200);
        defaults.deadline_unix_ms = None;
        defaults.approval = GroupApproval::None;
        defaults.max_attempts = 1;
        store.create_delegate_group(&defaults).expect("create");

        let loaded_defaults = store
            .delegate_group("grp-2")
            .expect("read")
            .expect("present");
        assert_eq!(loaded_defaults, defaults);
        assert_eq!(loaded_defaults.deadline_unix_ms, None);
        assert_eq!(loaded_defaults.approval, GroupApproval::None);

        assert!(store.delegate_group("nope").expect("read").is_none());
    }

    #[test]
    fn groups_for_task_filter_and_order() {
        let store = store();
        store
            .create_delegate_group(&sample_group("grp-b", "task-alpha", 200))
            .expect("create b");
        store
            .create_delegate_group(&sample_group("grp-a", "task-alpha", 100))
            .expect("create a");
        store
            .create_delegate_group(&sample_group("grp-c", "task-beta", 150))
            .expect("create c");

        let groups = store.delegate_groups_for_task("task-alpha").expect("query");
        let ids: Vec<&str> = groups.iter().map(|group| group.group_id.as_str()).collect();
        assert_eq!(ids, ["grp-a", "grp-b"]);
        assert!(groups.iter().all(|group| group.task_handle == "task-alpha"));

        let beta = store.delegate_groups_for_task("task-beta").expect("query");
        assert_eq!(beta.len(), 1);
        assert_eq!(beta[0].group_id, "grp-c");
        assert!(store
            .delegate_groups_for_task("task-gamma")
            .expect("query")
            .is_empty());
    }

    #[test]
    fn update_state_transitions_and_guard() {
        let store = store();
        store
            .create_delegate_group(&sample_group("grp-1", "task-alpha", 100))
            .expect("create");

        assert!(store
            .update_delegate_group_state("grp-1", DelegateGroupState::Running, 150)
            .expect("update"));
        let running = store
            .delegate_group("grp-1")
            .expect("read")
            .expect("present");
        assert_eq!(running.state, DelegateGroupState::Running);
        assert_eq!(running.updated_unix_ms, 150);

        assert!(store
            .update_delegate_group_state("grp-1", DelegateGroupState::Done, 200)
            .expect("update"));
        let done = store
            .delegate_group("grp-1")
            .expect("read")
            .expect("present");
        assert_eq!(done.state, DelegateGroupState::Done);
        assert_eq!(done.updated_unix_ms, 200);

        assert!(!store
            .update_delegate_group_state("grp-1", DelegateGroupState::Cancelled, 300)
            .expect("update"));
        let still_done = store
            .delegate_group("grp-1")
            .expect("read")
            .expect("present");
        assert_eq!(still_done.state, DelegateGroupState::Done);
        assert_eq!(still_done.updated_unix_ms, 200);

        assert!(!store
            .update_delegate_group_state("missing", DelegateGroupState::Cancelled, 400)
            .expect("update"));
    }
}

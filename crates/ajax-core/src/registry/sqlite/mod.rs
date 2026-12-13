use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::{refresh_task_annotations, InMemoryRegistry, RegistrySnapshotError};
use crate::ghost_task::is_registry_ghost_task;

mod activity;
mod connection_pool;
mod delegate_groups;
mod delegate_runs;
mod enums;
mod execution_recovery;
mod execution_store;
mod load;
mod migrations;
mod row_codec;
mod save;

#[cfg(test)]
use connection_pool::record_fresh_open;
use connection_pool::{discard, file_identity, take_idle, PooledConnection};
use load::{load_events, load_step_receipts, load_tasks};
use row_codec::database_error;
use save::save_registry;

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const BUSY_RETRY_INTERVAL: Duration = Duration::from_millis(1);

pub use delegate_groups::{DelegateGroup, DelegateGroupState, GroupApproval};
pub use delegate_runs::{DelegateAccess, DelegateRun, DelegateRunState};
pub use execution_recovery::{OwnerClaim, RunPrompt, RunRecord, UnfinishedExecution};
pub use execution_store::{
    CheckpointIntent, CheckpointResult, CommitReceipt, EventRewrite, ExecutionCommit,
    ExecutionCommitError, NewExecutionTask, NewPrompt, NewRun, PromptContentUpdate, RunUpdate,
    TaskTransition,
};

#[cfg(test)]
pub(crate) use enums::{
    parse_agent_client, parse_agent_runtime_status, parse_lifecycle_status, parse_live_status_kind,
    parse_registry_event_kind, parse_side_flag,
};

pub struct SqliteRegistryStore {
    path: PathBuf,
    owner_fence: Option<String>,
}

impl SqliteRegistryStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            owner_fence: None,
        }
    }

    pub fn with_owner_fence(mut self, boot_id: impl Into<String>) -> Self {
        self.owner_fence = Some(boot_id.into());
        self
    }

    pub fn load_tasks_only(&self) -> Result<InMemoryRegistry, RegistrySnapshotError> {
        let connection = self.open()?;

        let mut tasks = load_tasks(&connection)?;
        for task in &mut tasks {
            refresh_task_annotations(task);
        }

        Ok(InMemoryRegistry {
            tasks: tasks
                .into_iter()
                .map(|task| (task.id.clone(), task))
                .collect(),
            events: Vec::new(),
            step_receipts: BTreeMap::new(),
        })
    }

    fn open(&self) -> Result<PooledConnection, RegistrySnapshotError> {
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| RegistrySnapshotError::Io(error.to_string()))?;
        }
        let Some(identity) = file_identity(&self.path) else {
            discard(&self.path);
            return self.open_fresh();
        };
        if let Some(connection) = take_idle(&self.path, identity) {
            if let Err(error) = migrations::migrate(&connection) {
                discard(&self.path);
                return Err(error);
            }
            tighten_permissions(&self.path)?;
            return Ok(PooledConnection::new(
                self.path.clone(),
                identity,
                connection,
            ));
        }
        self.open_fresh()
    }

    fn open_fresh(&self) -> Result<PooledConnection, RegistrySnapshotError> {
        #[cfg(test)]
        record_fresh_open(&self.path);
        #[cfg(unix)]
        if !self.path.exists() {
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&self.path)
            {
                Ok(_file) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(RegistrySnapshotError::Io(error.to_string())),
            }
        }
        let mut connection = Connection::open(&self.path).map_err(database_error)?;
        tighten_permissions(&self.path)?;
        connection
            .pragma_update(None, "secure_delete", "ON")
            .map_err(database_error)?;
        connection
            .busy_handler(Some(busy_retry()))
            .map_err(database_error)?;
        migrations::migrate(&connection)?;
        let identity = file_identity(&self.path).ok_or_else(|| {
            RegistrySnapshotError::Io("registry database disappeared after open".to_string())
        })?;
        Ok(PooledConnection::new(
            self.path.clone(),
            identity,
            connection,
        ))
    }

    pub fn current_revision(&self) -> Result<u64, RegistrySnapshotError> {
        let connection = self.open()?;
        revision(&connection)
    }

    pub fn save_if_revision(
        &self,
        registry: &InMemoryRegistry,
        expected_revision: u64,
    ) -> Result<u64, RegistrySnapshotError> {
        self.save_if_revision_with_empty_policy(registry, expected_revision, false)
    }

    pub fn save_if_revision_allowing_empty_rewrite(
        &self,
        registry: &InMemoryRegistry,
        expected_revision: u64,
    ) -> Result<u64, RegistrySnapshotError> {
        self.save_if_revision_with_empty_policy(registry, expected_revision, true)
    }

    fn save_if_revision_with_empty_policy(
        &self,
        registry: &InMemoryRegistry,
        expected_revision: u64,
        allow_empty_rewrite: bool,
    ) -> Result<u64, RegistrySnapshotError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| RegistrySnapshotError::Io(error.to_string()))?;
        }
        let mut connection = self.open()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let actual = revision(&transaction)?;
        if actual != expected_revision {
            return Err(RegistrySnapshotError::RevisionConflict {
                expected: expected_revision,
                actual,
            });
        }
        prevent_accidental_empty_rewrite(&transaction, registry, allow_empty_rewrite)?;
        save_registry(&transaction, registry)?;
        let next = actual.saturating_add(1);
        transaction
            .execute(
                "UPDATE registry_meta SET value = ?1 WHERE key = 'revision'",
                [next as i64],
            )
            .map_err(database_error)?;
        transaction.commit().map_err(database_error)?;
        Ok(next)
    }
}

impl SqliteRegistryStore {
    pub fn load(&self) -> Result<InMemoryRegistry, RegistrySnapshotError> {
        let connection = self.open()?;

        let mut tasks = load_tasks(&connection)?;
        for task in &mut tasks {
            refresh_task_annotations(task);
        }
        let events = load_events(&connection)?;
        let step_receipts = load_step_receipts(&connection)?;

        Ok(InMemoryRegistry {
            tasks: tasks
                .into_iter()
                .map(|task| (task.id.clone(), task))
                .collect(),
            events,
            step_receipts: step_receipts
                .into_iter()
                .map(|receipt| (receipt.identity(), receipt))
                .collect(),
        })
    }

    pub fn save(&self, registry: &InMemoryRegistry) -> Result<(), RegistrySnapshotError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| RegistrySnapshotError::Io(error.to_string()))?;
        }

        let mut connection = self.open()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        prevent_accidental_empty_rewrite(&transaction, registry, false)?;
        save_registry(&transaction, registry)?;
        transaction
            .execute(
                "UPDATE registry_meta SET value = value + 1 WHERE key = 'revision'",
                [],
            )
            .map_err(database_error)?;
        transaction.commit().map_err(database_error)
    }
}

fn busy_retry() -> impl FnMut(i32) -> bool + Send + 'static {
    let mut started = Instant::now();
    move |attempts| {
        if attempts == 0 {
            started = Instant::now();
        }
        if started.elapsed() >= BUSY_TIMEOUT {
            return false;
        }
        std::thread::sleep(BUSY_RETRY_INTERVAL);
        true
    }
}

#[cfg(unix)]
fn tighten_permissions(path: &Path) -> Result<(), RegistrySnapshotError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .map(|meta| meta.permissions().mode())
        .unwrap_or(0);
    if mode & 0o777 != 0o600 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|error| RegistrySnapshotError::Io(error.to_string()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn tighten_permissions(_path: &Path) -> Result<(), RegistrySnapshotError> {
    Ok(())
}

fn prevent_accidental_empty_rewrite(
    transaction: &Transaction<'_>,
    registry: &InMemoryRegistry,
    allow_empty_rewrite: bool,
) -> Result<(), RegistrySnapshotError> {
    if allow_empty_rewrite || registry_has_persistable_tasks(registry) {
        return Ok(());
    }
    let existing_task_count: i64 = transaction
        .query_row("SELECT count(*) FROM registry_tasks", [], |row| row.get(0))
        .map_err(database_error)?;
    if existing_task_count > 0 {
        return Err(RegistrySnapshotError::EmptyRegistryOverwrite);
    }
    Ok(())
}

fn registry_has_persistable_tasks(registry: &InMemoryRegistry) -> bool {
    registry
        .tasks
        .values()
        .any(|task| !is_registry_ghost_task(task))
}

fn revision(connection: &Connection) -> Result<u64, RegistrySnapshotError> {
    connection
        .query_row(
            "SELECT value FROM registry_meta WHERE key = 'revision'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(database_error)
        .and_then(|value| {
            u64::try_from(value).map_err(|error| RegistrySnapshotError::Decode(error.to_string()))
        })
}

#[cfg(test)]
mod tests;

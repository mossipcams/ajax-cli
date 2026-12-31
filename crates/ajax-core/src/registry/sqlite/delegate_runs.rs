use rusqlite::{params, Row};
use std::path::Path;

use super::row_codec::database_error;
use super::SqliteRegistryStore;
use crate::registry::RegistrySnapshotError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegateRunState {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl DelegateRunState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegateAccess {
    Write,
    ReadOnly,
}

impl DelegateAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::ReadOnly => "read-only",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "write" => Some(Self::Write),
            "read-only" => Some(Self::ReadOnly),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelegateRun {
    pub run_id: String,
    pub task_handle: String,
    pub parent_run_id: Option<String>,
    pub session_handle: String,
    pub harness: String,
    pub model: String,
    pub scope_json: String,
    pub routing_json: String,
    pub isolation: String,
    pub base_commit: Option<String>,
    pub worktree_path: Option<String>,
    pub apply_state: Option<String>,
    pub access: DelegateAccess,
    pub group_id: Option<String>,
    pub state: DelegateRunState,
    pub report_path: Option<String>,
    pub artifacts_json: String,
    pub deadline_unix_ms: Option<i64>,
    pub budget_seconds: Option<u32>,
    pub created_unix_ms: i64,
    pub updated_unix_ms: i64,
}

fn delegate_run_from_row(row: &Row<'_>) -> Result<DelegateRun, RegistrySnapshotError> {
    let state_text: String = row.get("state").map_err(database_error)?;
    let state = DelegateRunState::parse(&state_text).ok_or_else(|| {
        RegistrySnapshotError::Decode(format!("unknown delegate run state: {state_text}"))
    })?;
    let access_text: String = row.get("access").map_err(database_error)?;
    let access = DelegateAccess::parse(&access_text).ok_or_else(|| {
        RegistrySnapshotError::Decode(format!("unknown delegate run access: {access_text}"))
    })?;
    Ok(DelegateRun {
        run_id: row.get("run_id").map_err(database_error)?,
        task_handle: row.get("task_handle").map_err(database_error)?,
        parent_run_id: row.get("parent_run_id").map_err(database_error)?,
        session_handle: row.get("session_handle").map_err(database_error)?,
        harness: row.get("harness").map_err(database_error)?,
        model: row.get("model").map_err(database_error)?,
        scope_json: row.get("scope_json").map_err(database_error)?,
        routing_json: row.get("routing_json").map_err(database_error)?,
        isolation: row.get("isolation").map_err(database_error)?,
        base_commit: row.get("base_commit").map_err(database_error)?,
        worktree_path: row.get("worktree_path").map_err(database_error)?,
        apply_state: row.get("apply_state").map_err(database_error)?,
        access,
        group_id: row.get("group_id").map_err(database_error)?,
        state,
        report_path: row.get("report_path").map_err(database_error)?,
        artifacts_json: row.get("artifacts_json").map_err(database_error)?,
        deadline_unix_ms: row.get("deadline_unix_ms").map_err(database_error)?,
        budget_seconds: row.get("budget_seconds").map_err(database_error)?,
        created_unix_ms: row.get("created_unix_ms").map_err(database_error)?,
        updated_unix_ms: row.get("updated_unix_ms").map_err(database_error)?,
    })
}
const DELEGATE_RUN_COLUMNS: &str = "run_id, task_handle, parent_run_id, session_handle, harness, \
     model, scope_json, routing_json, isolation, base_commit, worktree_path, apply_state, access, \
     budget_seconds, group_id, state, report_path, artifacts_json, deadline_unix_ms, \
     created_unix_ms, updated_unix_ms";

impl SqliteRegistryStore {
    pub fn create_delegate_run(&self, run: &DelegateRun) -> Result<(), RegistrySnapshotError> {
        let connection = self.open()?;
        connection
            .execute(
                "INSERT INTO delegate_runs (run_id, task_handle, parent_run_id, session_handle, \
             harness, model, scope_json, routing_json, isolation, base_commit, worktree_path, \
             apply_state, access, budget_seconds, group_id, state, report_path, artifacts_json, \
             deadline_unix_ms, created_unix_ms, updated_unix_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, \
             ?17, ?18, ?19, ?20, ?21)",
                params![
                    run.run_id,
                    run.task_handle,
                    run.parent_run_id,
                    run.session_handle,
                    run.harness,
                    run.model,
                    run.scope_json,
                    run.routing_json,
                    run.isolation,
                    run.base_commit,
                    run.worktree_path,
                    run.apply_state,
                    run.access.as_str(),
                    run.budget_seconds,
                    run.group_id,
                    run.state.as_str(),
                    run.report_path,
                    run.artifacts_json,
                    run.deadline_unix_ms,
                    run.created_unix_ms,
                    run.updated_unix_ms,
                ],
            )
            .map_err(database_error)?;
        Ok(())
    }

    pub fn delegate_run(&self, run_id: &str) -> Result<Option<DelegateRun>, RegistrySnapshotError> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare(&format!(
                "SELECT {DELEGATE_RUN_COLUMNS} FROM delegate_runs WHERE run_id = ?1"
            ))
            .map_err(database_error)?;
        let mut rows = statement.query(params![run_id]).map_err(database_error)?;
        match rows.next().map_err(database_error)? {
            Some(row) => delegate_run_from_row(row).map(Some),
            None => Ok(None),
        }
    }

    pub fn delegate_runs_for_task(
        &self,
        task_handle: &str,
    ) -> Result<Vec<DelegateRun>, RegistrySnapshotError> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare(&format!(
                "SELECT {DELEGATE_RUN_COLUMNS} FROM delegate_runs WHERE task_handle = ?1 \
                 ORDER BY created_unix_ms ASC, run_id ASC"
            ))
            .map_err(database_error)?;
        let mut rows = statement
            .query(params![task_handle])
            .map_err(database_error)?;
        let mut runs = Vec::new();
        while let Some(row) = rows.next().map_err(database_error)? {
            runs.push(delegate_run_from_row(row)?);
        }
        Ok(runs)
    }

    pub fn delegate_runs_for_cockpit(
        &self,
        updated_cutoff_unix_ms: i64,
    ) -> Result<Vec<DelegateRun>, RegistrySnapshotError> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare(&format!(
                "SELECT {DELEGATE_RUN_COLUMNS} FROM delegate_runs \
                 WHERE state IN ('queued', 'running') OR updated_unix_ms >= ?1 \
                 ORDER BY task_handle ASC, created_unix_ms ASC, run_id ASC"
            ))
            .map_err(database_error)?;
        let mut rows = statement
            .query(params![updated_cutoff_unix_ms])
            .map_err(database_error)?;
        let mut runs = Vec::new();
        while let Some(row) = rows.next().map_err(database_error)? {
            runs.push(delegate_run_from_row(row)?);
        }
        Ok(runs)
    }

    pub fn update_delegate_run_state(
        &self,
        run_id: &str,
        state: DelegateRunState,
        artifacts_json: Option<&str>,
        updated_unix_ms: i64,
        deadline_unix_ms: Option<i64>,
    ) -> Result<bool, RegistrySnapshotError> {
        let connection = self.open()?;
        let changed = match (artifacts_json, deadline_unix_ms) {
            (Some(artifacts_json), Some(deadline_unix_ms)) => connection.execute(
                "UPDATE delegate_runs SET state = ?1, updated_unix_ms = ?2, artifacts_json = ?3, \
                 deadline_unix_ms = ?4 WHERE run_id = ?5 AND state IN ('queued', 'running')",
                params![
                    state.as_str(),
                    updated_unix_ms,
                    artifacts_json,
                    deadline_unix_ms,
                    run_id
                ],
            ),
            (Some(artifacts_json), None) => connection.execute(
                "UPDATE delegate_runs SET state = ?1, updated_unix_ms = ?2, artifacts_json = ?3 \
                 WHERE run_id = ?4 AND state IN ('queued', 'running')",
                params![state.as_str(), updated_unix_ms, artifacts_json, run_id],
            ),
            (None, Some(deadline_unix_ms)) => connection.execute(
                "UPDATE delegate_runs SET state = ?1, updated_unix_ms = ?2, deadline_unix_ms = ?3 \
                 WHERE run_id = ?4 AND state IN ('queued', 'running')",
                params![state.as_str(), updated_unix_ms, deadline_unix_ms, run_id],
            ),
            (None, None) => connection.execute(
                "UPDATE delegate_runs SET state = ?1, updated_unix_ms = ?2 \
                 WHERE run_id = ?3 AND state IN ('queued', 'running')",
                params![state.as_str(), updated_unix_ms, run_id],
            ),
        }
        .map_err(database_error)?;
        Ok(changed > 0)
    }

    pub fn update_delegate_run_apply_state(
        &self,
        run_id: &str,
        apply_state: &str,
        artifacts_json: &str,
        updated_unix_ms: i64,
    ) -> Result<bool, RegistrySnapshotError> {
        let connection = self.open()?;
        let changed = connection
            .execute(
                "UPDATE delegate_runs SET apply_state = ?1, artifacts_json = ?2, \
                 updated_unix_ms = ?3 WHERE run_id = ?4 AND state = 'completed'",
                params![apply_state, artifacts_json, updated_unix_ms, run_id],
            )
            .map_err(database_error)?;
        Ok(changed > 0)
    }

    pub fn requeue_delegate_run(
        &self,
        run_id: &str,
        harness: &str,
        model: &str,
        routing_json: &str,
        updated_unix_ms: i64,
    ) -> Result<bool, RegistrySnapshotError> {
        let connection = self.open()?;
        let changed = connection
            .execute(
                "UPDATE delegate_runs SET state = 'queued', harness = ?1, model = ?2, \
                 routing_json = ?3, deadline_unix_ms = NULL, updated_unix_ms = ?4 \
                 WHERE run_id = ?5 AND state = 'running'",
                params![harness, model, routing_json, updated_unix_ms, run_id],
            )
            .map_err(database_error)?;
        Ok(changed > 0)
    }

    pub fn set_delegate_run_base(
        &self,
        run_id: &str,
        base_commit: &str,
        routing_json: &str,
        updated_unix_ms: i64,
    ) -> Result<bool, RegistrySnapshotError> {
        let connection = self.open()?;
        let changed = connection
            .execute(
                "UPDATE delegate_runs SET base_commit = ?1, routing_json = ?2, updated_unix_ms = ?3 \
                 WHERE run_id = ?4",
                params![base_commit, routing_json, updated_unix_ms, run_id],
            )
            .map_err(database_error)?;
        Ok(changed > 0)
    }

    pub fn close_delegate_run_result(
        &self,
        run_id: &str,
        apply_state: &str,
        updated_unix_ms: i64,
    ) -> Result<bool, RegistrySnapshotError> {
        let connection = self.open()?;
        let changed = connection
            .execute(
                "UPDATE delegate_runs SET apply_state = ?1, updated_unix_ms = ?2 \
                 WHERE run_id = ?3 AND state IN ('completed', 'failed', 'cancelled') \
                 AND (apply_state IS NULL OR apply_state IN ('pending', 'conflict'))",
                params![apply_state, updated_unix_ms, run_id],
            )
            .map_err(database_error)?;
        Ok(changed > 0)
    }

    pub fn set_delegate_run_worktree(
        &self,
        run_id: &str,
        base_commit: &str,
        worktree_path: &Path,
        updated_unix_ms: i64,
    ) -> Result<bool, RegistrySnapshotError> {
        let connection = self.open()?;
        let changed = connection
            .execute(
                "UPDATE delegate_runs SET base_commit = ?1, worktree_path = ?2, \
                 updated_unix_ms = ?3 WHERE run_id = ?4",
                params![
                    base_commit,
                    worktree_path.to_string_lossy(),
                    updated_unix_ms,
                    run_id
                ],
            )
            .map_err(database_error)?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::{DelegateAccess, DelegateRun, DelegateRunState, SqliteRegistryStore};
    use rusqlite::Connection;

    fn store() -> SqliteRegistryStore {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        SqliteRegistryStore::new(std::env::temp_dir().join(format!(
            "ajax-delegate-runs-{}-{nonce}.sqlite",
            std::process::id()
        )))
    }

    fn sample_run(run_id: &str, task_handle: &str, created_unix_ms: i64) -> DelegateRun {
        DelegateRun {
            run_id: run_id.to_string(),
            task_handle: task_handle.to_string(),
            parent_run_id: Some("parent-1".to_string()),
            session_handle: format!("session-{run_id}"),
            harness: "acpx".to_string(),
            model: "gpt-5".to_string(),
            scope_json: r#"{"paths":["crates/ajax-core"]}"#.to_string(),
            routing_json: "{}".to_string(),
            isolation: "worktree".to_string(),
            base_commit: Some("abc123".to_string()),
            worktree_path: Some("/tmp/child-worktree".to_string()),
            apply_state: Some("pending".to_string()),
            access: DelegateAccess::ReadOnly,
            group_id: Some("grp-1".to_string()),
            state: DelegateRunState::Queued,
            report_path: Some("/tmp/report.json".to_string()),
            artifacts_json: "{}".to_string(),
            deadline_unix_ms: None,
            budget_seconds: Some(600),
            created_unix_ms,
            updated_unix_ms: created_unix_ms,
        }
    }

    #[test]
    fn create_and_read_round_trips_every_field() {
        let store = store();
        let run = sample_run("run-1", "task-alpha", 100);
        store.create_delegate_run(&run).expect("create");

        let loaded = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(loaded, run);
        assert_eq!(loaded.budget_seconds, Some(600));
        assert_eq!(loaded.group_id.as_deref(), Some("grp-1"));
        assert_eq!(loaded.base_commit.as_deref(), Some("abc123"));
        assert_eq!(loaded.worktree_path.as_deref(), Some("/tmp/child-worktree"));
        assert_eq!(loaded.apply_state.as_deref(), Some("pending"));

        let mut with_none = sample_run("run-2", "task-alpha", 200);
        with_none.parent_run_id = None;
        with_none.report_path = None;
        with_none.group_id = None;
        with_none.base_commit = None;
        with_none.worktree_path = None;
        with_none.apply_state = None;
        store
            .create_delegate_run(&with_none)
            .expect("create optional run");

        let loaded_none = store.delegate_run("run-2").expect("read").expect("present");
        assert_eq!(loaded_none, with_none);
        assert_eq!(loaded_none.parent_run_id, None);
        assert_eq!(loaded_none.report_path, None);
        assert_eq!(loaded_none.group_id, None);
        assert_eq!(loaded_none.base_commit, None);
        assert_eq!(loaded_none.worktree_path, None);
        assert_eq!(loaded_none.apply_state, None);
    }

    #[test]
    fn runs_for_task_filter_and_order() {
        let store = store();
        store
            .create_delegate_run(&sample_run("run-b", "task-alpha", 200))
            .expect("create b");
        store
            .create_delegate_run(&sample_run("run-a", "task-alpha", 100))
            .expect("create a");
        store
            .create_delegate_run(&sample_run("run-c", "task-beta", 150))
            .expect("create c");

        let runs = store.delegate_runs_for_task("task-alpha").expect("query");
        let ids: Vec<&str> = runs.iter().map(|run| run.run_id.as_str()).collect();
        assert_eq!(ids, ["run-a", "run-b"]);
        assert!(runs.iter().all(|run| run.task_handle == "task-alpha"));

        let beta = store.delegate_runs_for_task("task-beta").expect("query");
        assert_eq!(beta.len(), 1);
        assert_eq!(beta[0].run_id, "run-c");
    }

    #[test]
    fn update_state_transitions_and_terminal_guard() {
        let store = store();
        store
            .create_delegate_run(&sample_run("run-1", "task-alpha", 100))
            .expect("create");

        let changed = store
            .update_delegate_run_state("run-1", DelegateRunState::Running, None, 150, Some(9_999))
            .expect("update");
        assert!(changed);
        let running = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(running.state, DelegateRunState::Running);
        assert_eq!(running.updated_unix_ms, 150);
        assert_eq!(running.artifacts_json, "{}");
        assert_eq!(running.deadline_unix_ms, Some(9_999));

        let changed = store
            .update_delegate_run_state(
                "run-1",
                DelegateRunState::Completed,
                Some(r#"{"files":["src/lib.rs"]}"#),
                200,
                None,
            )
            .expect("update");
        assert!(changed);
        let completed = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(completed.state, DelegateRunState::Completed);
        assert_eq!(completed.updated_unix_ms, 200);
        assert_eq!(completed.artifacts_json, r#"{"files":["src/lib.rs"]}"#);

        let changed = store
            .update_delegate_run_state("run-1", DelegateRunState::Failed, None, 300, None)
            .expect("update");
        assert!(!changed);
        let still_completed = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(still_completed.state, DelegateRunState::Completed);
        assert_eq!(still_completed.updated_unix_ms, 200);
    }

    #[test]
    fn update_apply_state_records_outcome_on_completed_runs() {
        let store = store();
        let mut run = sample_run("run-1", "task-alpha", 100);
        run.apply_state = None;
        store.create_delegate_run(&run).expect("create");

        let changed = store
            .update_delegate_run_apply_state(
                "run-1",
                "applied",
                r#"{"prompt":"ping","apply":{"files":["src/lib.rs"]}}"#,
                150,
            )
            .expect("update");
        assert!(!changed);
        let queued = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(queued.apply_state, None);

        store
            .update_delegate_run_state("run-1", DelegateRunState::Completed, None, 200, None)
            .expect("complete");
        let changed = store
            .update_delegate_run_apply_state(
                "run-1",
                "applied",
                r#"{"prompt":"ping","apply":{"files":["src/lib.rs"]}}"#,
                250,
            )
            .expect("update");
        assert!(changed);
        let applied = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(applied.apply_state.as_deref(), Some("applied"));
        assert_eq!(applied.updated_unix_ms, 250);
        assert_eq!(
            applied.artifacts_json,
            r#"{"prompt":"ping","apply":{"files":["src/lib.rs"]}}"#
        );
    }

    #[test]
    fn set_worktree_records_base_commit_and_path() {
        let store = store();
        let mut run = sample_run("run-1", "task-alpha", 100);
        run.base_commit = None;
        run.worktree_path = None;
        store.create_delegate_run(&run).expect("create");

        let changed = store
            .set_delegate_run_worktree(
                "run-1",
                "0d5e1f",
                std::path::Path::new("/tmp/swarm__delegate-run-1"),
                175,
            )
            .expect("set worktree");
        assert!(changed);

        let loaded = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(loaded.base_commit.as_deref(), Some("0d5e1f"));
        assert_eq!(
            loaded.worktree_path.as_deref(),
            Some("/tmp/swarm__delegate-run-1")
        );
        assert_eq!(loaded.updated_unix_ms, 175);
    }

    #[test]
    fn legacy_row_without_access_columns_defaults_write_and_no_deadline() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ajax-delegate-runs-legacy-{}-{nonce}.sqlite",
            std::process::id()
        ));
        {
            let connection = Connection::open(&path).expect("open");
            connection
                .execute_batch(
                    r#"
                    CREATE TABLE delegate_runs (
                        run_id TEXT PRIMARY KEY NOT NULL,
                        task_handle TEXT NOT NULL,
                        parent_run_id TEXT,
                        session_handle TEXT NOT NULL,
                        harness TEXT NOT NULL,
                        model TEXT NOT NULL,
                        scope_json TEXT NOT NULL DEFAULT '[]',
                        routing_json TEXT NOT NULL DEFAULT '{}',
                        isolation TEXT NOT NULL DEFAULT 'shared',
                        state TEXT NOT NULL,
                        report_path TEXT,
                        artifacts_json TEXT NOT NULL DEFAULT '{}',
                        created_unix_ms INTEGER NOT NULL,
                        updated_unix_ms INTEGER NOT NULL
                    );
                    INSERT INTO delegate_runs (
                        run_id, task_handle, parent_run_id, session_handle, harness, model,
                        scope_json, routing_json, isolation, state, report_path, artifacts_json,
                        created_unix_ms, updated_unix_ms
                    ) VALUES (
                        'legacy-1', 'task-a', NULL, 'task-a~legacy-1', 'cursor', 'auto',
                        '[]', '{}', 'shared', 'queued', NULL, '{}', 1, 1
                    );
                    "#,
                )
                .expect("seed legacy");
        }
        let store = SqliteRegistryStore::new(path.clone());
        let loaded = store
            .delegate_run("legacy-1")
            .expect("read")
            .expect("present");
        assert_eq!(loaded.access, DelegateAccess::Write);
        assert_eq!(loaded.deadline_unix_ms, None);
        assert_eq!(loaded.budget_seconds, None);
        assert_eq!(loaded.group_id, None);
        assert_eq!(loaded.base_commit, None);
        assert_eq!(loaded.worktree_path, None);
        assert_eq!(loaded.apply_state, None);
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn legacy_schema_with_removed_columns_accepts_store_inserts() {
        use super::super::delegate_groups::{DelegateGroup, DelegateGroupState};

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ajax-delegate-legacy-full-{}-{nanos}.sqlite",
            std::process::id()
        ));
        {
            let connection = Connection::open(&path).expect("open");
            connection
                .execute_batch(
                    r#"
                    CREATE TABLE delegate_runs (
                        run_id TEXT PRIMARY KEY NOT NULL,
                        task_handle TEXT NOT NULL,
                        parent_run_id TEXT,
                        session_handle TEXT NOT NULL,
                        harness TEXT NOT NULL,
                        model TEXT NOT NULL,
                        scope_json TEXT NOT NULL DEFAULT '[]',
                        routing_json TEXT NOT NULL DEFAULT '{}',
                        isolation TEXT NOT NULL DEFAULT 'shared',
                        state TEXT NOT NULL,
                        report_path TEXT,
                        artifacts_json TEXT NOT NULL DEFAULT '{}',
                        created_unix_ms INTEGER NOT NULL,
                        updated_unix_ms INTEGER NOT NULL,
                        access TEXT NOT NULL DEFAULT 'write',
                        deadline_unix_ms INTEGER,
                        budget_seconds INTEGER,
                        resources_json TEXT NOT NULL DEFAULT '[]',
                        group_id TEXT,
                        node_key TEXT,
                        depends_on_json TEXT NOT NULL DEFAULT '[]',
                        base_commit TEXT,
                        worktree_path TEXT,
                        apply_state TEXT
                    );
                    CREATE TABLE delegate_groups (
                        group_id TEXT PRIMARY KEY NOT NULL,
                        task_handle TEXT NOT NULL,
                        title TEXT NOT NULL DEFAULT '',
                        state TEXT NOT NULL,
                        deadline_unix_ms INTEGER,
                        max_attempts INTEGER NOT NULL DEFAULT 3,
                        approval TEXT NOT NULL DEFAULT 'none',
                        created_unix_ms INTEGER NOT NULL,
                        updated_unix_ms INTEGER NOT NULL
                    );
                    "#,
                )
                .expect("seed legacy schema");
        }
        let store = SqliteRegistryStore::new(path.clone());
        let run = sample_run("legacy-run", "task-a", 50);
        store.create_delegate_run(&run).expect("create run");
        let group = DelegateGroup {
            group_id: "legacy-grp".to_string(),
            task_handle: "task-a".to_string(),
            title: "legacy".to_string(),
            state: DelegateGroupState::Open,
            created_unix_ms: 50,
            updated_unix_ms: 50,
        };
        store.create_delegate_group(&group).expect("create group");
        assert_eq!(
            store
                .delegate_run("legacy-run")
                .expect("read")
                .expect("run"),
            run
        );
        assert_eq!(
            store
                .delegate_group("legacy-grp")
                .expect("read")
                .expect("group"),
            group
        );
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn missing_run_returns_none() {
        let store = store();
        let loaded = store.delegate_run("nope").expect("read");
        assert!(loaded.is_none());
    }

    #[test]
    fn requeue_moves_running_to_queued_with_new_route_and_null_deadline() {
        let store = store();
        let mut running = sample_run("run-1", "task-alpha", 100);
        running.state = DelegateRunState::Running;
        running.deadline_unix_ms = Some(9_999);
        store.create_delegate_run(&running).expect("create running");
        let changed = store
            .requeue_delegate_run("run-1", "codex", "gpt-6", r#"{"source":"requeue"}"#, 300)
            .expect("requeue");
        assert!(changed);
        let queued = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(queued.state, DelegateRunState::Queued);
        assert_eq!(queued.harness, "codex");
        assert_eq!(queued.model, "gpt-6");
        assert_eq!(queued.routing_json, r#"{"source":"requeue"}"#);
        assert_eq!(queued.deadline_unix_ms, None);
        assert_eq!(queued.updated_unix_ms, 300);

        let mut cancelled = sample_run("run-2", "task-alpha", 100);
        cancelled.state = DelegateRunState::Cancelled;
        store
            .create_delegate_run(&cancelled)
            .expect("create cancelled");
        assert!(!store
            .requeue_delegate_run("run-2", "codex", "gpt-6", "{}", 400)
            .expect("requeue cancelled"));
        let still_cancelled = store.delegate_run("run-2").expect("read").expect("present");
        assert_eq!(still_cancelled.state, DelegateRunState::Cancelled);
        assert_eq!(still_cancelled.harness, "acpx");
    }

    #[test]
    fn set_delegate_run_base_leaves_worktree_path_alone() {
        let store = store();
        let mut run = sample_run("run-1", "task-alpha", 100);
        run.base_commit = None;
        run.worktree_path = None;
        store.create_delegate_run(&run).expect("create");
        assert!(store
            .set_delegate_run_base("run-1", "def456", r#"{"source":"shared"}"#, 175)
            .expect("set base"));
        let loaded = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(loaded.base_commit.as_deref(), Some("def456"));
        assert_eq!(loaded.routing_json, r#"{"source":"shared"}"#);
        assert_eq!(loaded.worktree_path, None);
        assert_eq!(loaded.updated_unix_ms, 175);
    }

    #[test]
    fn close_delegate_run_result_works_on_failed_and_refuses_applied() {
        let store = store();
        let mut failed = sample_run("run-1", "task-alpha", 100);
        failed.state = DelegateRunState::Failed;
        failed.apply_state = None;
        store.create_delegate_run(&failed).expect("create failed");
        assert!(store
            .close_delegate_run_result("run-1", "conflict", 300)
            .expect("close failed"));
        let closed = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(closed.apply_state.as_deref(), Some("conflict"));
        assert_eq!(closed.updated_unix_ms, 300);

        let mut applied = sample_run("run-2", "task-alpha", 100);
        applied.state = DelegateRunState::Completed;
        applied.apply_state = Some("applied".to_string());
        store.create_delegate_run(&applied).expect("create applied");
        assert!(!store
            .close_delegate_run_result("run-2", "conflict", 400)
            .expect("close applied"));
        let still_applied = store.delegate_run("run-2").expect("read").expect("present");
        assert_eq!(still_applied.apply_state.as_deref(), Some("applied"));
    }

    #[test]
    fn cockpit_query_keeps_active_and_recent_terminal_only() {
        let store = store();
        let cutoff = 1_000;
        let mut active = sample_run("run-active", "task-alpha", 100);
        active.state = DelegateRunState::Running;
        active.updated_unix_ms = 50;
        store.create_delegate_run(&active).expect("create active");

        let mut queued = sample_run("run-queued", "task-alpha", 200);
        queued.state = DelegateRunState::Queued;
        queued.updated_unix_ms = 75;
        store.create_delegate_run(&queued).expect("create queued");

        let mut recent = sample_run("run-recent", "task-beta", 300);
        recent.state = DelegateRunState::Completed;
        recent.updated_unix_ms = 1_500;
        store.create_delegate_run(&recent).expect("create recent");

        let mut stale = sample_run("run-stale", "task-beta", 400);
        stale.state = DelegateRunState::Failed;
        stale.updated_unix_ms = 999;
        store.create_delegate_run(&stale).expect("create stale");

        let runs = store
            .delegate_runs_for_cockpit(cutoff)
            .expect("cockpit query");
        let ids: Vec<&str> = runs.iter().map(|run| run.run_id.as_str()).collect();
        assert_eq!(ids, ["run-active", "run-queued", "run-recent"]);
    }
}

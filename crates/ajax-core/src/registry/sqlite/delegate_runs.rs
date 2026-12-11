use rusqlite::{params, Row};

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
    pub state: DelegateRunState,
    pub report_path: Option<String>,
    pub artifacts_json: String,
    pub created_unix_ms: i64,
    pub updated_unix_ms: i64,
}

fn delegate_run_from_row(row: &Row<'_>) -> Result<DelegateRun, RegistrySnapshotError> {
    let state_text: String = row.get("state").map_err(database_error)?;
    let state = DelegateRunState::parse(&state_text).ok_or_else(|| {
        RegistrySnapshotError::Decode(format!("unknown delegate run state: {state_text}"))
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
        state,
        report_path: row.get("report_path").map_err(database_error)?,
        artifacts_json: row.get("artifacts_json").map_err(database_error)?,
        created_unix_ms: row.get("created_unix_ms").map_err(database_error)?,
        updated_unix_ms: row.get("updated_unix_ms").map_err(database_error)?,
    })
}

const DELEGATE_RUN_COLUMNS: &str = "run_id, task_handle, parent_run_id, session_handle, harness, \
     model, scope_json, routing_json, isolation, state, report_path, artifacts_json, \
     created_unix_ms, updated_unix_ms";

impl SqliteRegistryStore {
    pub fn create_delegate_run(&self, run: &DelegateRun) -> Result<(), RegistrySnapshotError> {
        let connection = self.open()?;
        connection
            .execute(
                "INSERT INTO delegate_runs (run_id, task_handle, parent_run_id, session_handle, \
             harness, model, scope_json, routing_json, isolation, state, report_path, \
             artifacts_json, created_unix_ms, updated_unix_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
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
                    run.state.as_str(),
                    run.report_path,
                    run.artifacts_json,
                    run.created_unix_ms,
                    run.updated_unix_ms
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

    pub fn delegate_session_handles(&self) -> Result<Vec<(String, String)>, RegistrySnapshotError> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare("SELECT task_handle, session_handle FROM delegate_runs")
            .map_err(database_error)?;
        let mut rows = statement.query([]).map_err(database_error)?;
        let mut handles = Vec::new();
        while let Some(row) = rows.next().map_err(database_error)? {
            handles.push((
                row.get::<_, String>(0).map_err(database_error)?,
                row.get::<_, String>(1).map_err(database_error)?,
            ));
        }
        Ok(handles)
    }

    pub fn update_delegate_run_state(
        &self,
        run_id: &str,
        state: DelegateRunState,
        artifacts_json: Option<&str>,
        updated_unix_ms: i64,
    ) -> Result<bool, RegistrySnapshotError> {
        let connection = self.open()?;
        let changed = match artifacts_json {
            Some(artifacts_json) => connection.execute(
                "UPDATE delegate_runs SET state = ?1, updated_unix_ms = ?2, artifacts_json = ?3 \
                 WHERE run_id = ?4 AND state IN ('queued', 'running')",
                params![state.as_str(), updated_unix_ms, artifacts_json, run_id],
            ),
            None => connection.execute(
                "UPDATE delegate_runs SET state = ?1, updated_unix_ms = ?2 \
                 WHERE run_id = ?3 AND state IN ('queued', 'running')",
                params![state.as_str(), updated_unix_ms, run_id],
            ),
        }
        .map_err(database_error)?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::{DelegateRun, DelegateRunState, SqliteRegistryStore};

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
            state: DelegateRunState::Queued,
            report_path: Some("/tmp/report.json".to_string()),
            artifacts_json: "{}".to_string(),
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

        let mut with_none = sample_run("run-2", "task-alpha", 200);
        with_none.parent_run_id = None;
        with_none.report_path = None;
        store
            .create_delegate_run(&with_none)
            .expect("create optional run");

        let loaded_none = store.delegate_run("run-2").expect("read").expect("present");
        assert_eq!(loaded_none, with_none);
        assert_eq!(loaded_none.parent_run_id, None);
        assert_eq!(loaded_none.report_path, None);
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
            .update_delegate_run_state("run-1", DelegateRunState::Running, None, 150)
            .expect("update");
        assert!(changed);
        let running = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(running.state, DelegateRunState::Running);
        assert_eq!(running.updated_unix_ms, 150);
        assert_eq!(running.artifacts_json, "{}");

        let changed = store
            .update_delegate_run_state(
                "run-1",
                DelegateRunState::Completed,
                Some(r#"{"files":["src/lib.rs"]}"#),
                200,
            )
            .expect("update");
        assert!(changed);
        let completed = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(completed.state, DelegateRunState::Completed);
        assert_eq!(completed.updated_unix_ms, 200);
        assert_eq!(completed.artifacts_json, r#"{"files":["src/lib.rs"]}"#);

        let changed = store
            .update_delegate_run_state("run-1", DelegateRunState::Failed, None, 300)
            .expect("update");
        assert!(!changed);
        let still_completed = store.delegate_run("run-1").expect("read").expect("present");
        assert_eq!(still_completed.state, DelegateRunState::Completed);
        assert_eq!(still_completed.updated_unix_ms, 200);
    }

    #[test]
    fn session_handles_pairs() {
        let store = store();
        store
            .create_delegate_run(&sample_run("run-1", "task-alpha", 100))
            .expect("create");
        store
            .create_delegate_run(&sample_run("run-2", "task-beta", 200))
            .expect("create");

        let mut handles = store.delegate_session_handles().expect("query");
        handles.sort();
        assert_eq!(
            handles,
            vec![
                ("task-alpha".to_string(), "session-run-1".to_string()),
                ("task-beta".to_string(), "session-run-2".to_string()),
            ]
        );
    }

    #[test]
    fn missing_run_returns_none() {
        let store = store();
        let loaded = store.delegate_run("nope").expect("read");
        assert!(loaded.is_none());
    }
}

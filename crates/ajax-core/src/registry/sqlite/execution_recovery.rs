use std::collections::HashMap;

use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};

use super::execution_store::parse_state;
use super::{database_error, NewRun, SqliteRegistryStore};
use crate::execution::{
    ExecutionState, Operation, ReplayPolicy, UnfinishedCheckpoint, CHECKPOINT_SCHEMA_VERSION,
};
use crate::registry::RegistrySnapshotError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    pub run_id: String,
    pub task_id: String,
    pub harness: String,
    pub model: String,
    pub native_session_id: Option<String>,
    pub capabilities_json: String,
    pub child: Option<(i64, i64)>,
    pub owner_boot_id: Option<String>,
    pub schema_version: u32,
    pub next_event_seq: u64,
    pub unreadable_history_rows: u64,
    pub child_started: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnfinishedExecution {
    pub task_exec_id: String,
    pub run_id: String,
    pub parent_id: Option<String>,
    pub kind: String,
    pub state: ExecutionState,
    pub cancel_requested: bool,
    pub prompt: Option<(String, String)>,
    pub checkpoint: Option<UnfinishedCheckpoint>,
    pub checkpoint_intent_json: Option<String>,
    pub external_operation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnerClaim {
    Acquired { previous: Option<(String, i64)> },
    HeldBy { boot_id: String, pid: i64 },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPrompt {
    pub idempotency_key: String,
    pub task_exec_id: String,
    pub content_json: String,
    pub state: ExecutionState,
}

pub(super) fn delete_runs_for_task_in(
    transaction: &Transaction<'_>,
    task_id: &str,
) -> Result<u64, RegistrySnapshotError> {
    transaction
        .execute(
            "DELETE FROM execution_checkpoints WHERE task_exec_id IN ( \
             SELECT task_exec_id FROM execution_tasks WHERE run_id IN ( \
             SELECT run_id FROM agent_runs WHERE task_id = ?1))",
            [task_id],
        )
        .map_err(database_error)?;
    for table in ["prompt_submissions", "execution_events", "execution_tasks"] {
        transaction.execute(
            &format!("DELETE FROM {table} WHERE run_id IN (SELECT run_id FROM agent_runs WHERE task_id = ?1)"),
            [task_id],
        ).map_err(database_error)?;
    }
    let deleted = transaction
        .execute("DELETE FROM agent_runs WHERE task_id = ?1", [task_id])
        .map_err(database_error)?;
    Ok(deleted as u64)
}

fn row_u64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value = row.get::<_, i64>(index)?;
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
}

fn run_record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRecord> {
    Ok(RunRecord {
        run_id: row.get(0)?,
        task_id: row.get(1)?,
        harness: row.get(2)?,
        model: row.get(3)?,
        native_session_id: row.get(4)?,
        capabilities_json: row.get(5)?,
        child: row.get::<_, Option<i64>>(6)?.zip(row.get(7)?),
        owner_boot_id: row.get(8)?,
        schema_version: row.get(9)?,
        next_event_seq: row_u64(row, 10)?,
        unreadable_history_rows: row_u64(row, 11)?,
        child_started: row.get(12)?,
    })
}

const RUN_COLUMNS: &str = "SELECT run_id, task_id, harness, model, native_session_id, \
     capabilities_json, child_pid, child_pgid, owner_boot_id, schema_version, next_event_seq, \
     unreadable_history_rows, child_started FROM agent_runs";

impl SqliteRegistryStore {
    pub fn list_run_task_ids(&self) -> Result<Vec<String>, RegistrySnapshotError> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare("SELECT DISTINCT task_id FROM agent_runs ORDER BY task_id")
            .map_err(database_error)?;
        let rows = statement
            .query_map([], |row| row.get(0))
            .map_err(database_error)?;
        rows.map(|row| row.map_err(database_error)).collect()
    }
    pub fn prompts_for_run(&self, run_id: &str) -> Result<Vec<RunPrompt>, RegistrySnapshotError> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare(
                "SELECT p.idempotency_key, p.task_exec_id, p.content_json, t.state \
             FROM prompt_submissions p \
             JOIN execution_tasks t ON t.task_exec_id = p.task_exec_id AND t.run_id = p.run_id \
             WHERE p.run_id = ?1 ORDER BY p.submission_id",
            )
            .map_err(database_error)?;
        let mut rows = statement.query([run_id]).map_err(database_error)?;
        let mut prompts = Vec::new();
        while let Some(row) = rows.next().map_err(database_error)? {
            prompts.push(RunPrompt {
                idempotency_key: row.get(0).map_err(database_error)?,
                task_exec_id: row.get(1).map_err(database_error)?,
                content_json: row.get(2).map_err(database_error)?,
                state: parse_state(&row.get::<_, String>(3).map_err(database_error)?)?,
            });
        }
        Ok(prompts)
    }

    pub fn latest_run_for_task(
        &self,
        task_id: &str,
    ) -> Result<Option<RunRecord>, RegistrySnapshotError> {
        let connection = self.open()?;
        let sql = format!("{RUN_COLUMNS} WHERE task_id = ?1 ORDER BY rowid DESC LIMIT 1");
        connection
            .query_row(&sql, [task_id], run_record_from_row)
            .optional()
            .map_err(database_error)
    }

    pub fn latest_chat_messages(
        &self,
        handles: &[String],
    ) -> Result<HashMap<String, (String, String)>, RegistrySnapshotError> {
        if handles.is_empty() {
            return Ok(HashMap::new());
        }
        let connection = self.open()?;
        let mut statement = connection
            .prepare(
                "SELECT json_extract(payload_json, '$.role'), json_extract(payload_json, '$.text') \
                 FROM execution_events \
                 WHERE run_id = (SELECT run_id FROM agent_runs WHERE task_id = ?1 ORDER BY rowid DESC LIMIT 1) \
                 AND json_valid(payload_json) \
                 AND json_extract(payload_json, '$.type') = 'message' \
                 AND json_extract(payload_json, '$.role') IN ('user', 'assistant', 'agent') \
                 AND trim(json_extract(payload_json, '$.text')) <> '' \
                 ORDER BY seq DESC LIMIT 1",
            )
            .map_err(database_error)?;
        let mut messages = HashMap::new();
        for handle in handles {
            let row: Option<(String, String)> = statement
                .query_row([handle], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
                .map_err(database_error)?;
            if let Some(message) = row {
                messages.insert(handle.clone(), message);
            }
        }
        Ok(messages)
    }

    pub fn runs_with_children(&self) -> Result<Vec<RunRecord>, RegistrySnapshotError> {
        let connection = self.open()?;
        let sql = format!("{RUN_COLUMNS} WHERE child_pid IS NOT NULL ORDER BY rowid");
        let mut statement = connection.prepare(&sql).map_err(database_error)?;
        let rows = statement
            .query_map([], run_record_from_row)
            .map_err(database_error)?;
        rows.map(|row| row.map_err(database_error)).collect()
    }

    pub fn create_run_with_history(
        &self,
        run: &NewRun,
        native_session_id: Option<&str>,
        first_seq: u64,
        events: &[String],
        unreadable_history_rows: u64,
    ) -> Result<(), RegistrySnapshotError> {
        let first_seq = i64::try_from(first_seq)
            .ok()
            .filter(|seq| *seq >= 1)
            .ok_or_else(|| RegistrySnapshotError::Encode("invalid first event sequence".into()))?;
        let next_seq = i64::try_from(events.len())
            .ok()
            .and_then(|len| first_seq.checked_add(len))
            .ok_or_else(|| RegistrySnapshotError::Encode("event sequence overflow".into()))?;
        let unreadable_history_rows = i64::try_from(unreadable_history_rows).unwrap_or(i64::MAX);
        let mut connection = self.open()?;
        let transaction = connection.transaction().map_err(database_error)?;
        transaction
            .execute(
                "INSERT INTO agent_runs (run_id, task_id, harness, model, native_session_id, \
             schema_version, next_event_seq, created_unix_ms, unreadable_history_rows) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    run.run_id,
                    run.task_id,
                    run.harness,
                    run.model,
                    native_session_id,
                    CHECKPOINT_SCHEMA_VERSION,
                    next_seq,
                    run.created_unix_ms,
                    unreadable_history_rows
                ],
            )
            .map_err(database_error)?;
        for (seq, payload) in (first_seq..next_seq).zip(events) {
            transaction
                .execute(
                    "INSERT INTO execution_events (run_id, seq, payload_json) VALUES (?1, ?2, ?3)",
                    params![run.run_id, seq, payload],
                )
                .map_err(database_error)?;
        }
        transaction.commit().map_err(database_error)
    }

    pub fn unfinished_executions(&self) -> Result<Vec<UnfinishedExecution>, RegistrySnapshotError> {
        let connection = self.open()?;
        let mut statement = connection.prepare(
            "SELECT t.task_exec_id, t.run_id, t.parent_id, t.kind, t.state, t.cancel_requested, \
             p.idempotency_key, p.content_json, c.operation, c.replay_policy, c.schema_version, \
             c.result_json IS NOT NULL, c.intent_json, c.external_operation_id \
             FROM execution_tasks t \
             LEFT JOIN prompt_submissions p ON p.submission_id = ( \
                 SELECT MIN(submission_id) FROM prompt_submissions \
                 WHERE task_exec_id = t.task_exec_id AND run_id = t.run_id) \
             LEFT JOIN execution_checkpoints c ON c.task_exec_id = t.task_exec_id \
                 AND c.version = (SELECT MAX(version) FROM execution_checkpoints \
                                  WHERE task_exec_id = t.task_exec_id) \
             WHERE t.state NOT IN ('completed', 'failed', 'cancelled') \
             ORDER BY t.run_id, p.submission_id IS NULL, p.submission_id, t.rowid",
        ).map_err(database_error)?;
        let mut rows = statement.query([]).map_err(database_error)?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next().map_err(database_error)? {
            let checkpoint = match row.get::<_, Option<String>>(8).map_err(database_error)? {
                Some(operation) => Some(UnfinishedCheckpoint {
                    operation: Operation::parse(&operation),
                    policy: ReplayPolicy::parse(&row.get::<_, String>(9).map_err(database_error)?),
                    schema_version: row.get(10).map_err(database_error)?,
                    has_result: row.get(11).map_err(database_error)?,
                }),
                None => None,
            };
            tasks.push(UnfinishedExecution {
                task_exec_id: row.get(0).map_err(database_error)?,
                run_id: row.get(1).map_err(database_error)?,
                parent_id: row.get(2).map_err(database_error)?,
                kind: row.get(3).map_err(database_error)?,
                state: parse_state(&row.get::<_, String>(4).map_err(database_error)?)?,
                cancel_requested: row.get(5).map_err(database_error)?,
                prompt: row
                    .get::<_, Option<String>>(6)
                    .map_err(database_error)?
                    .zip(row.get(7).map_err(database_error)?),
                checkpoint,
                checkpoint_intent_json: row.get(12).map_err(database_error)?,
                external_operation_id: row.get(13).map_err(database_error)?,
            });
        }
        Ok(tasks)
    }

    pub fn prune_execution_events(
        &self,
        run_id: &str,
        keep_last: u64,
    ) -> Result<u64, RegistrySnapshotError> {
        let connection = self.open()?;
        let keep_last = i64::try_from(keep_last).unwrap_or(i64::MAX);
        connection.execute(
            "DELETE FROM execution_events WHERE run_id = ?1 AND seq IN ( \
             SELECT seq FROM execution_events WHERE run_id = ?1 ORDER BY seq DESC LIMIT -1 OFFSET ?2)",
            params![run_id, keep_last],
        ).map(|count| count as u64).map_err(database_error)
    }

    pub fn delete_runs_for_task(&self, task_id: &str) -> Result<u64, RegistrySnapshotError> {
        let mut connection = self.open()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let deleted = delete_runs_for_task_in(&transaction, task_id)?;
        transaction.commit().map_err(database_error)?;
        Ok(deleted)
    }

    pub fn claim_execution_owner(
        &self,
        boot_id: &str,
        pid: i64,
        now_unix_ms: i64,
        stale_after_ms: i64,
    ) -> Result<OwnerClaim, RegistrySnapshotError> {
        let mut connection = self.open()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let owner: Option<(String, i64, i64)> = transaction
            .query_row(
                "SELECT boot_id, pid, heartbeat_unix_ms FROM execution_owner WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(database_error)?;
        let mut previous = None;
        if let Some((old_boot, old_pid, heartbeat)) = owner {
            if old_boot == boot_id {
                transaction
                    .execute(
                        "UPDATE execution_owner SET heartbeat_unix_ms = ?1 WHERE id = 1",
                        [now_unix_ms],
                    )
                    .map_err(database_error)?;
                transaction.commit().map_err(database_error)?;
                return Ok(OwnerClaim::Acquired { previous: None });
            }
            if i128::from(heartbeat) >= i128::from(now_unix_ms) - i128::from(stale_after_ms) {
                return Ok(OwnerClaim::HeldBy {
                    boot_id: old_boot,
                    pid: old_pid,
                });
            }
            previous = Some((old_boot, old_pid));
        }
        transaction.execute(
            "INSERT INTO execution_owner (id, boot_id, pid, heartbeat_unix_ms) VALUES (1, ?1, ?2, ?3) \
             ON CONFLICT(id) DO UPDATE SET boot_id = excluded.boot_id, pid = excluded.pid, \
             heartbeat_unix_ms = excluded.heartbeat_unix_ms",
            params![boot_id, pid, now_unix_ms],
        ).map_err(database_error)?;
        transaction.commit().map_err(database_error)?;
        Ok(OwnerClaim::Acquired { previous })
    }

    pub fn heartbeat_execution_owner(
        &self,
        boot_id: &str,
        now_unix_ms: i64,
    ) -> Result<bool, RegistrySnapshotError> {
        let connection = self.open()?;
        connection
            .execute(
                "UPDATE execution_owner SET heartbeat_unix_ms = ?2 WHERE id = 1 AND boot_id = ?1",
                params![boot_id, now_unix_ms],
            )
            .map(|count| count != 0)
            .map_err(database_error)
    }

    pub fn release_execution_owner(&self, boot_id: &str) -> Result<(), RegistrySnapshotError> {
        let connection = self.open()?;
        connection
            .execute(
                "DELETE FROM execution_owner WHERE id = 1 AND boot_id = ?1",
                [boot_id],
            )
            .map_err(database_error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::ExecutionCommit;
    use super::*;

    fn scratch_store(label: &str) -> SqliteRegistryStore {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/execution-recovery-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{label}-{}.sqlite", std::process::id()));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
        SqliteRegistryStore::new(path)
    }

    fn add_run(store: &SqliteRegistryStore, run_id: &str, task_id: &str, events: Vec<String>) {
        store
            .create_run(&NewRun {
                run_id: run_id.into(),
                task_id: task_id.into(),
                harness: "codex".into(),
                model: "model".into(),
                created_unix_ms: 1234,
            })
            .unwrap();
        store
            .commit_execution(&ExecutionCommit {
                run_id: run_id.into(),
                events,
                ..Default::default()
            })
            .unwrap();
    }

    fn message(role: &str, text: &str) -> String {
        format!("{{\"type\":\"message\",\"role\":\"{role}\",\"text\":\"{text}\"}}")
    }

    #[test]
    fn latest_chat_messages_returns_newest_assistant_message() {
        let store = scratch_store("latest-assistant");
        add_run(
            &store,
            "run-1",
            "task-a",
            vec![message("user", "hello"), message("assistant", "answer")],
        );
        let messages = store.latest_chat_messages(&["task-a".into()]).unwrap();
        assert_eq!(
            messages
                .get("task-a")
                .map(|(role, text)| (role.as_str(), text.as_str())),
            Some(("assistant", "answer"))
        );
    }

    #[test]
    fn latest_chat_messages_returns_user_message_after_reply() {
        let store = scratch_store("latest-user-after-reply");
        add_run(
            &store,
            "run-1",
            "task-a",
            vec![message("assistant", "answer"), message("user", "follow-up")],
        );
        let messages = store.latest_chat_messages(&["task-a".into()]).unwrap();
        assert_eq!(
            messages
                .get("task-a")
                .map(|(role, text)| (role.as_str(), text.as_str())),
            Some(("user", "follow-up"))
        );
    }

    #[test]
    fn latest_chat_messages_skips_trailing_note_and_tool_call() {
        let store = scratch_store("latest-skips-non-messages");
        add_run(
            &store,
            "run-1",
            "task-a",
            vec![
                message("assistant", "answer"),
                message("note", "MCP servers need attention"),
                r#"{"type":"tool_call","name":"read"}"#.into(),
                message("assistant", "   "),
            ],
        );
        let messages = store.latest_chat_messages(&["task-a".into()]).unwrap();
        assert_eq!(
            messages
                .get("task-a")
                .map(|(role, text)| (role.as_str(), text.as_str())),
            Some(("assistant", "answer"))
        );
    }

    #[test]
    fn latest_chat_messages_omits_handles_without_run_or_message() {
        let store = scratch_store("latest-missing-handles");
        add_run(
            &store,
            "run-1",
            "task-a",
            vec![r#"{"type":"note","text":"working"}"#.into()],
        );
        let messages = store
            .latest_chat_messages(&["task-a".into(), "no-run".into()])
            .unwrap();
        assert!(messages.is_empty());
        assert!(store.latest_chat_messages(&[]).unwrap().is_empty());
    }

    #[test]
    fn latest_chat_messages_ignores_older_run() {
        let store = scratch_store("latest-older-run-ignored");
        add_run(
            &store,
            "run-old",
            "task-a",
            vec![message("assistant", "old")],
        );
        add_run(&store, "run-new", "task-a", vec![message("user", "new")]);
        let messages = store.latest_chat_messages(&["task-a".into()]).unwrap();
        assert_eq!(
            messages
                .get("task-a")
                .map(|(role, text)| (role.as_str(), text.as_str())),
            Some(("user", "new"))
        );
    }
}

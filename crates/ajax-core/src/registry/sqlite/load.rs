use std::collections::BTreeMap;

use rusqlite::{types::FromSql, Connection, Params, Row};

use super::super::{RegistryEvent, RegistrySnapshotError};
use crate::ghost_task::is_registry_ghost_task;
use crate::models::{AgentAttempt, StepReceipt, Task, TaskId};

use super::enums::*;
use super::row_codec::*;

type Snapshot<T> = Result<T, RegistrySnapshotError>;

pub(crate) fn load_tasks(connection: &Connection) -> Result<Vec<Task>, RegistrySnapshotError> {
    load_matching_tasks(connection, None)
}

pub(crate) fn load_task(connection: &Connection, task_id: &str) -> Snapshot<Option<Task>> {
    Ok(load_matching_tasks(connection, Some(task_id))?.pop())
}

fn text(row: &Row<'_>, index: usize) -> Snapshot<String> {
    number(row, index)
}

fn number<T: FromSql>(row: &Row<'_>, index: usize) -> Snapshot<T> {
    row.get(index).map_err(database_error)
}

fn query_rows<T, P: Params>(
    connection: &Connection,
    sql: &str,
    params: P,
    mut decode: impl FnMut(&Row<'_>) -> Snapshot<T>,
) -> Snapshot<Vec<T>> {
    let mut statement = connection.prepare(sql).map_err(database_error)?;
    let mut rows = statement.query(params).map_err(database_error)?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().map_err(database_error)? {
        items.push(decode(row)?);
    }
    Ok(items)
}

fn task_indexes_by_id(tasks: &[Task]) -> BTreeMap<TaskId, usize> {
    tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.id.clone(), index))
        .collect()
}

fn apply_task_rows<T>(
    connection: &Connection,
    tasks: &mut [Task],
    sql: &str,
    decode: impl FnMut(&Row<'_>) -> Snapshot<(TaskId, T)>,
    mut apply: impl FnMut(&mut Task, T) -> Snapshot<()>,
) -> Snapshot<()> {
    let task_indexes = task_indexes_by_id(tasks);
    for (task_id, value) in query_rows(connection, sql, [], decode)? {
        if let Some(index) = task_indexes.get(&task_id).copied() {
            apply(&mut tasks[index], value)?;
        }
    }
    Ok(())
}

fn load_matching_tasks(connection: &Connection, task_id: Option<&str>) -> Snapshot<Vec<Task>> {
    let mut tasks = query_rows(
        connection,
        "SELECT t.task_id, t.repo, t.handle, t.title, t.branch, t.base_branch, \
             t.worktree_path, t.tmux_session, t.task_window, t.selected_agent, \
             w.lifecycle_status, w.agent_status, w.created_at_unix_seconds, \
             w.created_at_subsec_nanos, w.last_activity_at_unix_seconds, \
             w.last_activity_at_subsec_nanos, l.live_status_kind, l.live_status_summary, \
             l.live_status_observed_at_unix_seconds, l.live_status_observed_at_subsec_nanos, \
             g.git_worktree_exists, g.git_branch_exists, g.git_current_branch, g.git_dirty, \
             g.git_ahead, g.git_behind, g.git_merged, g.git_untracked_files, \
             g.git_unpushed_commits, g.git_conflicted, g.git_last_commit, tm.tmux_exists, \
             tm.tmux_session_name, wt.task_window_exists, wt.task_window_name, \
             wt.task_window_current_path, wt.task_window_points_at_expected_path, \
             r.runtime_health, r.runtime_observed_at_unix_seconds, \
             r.runtime_observed_at_subsec_nanos, r.runtime_observation_source, \
             r.runtime_observation_error, w.attention_acknowledged_at_unix_seconds, \
             w.attention_acknowledged_at_subsec_nanos \
             FROM registry_tasks t \
             LEFT JOIN registry_task_workflow w ON w.task_id = t.task_id \
             LEFT JOIN registry_task_live_status l ON l.task_id = t.task_id \
             LEFT JOIN registry_task_runtime_projection r ON r.task_id = t.task_id \
             LEFT JOIN registry_task_git_evidence g ON g.task_id = t.task_id \
             LEFT JOIN registry_task_tmux_evidence tm ON tm.task_id = t.task_id \
             LEFT JOIN registry_task_window_evidence wt ON wt.task_id = t.task_id \
             WHERE (?1 IS NULL OR t.task_id = ?1) \
             ORDER BY t.task_id",
        [task_id],
        task_from_row,
    )?;
    load_task_side_flags_by_task(connection, &mut tasks)?;
    tasks.retain(|task| !is_registry_ghost_task(task));
    load_task_metadata_by_task(connection, &mut tasks)?;
    load_agent_attempts_by_task(connection, &mut tasks)?;
    Ok(tasks)
}

fn load_task_side_flags_by_task(connection: &Connection, tasks: &mut [Task]) -> Snapshot<()> {
    apply_task_rows(
        connection,
        tasks,
        "SELECT task_id, flag FROM registry_task_side_flags ORDER BY task_id, flag",
        |row| Ok((TaskId::new(text(row, 0)?), text(row, 1)?)),
        |task, flag| parse_side_flag(&flag).map(|parsed| task.add_side_flag(parsed)),
    )
}

fn load_task_metadata_by_task(connection: &Connection, tasks: &mut [Task]) -> Snapshot<()> {
    apply_task_rows(
        connection,
        tasks,
        "SELECT task_id, key, value FROM registry_task_metadata ORDER BY task_id, key",
        |row| Ok((TaskId::new(text(row, 0)?), (text(row, 1)?, text(row, 2)?))),
        |task, (key, value)| {
            task.metadata.insert(key, value);
            Ok(())
        },
    )
}

fn load_agent_attempts_by_task(connection: &Connection, tasks: &mut [Task]) -> Snapshot<()> {
    let task_indexes = task_indexes_by_id(tasks);
    let mut statement = connection
        .prepare(
            "SELECT task_id, agent, launch_target, started_at_unix_seconds, finished_at_unix_seconds, \
             started_at_subsec_nanos, finished_at_subsec_nanos, status \
             FROM registry_agent_attempts ORDER BY task_id, sequence",
        )
        .map_err(database_error)?;
    let mut rows = statement.query([]).map_err(database_error)?;

    while let Some(row) = rows.next().map_err(database_error)? {
        let task_id = TaskId::new(text(row, 0)?);
        let Some(index) = task_indexes.get(&task_id).copied() else {
            continue;
        };
        let agent = parse_agent_client(&text(row, 1)?)?;
        let launch_target = text(row, 2)?;
        let started_at = unix_parts_to_system_time(number(row, 3)?, number(row, 5)?)?;
        let finished_at = match (number(row, 4)?, number(row, 6)?) {
            (Some(seconds), Some(nanos)) => Some(unix_parts_to_system_time(seconds, nanos)?),
            (None, None) => None,
            _ => {
                return Err(RegistrySnapshotError::Decode(
                    "agent attempt finished timestamp is incomplete".to_string(),
                ))
            }
        };
        let status = parse_agent_runtime_status(&text(row, 7)?)?;
        tasks[index].agent_attempts.push(AgentAttempt {
            agent,
            launch_target,
            started_at,
            finished_at,
            status,
        });
    }

    Ok(())
}

pub(crate) fn load_events(connection: &Connection) -> Snapshot<Vec<RegistryEvent>> {
    query_rows(
        connection,
        "SELECT task_id, kind, message, occurred_at_unix_seconds, occurred_at_subsec_nanos \
             FROM registry_events ORDER BY sequence",
        [],
        |row| {
            Ok(RegistryEvent {
                task_id: TaskId::new(text(row, 0)?),
                kind: parse_registry_event_kind(&text(row, 1)?)?,
                message: text(row, 2)?,
                occurred_at: unix_parts_to_system_time(number(row, 3)?, number(row, 4)?)?,
            })
        },
    )
}

pub(crate) fn load_step_receipts(connection: &Connection) -> Snapshot<Vec<StepReceipt>> {
    query_rows(
        connection,
        "SELECT task_id, operation, step_key, target, status, receipt_json, \
             created_at_unix_seconds, created_at_subsec_nanos \
             FROM step_receipts ORDER BY task_id, operation, step_key, target",
        [],
        |row| {
            let operation = parse_task_operation_kind(&text(row, 1)?)?;
            let status = parse_step_receipt_status(&text(row, 4)?)?;
            Ok(StepReceipt {
                task_id: TaskId::new(text(row, 0)?),
                operation,
                step_key: text(row, 2)?,
                target: text(row, 3)?,
                status,
                receipt_json: text(row, 5)?,
                created_at: unix_parts_to_system_time(number(row, 6)?, number(row, 7)?)?,
            })
        },
    )
}

use super::{task, InMemoryRegistry};
use crate::execution::{
    ExecutionState as State, Operation, ReplayPolicy, CHECKPOINT_SCHEMA_VERSION,
};
use crate::registry::{
    CheckpointIntent, CheckpointResult, CommitReceipt, EventRewrite, ExecutionCommit,
    ExecutionCommitError as CommitError, NewExecutionTask, NewPrompt, NewRun, RunUpdate,
    SqliteRegistryStore, TaskTransition,
};
use rusqlite::{types::Value, Connection};

const EXECUTION_TABLES: [&str; 6] = [
    "agent_runs",
    "execution_tasks",
    "prompt_submissions",
    "execution_checkpoints",
    "execution_events",
    "execution_owner",
];

const SEQ: &str = "SELECT next_event_seq FROM agent_runs";
const HARNESS: &str = "SELECT harness FROM agent_runs";
const PROMPTS: &str = "SELECT count(*) FROM prompt_submissions";
const SCHEMA: &str = "SELECT schema_version FROM agent_runs";
const TASKS: &str = "SELECT count(*) FROM execution_tasks";
const OUTCOME: &str = "SELECT outcome_json FROM execution_tasks WHERE task_exec_id = 'parent'";
const CHECKPOINTS: &str = "SELECT version, result_json FROM execution_checkpoints ORDER BY version";
const CHECKPOINT_ROWS: &str = "SELECT version, operation, replay_policy, external_operation_id, \
                                schema_version, intent_json, result_json FROM execution_checkpoints";
const RUN_UPDATE_COLUMNS: &str = "SELECT native_session_id, capabilities_json, model, child_pid, \
                                  child_pgid, owner_boot_id FROM agent_runs";

const FAIL_SEQUENCE: &str = r#"
    CREATE TRIGGER fail_sequence BEFORE UPDATE OF next_event_seq ON agent_runs
    BEGIN SELECT RAISE(ABORT, 'injected failure'); END;
"#;

const V9_SCHEMA: &str = r#"
    CREATE TABLE registry_tasks (
        task_id TEXT PRIMARY KEY NOT NULL, repo TEXT NOT NULL, handle TEXT NOT NULL,
        title TEXT NOT NULL, branch TEXT NOT NULL, base_branch TEXT NOT NULL,
        worktree_path TEXT NOT NULL, tmux_session TEXT NOT NULL,
        task_window TEXT NOT NULL, selected_agent TEXT NOT NULL
    );
    INSERT INTO registry_tasks VALUES (
        'old', 'repo', 'handle', 'title', 'branch', 'main', '/tmp/worktree', 'session', 'task', 'codex'
    );
    CREATE TABLE registry_meta (key TEXT PRIMARY KEY NOT NULL, value INTEGER NOT NULL);
    INSERT INTO registry_meta VALUES ('revision', 37);
    PRAGMA user_version = 9;
"#;

fn new_run(run_id: &str) -> NewRun {
    NewRun {
        run_id: run_id.into(),
        task_id: "registry-task".into(),
        harness: "codex".into(),
        model: "model".into(),
        created_unix_ms: 1234,
    }
}

fn temp_path() -> std::path::PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("ajax-execution-{}-{nonce}.sqlite", std::process::id());
    std::env::temp_dir().join(name)
}

fn store() -> SqliteRegistryStore {
    let store = SqliteRegistryStore::new(temp_path());
    store.create_run(&new_run("run")).unwrap();
    store
}

fn commit() -> ExecutionCommit {
    ExecutionCommit {
        run_id: "run".into(),
        ..Default::default()
    }
}

fn change(edit: impl FnOnce(&mut ExecutionCommit)) -> ExecutionCommit {
    let mut commit = commit();
    edit(&mut commit);
    commit
}

fn apply(store: &SqliteRegistryStore, change: ExecutionCommit) -> CommitReceipt {
    store.commit_execution(&change).unwrap()
}

fn rejected(store: &SqliteRegistryStore, change: ExecutionCommit) -> CommitError {
    store.commit_execution(&change).unwrap_err()
}

fn new_task(id: &str, parent: Option<&str>) -> NewExecutionTask {
    NewExecutionTask {
        task_exec_id: id.into(),
        parent_id: parent.map(str::to_owned),
        kind: "prompt".into(),
    }
}

fn prompt(id: &str) -> NewPrompt {
    NewPrompt {
        idempotency_key: "key".into(),
        task_exec_id: id.into(),
        content_json: "{}".into(),
    }
}

fn to(id: &str, state: State) -> TaskTransition {
    TaskTransition {
        task_exec_id: id.into(),
        to: state,
        outcome_json: None,
    }
}

fn intent(id: &str) -> CheckpointIntent {
    CheckpointIntent {
        task_exec_id: id.into(),
        operation: Operation::PromptDispatch,
        replay_policy: ReplayPolicy::Reconcile,
        external_operation_id: Some("external".into()),
        intent_json: "{\"prompt\":1}".into(),
    }
}

fn result(id: &str) -> CheckpointResult {
    CheckpointResult {
        task_exec_id: id.into(),
        result_json: "{\"ok\":true}".into(),
    }
}

fn rewrite(seq: u64, payload: &str) -> EventRewrite {
    EventRewrite {
        seq,
        payload: payload.into(),
    }
}

fn admission(id: &str, event: &str) -> ExecutionCommit {
    change(|commit| {
        commit.new_tasks = vec![new_task(id, None)];
        commit.prompts = vec![prompt(id)];
        commit.events = vec![event.into()];
    })
}

fn with_events(payloads: &[&str]) -> ExecutionCommit {
    let payloads = payloads.iter().map(|payload| (*payload).into()).collect();
    change(|commit| commit.events = payloads)
}

fn state(store: &SqliteRegistryStore, id: &str) -> Option<State> {
    store.execution_task_state(id).unwrap()
}

fn recorded(store: &SqliteRegistryStore) -> Vec<(u64, String)> {
    store.execution_events_since("run", 0).unwrap()
}

fn cell(store: &SqliteRegistryStore, sql: &str) -> i64 {
    store
        .open()
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

fn text(store: &SqliteRegistryStore, sql: &str) -> String {
    store
        .open()
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

fn rows_via(connection: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut statement = connection.prepare(sql).unwrap();
    let columns = statement.column_count();
    statement
        .query_map([], |row| (0..columns).map(|index| row.get(index)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn rows(store: &SqliteRegistryStore, sql: &str) -> Vec<Vec<Value>> {
    rows_via(&store.open().unwrap(), sql)
}

fn snapshot(store: &SqliteRegistryStore, tables: &[&str]) -> Vec<Vec<Vec<Value>>> {
    tables
        .iter()
        .map(|table| rows(store, &format!("SELECT * FROM {table}")))
        .collect()
}

#[test]
fn prompt_admission_creates_task_prompt_and_event_atomically() {
    let store = store();
    let receipt = apply(&store, admission("task", "{\"admitted\":true}"));
    assert_eq!(receipt.event_seqs, vec![1]);
    assert!(receipt.duplicate_prompts.is_empty());
    assert_eq!(state(&store, "task"), Some(State::Pending));
    assert_eq!(state(&store, "unknown"), None);
    assert_eq!(cell(&store, PROMPTS), 1);
    assert_eq!(cell(&store, SCHEMA), i64::from(CHECKPOINT_SCHEMA_VERSION));
    assert_eq!(recorded(&store), vec![(1, "{\"admitted\":true}".into())]);
}

#[test]
fn duplicate_idempotency_key_makes_the_entire_commit_a_no_op() {
    let store = store();
    let admission = admission("task", "{}");
    apply(&store, admission.clone());
    let retry = apply(&store, admission);
    assert_eq!(retry.duplicate_prompts, vec!["key"]);
    assert!(retry.event_seqs.is_empty());
    let mixed = change(|commit| {
        commit.new_tasks = vec![new_task("retry", None), new_task("other", None)];
        commit.prompts = vec![prompt("retry")];
        commit.transitions = vec![to("task", State::Running)];
        commit.events = vec!["{}".into()];
    });
    let receipt = apply(&store, mixed);
    assert_eq!(receipt.duplicate_prompts, vec!["key"]);
    assert!(receipt.event_seqs.is_empty());
    assert_eq!(state(&store, "retry"), None);
    assert_eq!(state(&store, "other"), None);
    assert_eq!(state(&store, "task"), Some(State::Pending));
    assert_eq!(cell(&store, PROMPTS), 1);
    assert_eq!(recorded(&store), vec![(1, "{}".into())]);
    assert_eq!(cell(&store, SEQ), 2);
}

#[test]
fn duplicate_keys_within_one_commit_make_the_entire_commit_a_no_op() {
    let store = store();
    let duplicated = change(|commit| {
        commit.new_tasks = vec![new_task("task", None), new_task("retry", None)];
        commit.prompts = vec![prompt("task"), prompt("task"), prompt("retry")];
        commit.events = vec!["{}".into()];
    });
    let receipt = apply(&store, duplicated);
    assert_eq!(receipt.duplicate_prompts, vec!["key", "key"]);
    assert!(receipt.event_seqs.is_empty());
    assert_eq!(state(&store, "task"), None);
    assert_eq!(state(&store, "retry"), None);
    assert_eq!(cell(&store, PROMPTS), 0);
    assert!(recorded(&store).is_empty());
    assert_eq!(cell(&store, SEQ), 1);
}

#[test]
fn event_sequences_are_consecutive_across_commits_and_independent_per_run() {
    let store = store();
    let first = apply(&store, with_events(&["1", "2"]));
    assert_eq!(first.event_seqs, vec![1, 2]);
    apply(&store, commit());
    let third = apply(&store, with_events(&["3"]));
    assert_eq!(third.event_seqs, vec![3]);
    let since = store.execution_events_since("run", 1).unwrap();
    assert_eq!(since, vec![(2, "2".into()), (3, "3".into())]);
    let exhausted = store.execution_events_since("run", u64::MAX).unwrap();
    assert!(exhausted.is_empty());
    assert_eq!(cell(&store, SEQ), 4);
    store.create_run(&new_run("other")).unwrap();
    let other = ExecutionCommit {
        run_id: "other".into(),
        ..with_events(&["0"])
    };
    assert_eq!(apply(&store, other).event_seqs, vec![1]);
}

#[test]
fn effect_sandwich_records_result_before_transition_and_next_intent() {
    let store = store();
    let running = change(|commit| {
        commit.new_tasks = vec![new_task("task", None)];
        commit.transitions = vec![to("task", State::Running)];
        commit.checkpoint_intents = vec![intent("task")];
    });
    apply(&store, running);
    let recorded_intent = vec![vec![
        Value::Integer(1),
        Value::Text("prompt_dispatch".into()),
        Value::Text("reconcile".into()),
        Value::Text("external".into()),
        Value::Integer(i64::from(CHECKPOINT_SCHEMA_VERSION)),
        Value::Text("{\"prompt\":1}".into()),
        Value::Null,
    ]];
    assert_eq!(rows(&store, CHECKPOINT_ROWS), recorded_intent);
    let waiting = change(|commit| {
        commit.checkpoint_results = vec![result("task")];
        commit.transitions = vec![to("task", State::Waiting)];
        commit.checkpoint_intents = vec![intent("task")];
    });
    apply(&store, waiting);
    let open = vec![
        vec![Value::Integer(1), Value::Text("{\"ok\":true}".into())],
        vec![Value::Integer(2), Value::Null],
    ];
    assert_eq!(rows(&store, CHECKPOINTS), open);
    assert_eq!(state(&store, "task"), Some(State::Waiting));
}

#[test]
fn invalid_transition_rolls_back_new_rows_and_sequence() {
    let store = store();
    let invalid = change(|commit| {
        commit.new_tasks = vec![new_task("task", None)];
        commit.prompts = vec![prompt("task")];
        commit.transitions = vec![to("task", State::Completed)];
        commit.checkpoint_intents = vec![intent("task")];
        commit.events = vec!["{}".into()];
    });
    let error = rejected(&store, invalid);
    assert!(matches!(error, CommitError::InvalidTransition {
        task_exec_id, from: State::Pending, to: State::Completed
    } if task_exec_id == "task"));
    for table in &EXECUTION_TABLES[1..5] {
        assert_eq!(cell(&store, &format!("SELECT count(*) FROM {table}")), 0);
    }
    assert_eq!(cell(&store, SEQ), 1);
}

#[test]
fn parent_completion_observes_children_inside_the_transaction() {
    let store = store();
    let parents = change(|commit| {
        commit.new_tasks = vec![new_task("parent", None), new_task("child", Some("parent"))];
        commit.transitions = vec![to("parent", State::Running), to("child", State::Running)];
    });
    apply(&store, parents);
    let completing = change(|commit| commit.transitions = vec![to("parent", State::Completing)]);
    let early = rejected(&store, completing);
    let CommitError::ChildrenNotTerminal { task_exec_id } = early else {
        panic!("{early:?}")
    };
    assert_eq!(task_exec_id, "parent");
    let children = change(|commit| {
        commit.transitions = vec![
            to("child", State::Completing),
            to("child", State::Completed),
            to("parent", State::Completing),
        ];
    });
    apply(&store, children);
    assert_eq!(state(&store, "parent"), Some(State::Completing));
    let adding_child = change(|commit| {
        commit.new_tasks = vec![new_task("new-child", Some("parent"))];
        commit.transitions = vec![to("parent", State::Completed)];
    });
    let error = rejected(&store, adding_child);
    assert!(matches!(error, CommitError::ChildrenNotTerminal { .. }));
    assert_eq!(state(&store, "new-child"), None);
    let finished = change(|commit| {
        commit.transitions = vec![TaskTransition {
            outcome_json: Some("{\"done\":true}".into()),
            ..to("parent", State::Completed)
        }];
    });
    apply(&store, finished);
    assert_eq!(state(&store, "parent"), Some(State::Completed));
    assert_eq!(text(&store, OUTCOME), "{\"done\":true}");
}

#[test]
fn unknown_run_and_tasks_are_errors() {
    let store = store();
    let unknown_run = ExecutionCommit {
        run_id: "missing".into(),
        new_tasks: vec![new_task("task", None)],
        events: vec!["{}".into()],
        ..Default::default()
    };
    let error = rejected(&store, unknown_run);
    assert!(matches!(error, CommitError::UnknownRun(id) if id == "missing"));
    for unknown_task in [
        change(|commit| commit.prompts = vec![prompt("missing")]),
        change(|commit| commit.transitions = vec![to("missing", State::Running)]),
        change(|commit| commit.checkpoint_intents = vec![intent("missing")]),
        change(|commit| commit.checkpoint_results = vec![result("missing")]),
    ] {
        let error = rejected(&store, unknown_task);
        assert!(matches!(error, CommitError::UnknownTask(id) if id == "missing"));
    }
    assert_eq!(cell(&store, TASKS), 0);
    assert_eq!(cell(&store, SEQ), 1);
}

#[test]
fn checkpoint_result_requires_the_latest_checkpoint_to_be_open() {
    let store = store();
    let admitted = change(|commit| commit.new_tasks = vec![new_task("task", None)]);
    apply(&store, admitted);
    let completion = change(|commit| commit.checkpoint_results = vec![result("task")]);
    let error = rejected(&store, completion.clone());
    assert!(matches!(error, CommitError::NoOpenCheckpoint { .. }));
    let opened = change(|commit| commit.checkpoint_intents = vec![intent("task"), intent("task")]);
    apply(&store, opened);
    apply(&store, completion.clone());
    let error = rejected(&store, completion);
    assert!(matches!(error, CommitError::NoOpenCheckpoint { .. }));
    let open = vec![
        vec![Value::Integer(1), Value::Null],
        vec![Value::Integer(2), Value::Text("{\"ok\":true}".into())],
    ];
    assert_eq!(rows(&store, CHECKPOINTS), open);
}

#[test]
fn run_updates_preserve_unset_fields_and_clear_nullable_fields() {
    let store = store();
    let started = change(|commit| {
        commit.run_update = Some(RunUpdate {
            native_session_id: Some(Some("session".into())),
            capabilities_json: Some("{\"resume\":true}".into()),
            model: Some("new-model".into()),
            child: Some(Some((42, 43))),
            owner_boot_id: Some(Some("boot".into())),
            ..Default::default()
        });
    });
    apply(&store, started);
    let expected = vec![vec![
        Value::Text("session".into()),
        Value::Text("{\"resume\":true}".into()),
        Value::Text("new-model".into()),
        Value::Integer(42),
        Value::Integer(43),
        Value::Text("boot".into()),
    ]];
    assert_eq!(rows(&store, RUN_UPDATE_COLUMNS), expected);
    let untouched = change(|commit| commit.run_update = Some(RunUpdate::default()));
    apply(&store, untouched);
    assert_eq!(rows(&store, RUN_UPDATE_COLUMNS), expected);
    let cleared = change(|commit| {
        commit.run_update = Some(RunUpdate {
            native_session_id: Some(None),
            child: Some(None),
            owner_boot_id: Some(None),
            ..Default::default()
        });
    });
    apply(&store, cleared);
    let mut nulled = expected;
    for column in [0, 3, 4, 5] {
        nulled[0][column] = Value::Null;
    }
    assert_eq!(rows(&store, RUN_UPDATE_COLUMNS), nulled);
}

#[test]
fn run_update_commits_harness_when_provided() {
    let store = store();
    assert_eq!(
        rows(&store, HARNESS),
        vec![vec![Value::Text("codex".into())]]
    );
    let switched = change(|commit| {
        commit.run_update = Some(RunUpdate {
            harness: Some("claude".into()),
            ..Default::default()
        });
    });
    apply(&store, switched);
    assert_eq!(
        rows(&store, HARNESS),
        vec![vec![Value::Text("claude".into())]]
    );
    apply(&store, commit());
    assert_eq!(
        rows(&store, HARNESS),
        vec![vec![Value::Text("claude".into())]]
    );
}

#[test]
fn late_store_error_rolls_back_every_section() {
    let store = store();
    let queued = change(|commit| {
        commit.new_tasks = vec![new_task("task", None)];
        commit.checkpoint_intents = vec![intent("task")];
    });
    apply(&store, queued);
    let tables = &EXECUTION_TABLES[..5];
    let before = snapshot(&store, tables);
    let connection = store.open().unwrap();
    connection.execute_batch(FAIL_SEQUENCE).unwrap();
    let failing = change(|commit| {
        commit.new_tasks = vec![new_task("new", None)];
        commit.prompts = vec![prompt("new")];
        commit.checkpoint_results = vec![result("task")];
        commit.transitions = vec![to("task", State::Running)];
        commit.checkpoint_intents = vec![intent("task")];
        commit.events = vec!["{}".into()];
        commit.run_update = Some(RunUpdate {
            model: Some("changed".into()),
            ..Default::default()
        });
    });
    let error = rejected(&store, failing);
    assert!(matches!(error, CommitError::Store(_)));
    assert_eq!(snapshot(&store, tables), before);
    connection
        .execute_batch("DROP TRIGGER fail_sequence")
        .unwrap();
    assert_eq!(apply(&store, with_events(&["{}"])).event_seqs, vec![1]);
}

#[test]
fn v9_migration_preserves_registry_row_and_adds_six_execution_tables() {
    let path = temp_path();
    let connection = Connection::open(&path).unwrap();
    connection.execute_batch(V9_SCHEMA).unwrap();
    let before = rows_via(&connection, "SELECT * FROM registry_tasks");
    let store = SqliteRegistryStore::new(path);
    assert_eq!(store.current_revision().unwrap(), 37);
    assert_eq!(cell(&store, "PRAGMA user_version"), 10);
    assert_eq!(
        rows_via(&connection, "SELECT * FROM registry_tasks"),
        before
    );
    let exists = "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = '{table}'";
    for table in EXECUTION_TABLES {
        assert_eq!(cell(&store, &exists.replace("{table}", table)), 1);
    }
    store.create_run(&new_run("run")).unwrap();
    assert_eq!(
        rows_via(&connection, "SELECT * FROM registry_tasks"),
        before
    );
}

#[test]
fn registry_save_preserves_execution_rows() {
    let store = store();
    let admitted = change(|commit| {
        commit.new_tasks = vec![new_task("task", None)];
        commit.prompts = vec![prompt("task")];
        commit.checkpoint_intents = vec![intent("task")];
        commit.events = vec!["{}".into()];
    });
    apply(&store, admitted);
    let owner = "INSERT INTO execution_owner VALUES (1, 'boot', 42, 1234)";
    store.open().unwrap().execute(owner, []).unwrap();
    let before = snapshot(&store, &EXECUTION_TABLES);
    let task = task("registry-task", "repo", "handle");
    let registry = InMemoryRegistry {
        tasks: [(task.id.clone(), task)].into_iter().collect(),
        events: Vec::new(),
        step_receipts: Default::default(),
    };
    store.save(&registry).unwrap();
    store.save(&registry).unwrap();
    assert_eq!(cell(&store, "SELECT count(*) FROM registry_tasks"), 1);
    assert_eq!(snapshot(&store, &EXECUTION_TABLES), before);
}

#[test]
fn event_rewrites_replace_existing_event_payloads_in_the_same_commit() {
    let store = store();
    apply(&store, with_events(&["1", "2"]));
    let rewritten = change(|commit| {
        commit.events = vec!["3".into()];
        commit.event_rewrites = vec![rewrite(1, "1-replaced")];
    });
    let receipt = apply(&store, rewritten);
    assert_eq!(receipt.event_seqs, vec![3]);
    let replaced = vec![(1, "1-replaced".into()), (2, "2".into()), (3, "3".into())];
    assert_eq!(recorded(&store), replaced);
    assert_eq!(cell(&store, SEQ), 4);
}

#[test]
fn event_rewrite_for_a_missing_seq_is_a_no_op() {
    let store = store();
    let missing = change(|commit| {
        commit.events = vec!["1".into()];
        commit.event_rewrites = vec![rewrite(99, "gone")];
    });
    let receipt = apply(&store, missing);
    assert_eq!(receipt.event_seqs, vec![1]);
    assert_eq!(recorded(&store), vec![(1, "1".into())]);
    assert_eq!(cell(&store, SEQ), 2);
}

#[test]
fn fenced_and_duplicate_commits_do_not_apply_event_rewrites() {
    let store = store();
    apply(&store, admission("task", "{}"));
    let fenced = change(|commit| {
        commit.owner_fence = Some("other-boot".into());
        commit.event_rewrites = vec![rewrite(1, "rewritten")];
    });
    let error = rejected(&store, fenced);
    assert!(matches!(error, CommitError::Fenced));
    let duplicate = change(|commit| {
        commit.prompts = vec![prompt("task")];
        commit.events = vec!["{}".into()];
        commit.event_rewrites = vec![rewrite(1, "rewritten")];
    });
    let retry = apply(&store, duplicate);
    assert_eq!(retry.duplicate_prompts, vec!["key"]);
    assert!(retry.event_seqs.is_empty());
    assert_eq!(recorded(&store), vec![(1, "{}".into())]);
    assert_eq!(cell(&store, SEQ), 2);
}

use super::rstest;
use super::SqliteRegistryStore;

use crate::execution::{ExecutionState as State, Operation, ReplayPolicy};
use crate::registry::sqlite::{
    CheckpointIntent, CheckpointResult, ExecutionCommit, ExecutionCommitError, NewExecutionTask,
    NewPrompt, NewRun, TaskTransition,
};

const PARENT_TASK: &str = "run-1:prompt:p1";
const PROMPT_CONTENT: &str = "{\"prompt_text\":\"hi\"}";
const CHILD: &str = "registry::sqlite::tests::execution_crash::crash_child";

struct CrashDb(std::path::PathBuf);

impl Drop for CrashDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn run_child(scenario: &str, db: &std::path::Path) -> std::process::ExitStatus {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", CHILD]);
    command.args(["--nocapture", "--test-threads=1"]);
    command.env("AJAX_CRASH_SCENARIO", scenario);
    command.env("AJAX_CRASH_DB", db);
    command.output().expect("spawn child test process").status
}

fn crashed_store(scenario: &str, label: &str) -> (CrashDb, SqliteRegistryStore) {
    let name = format!("ajax-crash-{}-{label}.db", std::process::id());
    let path = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&path);
    let status = run_child(scenario, &path);
    assert!(!status.success(), "child must be killed, not exit cleanly");
    let store = SqliteRegistryStore::new(&path);
    (CrashDb(path), store)
}

fn create_run(store: &SqliteRegistryStore, run_id: &str, task_id: &str) {
    let run = NewRun {
        run_id: run_id.into(),
        task_id: task_id.into(),
        harness: "mock".into(),
        model: "auto".into(),
        created_unix_ms: 1,
    };
    store.create_run(&run).expect("create run");
}

fn transition(id: &str, to: State) -> TaskTransition {
    TaskTransition {
        task_exec_id: id.into(),
        to,
        outcome_json: None,
    }
}

fn task(id: &str, parent: Option<&str>, kind: &str) -> NewExecutionTask {
    NewExecutionTask {
        task_exec_id: id.into(),
        parent_id: parent.map(Into::into),
        kind: kind.into(),
    }
}

fn parent_task(run_id: &str) -> String {
    format!("{run_id}:prompt:p1")
}

fn admission(run_id: &str, events: Vec<String>) -> ExecutionCommit {
    let task_exec_id = parent_task(run_id);
    ExecutionCommit {
        run_id: run_id.into(),
        new_tasks: vec![task(&task_exec_id, None, "prompt")],
        prompts: vec![NewPrompt {
            idempotency_key: "p1".into(),
            task_exec_id,
            content_json: PROMPT_CONTENT.into(),
        }],
        events,
        ..Default::default()
    }
}

fn admitted(store: &SqliteRegistryStore) {
    create_run(store, "run-1", "web/t");
    let commit = admission("run-1", vec!["\"user:hi\"".into()]);
    store.commit_execution(&commit).expect("admission commit");
}

fn dispatch(store: &SqliteRegistryStore, run_id: &str, policy: ReplayPolicy, op_id: Option<&str>) {
    let intent = CheckpointIntent {
        task_exec_id: parent_task(run_id),
        operation: Operation::PromptDispatch,
        replay_policy: policy,
        external_operation_id: op_id.map(Into::into),
        intent_json: "{}".into(),
    };
    let commit = ExecutionCommit {
        run_id: run_id.into(),
        transitions: vec![transition(&parent_task(run_id), State::Running)],
        checkpoint_intents: vec![intent],
        ..Default::default()
    };
    store.commit_execution(&commit).expect("dispatch commit");
}

fn transition_to(store: &SqliteRegistryStore, id: &str, to: State) {
    let commit = ExecutionCommit {
        run_id: "run-1".into(),
        transitions: vec![transition(id, to)],
        ..Default::default()
    };
    let result = store.commit_execution(&commit);
    result.unwrap_or_else(|error| panic!("transition {id} -> {to:?}: {error}"));
}

#[test]
fn crash_child() {
    let Ok(scenario) = std::env::var("AJAX_CRASH_SCENARIO") else {
        return;
    };
    let db = std::path::PathBuf::from(std::env::var("AJAX_CRASH_DB").expect("crash db"));
    let store = SqliteRegistryStore::new(&db);

    match scenario.as_str() {
        "before_admission" => create_run(&store, "run-1", "web/t"),
        "admitted_not_dispatched" => admitted(&store),
        "dispatched_uncertain" | "cancel_intent_survives" => {
            admitted(&store);
            dispatch(&store, "run-1", ReplayPolicy::Unsafe, None);
        }
        "dispatched_reconcilable" => {
            admitted(&store);
            dispatch(&store, "run-1", ReplayPolicy::Reconcile, Some("op-9"));
        }
        "result_committed_before_crash" => {
            admitted(&store);
            dispatch(&store, "run-1", ReplayPolicy::Unsafe, None);
            let commit = ExecutionCommit {
                run_id: "run-1".into(),
                checkpoint_results: vec![CheckpointResult {
                    task_exec_id: PARENT_TASK.into(),
                    result_json: "{\"ok\":true}".into(),
                }],
                transitions: vec![transition(PARENT_TASK, State::Completing)],
                ..Default::default()
            };
            store.commit_execution(&commit).expect("result commit");
        }
        "child_running_blocks_parent" => {
            create_run(&store, "run-1", "web/t");
            let commit = ExecutionCommit {
                run_id: "run-1".into(),
                new_tasks: vec![
                    task("run-1:turn", None, "turn"),
                    task("run-1:sub", Some("run-1:turn"), "prompt"),
                ],
                ..Default::default()
            };
            store.commit_execution(&commit).expect("task commit");
            transition_to(&store, "run-1:turn", State::Running);
            transition_to(&store, "run-1:sub", State::Running);
        }
        "multiple_runs" => {
            for (run_id, task_id) in [("run-1", "web/a"), ("run-2", "web/b"), ("run-3", "web/c")] {
                create_run(&store, run_id, task_id);
                let commit = admission(run_id, Vec::new());
                store.commit_execution(&commit).expect("admission commit");
            }
            dispatch(&store, "run-2", ReplayPolicy::Unsafe, None);
        }
        other => panic!("unknown crash scenario {other:?}"),
    }

    std::process::abort();
}

#[test]
fn before_admission_crash_leaves_nothing() {
    let (_db, store) = crashed_store("before_admission", "before_admission_crash_leaves_nothing");
    assert!(store.prompts_for_run("run-1").unwrap().is_empty());
    assert!(store.unfinished_executions().unwrap().is_empty());
    assert!(store.execution_events_since("run-1", 0).unwrap().is_empty());
}

#[rstest]
#[case("admitted_not_dispatched", State::Pending, None, None)]
#[case("dispatched_uncertain", State::Running, Some((ReplayPolicy::Unsafe, false)), None)]
#[case("dispatched_reconcilable", State::Running, Some((ReplayPolicy::Reconcile, false)), Some("op-9"))]
#[case("result_committed_before_crash", State::Completing, Some((ReplayPolicy::Unsafe, true)), None)]
#[case("cancel_intent_survives", State::Running, Some((ReplayPolicy::Unsafe, false)), None)]
fn crash_leaves_one_recoverable_task(
    #[case] scenario: &str,
    #[case] state: State,
    #[case] expected_checkpoint: Option<(ReplayPolicy, bool)>,
    #[case] op_id: Option<&str>,
) {
    let (_db, store) = crashed_store(scenario, &format!("case-{scenario}"));
    let prompts = store.prompts_for_run("run-1").unwrap();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].idempotency_key, "p1");
    assert_eq!(prompts[0].content_json, PROMPT_CONTENT);
    assert_eq!(prompts[0].state, state);
    let events = store.execution_events_since("run-1", 0).unwrap();
    assert_eq!(events, vec![(1, "\"user:hi\"".into())]);

    let unfinished = store.unfinished_executions().unwrap();
    assert_eq!(unfinished.len(), 1);
    let entry = &unfinished[0];
    assert_eq!(entry.task_exec_id, PARENT_TASK);
    assert_eq!(entry.state, state);
    assert_eq!(entry.external_operation_id.as_deref(), op_id);
    let checkpoint = entry.checkpoint.as_ref();
    let observed = checkpoint.map(|value| (value.policy, value.has_result));
    assert_eq!(observed, expected_checkpoint);
    assert_eq!(entry.prompt, Some(("p1".into(), PROMPT_CONTENT.into())));
}

#[test]
fn re_admission_after_crash_dedupes_prompt() {
    let (_db, store) = crashed_store(
        "admitted_not_dispatched",
        "re_admission_after_crash_dedupes_prompt",
    );
    let commit = admission("run-1", vec!["\"user:hi\"".into()]);
    let committed = store.commit_execution(&commit);
    let receipt = committed.expect("re-admission commit");
    assert_eq!(receipt.duplicate_prompts, vec!["p1"]);
    assert!(receipt.event_seqs.is_empty());

    let prompts = store.prompts_for_run("run-1").unwrap();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].state, State::Pending);
}

#[test]
fn cancel_requested_after_crash_is_reported() {
    let (_db, store) = crashed_store(
        "cancel_intent_survives",
        "cancel_requested_after_crash_is_reported",
    );
    let commit = ExecutionCommit {
        run_id: "run-1".into(),
        cancel_requests: vec![PARENT_TASK.into()],
        ..Default::default()
    };
    store.commit_execution(&commit).expect("cancel commit");
    let unfinished = store.unfinished_executions().unwrap();
    assert_eq!(unfinished.len(), 1);
    assert!(unfinished[0].cancel_requested);
    let checkpoint = unfinished[0].checkpoint.expect("checkpoint survives");
    assert!(!checkpoint.has_result);
}

#[test]
fn dispatched_uncertain_interrupts_after_crash() {
    let (_db, store) = crashed_store(
        "dispatched_uncertain",
        "dispatched_uncertain_interrupts_after_crash",
    );
    transition_to(&store, PARENT_TASK, State::Interrupted);
    let unfinished = store.unfinished_executions().unwrap();
    assert_eq!(unfinished.len(), 1);
    assert_eq!(unfinished[0].state, State::Interrupted);
    assert_ne!(unfinished[0].state, State::Completed);
}

#[test]
fn completion_after_result_crash_leaves_no_unfinished_task() {
    let (_db, store) = crashed_store(
        "result_committed_before_crash",
        "completion_after_result_crash_leaves_no_unfinished_task",
    );
    transition_to(&store, PARENT_TASK, State::Completed);
    let unfinished = store.unfinished_executions().unwrap();
    assert!(unfinished.is_empty(), "completed task leaves the list");
}

#[test]
fn child_running_blocks_parent_completion() {
    let (_db, store) = crashed_store(
        "child_running_blocks_parent",
        "child_running_blocks_parent_completion",
    );
    let commit = ExecutionCommit {
        run_id: "run-1".into(),
        transitions: vec![transition("run-1:turn", State::Completing)],
        ..Default::default()
    };
    let blocked = store.commit_execution(&commit);
    assert!(matches!(
        blocked,
        Err(ExecutionCommitError::ChildrenNotTerminal { task_exec_id }) if task_exec_id == "run-1:turn"
    ));

    transition_to(&store, "run-1:sub", State::Failed);
    transition_to(&store, "run-1:turn", State::Completing);
    transition_to(&store, "run-1:turn", State::Completed);

    let unfinished = store.unfinished_executions().unwrap();
    assert!(unfinished
        .iter()
        .all(|entry| entry.task_exec_id != "run-1:turn"));
}

#[test]
fn multiple_runs_all_survive_with_their_states() {
    let (_db, store) = crashed_store(
        "multiple_runs",
        "multiple_runs_all_survive_with_their_states",
    );
    let unfinished = store.unfinished_executions().unwrap();
    assert_eq!(unfinished.len(), 3);

    let by_run: std::collections::BTreeMap<_, _> = unfinished
        .iter()
        .map(|entry| (entry.run_id.clone(), entry.state))
        .collect();
    assert_eq!(by_run.get("run-1"), Some(&State::Pending));
    assert_eq!(by_run.get("run-2"), Some(&State::Running));
    assert_eq!(by_run.get("run-3"), Some(&State::Pending));

    assert_eq!(
        store.list_run_task_ids().unwrap(),
        vec!["web/a", "web/b", "web/c"]
    );
}

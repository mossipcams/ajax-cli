use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ajax_core::models::AgentClient;
use ajax_core::registry::SqliteRegistryStore;
use serde_json::Value;

use crate::adapters::web_session_acp::with_test_claude_sdk_module;
use crate::adapters::web_session_store::{
    prompt_ledger, record_child_identity, try_load as load_transcript,
};

use super::headless_dispatch::{run_all, HeadlessTarget};
use super::test_support;
use super::{SessionStorage, TaskSessionDirectory};

type Directory = Arc<TaskSessionDirectory>;
type Phase = prompt_ledger::PromptPhase;
type Outcome = Vec<(String, Result<(), String>)>;

fn store(dir: &Path) -> SqliteRegistryStore {
    SqliteRegistryStore::new(dir.join("ajax.db"))
}

fn seed_queued(dir: &Path, handle: &str, prompt_id: &str, prompt_text: &str) {
    let store = store(dir);
    record_child_identity(&store, dir, handle, "claude", None, "foreign-boot")
        .expect("record child identity");
    let mut ledger = prompt_ledger::PromptLedger::default();
    ledger.upsert_queued(
        prompt_id.to_owned(),
        format!("transcript {prompt_id}"),
        prompt_text.to_owned(),
        Vec::new(),
    );
    prompt_ledger::try_persist(&store, dir, handle, &ledger).expect("persist ledger");
}

fn prompt_phase(dir: &Path, handle: &str) -> Option<Phase> {
    let ledger = prompt_ledger::try_load(&store(dir), dir, handle).expect("load ledger");
    ledger.entry("p1").map(|entry| entry.phase)
}

fn target(dir: &Path, handle: &str, worktree: &str) -> HeadlessTarget {
    HeadlessTarget {
        handle: handle.to_owned(),
        worktree_path: dir.join(worktree),
        model: "auto".to_owned(),
        agent: AgentClient::Claude,
    }
}

fn fixture(name: &str) -> (PathBuf, Directory) {
    let dir = test_support::scratch_dir(name);
    std::fs::create_dir_all(dir.join("wt")).expect("create worktree dir");
    let directory = TaskSessionDirectory::new(SessionStorage::under(dir.clone()));
    (dir, directory)
}

fn dispatch(directory: &Directory, targets: Vec<HeadlessTarget>, budget: Duration) -> Outcome {
    let runtime = tokio::runtime::Runtime::new().expect("build runtime");
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_claude_sdk.mjs");
    with_test_claude_sdk_module(&sdk, || {
        runtime.block_on(run_all(directory, targets, budget))
    })
}

#[test]
fn startup_scan_lists_and_runner_dispatches_a_queued_prompt() {
    let (dir, directory) = fixture("headless-dispatch-startup");
    seed_queued(&dir, "web/queued", "p1", "hello");
    let handles = directory.startup_dispatch_handles().expect("scan runs");
    assert_eq!(handles, vec!["web/queued".to_owned()]);
    assert_eq!(directory.startup_dispatch_handles(), Ok(Vec::new()));

    let targets = vec![target(&dir, "web/queued", "wt")];
    let results = dispatch(&directory, targets, Duration::from_secs(20));
    assert_eq!(results, vec![("web/queued".to_owned(), Ok(()))]);
    assert_eq!(prompt_phase(&dir, "web/queued"), Some(Phase::Completed));

    let session = load_transcript::<Value>(&store(&dir), &dir, "web/queued", "claude")
        .expect("load transcript");
    let is_agent = |event: &Value| event["type"] == "message" && event["role"] == "agent";
    assert!(
        session.events.iter().any(is_agent),
        "the transcript must contain an agent message"
    );
}

#[test]
fn a_failing_chat_does_not_block_the_next_one() {
    let (dir, directory) = fixture("headless-dispatch-failure-isolation");
    seed_queued(&dir, "web/a-fails", "p1", "first fails");
    seed_queued(&dir, "web/b-runs", "p1", "second runs");
    let targets = vec![
        target(&dir, "web/a-fails", "does-not-exist"),
        target(&dir, "web/b-runs", "wt"),
    ];
    let results = dispatch(&directory, targets, Duration::from_secs(20));
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].0, "web/a-fails");
    assert!(results[0].1.is_err(), "missing worktree must fail");
    assert_eq!(results[1], ("web/b-runs".to_owned(), Ok(())));

    assert_eq!(prompt_phase(&dir, "web/a-fails"), Some(Phase::Queued));
    assert_eq!(prompt_phase(&dir, "web/b-runs"), Some(Phase::Completed));
}

#[test]
fn a_turn_that_never_finishes_times_out_and_releases() {
    let (dir, directory) = fixture("headless-dispatch-timeout");
    seed_queued(&dir, "web/slow", "p1", "SLOW first");
    let started = Instant::now();
    let targets = vec![target(&dir, "web/slow", "wt")];
    let results = dispatch(&directory, targets, Duration::from_secs(1));
    let elapsed = started.elapsed();
    assert_eq!(results.len(), 1);
    let Err(error) = results[0].1.as_ref() else {
        panic!("a never-finishing turn must time out");
    };
    assert!(error.contains("timed out"), "{error}");
    assert!(elapsed < Duration::from_secs(10), "took {elapsed:?}");
    assert_ne!(prompt_phase(&dir, "web/slow"), Some(Phase::Completed));
}

#[test]
fn an_incomplete_scan_is_rescanned_without_rehanding_out_issue_1326() {
    let (dir, directory) = fixture("headless-dispatch-incomplete-scan");
    seed_queued(&dir, "web/a", "p1", "first");
    seed_queued(&dir, "web/b", "p2", "second");
    let broken = prompt_ledger::ledger_path(&dir, "web/b");
    std::fs::create_dir_all(broken.parent().unwrap()).expect("create ledger dir");
    std::fs::write(&broken, "malformed ledger").expect("corrupt ledger");

    let first = directory.startup_dispatch_handles().expect("scan runs");
    assert_eq!(first, vec!["web/a".to_owned()]);
    assert!(!directory.headless_scan_complete());

    std::fs::remove_file(&broken).expect("clear ledger failure");
    let second = directory.startup_dispatch_handles().expect("scan runs");
    assert_eq!(second, vec!["web/b".to_owned()]);
    assert!(directory.headless_scan_complete());

    assert_eq!(directory.startup_dispatch_handles(), Ok(Vec::new()));
    let mut handed_out: Vec<String> = first.into_iter().chain(second).collect();
    handed_out.sort();
    handed_out.dedup();
    assert_eq!(handed_out.len(), 2, "no handle is handed out twice");
}

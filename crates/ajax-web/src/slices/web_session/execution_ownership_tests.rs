use super::execution_ownership::ExecutionOwnership;
use super::test_support::{self, fake_acp_fixture, BlockingSessionDirectory};
use super::{SessionActivity, SessionStorage, TaskSessionDirectory};
use crate::adapters::web_session_acp::with_test_acp_program;
use crate::adapters::web_session_store::{try_load, try_save_meta};
use ajax_core::models::AgentClient;
use ajax_core::registry::OwnerClaim;
use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

type Meta<'a> = (&'a str, &'a str, &'a str);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

fn spawn_sleep_helper(seconds: &str) -> Child {
    Command::new("sleep")
        .arg(seconds)
        .stdin(Stdio::null())
        .spawn()
        .expect("spawn sleep helper")
}

fn stop_sleep_helper(mut child: Child) {
    child.kill().expect("kill sleep helper");
    child.wait().expect("wait on sleep helper");
}

fn claim_foreign_owner(dir: &Path, pid: i64) -> OwnerClaim {
    SessionStorage::under(dir.to_path_buf())
        .registry_store()
        .claim_execution_owner("other", pid, now_ms(), 30_000)
        .unwrap()
}

fn save(storage: &SessionStorage, dir: &Path, handle: &str, meta: Meta<'_>) -> io::Result<()> {
    let store = storage.registry_store();
    let (harness, session, model) = meta;
    try_save_meta(&store, dir, handle, harness, Some(session), model)
}

fn assert_saved(storage: &SessionStorage, dir: &Path, handle: &str, meta: Meta<'_>) {
    let store = storage.registry_store();
    let (harness, session, model) = meta;
    let saved =
        try_load::<serde_json::Value>(&store, dir, handle, harness).expect("load session metadata");
    assert_eq!(saved.harness, harness);
    assert_eq!(saved.acp_session_id.as_deref(), Some(session));
    assert_eq!(saved.model, model);
}

#[test]
fn second_directory_takes_over_and_fences_the_first_lease() {
    let dir = test_support::scratch_dir("exec-ownership-same-process");
    let first_storage = SessionStorage::under(dir.clone());
    let first = ExecutionOwnership::new(first_storage.clone());
    assert!(first.ensure_owner().is_ok());

    let second = ExecutionOwnership::new(SessionStorage::under(dir));
    assert!(second.ensure_owner().is_ok());
    let store = first_storage.registry_store();
    let renewed = store.heartbeat_execution_owner(first.boot_id(), now_ms());
    assert!(!renewed.unwrap());

    first.heartbeat();
    let err = first.check().expect_err("lease must be lost");
    assert!(err.contains("ownership lost"), "{err}");
}

#[test]
fn healthy_ownership_survives_repeated_ensure_and_heartbeats() {
    let dir = test_support::scratch_dir("exec-ownership-healthy");
    let ownership = ExecutionOwnership::new(SessionStorage::under(dir));
    assert!(ownership.ensure_owner().is_ok());
    assert!(ownership.ensure_owner().is_ok());

    for _ in 0..5 {
        ownership.heartbeat();
    }

    assert!(ownership.check().is_ok());
}

#[test]
fn directory_writes_before_first_claim_issue_1327() {
    let dir = test_support::scratch_dir("exec-ownership-before-claim");
    let directory = TaskSessionDirectory::new(SessionStorage::under(dir.clone()));
    let meta = ("codex", "idle-session", "idle-model");
    for (index, storage) in directory.execution_storages_for_test().iter().enumerate() {
        let handle = format!("web/before-claim-{index}");
        save(storage, &dir, &handle, meta).expect("an unclaimed directory allows idle writes");
        assert_saved(storage, &dir, &handle, meta);
    }
    drop(directory);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn takeover_fences_directory_and_recovery_writes_issue_1327() {
    let dir = test_support::scratch_dir("exec-ownership-fenced-writes");
    let first = TaskSessionDirectory::new(SessionStorage::under(dir.clone()));
    first.startup_dispatch_handles().unwrap();
    let before = ("codex", "original-session", "original-model");
    for (index, storage) in first.execution_storages_for_test().iter().enumerate() {
        let handle = format!("web/fenced-{index}");
        save(storage, &dir, &handle, before).expect("first owner commits");
        assert_saved(storage, &dir, &handle, before);
    }

    let store = SessionStorage::under(dir.clone()).registry_store();
    let boot = first.ownership_boot_id();
    let renewed = store.heartbeat_execution_owner(&boot, 0);
    assert!(renewed.unwrap());
    let second = TaskSessionDirectory::new(first.execution_storages_for_test()[0].clone());
    second.startup_dispatch_handles().expect("stale takeover");
    assert_ne!(first.ownership_boot_id(), second.ownership_boot_id());

    let after = ("claude", "current-session", "current-model");
    let stale = ("claude", "stale-session", "stale-model");
    let olds = first.execution_storages_for_test();
    let news = second.execution_storages_for_test();
    for (index, (old, new)) in olds.iter().zip(news).enumerate() {
        let handle = format!("web/fenced-{index}");
        let error = save(old, &dir, &handle, stale).unwrap_err();
        assert!(error.to_string().contains("fenced"), "{error}");
        assert_saved(new, &dir, &handle, before);

        save(new, &dir, &handle, after).expect("current storage commits");
        assert_saved(new, &dir, &handle, after);
    }
    drop((first, second));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn foreign_owner_refuses_while_alive_and_is_replaced_after_it_dies() {
    let dir = test_support::scratch_dir("exec-ownership-live-foreign");
    let child = spawn_sleep_helper("30");
    let pid = child.id() as i64;
    let claim = claim_foreign_owner(&dir, pid);
    assert!(matches!(claim, OwnerClaim::Acquired { .. }));

    for lost in [false, true] {
        let ownership = ExecutionOwnership::new(SessionStorage::under(dir.clone()));
        if lost {
            ownership.mark_lost_for_test();
            ownership.heartbeat();
            assert!(ownership.check().is_err());
        }
        let err = ownership.ensure_owner().unwrap_err();
        assert!(err.contains("another Ajax web host"), "{err}");
        assert!(err.contains(&pid.to_string()), "{err}");
    }

    stop_sleep_helper(child);
    for lost in [false, true] {
        let ownership = ExecutionOwnership::new(SessionStorage::under(dir.clone()));
        if lost {
            ownership.mark_lost_for_test();
            ownership.heartbeat();
            assert!(ownership.check().is_ok());
        }
        assert!(ownership.ensure_owner().is_ok(), "dead owner replaced");
    }
}

#[test]
fn dropping_ownership_releases_the_lease() {
    let dir = test_support::scratch_dir("exec-ownership-drop");
    let store = SessionStorage::under(dir.clone()).registry_store();
    let ownership = ExecutionOwnership::new(SessionStorage::under(dir));
    assert!(ownership.ensure_owner().is_ok());
    drop(ownership);

    let claim = store
        .claim_execution_owner("x", 1, now_ms(), 30_000)
        .unwrap();
    assert!(matches!(claim, OwnerClaim::Acquired { previous: None }));
}

#[test]
fn unreadable_store_reports_unreadable_and_repeated_heartbeat_errors_lose_the_lease() {
    let dir = test_support::scratch_dir("exec-ownership-unreadable");
    std::fs::create_dir_all(dir.join("ajax.db")).expect("create bogus db dir");
    let ownership = ExecutionOwnership::new(SessionStorage::under(dir.clone()));

    let err = ownership.ensure_owner().unwrap_err();
    assert!(err.contains("stored session is unreadable"), "{err}");
    assert!(err.contains("ownership unavailable"), "{err}");

    ownership.heartbeat();
    assert!(ownership.check().is_ok());
    ownership.heartbeat();
    assert!(ownership.check().is_ok());
    ownership.heartbeat();
    let err = ownership.check().unwrap_err();
    assert!(err.contains("ownership lost"), "{err}");

    std::fs::remove_dir_all(dir.join("ajax.db")).expect("remove bogus db dir");
    ownership.heartbeat();
    assert!(ownership.check().is_ok());
}

#[test]
fn acquire_retry_recovers_a_lost_lease() {
    let dir = test_support::scratch_dir("exec-ownership-lost-acquire-retry");
    let ownership = ExecutionOwnership::new(SessionStorage::under(dir));
    ownership.mark_lost_for_test();
    assert!(ownership.ensure_owner().is_ok());
    assert!(ownership.check().is_ok());
}

#[test]
fn recovered_turns_that_fail_to_report_are_retried_on_the_next_heartbeat() {
    let dir = test_support::scratch_dir("exec-ownership-requeue");
    let directory = TaskSessionDirectory::new(SessionStorage::under(dir.clone()));

    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    directory.set_report_session_activity(Arc::new(move |_: &str, _: SessionActivity| {
        count.fetch_add(1, Ordering::SeqCst) > 0
    }));
    directory.requeue_recovered_handles_for_test(vec!["web/requeue".to_string()]);

    directory.heartbeat_execution_ownership();
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the first report succeeds");
    directory.heartbeat_execution_ownership();
    assert_eq!(calls.load(Ordering::SeqCst), 2, "retried after a failure");
    directory.heartbeat_execution_ownership();
    assert_eq!(calls.load(Ordering::SeqCst), 2, "reports once");

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lost_ownership_refuses_prompts_and_leaves_the_transcript_unchanged() {
    let dir = test_support::scratch_dir("exec-ownership-prompt-refused");
    let handle = "web/exec-ownership-prompt-refused";
    let directory = BlockingSessionDirectory::new(dir.clone());

    with_test_acp_program(&fake_acp_fixture(), || {
        directory
            .acquire(handle, &dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        let (before, cursor) = directory.read_from(handle, 0);
        let foreign = ExecutionOwnership::new(SessionStorage::under(dir.clone()));
        assert!(foreign.ensure_owner().is_ok());
        directory.inner().heartbeat_execution_ownership();

        let err = directory
            .submit_prompt_with_id(handle, "p1".to_string(), "hello".to_string())
            .expect_err("a lost lease must refuse");
        assert!(err.contains("ownership lost"), "{err}");

        let (after, next) = directory.read_from(handle, 0);
        assert_eq!((after, next), (before, cursor), "unchanged");
    });
    drop(directory);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn healthy_heartbeat_retries_an_incomplete_startup_sweep_issue_1326() {
    use super::process_identity;
    use crate::adapters::web_session_store::{
        prompt_ledger,
        prompt_ledger::{PromptLedger, PromptPhase},
        record_child_identity,
    };
    use ajax_core::registry::SqliteRegistryStore;

    let dir = test_support::scratch_dir("exec-ownership-sweep-retry");
    let store = SqliteRegistryStore::new(dir.join("ajax.db"));
    let child = spawn_sleep_helper("60");
    let pid = child.id() as i64;
    let token = process_identity::start_token(pid).unwrap();
    let identity = Some((pid, token));
    record_child_identity(&store, &dir, "handle", "acp", identity, "foreign-boot")
        .expect("record child identity");
    let mut ledger = PromptLedger::default();
    ledger.upsert_queued("p1".into(), "text".into(), "prompt".into(), Vec::new());
    assert!(ledger.mark_dispatching("p1"));
    prompt_ledger::try_persist(&store, &dir, "handle", &ledger).expect("persist ledger");

    let guard = prompt_ledger::ForcePersistFailGuard::enable();
    let ownership = ExecutionOwnership::new(SessionStorage::under(dir.clone()));
    assert!(ownership.ensure_owner().is_ok(), "claim succeeds");
    assert!(ownership.take_recovered_handles().is_empty());

    drop(guard);
    ownership.heartbeat();
    let handles = ownership.take_recovered_handles();
    assert_eq!(handles, vec!["handle".to_string()], "recovers once");
    let stored = prompt_ledger::try_load(&store, &dir, "handle").expect("load ledger");
    assert_eq!(stored.entry("p1").unwrap().phase, PromptPhase::Interrupted);

    ownership.heartbeat();
    assert!(ownership.take_recovered_handles().is_empty());
    stop_sleep_helper(child);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_entry_for_acquire_keeps_worker_free_while_owner_claim_blocks_issue_1787() {
    use super::TaskSessionDirectory;
    use ajax_core::registry::SqliteRegistryStore;
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = test_support::scratch_dir("issue-1787");
    let db_path = dir.join("ajax.db");
    let store = SqliteRegistryStore::new(&db_path);
    store.load_tasks_only().expect("initialize registry schema");

    let (lock_ready_tx, lock_ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let db_for_lock = db_path.clone();
    let lock_holder = std::thread::spawn(move || {
        let connection = rusqlite::Connection::open(&db_for_lock).expect("open db for lock");
        connection
            .execute_batch("BEGIN IMMEDIATE")
            .expect("begin immediate");
        let _ = lock_ready_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_millis(1_500));
    });

    lock_ready_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("lock holder ready");

    let directory = TaskSessionDirectory::new(SessionStorage::under(dir.clone()));
    let handle = "web/issue-1787".to_string();
    let acquire = tokio::spawn(async move { directory.ensure_entry_for_acquire(&handle).await });

    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !acquire.is_finished(),
        "ensure_entry_for_acquire must still be waiting on the write lock"
    );

    let (progress_tx, progress_rx) = mpsc::channel();
    tokio::spawn(async move {
        let _ = progress_tx.send(());
    });
    let progressed = progress_rx.recv_timeout(Duration::from_millis(300)).is_ok();

    drop(release_tx);
    let _ = lock_holder.join();
    let _ = acquire.await;

    let _ = std::fs::remove_dir_all(dir);

    assert!(
        progressed,
        "ensure_entry_for_acquire must not block the tokio worker while owner claim waits on SQLite"
    );
}

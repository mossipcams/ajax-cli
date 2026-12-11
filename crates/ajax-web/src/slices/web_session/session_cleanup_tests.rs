use super::session_cleanup::{
    is_session_owned, owned_session_handles, prune_stale_persisted_sessions,
};
use super::test_support::{has_message, scratch_dir, BlockingSessionDirectory};
use super::SessionStorage;
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use crate::adapters::web_session_store;
use ajax_core::models::{AgentClient, LifecycleStatus};
use std::collections::HashSet;

fn note(text: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "message",
        "role": "agent",
        "text": text,
    })
}

fn transcript(dir: &std::path::Path, handle: &str) -> Vec<serde_json::Value> {
    web_session_store::load::<serde_json::Value>(dir, handle).events
}

fn acquire_held(directory: &BlockingSessionDirectory, dir: &std::path::Path, handles: &[&str]) {
    let script = super::test_support::fake_acp_fixture();
    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            for handle in handles {
                directory
                    .acquire(handle, dir, "auto", AgentClient::Cursor)
                    .expect("acquire session");
            }
        });
    });
}

fn assert_session(
    dir: &std::path::Path,
    directory: &BlockingSessionDirectory,
    handle: &str,
    kept: Option<&str>,
) {
    let live = directory.inner().has_live_entry(handle);
    let events = transcript(dir, handle);
    match kept {
        Some(text) => {
            assert!(live, "owned session must stay live");
            assert!(events.contains(&note(text)), "transcript must survive");
        }
        None => {
            assert!(!live, "unowned session must be shut down");
            assert!(events.is_empty(), "unowned transcript must be deleted");
        }
    }
}

#[test]
fn issue_977_startup_prunes_only_unowned_persisted_sessions() {
    let dir = scratch_dir("startup-prune");
    let handle = "web/fix-login";
    let stale_handle = "web/stale-dropped";
    web_session_store::append_events(&dir, handle, &[note("keep")]);
    web_session_store::append_events(&dir, stale_handle, &[note("drop")]);
    let mut task = crate::test_support::fix_login_task();
    task.lifecycle_status = LifecycleStatus::Reviewable;
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let owned = owned_session_handles(&context);
    let everything = HashSet::from([handle.to_string(), stale_handle.to_string()]);
    let storage = SessionStorage::under(dir.clone());

    assert!(prune_stale_persisted_sessions(&storage, &everything).is_empty());
    assert_eq!(
        prune_stale_persisted_sessions(&storage, &owned),
        vec![stale_handle.to_string()]
    );
    assert_eq!(transcript(&dir, handle), vec![note("keep")]);
    assert!(
        transcript(&dir, stale_handle).is_empty(),
        "stale transcript must be deleted at startup"
    );

    let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn issue_977_owned_child_handles_survive_startup_prune() {
    let dir = scratch_dir("startup-prune-child");
    let parent = "web/fix-login";
    let child = format!("{parent}~ab12");
    let orphan_child = "web/stale-dropped~cd34";
    web_session_store::append_events(&dir, &child, &[note("keep")]);
    web_session_store::append_events(&dir, orphan_child, &[note("drop")]);
    let owned = HashSet::from([parent.to_string()]);
    let storage = SessionStorage::under(dir.clone());

    assert_eq!(
        prune_stale_persisted_sessions(&storage, &owned),
        vec![orphan_child.to_string()]
    );
    assert!(prune_stale_persisted_sessions(&storage, &owned).is_empty());
    assert_eq!(transcript(&dir, &child), vec![note("keep")]);
    assert!(
        transcript(&dir, orphan_child).is_empty(),
        "unowned child transcript must be deleted at startup"
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn issue_977_removed_tasks_are_not_session_owners() {
    let mut task = crate::test_support::fix_login_task();
    task.lifecycle_status = LifecycleStatus::Removed;
    let context = crate::test_support::context_with_tasks(&["web"], vec![task]);

    assert!(!is_session_owned(&context, "web/fix-login"));
    assert!(owned_session_handles(&context).is_empty());
}

#[test]
fn issue_977_drop_cleanup_isolates_handle_reuse() {
    let dir = scratch_dir("drop-reuse");
    let handle = "web/reuse-handle";
    web_session_store::append_events(&dir, handle, &[note("old transcript")]);
    let directory = BlockingSessionDirectory::new(dir.clone());
    acquire_held(&directory, &dir, &[handle]);
    directory
        .submit_prompt(handle, "before drop".to_string())
        .expect("prompt before drop");

    directory.cleanup_session(handle);
    assert!(
        !web_session_store::session_path(&dir, handle).exists(),
        "drop cleanup must delete persisted transcript"
    );

    acquire_held(&directory, &dir, &[handle]);
    let (events, _) = directory.read_from(handle, 0);
    assert!(
        !has_message(&events, "agent", "old transcript")
            && !has_message(&events, "agent", "before drop"),
        "reused handle must not replay the dropped task's transcript"
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn issue_1436_registry_reload_shuts_down_live_sessions_for_unowned_handles() {
    let dir = scratch_dir("reload-unowned");
    let kept = "web/kept";
    let dropped = "web/dropped";
    web_session_store::append_events(&dir, kept, &[note("kept transcript")]);
    web_session_store::append_events(&dir, dropped, &[note("dropped transcript")]);
    let directory = BlockingSessionDirectory::new(dir.clone());
    acquire_held(&directory, &dir, &[kept, dropped]);
    let owned: HashSet<String> = [kept.to_string()].into_iter().collect();
    let is_owned = |handle: &str| owned.contains(handle);

    let runtime = directory.runtime_handle();
    runtime.block_on(directory.inner().cleanup_unowned(is_owned));

    assert_session(&dir, &directory, dropped, None);
    assert_session(&dir, &directory, kept, Some("kept transcript"));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn issue_1436_handle_owned_again_before_cleanup_keeps_its_session() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = scratch_dir("reowned");
    let recreated = "web/recreated";
    web_session_store::append_events(&dir, recreated, &[note("recreated transcript")]);
    let directory = BlockingSessionDirectory::new(dir.clone());
    acquire_held(&directory, &dir, &[recreated]);
    let checks = AtomicUsize::new(0);
    let owned_after_first_check = |_: &str| checks.fetch_add(1, Ordering::SeqCst) > 0;

    directory
        .runtime_handle()
        .block_on(directory.inner().cleanup_unowned(owned_after_first_check));

    assert!(
        checks.load(Ordering::SeqCst) > 1,
        "ownership must be re-checked before the actor is shut down"
    );
    assert_session(&dir, &directory, recreated, Some("recreated transcript"));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn issue_1436_registry_reload_keeps_sessions_when_every_handle_is_owned() {
    let dir = scratch_dir("reload-owned");
    let first = "web/first";
    let second = "web/second";
    web_session_store::append_events(&dir, first, &[note("first transcript")]);
    web_session_store::append_events(&dir, second, &[note("second transcript")]);
    let directory = BlockingSessionDirectory::new(dir.clone());
    acquire_held(&directory, &dir, &[first, second]);
    let owned: HashSet<String> = [first.to_string(), second.to_string()]
        .into_iter()
        .collect();

    directory.runtime_handle().block_on(
        directory
            .inner()
            .cleanup_unowned(|handle| owned.contains(handle)),
    );

    assert_session(&dir, &directory, first, Some("first transcript"));
    assert_session(&dir, &directory, second, Some("second transcript"));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn issue_1436_ownership_check_runs_without_the_sessions_lock() {
    use std::{sync::mpsc, sync::Arc, time::Duration};

    let dir = scratch_dir("lock-order");
    let handle = "web/lock-order";
    web_session_store::append_events(&dir, handle, &[note("unowned transcript")]);
    let directory = BlockingSessionDirectory::new(dir.clone());
    acquire_held(&directory, &dir, &[handle]);

    let inner = Arc::clone(directory.inner());
    let probe = Arc::clone(&inner);
    let runtime = directory.runtime_handle();
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        runtime.block_on(inner.cleanup_unowned(move |candidate| {
            probe.has_live_entry(candidate);
            false
        }));
        let _ = done.send(());
    });
    finished
        .recv_timeout(Duration::from_secs(10))
        .expect("cleanup must not call is_owned while holding the sessions lock");

    assert_session(&dir, &directory, handle, None);

    let _ = std::fs::remove_dir_all(dir);
}

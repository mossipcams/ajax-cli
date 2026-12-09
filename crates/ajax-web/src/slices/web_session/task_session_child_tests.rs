use super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::SessionStorage;
use crate::adapters::web_session_acp::with_test_acp_program;

use ajax_core::models::AgentClient;

fn acquire(dir: &std::path::Path, handle: &str, directory: &BlockingSessionDirectory) -> u32 {
    directory
        .acquire(handle, dir, "auto", AgentClient::Cursor)
        .expect("acquire");
    let pid = directory.child_id(handle).expect("child id");
    let run = SessionStorage::under(dir.to_path_buf())
        .registry_store()
        .latest_run_for_task(handle)
        .unwrap()
        .unwrap();
    assert_eq!(run.child, Some((pid as i64, pid as i64)));
    let expected_token = super::process_identity::start_token(pid as i64);
    assert!(expected_token.is_some());
    assert_eq!(run.child_started, expected_token);
    assert_eq!(
        run.owner_boot_id,
        Some(directory.inner().ownership_boot_id())
    );
    pid
}

#[test]
fn acquire_records_the_child_identity_and_respawn_updates_the_pid() {
    let dir = scratch_dir("child-identity");
    let handle = "web/child-identity";
    let directory = BlockingSessionDirectory::new(dir.clone());

    with_test_acp_program(&fake_acp_fixture(), || {
        let pid = acquire(&dir, handle, &directory);
        directory.kill_host_for_test(handle);
        let respawned = acquire(&dir, handle, &directory);
        assert_ne!(pid, respawned);
    });

    let _ = std::fs::remove_dir_all(dir);
}

use super::*;

#[test]
fn cockpit_refresh_that_drops_a_task_shuts_down_its_live_session() {
    use crate::adapters::web_session_acp::with_test_acp_program;
    use crate::slices::web_session::test_support as session_support;
    use ajax_core::models::AgentClient;

    let worktree = session_support::scratch_dir("unowned-refresh-worktree");
    let handle = "web/fix-login";
    let state = state_with_bridge_and_task(TestBridge {
        drop_task_on_refresh: Some(handle.to_string()),
        ..TestBridge::default()
    });
    let directory = Arc::clone(&state.task_session_directory);
    let rt = tokio::runtime::Runtime::new().expect("test runtime");

    with_test_acp_program(&session_support::fake_acp_fixture(), || {
        rt.block_on(directory.acquire(handle, &worktree, "auto", AgentClient::Cursor))
    })
    .expect("acquire before refresh");
    assert!(directory.has_live_entry(handle));
    rt.block_on(refresh_cockpit_and_cache(&state, RefreshTier::Live, false));
    rt.block_on(async {
        for _ in 0..200 {
            if !directory.has_live_entry(handle) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    assert!(!directory.has_live_entry(handle), "live session ended");
}

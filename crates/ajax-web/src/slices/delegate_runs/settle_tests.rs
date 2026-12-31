use super::super::super::test_support::{scratch_dir, BlockingSessionDirectory};
use super::super::routes::RouteFailure;
use super::super::{
    fixtures::delegate_run, insert_for_test, native::Native, route_health, routes, ParentTask,
    TaskSessionDirectory,
};
use super::handle_failure;
use crate::slices::web_session::SessionStorage;
use ajax_core::{adapters::agent::PI_DEFAULT_MODEL, registry::DelegateRunState};
use std::{path::PathBuf, sync::Arc};

#[tokio::test]
async fn cancelled_run_does_not_cool_its_route_down() {
    route_health::reset_cooldowns();
    let state_dir = std::env::temp_dir().join(format!(
        "ajax-settle-cancel-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let directory = Arc::new(TaskSessionDirectory::new(SessionStorage::under(
        state_dir.clone(),
    )));
    let parent = ParentTask {
        handle: "web/swarm".to_string(),
        worktree_path: PathBuf::from("/tmp/unused-worktree"),
    };
    let run = delegate_run("web/swarm", "run-cancel-cool", DelegateRunState::Running);
    let mut run = run;
    run.harness = "pi".to_string();
    run.model = PI_DEFAULT_MODEL.to_string();
    run.routing_json = serde_json::json!({
        "ajax": { "auto": true, "reason": "local first" }
    })
    .to_string();
    insert_for_test(directory.as_ref(), &run);
    directory
        .storage
        .registry_store()
        .update_delegate_run_state(
            "run-cancel-cool",
            DelegateRunState::Cancelled,
            None,
            1,
            None,
        )
        .unwrap();
    let native = Native::from_routing(&run.routing_json);
    handle_failure(
        &directory,
        &parent,
        &run,
        &native,
        RouteFailure::Unavailable,
        "local model server is down (503)",
        false,
    )
    .await;
    assert!(
        route_health::down_reason(&routes::route_id("pi", PI_DEFAULT_MODEL)).is_none(),
        "cancelled run must not cool its route"
    );
    let _ = std::fs::remove_dir_all(state_dir);
}

#[test]
fn cancelled_run_is_not_requeued() {
    let dir = scratch_dir("delegate-runs-cancelled-not-requeued");
    let directory = BlockingSessionDirectory::new(dir.clone());
    let mut run = delegate_run("web/swarm", "run-cancelled", DelegateRunState::Cancelled);
    run.artifacts_json = serde_json::json!({ "prompt": "ping" }).to_string();
    directory
        .inner()
        .storage
        .registry_store()
        .create_delegate_run(&run)
        .unwrap();
    let requeued = directory
        .inner()
        .storage
        .registry_store()
        .requeue_delegate_run("run-cancelled", "cursor", "composer-2.5", "{}", 1)
        .unwrap();
    assert!(!requeued);
    let stored = directory
        .inner()
        .storage
        .registry_store()
        .delegate_run("run-cancelled")
        .unwrap()
        .unwrap();
    assert_eq!(stored.state, DelegateRunState::Cancelled);
    assert_eq!(stored.harness, "cursor");
    let _ = std::fs::remove_dir_all(dir);
}

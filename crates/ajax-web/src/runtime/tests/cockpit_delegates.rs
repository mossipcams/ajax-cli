use super::{app_with, context_with_task, get, json_of, TestBridge};
use ajax_core::registry::{DelegateRun, DelegateRunState};
use axum::http::StatusCode;

const TASK: &str = "web/fix-login";
const WINDOW_MS: i64 = 10 * 60 * 1000;

fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn store(
    state: &super::super::WebAppState<super::OkRunner, TestBridge>,
) -> ajax_core::registry::SqliteRegistryStore {
    crate::slices::web_session::SessionStorage::under((*state.state_dir).clone()).registry_store()
}

fn insert_run(state: &super::super::WebAppState<super::OkRunner, TestBridge>, run: DelegateRun) {
    store(state).create_delegate_run(&run).unwrap();
}

fn row(
    run_id: &str,
    state: DelegateRunState,
    updated_unix_ms: i64,
    group_id: Option<&str>,
    node_key: Option<&str>,
    prompt: &str,
) -> DelegateRun {
    DelegateRun {
        session_handle: format!("{TASK}~{run_id}"),
        updated_unix_ms,
        created_unix_ms: updated_unix_ms.saturating_sub(1),
        group_id: group_id.map(str::to_string),
        node_key: node_key.map(str::to_string),
        artifacts_json: serde_json::json!({ "prompt": prompt }).to_string(),
        scope_json: serde_json::to_string(&["crates/ajax-web".to_string()]).unwrap(),
        ..crate::slices::web_session::delegate_run_fixtures::delegate_run(TASK, run_id, state)
    }
}

fn card_delegates(body: &serde_json::Value) -> &serde_json::Value {
    body["cards"]
        .as_array()
        .and_then(|cards| cards.iter().find(|card| card["qualified_handle"] == TASK))
        .expect("parent task card")
        .get("delegates")
        .expect("delegates field")
}

#[tokio::test]
async fn cockpit_payload_includes_active_delegate_child() {
    let now = unix_ms();
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "cockpit-delegate-active",
    );
    insert_run(
        &state,
        row(
            "run-live",
            DelegateRunState::Running,
            now,
            None,
            None,
            "active child",
        ),
    );
    let response = get(&app, &cookie, "/api/cockpit").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let delegates = card_delegates(&body).as_array().expect("delegates array");
    assert_eq!(delegates.len(), 1);
    assert_eq!(delegates[0]["run_id"], "run-live");
    assert_eq!(delegates[0]["session_handle"], format!("{TASK}~run-live"));
    assert_eq!(delegates[0]["state"], "running");
    assert!(body["cards"]
        .as_array()
        .expect("cards")
        .iter()
        .all(|card| card["qualified_handle"] != delegates[0]["session_handle"]));
}

#[tokio::test]
async fn cockpit_payload_hides_finished_delegate_outside_ten_minute_window() {
    let now = unix_ms();
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "cockpit-delegate-window",
    );
    insert_run(
        &state,
        row(
            "recent",
            DelegateRunState::Completed,
            now - 60_000,
            None,
            None,
            "recent",
        ),
    );
    insert_run(
        &state,
        row(
            "stale",
            DelegateRunState::Completed,
            now - WINDOW_MS - 1,
            None,
            None,
            "stale",
        ),
    );
    let body = json_of(get(&app, &cookie, "/api/cockpit").await).await;
    let run_ids = card_delegates(&body)
        .as_array()
        .expect("delegates array")
        .iter()
        .map(|row| row["run_id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(run_ids, vec!["recent"]);
}

#[tokio::test]
async fn cockpit_payload_keeps_latest_group_node_attempt_only() {
    let now = unix_ms();
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "cockpit-delegate-dedupe",
    );
    insert_run(
        &state,
        row(
            "attempt-1",
            DelegateRunState::Failed,
            now - 120_000,
            Some("plan"),
            Some("api"),
            "first try",
        ),
    );
    insert_run(
        &state,
        row(
            "attempt-2",
            DelegateRunState::Running,
            now,
            Some("plan"),
            Some("api"),
            "second try",
        ),
    );
    let body = json_of(get(&app, &cookie, "/api/cockpit").await).await;
    let delegates = card_delegates(&body).as_array().expect("delegates array");
    assert_eq!(delegates.len(), 1);
    assert_eq!(delegates[0]["run_id"], "attempt-2");
    assert_eq!(delegates[0]["label"], "api");
}

#[tokio::test]
async fn cockpit_payload_includes_ungrouped_delegate_child() {
    let now = unix_ms();
    let (state, cookie, app) = app_with(
        context_with_task(),
        TestBridge::default(),
        "cockpit-delegate-ungrouped",
    );
    insert_run(
        &state,
        row(
            "solo",
            DelegateRunState::Queued,
            now,
            None,
            None,
            "  \n  polish UI\n",
        ),
    );
    let body = json_of(get(&app, &cookie, "/api/cockpit").await).await;
    let delegates = card_delegates(&body).as_array().expect("delegates array");
    assert_eq!(delegates.len(), 1);
    assert_eq!(delegates[0]["label"], "polish UI");
    assert_eq!(delegates[0]["group_id"], serde_json::Value::Null);
}

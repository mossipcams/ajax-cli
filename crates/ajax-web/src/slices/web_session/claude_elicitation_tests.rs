use std::path::Path;

use super::test_support::{self, BlockingSessionDirectory};
use super::SessionServerEvent::{ElicitationRequest, Message};
use crate::adapters::web_session_acp::with_test_claude_sdk_module;
use ajax_core::models::AgentClient;

const HANDLE: &str = "web/claude-elicit";

fn run_claude_elicitation(expected: &str, action: impl FnOnce(&BlockingSessionDirectory, &str)) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_claude_sdk.mjs");
    with_test_claude_sdk_module(&fixture, || {
        let state_dir = test_support::scratch_dir("claude-elicit");
        let dir = BlockingSessionDirectory::new(state_dir.clone());
        let worktree = state_dir.join("wt");
        std::fs::create_dir_all(&worktree).expect("create worktree dir");
        dir.acquire(HANDLE, &worktree, "auto", AgentClient::Claude)
            .expect("acquire must succeed");
        dir.submit_prompt_with_id(HANDLE, "p1".into(), "ELICIT go".into())
            .expect("submit p1");
        let mut request_id = None;
        test_support::pump_until(&dir, HANDLE, std::time::Duration::from_secs(10), |events| {
            request_id = events.iter().find_map(|event| match event {
                ElicitationRequest { request_id: id, .. } => Some(id.clone()),
                _ => None,
            });
            request_id.is_some()
        });
        action(&dir, request_id.expect("elicitation request id").as_str());
        test_support::pump_until(&dir, HANDLE, std::time::Duration::from_secs(10), |events| {
            events.iter().any(|event| match event {
                Message { role, text, .. } => role == "agent" && text.contains(expected),
                _ => false,
            })
        });
        let _ = std::fs::remove_dir_all(&state_dir);
    });
}

#[test]
fn claude_elicitation_accept_finishes_the_turn() {
    run_claude_elicitation(r#"elicit:accept:{"name":"Ada"}"#, |dir, request_id| {
        let content = serde_json::json!({ "name": "Ada" });
        let rt = tokio::runtime::Runtime::new().unwrap();
        let inner = dir.inner();
        rt.block_on(inner.answer_elicitation(HANDLE, request_id, "accept", Some(content)))
            .expect("answer elicitation");
    });
}

#[test]
fn claude_cancel_resolves_a_pending_elicitation() {
    run_claude_elicitation("elicit:cancel", |dir, _| {
        dir.cancel(HANDLE, false).expect("cancel");
    });
}

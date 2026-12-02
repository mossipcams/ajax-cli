use std::path::{Path, PathBuf};
use std::time::Duration;

use ajax_core::models::AgentClient;

use crate::adapters::web_session_acp::with_test_claude_sdk_module;

use super::test_support::{self, BlockingSessionDirectory};
use super::SessionServerEvent;

const HANDLE: &str = "web/claude-stop";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_claude_sdk.mjs")
}

fn agent_said(events: &[SessionServerEvent], expected: &str) -> bool {
    events.iter().any(|event| {
        matches!(event, SessionServerEvent::Message { role, text, .. }
            if role == "agent" && text.contains(expected))
    })
}

fn cancelled_turn_ends(events: &[SessionServerEvent]) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(event, SessionServerEvent::TurnEnd { stop_reason }
                if stop_reason.as_deref() == Some("cancelled"))
        })
        .count()
}

#[test]
fn stop_kills_a_turn_that_ignores_interrupt() {
    with_test_claude_sdk_module(&fixture(), || {
        let state_dir = test_support::scratch_dir("claude-stop");
        let dir = BlockingSessionDirectory::new(state_dir.clone());
        let worktree = state_dir.join("wt");
        std::fs::create_dir_all(&worktree).expect("create worktree dir");
        dir.acquire(HANDLE, &worktree, "auto", AgentClient::Claude)
            .expect("acquire must succeed");
        dir.submit_prompt_with_id(HANDLE, "p1".into(), "please WEDGE".into())
            .expect("submit p1");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(10), |events| {
            agent_said(events, "wedged")
        });

        dir.cancel(HANDLE, true).expect("cancel");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(4), |events| {
            cancelled_turn_ends(events) == 1
        });
        let (events, _) = dir.read_from(HANDLE, 0);
        assert!(
            events.iter().any(|event| matches!(event,
                SessionServerEvent::Message { role, text, .. }
                    if role == "note" && text.contains("restarted"))),
            "a forced stop must say the agent was restarted: {events:?}"
        );

        dir.submit_prompt_with_id(HANDLE, "p2".into(), "hello".into())
            .expect("submit p2 after the forced stop");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(10), |events| {
            agent_said(events, "ok")
        });
    });
}

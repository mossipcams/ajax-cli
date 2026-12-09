use std::{path::Path, time::Duration};

use ajax_core::models::AgentClient;

use crate::adapters::web_session_acp::with_test_claude_sdk_module;

use super::test_support::{self, BlockingSessionDirectory};
use super::SessionServerEvent::ToolCall;
use super::ToolContent;

const HANDLE: &str = "web/native-diff-write";

#[test]
fn claude_write_tool_call_keeps_its_diff_after_the_result_update() {
    let state_dir = test_support::scratch_dir("native-diff-write");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_claude_sdk.mjs");
    with_test_claude_sdk_module(&fixture, || {
        let worktree = state_dir.join("wt");
        std::fs::create_dir_all(&worktree).expect("create worktree dir");
        let dir = BlockingSessionDirectory::new(state_dir);
        dir.acquire(HANDLE, &worktree, "auto", AgentClient::Claude)
            .expect("acquire must succeed");
        dir.submit_prompt_with_id(HANDLE, "p1".into(), "TOOL go".to_string())
            .expect("submit p1");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(20), |events| {
            events
                .iter()
                .any(|event| matches!(event, ToolCall { status, .. } if status == "completed"))
        });
        let mut events = dir.read_from(HANDLE, 0).0.into_iter().rev();
        let Some(settled) = events.find_map(|event| match event {
            ToolCall { content, .. } if !content.is_empty() => Some(content),
            _ => None,
        }) else {
            panic!("the Write call must reach the wire with its diff block");
        };
        assert!(
            matches!(
                settled.as_slice(),
                [ToolContent::Diff { path, old_text: None, new_text }, ToolContent::Text { text }]
                    if path == "x" && new_text == "x" && text == "wrote x"
            ),
            "the settled content must keep the Write diff and the tool result text: {settled:?}"
        );
    });
}

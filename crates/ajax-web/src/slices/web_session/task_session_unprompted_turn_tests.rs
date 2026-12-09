use std::{path::Path, time::Duration};

use ajax_core::models::AgentClient;

use crate::adapters::{web_session_acp::with_test_claude_sdk_module, web_session_store};

use super::test_support::{has_message, pump_until, scratch_dir, BlockingSessionDirectory};
use super::SessionServerEvent::{self, Message, TurnEnd};

const HANDLE: &str = "web/claude-wakeup";

#[test]
fn unprompted_wakeup_turns_stay_separate_issue_1559() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_claude_sdk.mjs");
    with_test_claude_sdk_module(&fixture, || {
        let state_dir = scratch_dir("claude-wakeup");
        let dir = BlockingSessionDirectory::new(state_dir.clone());
        let worktree = state_dir.join("wt");
        std::fs::create_dir_all(&worktree).expect("create worktree dir");
        dir.acquire(HANDLE, &worktree, "auto", AgentClient::Claude)
            .expect("acquire must succeed");
        dir.submit_prompt_with_id(HANDLE, "p1".into(), "WAKEUP go".into())
            .expect("submit p1");
        pump_until(&dir, HANDLE, Duration::from_secs(10), |events| {
            has_message(events, "agent", "C.")
        });

        let stored = web_session_store::load::<SessionServerEvent>(&state_dir, HANDLE);
        let messages: Vec<(usize, &str, &str)> = stored
            .events
            .iter()
            .enumerate()
            .filter(|(_, event)| matches!(event, Message { role, .. } if role == "agent"))
            .filter_map(|(index, event)| match event {
                Message { text, item_id, .. } => Some((index, text.as_str(), item_id.as_str())),
                _ => None,
            })
            .collect();
        let texts: Vec<&str> = messages.iter().map(|(_, text, _)| *text).collect();
        assert_eq!(texts, ["A.", "B.", "C."], "{texts:?}");
        let mut item_ids: Vec<&str> = messages.iter().map(|(_, _, id)| *id).collect();
        item_ids.sort_unstable();
        item_ids.dedup();
        assert_eq!(item_ids.len(), 3, "each turn its own item: {messages:?}");

        let index_of = |want: &str| match messages.iter().find(|message| message.1 == want) {
            Some(message) => message.0,
            None => panic!("missing {want} message"),
        };
        let (from, to) = (index_of("B."), index_of("C."));
        let between = &stored.events[from..to];
        assert!(between.iter().any(|event| matches!(event, TurnEnd { .. })));

        let _ = std::fs::remove_dir_all(&state_dir);
    });
}

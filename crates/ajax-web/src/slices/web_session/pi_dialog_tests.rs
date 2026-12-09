use std::{path::Path, time::Duration};

use ajax_core::{models::AgentClient, registry::SqliteRegistryStore};

use crate::adapters::web_session_acp::with_test_pi_program;
use crate::adapters::web_session_store::prompt_ledger::{try_load, PromptPhase};

use super::test_support::{self, BlockingSessionDirectory};
use super::SessionServerEvent;

const HANDLE: &str = "web/pi-dialog";

#[test]
fn pi_confirm_dialog_reaches_the_browser_and_answer_finishes_the_turn() {
    let state_dir = test_support::scratch_dir("pi-dialog");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_pi_rpc.js");
    with_test_pi_program(&fixture, &["--ui-confirm"], || {
        let dir = BlockingSessionDirectory::new(state_dir.clone());
        dir.acquire(HANDLE, &state_dir, "auto", AgentClient::Pi)
            .expect("acquire must succeed");
        dir.submit_prompt_with_id(HANDLE, "p1".into(), "go".into())
            .expect("submit p1");
        let mut request_id = None;
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(5), |events| {
            request_id = events.iter().find_map(|event| match event {
                SessionServerEvent::ElicitationRequest { request_id: id, .. } => Some(id.clone()),
                _ => None,
            });
            request_id.is_some()
        });
        let request_id = request_id.expect("elicitation request id");
        let content = serde_json::json!({ "confirmed": true });
        let inner = dir.inner();
        let answer = inner.answer_elicitation(HANDLE, &request_id, "accept", Some(content));
        dir.runtime_handle().block_on(answer).expect("answer sent");
        let store = SqliteRegistryStore::new(state_dir.join("ajax.db"));
        let ledger = || try_load(&store, &state_dir, HANDLE).expect("ledger load");
        let phase = |id: &str| ledger().entry(id).map(|entry| entry.phase);
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(5), |events| {
            test_support::has_message(events, "agent", "confirmed:true")
                && phase("p1") == Some(PromptPhase::Completed)
        });
        assert_eq!(phase("p1"), Some(PromptPhase::Completed), "still running");
        let _ = std::fs::remove_dir_all(&state_dir);
    });
}

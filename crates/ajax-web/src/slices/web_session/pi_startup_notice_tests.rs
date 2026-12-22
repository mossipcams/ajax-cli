use std::path::Path;

use ajax_core::models::AgentClient;

use crate::adapters::web_session_acp::with_test_pi_program;

use super::test_support::{scratch_dir, BlockingSessionDirectory};
use super::SessionServerEvent;

const HANDLE: &str = "web/pi-startup";
const STARTUP_TEXT: &str = "log_cleanup: removed 1 daily logs";

#[test]
fn pi_startup_notify_is_not_an_agent_turn_issue_1840() {
    let state_dir = scratch_dir("pi-startup");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_pi_rpc.js");
    with_test_pi_program(&fixture, &["--startup-notify"], || {
        let dir = BlockingSessionDirectory::new(state_dir.clone());
        dir.acquire(HANDLE, &state_dir, "auto", AgentClient::Pi)
            .expect("acquire must succeed");
        for _ in 0..40 {
            dir.pump(HANDLE);
        }
        let (events, _) = dir.read_from(HANDLE, 0);
        assert!(
            !events.iter().any(|event| {
                matches!(
                    event,
                    SessionServerEvent::Message { role, ..  } if role == "agent"
                )
            }),
            "startup must not create an agent turn: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, SessionServerEvent::TurnEnd { .. })),
            "startup must not end a phantom turn: {events:?}"
        );
        assert!(
            events.iter().any(|event| {
                matches!(
                    event,
                    SessionServerEvent::Message { role, text, ..  }
                        if role == "note" && text == STARTUP_TEXT
                )
            }),
            "startup notify may appear as a host note: {events:?}"
        );
        let attach = dir.runtime_handle().block_on(dir.inner().attach_snapshot(
            HANDLE,
            "auto".to_string(),
            None,
        ));
        assert_eq!(attach.snapshot.turn_state, "idle");
        assert!(!attach.snapshot.agent_pending);
        let _ = std::fs::remove_dir_all(&state_dir);
    });
}

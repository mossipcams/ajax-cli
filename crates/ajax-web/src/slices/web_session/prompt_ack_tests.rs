use super::task_session_exit::begin_failure_events;
use super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::SessionServerEvent::{self, Error};
use crate::adapters::web_session_acp::with_test_acp_program;
use crate::adapters::web_session_store::prompt_ledger::{self, PromptLedger, PromptPhase};
use ajax_core::models::AgentClient;
use std::path::{Path, PathBuf};

fn ack_count(events: &[SessionServerEvent], id: &str) -> usize {
    let acked = SessionServerEvent::PromptAccepted {
        client_message_id: id.to_string(),
    };
    events.iter().filter(|event| **event == acked).count()
}

fn interrupted(label: &str, id: &str) -> (PathBuf, String) {
    let dir = scratch_dir(label);
    let handle = format!("web/{label}");
    let mut ledger = PromptLedger::default();
    ledger.upsert_queued(id.to_string(), "hold".into(), "hold".into(), Vec::new());
    assert!(ledger.mark_dispatching(id));
    prompt_ledger::persist(&dir, &handle, &ledger).expect("seed ledger");
    (dir, handle)
}

fn recovered_session(dir: &Path, handle: &str, id: &str) -> BlockingSessionDirectory {
    with_test_acp_program(&fake_acp_fixture(), || {
        let directory = BlockingSessionDirectory::new(dir.to_path_buf());
        let acquired = directory.acquire(handle, dir, "auto", AgentClient::Cursor);
        acquired.expect("acquire");
        let (events, _) = directory.read_from(handle, 0);
        assert_eq!(ack_count(&events, id), 1);
        directory
    })
}

#[test]
fn interrupted_prompt_is_acknowledged_once_and_not_again_on_reconnect() {
    let (dir, handle) = interrupted("prompt-ack-interrupted", "interrupted-1");
    let directory = recovered_session(&dir, &handle, "interrupted-1");
    let loaded = prompt_ledger::load(&dir, &handle).expect("load ledger");
    let phase = loaded.entry("interrupted-1").map(|entry| entry.phase);
    assert_eq!(phase, Some(PromptPhase::Interrupted));
    drop(directory);
    drop(recovered_session(&dir, &handle, "interrupted-1"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn resent_interrupted_prompt_is_acknowledged_directly() {
    let (dir, handle) = interrupted("prompt-ack-resend-interrupted", "interrupted-2");
    let directory = recovered_session(&dir, &handle, "interrupted-2");
    let resend = directory.submit_prompt_with_id(&handle, "interrupted-2".into(), "hold".into());
    let error = resend.expect_err("a resent interrupted prompt is refused");
    assert!(error.contains("interrupted"), "{error}");
    let (events, _) = directory.read_from(&handle, 0);
    assert_eq!(ack_count(&events, "interrupted-2"), 2, "the resend acks");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn begin_failure_acknowledges_only_unacknowledged_ids_and_always_reports_the_error() {
    for (id, text, acknowledged, acks, total) in [
        (Some("fail-1"), "boom", false, 1, 2),
        (Some("queued-1"), "queued prompt failed", true, 0, 1),
        (None, "boom", false, 0, 1),
    ] {
        let events = begin_failure_events(id, text.to_string(), acknowledged);
        let acked = ack_count(&events, id.unwrap_or_default());
        assert_eq!((events.len(), acked), (total, acks));
        assert!(matches!(events.last(), Some(Error { message }) if message.as_str() == text));
    }
}

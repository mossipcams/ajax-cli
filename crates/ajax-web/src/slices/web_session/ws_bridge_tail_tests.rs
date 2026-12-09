use super::task_session::AttachSnapshot;
use super::test_support::{fake_acp_fixture, has_message, scratch_dir, BlockingSessionDirectory};
use super::ws_bridge::{outbound_frames, should_skip_replayed_envelopes};
use super::{
    apply_client_message, SessionClientMessage, SessionEventEnvelope, SessionServerEvent,
    SessionSnapshot,
};
use crate::adapters::web_session_acp::with_test_acp_program;
use ajax_core::models::AgentClient;
use std::path::Path;

const RESTARTED: &str = "Agent restarted.";

fn with_tail_session<F>(label: &str, body: F)
where
    F: FnOnce(&BlockingSessionDirectory, &Path, &str),
{
    let dir = scratch_dir(label);
    let handle = format!("web/{label}");
    let directory = BlockingSessionDirectory::new(dir.clone());
    with_test_acp_program(&fake_acp_fixture(), || body(&directory, &dir, &handle));
    let _ = std::fs::remove_dir_all(&dir);
}

fn acquire(directory: &BlockingSessionDirectory, dir: &Path, handle: &str) {
    directory
        .acquire(handle, dir, "auto", AgentClient::Cursor)
        .expect("acquire");
}

fn attach(
    directory: &BlockingSessionDirectory,
    handle: &str,
    cursor: Option<usize>,
) -> AttachSnapshot {
    let pending = directory
        .inner()
        .attach_snapshot(handle, "auto".to_string(), cursor);
    directory.runtime_handle().block_on(pending)
}

fn tail_seed(directory: &BlockingSessionDirectory, dir: &Path, handle: &str) {
    let mut generation = directory.generation(handle);
    let raw = r#"{"type":"prompt","text":"tail-nonce","clientMessageId":"prompt-tail"}"#;
    send_client_message(directory, dir, handle, raw, &mut generation);
    directory.pump(handle);
}

fn send_client_message(
    directory: &BlockingSessionDirectory,
    dir: &Path,
    handle: &str,
    raw: &str,
    generation: &mut u64,
) {
    let message: SessionClientMessage = serde_json::from_str(raw).expect("client message");
    let applied = apply_client_message(directory.inner(), handle, dir, message, generation, None);
    directory
        .runtime_handle()
        .block_on(applied)
        .expect("client message over an attached socket");
}

#[test]
fn tail_attach_replay_follows_client_cursor() {
    let cases = [
        ("tail-attach-tail", None, true, true, 0usize),
        ("tail-attach-resume", Some(1), false, false, 1usize),
    ];
    for (label, cursor, transcript_present, skip_when_tail, first_cursor) in cases {
        with_tail_session(label, |directory, dir, handle| {
            acquire(directory, dir, handle);
            tail_seed(directory, dir, handle);
            let attach = attach(directory, handle, cursor);
            assert_eq!(attach.snapshot.transcript.is_some(), transcript_present);
            let skip = should_skip_replayed_envelopes(true, &attach.snapshot);
            assert_eq!(skip, skip_when_tail);
            assert!(!should_skip_replayed_envelopes(false, &attach.snapshot));
            assert!(!attach.replayed.is_empty());
            assert_eq!(attach.replayed[0].cursor, first_cursor);
            assert!(attach.replayed.iter().all(|env| env.cursor >= first_cursor));

            let snapshot_cursor = attach.snapshot.cursor;
            tail_seed(directory, dir, handle);
            let batch =
                directory.collect_outbound(handle, snapshot_cursor, directory.generation(handle));
            assert!(
                !batch.events.is_empty(),
                "live event after the attach must flow"
            );
            assert_eq!(batch.events[0].cursor, snapshot_cursor);
        });
    }
}

fn ready_envelope(cursor: usize) -> SessionEventEnvelope {
    SessionEventEnvelope::new(
        cursor,
        SessionServerEvent::Ready {
            model: "auto".to_string(),
            busy: false,
        },
    )
}

fn outbound_frame_events(count: usize) -> Vec<SessionEventEnvelope> {
    (0..count).map(ready_envelope).collect()
}

fn outbound_frame_snapshot(with_transcript: bool) -> SessionSnapshot {
    let chrome = super::protocol::SessionChrome {
        session_config_options: None,
        available_commands: None,
        prompt_capabilities: None,
        session_title: None,
    };
    let mut snapshot = SessionSnapshot::new(
        0,
        "auto".to_string(),
        false,
        with_transcript,
        None,
        None,
        chrome,
    );
    if with_transcript {
        snapshot = snapshot.with_transcript(vec![ready_envelope(0)], Some(0));
    }
    snapshot
}

#[test]
fn outbound_frames_drops_replay_only_for_tail_snapshot_with_transcript() {
    let cases = [
        (None, 2usize, true, true),
        (Some(true), 3, true, false),
        (Some(true), 3, false, true),
        (Some(false), 2, true, true),
    ];
    for (with_transcript, event_count, tail_snapshot, events_kept) in cases {
        let snapshot = with_transcript.map(outbound_frame_snapshot);
        let events = outbound_frame_events(event_count);
        let (out_snapshot, out_events) =
            outbound_frames(snapshot.clone(), events.clone(), tail_snapshot);
        assert_eq!(out_snapshot, snapshot);
        let expected = if events_kept { events } else { Vec::new() };
        assert_eq!(out_events, expected);
    }
}

#[test]
fn attached_socket_control_messages_keep_host_note() {
    let cases = [
        ("restart-1574", r#"{"type":"restart"}"#, RESTARTED),
        ("retry-restore", r#"{"type":"retry_restore"}"#, RESTARTED),
        (
            "start-fresh",
            r#"{"type":"start_fresh"}"#,
            "Context cleared.",
        ),
    ];
    for (label, raw, expected_note) in cases {
        with_tail_session(label, |directory, dir, handle| {
            acquire(directory, dir, handle);
            let attach = attach(directory, handle, None);
            let mut generation = attach.generation;
            send_client_message(directory, dir, handle, raw, &mut generation);
            let batch = directory.collect_outbound(handle, attach.snapshot.cursor, generation);
            assert!(
                !batch.events.is_empty() || batch.snapshot.is_some(),
                "attached socket keeps receiving events after {label}"
            );
            let (events, _) = directory.read_from(handle, 0);
            assert!(has_message(&events, "note", expected_note));
        });
    }
}

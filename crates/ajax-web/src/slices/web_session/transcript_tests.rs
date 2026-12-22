use super::transcript::{
    already_noted, context_reset_note, is_superseded_marker, slot_must_replace, TranscriptLog,
};
use crate::adapters::web_session_store::{self, MAX_LOG_EVENTS};
use crate::slices::web_session::SessionServerEvent;

fn message(item_id: &str, text: &str, message_id: Option<String>) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: "agent".to_string(),
        text: text.to_string(),
        content_blocks: Vec::new(),
        item_id: item_id.to_string(),
        message_id,
        at_ms: None,
    }
}

fn stamped_agent_message(item_id: &str, text: &str, at_ms: i64) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: "agent".to_string(),
        text: text.to_string(),
        content_blocks: Vec::new(),
        item_id: item_id.to_string(),
        message_id: None,
        at_ms: Some(at_ms),
    }
}

fn note(text: &str) -> SessionServerEvent {
    message(&format!("t-{text}"), text, None)
}

fn version(item_id: &str, text: &str) -> SessionServerEvent {
    message(item_id, text, Some(format!("m-{item_id}-{text}")))
}

fn marker(item_id: &str) -> SessionServerEvent {
    message(item_id, "", None)
}

fn log_of(events: &[SessionServerEvent]) -> TranscriptLog {
    let mut log = TranscriptLog::default();
    log.append(events.to_vec());
    log
}

fn permission_request(request_id: &str, title: &str) -> SessionServerEvent {
    SessionServerEvent::PermissionRequest {
        request_id: request_id.to_string(),
        title: Some(title.to_string()),
        detail: None,
    }
}

fn permission_resolved(request_id: &str) -> SessionServerEvent {
    SessionServerEvent::PermissionResolved {
        request_id: request_id.to_string(),
        approved: true,
    }
}

#[test]
fn the_context_reset_note_is_host_commentary_and_is_written_once() {
    let note = context_reset_note();
    let SessionServerEvent::Message { role, .. } = &note else {
        panic!("expected a message event, got {note:?}");
    };
    assert_eq!(role, "note", "an agent role would mark the thread busy");
    let mut log = TranscriptLog::default();
    assert!(!already_noted(&log, &note));
    log.append(vec![note.clone()]);
    assert!(already_noted(&log, &note), "written twice");
}

#[test]
fn slot_must_replace_only_when_child_is_unhealthy() {
    assert!(!slot_must_replace(true, false), "healthy child is leased");
    assert!(slot_must_replace(false, false), "dead child must replace");
    assert!(slot_must_replace(true, true), "exited host must replace");
}

#[test]
fn each_cursor_replays_only_the_events_it_has_not_seen() {
    let mut log = log_of(&[note("one"), note("two")]);
    assert_eq!(log.read_from(0), (vec![note("one"), note("two")], 2));
    assert!(log.read_from(2).0.is_empty());
    let (first, cursor) = log.read_from(0);
    assert_eq!(log.read_from(0), (first, cursor));
    log.append(vec![note("three")]);
    assert_eq!(log.read_from(cursor), (vec![note("three")], 3));
}

#[test]
fn trimming_keeps_cursors_absolute_and_resumes_at_the_oldest_kept_event() {
    let ids = 0..MAX_LOG_EVENTS + 10;
    let padded: Vec<_> = ids.map(|i| note(&i.to_string())).collect();
    let log = log_of(&padded);
    assert_eq!((log.events.len(), log.dropped), (MAX_LOG_EVENTS, 10));
    let (events, next) = log.read_from(0);
    assert_eq!((events.len(), &events[0]), (MAX_LOG_EVENTS, &note("10")));
    assert_eq!(next, MAX_LOG_EVENTS + 10);
}

#[test]
fn read_from_omits_resolved_permission_requests_and_keeps_unresolved_ones() {
    let resolved = permission_resolved("7");
    let mut log = log_of(&[permission_request("7", "Run tests?"), resolved.clone()]);
    log.append(vec![permission_request("9", "Deploy?")]);
    let expected = vec![resolved, permission_request("9", "Deploy?")];
    assert_eq!(log.read_from(0).0, expected);
}

#[test]
fn disk_backed_read_from_honors_dropped_offset() {
    let dir = std::env::temp_dir().join(format!("ajax-web-transcript-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ids = 0..MAX_LOG_EVENTS + 5;
    let events: Vec<_> = ids.map(|i| note(&i.to_string())).collect();
    web_session_store::append_events(&dir, "web/fix-login", &events);
    let loaded = web_session_store::load::<SessionServerEvent>(&dir, "web/fix-login");
    assert_eq!((loaded.dropped, loaded.events.len()), (5, MAX_LOG_EVENTS));
    let (events, next) = TranscriptLog::from_events(loaded.events, loaded.dropped).read_from(0);
    assert_eq!((events.len(), &events[0]), (MAX_LOG_EVENTS, &note("5")));
    assert_eq!(next, MAX_LOG_EVENTS + 5);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn is_superseded_marker_accepts_markers_and_rejects_real_messages_other_events_and_empty_item_ids()
{
    assert!(is_superseded_marker(&marker("i1")));
    assert!(!is_superseded_marker(&marker("")));
    assert!(!is_superseded_marker(&version("i1", "hello")));
    assert!(!is_superseded_marker(&SessionServerEvent::UsageReset));
}

#[test]
fn superseded_cursors_pick_the_newest_real_version_per_item_and_skip_markers() {
    let mut log = log_of(&[version("i1", "v1"), note("b")]);
    log.append(vec![version("i1", "v2"), version("i2", "v1")]);
    let unknown = log.superseded_cursors_for(&[version("i3", "x")]);
    assert_eq!(unknown, Vec::<usize>::new());
    let cursors = log.superseded_cursors_for(&[version("i1", "v3"), version("i2", "v2")]);
    assert_eq!(cursors, vec![2, 3]);
    log.mark_superseded(&[0]);
    let older_marked = log.superseded_cursors_for(&[version("i1", "v3")]);
    assert_eq!(older_marked, vec![2]);
    log.mark_superseded(&[2]);
    let marked = log.superseded_cursors_for(&[version("i1", "v3")]);
    assert_eq!(marked, Vec::<usize>::new());
}

#[test]
fn superseded_cursors_are_sorted_deduped_and_absolute() {
    let ids = 0..MAX_LOG_EVENTS;
    let padded: Vec<_> = ids.map(|i| note(&format!("pad-{i}"))).collect();
    let mut log = log_of(&padded);
    log.append(vec![version("i1", "v1")]);
    log.append(vec![version("i2", "v1"), version("i2", "v2")]);
    let batch = [version("i1", "v2"), version("i2", "v3"), version("i2", "x")];
    let cursors = log.superseded_cursors_for(&batch);
    assert_eq!(cursors, vec![MAX_LOG_EVENTS, MAX_LOG_EVENTS + 2]);
}

#[test]
fn mark_superseded_writes_the_marker_in_place_and_keeps_cursors_stable() {
    let mut log = log_of(&[version("i1", "v1"), note("b"), version("i2", "v9")]);
    let next = log.absolute_next_cursor();
    log.mark_superseded(&[0, 1, 3, 99]);
    let expected = vec![marker("i1"), marker("t-b"), version("i2", "v9")];
    assert_eq!(log.events, expected);
    assert_eq!((log.dropped, log.absolute_next_cursor()), (0, next));
}

#[test]
fn reads_skip_markers_but_keep_the_absolute_cursors_of_other_events() {
    let mut log = log_of(&[version("i1", "v1"), note("b")]);
    let cursors = log.superseded_cursors_for(&[version("i1", "v2")]);
    assert_eq!(cursors, vec![0]);
    log.mark_superseded(&cursors);
    log.append(vec![version("i1", "v2")]);
    assert_eq!(log.read_from(0), (vec![note("b"), version("i1", "v2")], 3));
    let (envelopes, next) = log.read_from_enveloped(0);
    let seen: Vec<_> = envelopes.iter().map(|e| (e.cursor, &e.payload)).collect();
    assert_eq!(seen, vec![(1, &note("b")), (2, &version("i1", "v2"))]);
    assert_eq!(next, 3);
}

#[test]
fn marker_for_matches_the_committed_log_without_mutating_it() {
    let mut original = version("i1", "v1");
    if let SessionServerEvent::Message { content_blocks, .. } = &mut original {
        content_blocks.push(super::output_content::OutputContentBlockWire::Image {
            mime_type: "image/png".into(),
            uri: None,
            data: Some("payload".into()),
        });
    }
    let reset = SessionServerEvent::UsageReset;
    let mut log = TranscriptLog::from_events(vec![original.clone(), reset.clone()], 5);
    assert_eq!(log.marker_for(4), None);
    assert_eq!(log.marker_for(6), None);
    assert_eq!(log.marker_for(7), None);
    assert_eq!(log.marker_for(usize::MAX), None);
    let replacement = log.marker_for(5).unwrap();
    assert_eq!(replacement, marker("i1"));
    assert_eq!(log.events[0], original);
    let next = log.absolute_next_cursor();
    log.mark_superseded(&[4, 5, 6, 7, usize::MAX]);
    assert_eq!(log.events, vec![replacement, reset]);
    assert_eq!((log.dropped, log.absolute_next_cursor()), (5, next));
    log.append(vec![version("i1", "v2")]);
    let (events, cursor) = log.read_from_enveloped(5);
    let last = events.last().unwrap();
    assert_eq!((last.cursor, cursor), (7, 8));
    assert_eq!(last.payload, version("i1", "v2"));
}

#[test]
fn message_at_ms_survives_transcript_storage_and_replay() {
    let at_ms = 1_735_000_000_123i64;
    let event = stamped_agent_message("i9", "stored time", at_ms);
    let dir = std::env::temp_dir().join(format!("ajax-web-at-ms-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    web_session_store::append_events(&dir, "web/at-ms", std::slice::from_ref(&event));
    let loaded = web_session_store::load::<SessionServerEvent>(&dir, "web/at-ms");
    assert_eq!(loaded.events.len(), 1);
    assert_eq!(loaded.events[0], event);
    let (replayed, _) = TranscriptLog::from_events(loaded.events, loaded.dropped).read_from(0);
    assert_eq!(replayed, vec![event]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn stamp_messages_for_persist_reuses_at_ms_for_the_same_item_id() {
    let first_at = 1_735_000_111_222i64;
    let log = log_of(&[stamped_agent_message("i1", "v1", first_at)]);
    let mut updated = message("i1", "v2", Some("m2".to_string()));
    log.stamp_messages_for_persist(std::slice::from_mut(&mut updated));
    let SessionServerEvent::Message { at_ms, text, .. } = updated else {
        panic!("expected message");
    };
    assert_eq!(text, "v2");
    assert_eq!(at_ms, Some(first_at));
}

use super::protocol::{PendingPermission, SessionChrome, SessionEventEnvelope, SessionSnapshot};
use super::replay::{
    attach_inline_tail, build_attach, pending_permission, plan_replay, read_before,
    TAIL_EVENT_LIMIT,
};
use super::transcript::TranscriptLog;
use crate::adapters::web_session_store::MAX_LOG_EVENTS;
use crate::slices::web_session::output_content::OutputContentBlockWire;
use crate::slices::web_session::SessionServerEvent;

type Attached = (SessionSnapshot, Vec<SessionEventEnvelope>);

fn message(role: &str, text: &str) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: role.to_string(),
        text: text.to_string(),
        content_blocks: Vec::new(),
        item_id: format!("{role}-{text}"),
        message_id: None,
        at_ms: None,
    }
}

fn note(text: &str) -> SessionServerEvent {
    message("agent", text)
}

fn user_note(text: &str) -> SessionServerEvent {
    message("user", text)
}

fn texts(values: &[&str]) -> Vec<SessionServerEvent> {
    values.iter().map(|text| note(text)).collect()
}

fn notes(prefix: &str, count: usize) -> Vec<SessionServerEvent> {
    (0..count)
        .map(|index| note(&format!("{prefix}-{index}")))
        .collect()
}

fn permission_request(request_id: &str) -> SessionServerEvent {
    SessionServerEvent::PermissionRequest {
        request_id: request_id.to_string(),
        title: Some("Run?".to_string()),
        detail: None,
    }
}

fn permission_resolved(request_id: &str, approved: bool) -> SessionServerEvent {
    SessionServerEvent::PermissionResolved {
        request_id: request_id.to_string(),
        approved,
    }
}

fn log_of(events: Vec<SessionServerEvent>) -> TranscriptLog {
    let mut log = TranscriptLog::default();
    log.append(events);
    log
}

fn attach(log: &TranscriptLog, cursor: Option<usize>) -> Attached {
    build_attach(
        log,
        "auto".to_string(),
        false,
        cursor,
        SessionChrome::default(),
    )
}

fn reset_snapshot(next: usize) -> SessionSnapshot {
    SessionSnapshot::new(
        next,
        "auto".to_string(),
        false,
        true,
        None,
        None,
        SessionChrome::default(),
    )
}

fn snapshot_events(snapshot: &SessionSnapshot) -> Vec<SessionEventEnvelope> {
    snapshot
        .transcript
        .clone()
        .expect("snapshot carries transcript")
}

fn cursors(events: &[SessionEventEnvelope]) -> Vec<usize> {
    events.iter().map(|env| env.cursor).collect()
}

#[test]
fn plan_replay_resets_from_start_or_replay_floor_issue_1031() {
    let log = log_of(notes("n", MAX_LOG_EVENTS + 3));
    assert!(log.dropped > 0);
    let dropped = log.dropped;
    for (cursor, expected_from) in [(None, 0usize), (Some(0), dropped)] {
        let plan = plan_replay(cursor, &log);
        assert!(plan.reset, "cursor {cursor:?}");
        assert_eq!(plan.from, expected_from, "cursor {cursor:?}");
    }
}

#[test]
fn reconnect_replays_after_cursor_into_resumable_snapshot_without_transcript() {
    let log = log_of(vec![note("one"), note("two")]);
    let plan = plan_replay(Some(1), &log);
    assert!(!plan.reset);
    assert_eq!(plan.from, 1);
    let (events, _) = log.read_from(plan.from);
    assert_eq!(events, vec![note("two")]);
    let (snapshot, replayed) = attach(&log, Some(1));
    assert!(!snapshot.reset);
    assert!(snapshot.transcript.is_none());
    assert!(snapshot.transcript_from.is_none());
    assert_eq!(replayed.len(), 1);
    assert_eq!(replayed[0].cursor, 1);
}

#[test]
fn resolved_permission_is_not_pending_after_reconnect_issue_1018() {
    let mut log = log_of(vec![permission_request("p1")]);
    log.append(vec![permission_resolved("p1", true)]);
    let (snapshot, _) = attach(&log, None);
    assert!(snapshot.pending_permission.is_none());
}

#[test]
fn filtered_permissions_keep_absolute_cursors() {
    let mut events = vec![note("before")];
    events.push(permission_request("p1"));
    events.push(permission_resolved("p1", true));
    events.push(note("after"));
    let log = log_of(events);
    let (envelopes, _) = log.read_from_enveloped(0);
    assert_eq!(envelopes.len(), 3);
    assert_eq!(envelopes[0].cursor, 0);
    assert_eq!(envelopes[1].cursor, 2);
    assert_eq!(envelopes[2].cursor, 3);
}

#[test]
fn reset_snapshot_carries_retained_transcript_in_cursor_order() {
    for dropped in [0, 5] {
        let log = TranscriptLog::from_events(vec![note("one"), note("two")], dropped);
        let (snapshot, replayed) = attach(&log, None);
        assert!(snapshot.reset);
        let transcript = snapshot_events(&snapshot);
        assert_eq!(transcript, replayed);
        assert_eq!(transcript.len(), 2);
        assert_eq!(transcript[0].cursor, dropped);
        assert_eq!(transcript[1].cursor, dropped + 1);
        assert_eq!(snapshot.transcript_from, Some(dropped));
    }
}

#[test]
fn empty_reset_snapshot_carries_empty_transcript_and_cursor_bounds() {
    let log = TranscriptLog::default();
    let (snapshot, replayed) = attach(&log, None);
    assert!(snapshot.reset);
    assert_eq!(snapshot.transcript, Some(Vec::new()));
    assert!(replayed.is_empty());
    let next = log.dropped + log.events.len();
    assert_eq!(snapshot.transcript_from, Some(next));
    assert_eq!(snapshot.transcript_floor, Some(log.dropped));
}

#[test]
fn reset_snapshot_carries_only_tail_with_transcript_from_and_floor() {
    let log = log_of(notes("n", MAX_LOG_EVENTS + 3));
    assert!(log.dropped > 0);
    let (snapshot, replayed) = attach(&log, Some(0));
    assert!(snapshot.reset);
    let transcript = snapshot_events(&snapshot);
    assert_eq!(transcript.len(), TAIL_EVENT_LIMIT);
    let first_cursor = log.dropped + MAX_LOG_EVENTS - TAIL_EVENT_LIMIT;
    assert_eq!(transcript.first().map(|env| env.cursor), Some(first_cursor));
    assert_eq!(snapshot.transcript_from, Some(first_cursor));
    assert_eq!(snapshot.transcript_floor, Some(log.dropped));
    assert_eq!(replayed.len(), MAX_LOG_EVENTS);
    assert_eq!(replayed.first().map(|env| env.cursor), Some(log.dropped));
}

#[test]
fn open_permission_older_than_tail_limit_stays_inside_transcript() {
    let mut events = vec![permission_request("p1")];
    events.extend(notes("tail", TAIL_EVENT_LIMIT + 100));
    let log = log_of(events);
    assert!(log.events.len() > TAIL_EVENT_LIMIT);
    let (snapshot, replayed) = attach(&log, None);
    assert!(snapshot.reset);
    assert!(snapshot.pending_permission.is_some());
    let transcript = snapshot_events(&snapshot);
    assert_eq!(transcript, replayed);
    assert_eq!(transcript.len(), TAIL_EVENT_LIMIT + 101);
    assert_eq!(snapshot.transcript_from, Some(0));
    assert!(matches!(
        transcript[0].payload,
        SessionServerEvent::PermissionRequest { ref request_id, .. }
            if request_id == "p1"
    ));
}

#[test]
fn cold_attach_sends_only_a_small_recent_window_of_a_long_transcript() {
    let mut events = notes("old", 800);
    events.push(user_note("go"));
    events.extend(notes("agent", 199));
    let log = log_of(events);
    let (snapshot, _) = attach(&log, None);
    let transcript = snapshot_events(&snapshot);
    assert_eq!(transcript.len(), 200);
    assert_eq!(snapshot.transcript_from, Some(800));
    assert_eq!(snapshot.transcript_floor, Some(0));
}

#[test]
fn reset_tail_snaps_back_to_user_message_boundary() {
    let mut events = vec![user_note("go")];
    events.extend(notes("agent", TAIL_EVENT_LIMIT + 9));
    let log = log_of(events);
    assert!(log.events.len() > TAIL_EVENT_LIMIT);
    let (snapshot, _) = attach(&log, None);
    let transcript = snapshot_events(&snapshot);
    assert_eq!(transcript.len(), TAIL_EVENT_LIMIT + 10);
    assert_eq!(transcript.first().map(|env| env.cursor), Some(0));
    assert!(matches!(
        transcript[0].payload,
        SessionServerEvent::Message { ref role, ..  } if role == "user"
    ));
    assert_eq!(snapshot.transcript_from, Some(0));
}

#[test]
fn reset_tail_falls_back_to_naive_start_when_user_message_beyond_limit() {
    let mut events = vec![user_note("go")];
    events.extend(notes("agent", TAIL_EVENT_LIMIT * 2));
    let log = log_of(events);
    let (snapshot, _) = attach(&log, None);
    let transcript = snapshot_events(&snapshot);
    assert_eq!(transcript.len(), TAIL_EVENT_LIMIT);
    let first_cursor = log.dropped + log.events.len() - TAIL_EVENT_LIMIT;
    assert_eq!(transcript.first().map(|env| env.cursor), Some(first_cursor));
    assert_eq!(snapshot.transcript_from, Some(first_cursor));
}

#[test]
fn read_before_returns_preceding_events_ascending() {
    let log = log_of(texts(&["a", "b", "c", "d", "e", "f"]));
    let page = read_before(&log, 6, 3);
    assert_eq!(page.events.len(), 3);
    assert_eq!(cursors(&page.events), vec![3, 4, 5]);
    assert_eq!(page.from, 3);
    assert_eq!(page.floor, 0);
}

#[test]
fn read_before_snaps_back_to_user_message() {
    let mut events = vec![user_note("go")];
    events.extend(texts(&["a", "b", "c", "d"]));
    let log = log_of(events);
    let page = read_before(&log, 5, 4);
    assert_eq!(page.from, 0);
    assert!(matches!(
        page.events[0].payload,
        SessionServerEvent::Message { ref role, ..  } if role == "user"
    ));
    assert_eq!(page.events.len(), 5);
}

#[test]
fn read_before_stops_at_floor_when_events_dropped() {
    let log = TranscriptLog::from_events(vec![note("one"), note("two"), note("three")], 7);
    assert_eq!(log.dropped, 7);
    let page = read_before(&log, 10, 5);
    assert_eq!(page.floor, log.dropped);
    assert!(page.from >= page.floor);
    assert_eq!(cursors(&page.events), vec![7, 8, 9]);
}

#[test]
fn read_before_clamps_past_end_and_returns_empty_pages_at_bounds() {
    let log = log_of(vec![note("one"), note("two")]);
    let page = read_before(&log, 99, 3);
    assert_eq!(cursors(&page.events), vec![0, 1]);
    assert_eq!(page.from, 0);

    let page = read_before(&log, 0, 3);
    assert!(page.events.is_empty());
    assert_eq!(page.from, 0);
    assert_eq!(page.floor, 0);

    let page = read_before(&log, 2, 0);
    assert!(page.events.is_empty());
    assert_eq!(page.from, 2);
}

#[test]
fn walking_back_with_from_reproduces_full_retained_log() {
    let mut events = vec![user_note("go"), note("a"), user_note("again")];
    events.extend(texts(&["b", "c"]));
    events.push(user_note("third"));
    events.push(note("d"));
    let log = log_of(events);
    let next = log.absolute_next_cursor();
    let mut before = next;
    let mut pages: Vec<Vec<usize>> = Vec::new();
    while before > 0 {
        let page = read_before(&log, before, 2);
        assert!(!page.events.is_empty(), "walk must terminate at floor");
        assert!(page.from <= before);
        pages.push(cursors(&page.events));
        if page.from == page.floor {
            break;
        }
        before = page.from;
    }
    let collected: Vec<usize> = pages.into_iter().rev().flatten().collect();
    assert_eq!(collected, (0..next).collect::<Vec<_>>());
}

#[test]
fn read_before_empty_page_past_filtered_permissions_still_walks_to_floor() {
    let mut events = vec![user_note("go")];
    events.extend(texts(&["a", "b"]));
    events.push(permission_request("p1"));
    events.push(permission_request("p2"));
    events.push(permission_resolved("p1", true));
    events.push(permission_resolved("p2", false));
    let log = log_of(events);
    let before = 5;
    let page = read_before(&log, before, 2);
    assert!(page.events.is_empty());
    assert_eq!(page.floor, log.dropped);
    assert!(page.from < before, "empty page must make progress");

    let mut cursor = page.from;
    let mut steps = 0;
    while cursor > log.dropped {
        let next_page = read_before(&log, cursor, 2);
        assert!(next_page.from < cursor, "every page must lower the cursor");
        cursor = next_page.from;
        steps += 1;
        assert!(steps <= 8, "walk must terminate at the floor");
    }
    assert_eq!(cursor, log.dropped);
}

#[test]
fn attach_inline_tail_widens_tail_only_for_snapshot_pending_ids() {
    let mut events = vec![permission_request("p1")];
    events.extend(notes("tail", TAIL_EVENT_LIMIT + 50));
    let log = log_of(events);
    let (replayed, next) = log.read_from_enveloped(log.dropped);
    let cases = [
        ("p1", TAIL_EVENT_LIMIT + 51, 0),
        ("p2", TAIL_EVENT_LIMIT, next - TAIL_EVENT_LIMIT),
    ];
    for (request_id, expected_len, expected_from) in cases {
        let mut snapshot = reset_snapshot(next);
        snapshot.pending_permission = Some(PendingPermission {
            request_id: request_id.to_string(),
            title: None,
            detail: None,
        });
        let snapshot = attach_inline_tail(snapshot, &replayed, next, log.dropped);
        let len = snapshot_events(&snapshot).len();
        assert_eq!(len, expected_len, "pending {request_id}");
        let from = snapshot.transcript_from;
        assert_eq!(from, Some(expected_from), "{request_id}");
    }
}

#[test]
fn attach_inline_tail_empty_events_gives_empty_transcript_and_next_cursor() {
    let snapshot = attach_inline_tail(reset_snapshot(7), &[], 7, 2);
    assert_eq!(snapshot.transcript, Some(Vec::new()));
    assert_eq!(snapshot.transcript_from, Some(7));
    assert_eq!(snapshot.transcript_floor, Some(2));
}

fn stream_msg(
    text: &str,
    item_id: &str,
    blocks: Vec<OutputContentBlockWire>,
) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: "agent".to_string(),
        text: text.to_string(),
        content_blocks: blocks,
        item_id: item_id.to_string(),
        message_id: None,
        at_ms: None,
    }
}

fn resource_block(uri: &str) -> OutputContentBlockWire {
    OutputContentBlockWire::Resource {
        uri: uri.to_string(),
        mime_type: None,
        text: Some("body".to_string()),
        blob: None,
    }
}

fn message_parts(env: &SessionEventEnvelope) -> (&str, &[OutputContentBlockWire], &str) {
    match &env.payload {
        SessionServerEvent::Message {
            text,
            content_blocks,
            item_id,
            ..
        } => (text.as_str(), content_blocks.as_slice(), item_id.as_str()),
        other => panic!("expected Message payload, got {other:?}"),
    }
}

fn tool_call(call_id: &str) -> SessionServerEvent {
    SessionServerEvent::ToolCall {
        call_id: call_id.to_string(),
        title: "ls".to_string(),
        kind: "read".to_string(),
        status: "in_progress".to_string(),
        locations: Vec::new(),
        content: Vec::new(),
    }
}

#[test]
fn attach_compacts_streamed_message_versions_issue_1352() {
    let log = log_of(vec![
        user_note("go"),
        stream_msg("he", "i1", Vec::new()),
        stream_msg("hel", "i1", vec![resource_block("a")]),
        stream_msg("hello", "i1", vec![resource_block("b")]),
    ]);
    let (snapshot, _) = attach(&log, None);
    let transcript = snapshot_events(&snapshot);
    assert_eq!(transcript.len(), 2);
    assert_eq!(cursors(&transcript), vec![0, 1]);
    let (text, blocks, item_id) = message_parts(&transcript[1]);
    assert_eq!(text, "hello");
    assert_eq!(blocks.to_vec(), vec![resource_block("b")]);
    assert_eq!(item_id, "i1");
    assert_eq!(snapshot.cursor, 4);
    assert_eq!(snapshot.transcript_from, Some(0));
    assert_eq!(snapshot.transcript_floor, Some(0));
}

#[test]
fn attach_compaction_keeps_first_seen_item_order() {
    let log = log_of(vec![
        stream_msg("t1", "i1", Vec::new()),
        stream_msg("a1", "i2", Vec::new()),
        stream_msg("t2", "i1", vec![resource_block("x")]),
        stream_msg("a2", "i2", vec![resource_block("y")]),
    ]);
    let (snapshot, _) = attach(&log, None);
    let transcript = snapshot_events(&snapshot);
    assert_eq!(transcript.len(), 2);
    assert_eq!(cursors(&transcript), vec![0, 1]);
    let folded: Vec<&str> = transcript.iter().map(|env| message_parts(env).0).collect();
    assert_eq!(folded, vec!["t2", "a2"]);
    let expected = [("i1", resource_block("x")), ("i2", resource_block("y"))];
    for (env, (expected_id, expected_block)) in transcript.iter().zip(expected) {
        let (_, blocks, item_id) = message_parts(env);
        assert_eq!(item_id, expected_id);
        assert_eq!(blocks.to_vec(), vec![expected_block]);
    }
}

#[test]
fn attach_compaction_leaves_tool_calls_and_empty_item_ids_alone() {
    let log = log_of(vec![
        stream_msg("same", "", Vec::new()),
        stream_msg("same", "", Vec::new()),
        tool_call("c1"),
        tool_call("c1"),
    ]);
    let (snapshot, _) = attach(&log, None);
    let transcript = snapshot_events(&snapshot);
    assert_eq!(transcript.len(), 4);
    assert_eq!(cursors(&transcript), vec![0, 1, 2, 3]);
    for (idx, env) in transcript.iter().enumerate() {
        match &env.payload {
            SessionServerEvent::Message { text, item_id, .. } => {
                assert_eq!(text, "same");
                assert!(item_id.is_empty());
            }
            SessionServerEvent::ToolCall { call_id, .. } => {
                assert!(idx == 2 || idx == 3);
                assert_eq!(call_id, "c1");
            }
            other => panic!("unexpected payload at {idx}: {other:?}"),
        }
    }
}

#[test]
fn read_before_compacts_streamed_versions_and_keeps_from() {
    let log = log_of(vec![
        user_note("go"),
        stream_msg("he", "i1", Vec::new()),
        stream_msg("hello", "i1", vec![resource_block("z")]),
    ]);
    let page = read_before(&log, 3, 3);
    assert_eq!(page.from, 0);
    assert_eq!(page.floor, 0);
    assert_eq!(page.events.len(), 2);
    assert_eq!(cursors(&page.events), vec![0, 1]);
    let (text, blocks, item_id) = message_parts(&page.events[1]);
    assert_eq!(text, "hello");
    assert_eq!(blocks.to_vec(), vec![resource_block("z")]);
    assert_eq!(item_id, "i1");
}

#[test]
fn pending_permission_ignores_request_resolved_earlier_in_the_log() {
    let mut log = log_of(vec![permission_resolved("perm-1", true)]);
    log.append(vec![permission_request("perm-1")]);
    assert!(pending_permission(&log).is_none());
    log.append(vec![permission_request("perm-2")]);
    assert_eq!(
        pending_permission(&log).map(|pending| pending.request_id),
        Some("perm-2".to_string())
    );
}

use super::protocol::{
    parse_client_cursor, parse_tail_snapshot_flag, SessionChrome, SessionEventEnvelope,
    SessionSnapshot, SESSION_PROTOCOL_VERSION,
};
use crate::slices::web_session::{SessionClientMessage, SessionServerEvent};

fn turn_end(cursor: usize) -> SessionEventEnvelope {
    SessionEventEnvelope::new(
        cursor,
        SessionServerEvent::TurnEnd {
            stop_reason: Some("end_turn".to_string()),
        },
    )
}

fn base_snapshot(busy: bool, reset: bool) -> SessionSnapshot {
    SessionSnapshot::new(
        7,
        "composer-2.5".to_string(),
        busy,
        reset,
        None,
        None,
        SessionChrome::default(),
    )
}

#[test]
fn restart_client_message_parses_from_wire_type() {
    let message: SessionClientMessage =
        serde_json::from_str(r#"{"type":"restart"}"#).expect("restart message");
    assert_eq!(message, SessionClientMessage::Restart);
}

#[test]
fn snapshot_and_event_envelopes_serialize_protocol_v2_fields() {
    let snapshot = serde_json::to_value(base_snapshot(true, false)).unwrap();
    let event = serde_json::to_value(turn_end(3)).unwrap();
    for (json, kind, cursor) in [(&snapshot, "snapshot", 7), (&event, "event", 3)] {
        assert_eq!(json["type"], kind);
        assert_eq!(json["protocolVersion"], SESSION_PROTOCOL_VERSION);
        assert_eq!(json["cursor"], cursor);
    }
    assert_eq!(snapshot["model"], "composer-2.5");
    assert_eq!(snapshot["turnState"], "busy");
    assert_eq!(snapshot["reset"], false);
    assert_eq!(event["payload"]["type"], "turn_end");
}

#[test]
fn parse_client_cursor_reads_query_param() {
    assert_eq!(parse_client_cursor(Some("cursor=12&model=auto")), Some(12));
    assert_eq!(parse_client_cursor(Some("model=auto")), None);
}

#[test]
fn v1_message_records_without_item_id_deserialize() {
    let value = serde_json::json!({
        "type": "message",
        "role": "agent",
        "text": "legacy"
    });
    let event: SessionServerEvent = serde_json::from_value(value).unwrap();
    assert!(matches!(
        event,
        SessionServerEvent::Message { text, item_id, ..  } if text == "legacy" && item_id.is_empty()
    ));
}

#[test]
fn snapshot_transcript_keys_are_omitted_until_set_and_round_trip() {
    let base = base_snapshot(false, true);
    let unset = serde_json::to_value(&base).unwrap();
    assert!(unset.get("transcript").is_none());
    assert!(unset.get("transcriptFrom").is_none());
    assert!(unset.get("transcriptFloor").is_none());
    let legacy: SessionSnapshot = serde_json::from_value(unset).unwrap();
    assert!(legacy.transcript.is_none());
    assert!(legacy.transcript_from.is_none());
    assert!(legacy.transcript_floor.is_none());

    let empty = base.clone().with_transcript(Vec::new(), None);
    assert!(empty.transcript_from.is_none());
    let json = serde_json::to_value(&empty).unwrap();
    assert_eq!(json["transcript"], serde_json::json!([]));

    let envelope = turn_end(3);
    let mut value = serde_json::to_value(&base).unwrap();
    value["transcript"] = serde_json::json!([serde_json::to_value(&envelope).unwrap()]);
    let parsed: SessionSnapshot = serde_json::from_value(value).unwrap();
    assert_eq!(parsed.transcript, Some(vec![envelope]));
    assert!(parsed.transcript_from.is_none());

    let envelope = turn_end(1703);
    let snapshot = base
        .with_transcript(vec![envelope.clone()], Some(1703))
        .with_transcript_floor(5);
    assert_eq!(snapshot.transcript_from, Some(1703));
    assert_eq!(snapshot.transcript_floor, Some(5));
    let mut json = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(json["transcriptFrom"], 1703);
    assert_eq!(json["transcriptFloor"], 5);

    json["transcriptFrom"] = serde_json::json!(5);
    let parsed: SessionSnapshot = serde_json::from_value(json).unwrap();
    assert_eq!(parsed.transcript_from, Some(5));
    assert_eq!(parsed.transcript, Some(vec![envelope]));
}

#[test]
fn tail_snapshot_flag_requires_exact_key_and_value() {
    for (query, expected) in [
        (Some("snapshotTail=1"), true),
        (Some("cursor=5&snapshotTail=1&model=x"), true),
        (Some("snapshotTail=0"), false),
        (Some("snapshotTail=true"), false),
        (Some("snapshotTail="), false),
        (Some("snapshotTail"), false),
        (Some("xsnapshotTail=1"), false),
        (None, false),
    ] {
        assert_eq!(parse_tail_snapshot_flag(query), expected);
    }
}

#[test]
fn prompts_blocked_is_omitted_unless_the_durability_fault_blocks_prompts() {
    let base = base_snapshot(false, true)
        .with_transcript_error(Some("activity report failed".to_string()));
    let notice_only = serde_json::to_value(&base).unwrap();
    assert_eq!(notice_only["transcriptError"], "activity report failed");
    assert!(notice_only.get("promptsBlocked").is_none());

    let blocked = base.with_prompts_blocked(true);
    let mut json = serde_json::to_value(&blocked).unwrap();
    assert_eq!(json["promptsBlocked"], true);

    json.as_object_mut().unwrap().remove("promptsBlocked");
    let parsed: SessionSnapshot = serde_json::from_value(json).unwrap();
    assert!(!parsed.prompts_blocked);
}

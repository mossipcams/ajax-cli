use super::normalize::{is_stream_continuation, merge_stream_text, StreamNormalizer};
use crate::slices::web_session::SessionServerEvent;

fn message(role: &str, text: &str) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: role.to_string(),
        text: text.to_string(),
        content_blocks: Vec::new(),
        item_id: String::new(),
        message_id: None,
        at_ms: None,
    }
}

fn agent_message(text: &str) -> SessionServerEvent {
    message("agent", text)
}

fn message_parts(event: &SessionServerEvent) -> Option<(&str, &str)> {
    match event {
        SessionServerEvent::Message { text, item_id, .. } => {
            Some((item_id.as_str(), text.as_str()))
        }
        _ => None,
    }
}

fn agent_item_ids(events: &[SessionServerEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionServerEvent::Message { role, item_id, .. } if role == "agent" => {
                Some(item_id.as_str())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn merge_stream_text_appends_deltas_and_replaces_cumulative() {
    assert_eq!(merge_stream_text("hel", "lo"), "hello");
    assert_eq!(merge_stream_text("Hello", "Hello world"), "Hello world");
    assert_eq!(merge_stream_text("same", "same"), "same");
}

#[test]
fn is_stream_continuation_detects_cumulative_delta_and_sentence_chunks() {
    assert!(is_stream_continuation("hel", "lo"));
    assert!(is_stream_continuation("Hello", "Hello world"));
    assert!(is_stream_continuation("First reply.", "Second reply."));
}

#[test]
fn agent_stream_chunks_publish_one_complete_transcript_item() {
    for (chunks, expected) in [
        (["hel", "hello"], "hello"),
        (
            ["First sentence. ", "Second sentence."],
            "First sentence. Second sentence.",
        ),
    ] {
        let mut normalizer = StreamNormalizer::default();
        let events = normalizer.normalize_batch(chunks.map(agent_message).to_vec());
        assert_eq!(events.len(), 1);
        let Some((item_id, text)) = message_parts(&events[0]) else {
            panic!("expected message");
        };
        assert_eq!(text, expected);
        assert!(!item_id.is_empty());
    }
}

#[test]
fn mid_stream_telemetry_does_not_split_the_open_reply() {
    let mut normalizer = StreamNormalizer::default();
    let events = normalizer.normalize_batch(vec![
        agent_message("A wake word listens "),
        SessionServerEvent::Usage {
            used: 100,
            size: 200,
        },
        SessionServerEvent::Status {
            state: "thinking".to_string(),
            detail: None,
        },
        agent_message("for its name."),
    ]);
    let messages: Vec<(&str, &str)> = events.iter().filter_map(message_parts).collect();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].0, messages[1].0);
    assert_eq!(messages[1].1, "A wake word listens for its name.");
}

#[test]
fn tool_call_between_chunks_still_opens_a_new_reply_item() {
    let mut normalizer = StreamNormalizer::default();
    let events = normalizer.normalize_batch(vec![
        agent_message("Let me check."),
        SessionServerEvent::ToolCall {
            call_id: "c1".to_string(),
            title: "read".to_string(),
            kind: "read".to_string(),
            status: "completed".to_string(),
            locations: Vec::new(),
            content: Vec::new(),
        },
        agent_message("Found it."),
    ]);
    let ids = agent_item_ids(&events);
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn user_prompt_closes_reply_lanes_so_next_turn_does_not_append() {
    let mut normalizer = StreamNormalizer::default();
    let events = normalizer.normalize_batch(vec![
        agent_message("First reply."),
        message("user", "Next prompt"),
        agent_message("Second reply."),
    ]);
    assert_eq!(events.len(), 3);
    let agent_ids = agent_item_ids(&events);
    assert_eq!(agent_ids.len(), 2);
    assert_ne!(agent_ids[0], agent_ids[1]);
}

#[test]
fn cumulative_and_delta_acp_streams_produce_the_same_transcript() {
    let mut delta = StreamNormalizer::default();
    let mut cumulative = StreamNormalizer::default();
    let delta_out = delta.normalize_batch(vec![agent_message("The "), agent_message("bug")]);
    let cumulative_out =
        cumulative.normalize_batch(vec![agent_message("The "), agent_message("The bug")]);
    let final_delta = delta_out
        .last()
        .and_then(message_parts)
        .map(|(_, text)| text.to_string());
    let final_cumulative = cumulative_out
        .last()
        .and_then(message_parts)
        .map(|(_, text)| text.to_string());
    assert_eq!(final_delta, Some("The bug".to_string()));
    assert_eq!(final_cumulative, Some("The bug".to_string()));
}

#[test]
fn seeded_normalizer_does_not_reuse_item_ids_from_persisted_log() {
    let persisted = |item_id: &str| SessionServerEvent::Message {
        role: "agent".to_string(),
        text: "old".to_string(),
        content_blocks: Vec::new(),
        item_id: item_id.to_string(),
        message_id: None,
        at_ms: None,
    };
    let mut normalizer = StreamNormalizer::seeded_from(&[persisted("i1"), persisted("i12")]);
    let events = normalizer.normalize_batch(vec![agent_message("new")]);
    assert_eq!(agent_item_ids(&events), ["i13"]);
}

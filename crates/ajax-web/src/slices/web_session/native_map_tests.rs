use agent_client_protocol::v1::schema::{
    Content, ContentBlock, ContentChunk, Plan as AcpPlan, PlanEntry as AcpPlanEntry,
    PlanEntryPriority, PlanEntryStatus, SessionNotification, SessionUpdate, TextContent,
    ToolCall as AcpToolCall, ToolCallContent as AcpToolContent, ToolCallStatus as AcpStatus,
    ToolCallUpdate as AcpToolUpdate, ToolCallUpdateFields as AcpToolUpdateFields,
    ToolKind as AcpToolKind, UsageUpdate as AcpUsageUpdate,
};

use super::acp_map::map_acp_session_notification;
use super::native_map::map_native_event;
use crate::adapters::web_session_acp::{NativeEvent, NativeImage};

type Events = Vec<super::SessionServerEvent>;
type Block = super::ToolContent;

fn acp_events(update: &SessionUpdate) -> Events {
    map_acp_session_notification(&SessionNotification::new("s1".to_string(), update.clone()))
}

fn chunk(update: impl FnOnce(ContentChunk) -> SessionUpdate, text: &str) -> Events {
    let block = ContentBlock::Text(TextContent::new(text));
    acp_events(&update(ContentChunk::new(block)))
}

fn usage_event(used: u64, size: u64) -> NativeEvent {
    NativeEvent::Usage { used, size }
}

fn usage_update(used: u64, size: u64) -> Events {
    acp_events(&SessionUpdate::UsageUpdate(AcpUsageUpdate::new(used, size)))
}

fn plan_entry(content: &str, status: PlanEntryStatus) -> AcpPlanEntry {
    AcpPlanEntry::new(content, PlanEntryPriority::Medium, status)
}

fn diff(path: &str, old_text: Option<&str>, new_text: &str) -> Block {
    Block::Diff {
        path: path.to_string(),
        old_text: old_text.map(str::to_string),
        new_text: new_text.to_string(),
    }
}

fn text(text: &str) -> Block {
    Block::Text { text: text.into() }
}

fn tool_call_content(events: Events) -> Vec<Block> {
    match events.as_slice() {
        [super::SessionServerEvent::ToolCall { content, .. }] => content.clone(),
        other => panic!("expected exactly one ToolCall event, got {other:?}"),
    }
}

#[test]
fn text_and_thought_chunks_match_acp_chunks() {
    for text in ["hello", "thinking...", ""] {
        let agent = chunk(SessionUpdate::AgentMessageChunk, text);
        let thought = chunk(SessionUpdate::AgentThoughtChunk, text);
        let actual = map_native_event(&NativeEvent::AgentText(text.to_string()));
        assert_eq!(actual, agent, "{text:?}");
        let actual = map_native_event(&NativeEvent::AgentThought(text.to_string()));
        assert_eq!(actual, thought, "{text:?}");
    }
}

#[test]
fn tool_calls_match_acp_tool_calls() {
    for ((id, title, kind, status), input, acp_kind, acp_status) in [
        (
            ("t1", "ls -la", "execute", "in_progress"),
            Some(serde_json::json!({"command": "ls -la"})),
            AcpToolKind::Execute,
            AcpStatus::InProgress,
        ),
        (
            ("t2", "Read file", "read", "pending"),
            None,
            AcpToolKind::Read,
            AcpStatus::Pending,
        ),
    ] {
        let call = AcpToolCall::new(id, title).kind(acp_kind);
        let call = call.status(acp_status).raw_input(input.clone());
        let expected = acp_events(&SessionUpdate::ToolCall(call));
        let actual = map_native_event(&NativeEvent::ToolCall {
            id: id.to_string(),
            title: title.to_string(),
            kind: kind.to_string(),
            status: status.to_string(),
            raw_input: input,
        });
        assert_eq!(actual, expected, "{id}");
    }
}

#[test]
fn tool_call_updates_match_acp_tool_call_updates() {
    let raw_input = serde_json::json!({"file_path": "/tmp/a.txt"});
    for (id, status, acp_status, content, input) in [
        ("t1", "completed", AcpStatus::Completed, Some("done"), None),
        ("t1", "failed", AcpStatus::Failed, None, None),
        (
            "t3",
            "in_progress",
            AcpStatus::InProgress,
            None,
            Some(raw_input),
        ),
    ] {
        let acp_content = content.map(|text| {
            let block = ContentBlock::Text(TextContent::new(text));
            vec![AcpToolContent::Content(Content::new(block))]
        });
        let fields = AcpToolUpdateFields::default()
            .status(acp_status)
            .content(acp_content)
            .raw_input(input.clone());
        let update = AcpToolUpdate::new(id, fields);
        let expected = acp_events(&SessionUpdate::ToolCallUpdate(update));
        let actual = map_native_event(&NativeEvent::ToolCallUpdate {
            id: id.to_string(),
            status: status.to_string(),
            content: content.map(str::to_string),
            images: Vec::new(),
            raw_input: input,
        });
        assert_eq!(actual, expected, "{id} {status}");
    }
}

#[test]
fn plan_matches_acp_plan() {
    assert_eq!(
        map_native_event(&NativeEvent::Plan(vec![
            ("step a".to_string(), "in_progress".to_string()),
            ("  step b  ".to_string(), "pending".to_string()),
        ])),
        acp_events(&SessionUpdate::Plan(AcpPlan::new(vec![
            plan_entry("step a", PlanEntryStatus::InProgress),
            plan_entry("  step b  ", PlanEntryStatus::Pending),
        ]))),
    );
}

#[test]
fn usage_and_unknown_events_map_to_usage_updates_or_reset() {
    for (event, expected) in [
        (usage_event(1200, 4000), usage_update(1200, 4000)),
        (usage_event(5, 0), usage_update(5, 0)),
        (
            NativeEvent::UsageUnknown,
            vec![super::SessionServerEvent::UsageReset],
        ),
    ] {
        assert_eq!(map_native_event(&event), expected, "{event:?}");
    }
}

#[test]
fn tool_call_raw_inputs_produce_expected_diffs() {
    for (raw_input, expected) in [
        (
            serde_json::json!({"file_path": "/tmp/a.txt", "old_string": "foo", "new_string": "bar"}),
            vec![diff("/tmp/a.txt", Some("foo"), "bar")],
        ),
        (
            serde_json::json!({"file_path": "/tmp/a.txt", "edits": [
                { "old_string": "a", "new_string": "b" },
                { "old_text": "c", "newText": "d" },
            ]}),
            vec![
                diff("/tmp/a.txt", Some("a"), "b"),
                diff("/tmp/a.txt", Some("c"), "d"),
            ],
        ),
        (
            serde_json::json!({"file_path": "/tmp/b.rs", "oldText": "let x = 1;", "newText": "let x = 2;"}),
            vec![diff("/tmp/b.rs", Some("let x = 1;"), "let x = 2;")],
        ),
        (
            serde_json::json!({"file_path": "/tmp/new.txt", "content": "fresh file"}),
            vec![diff("/tmp/new.txt", None, "fresh file")],
        ),
        (serde_json::json!({ "command": "ls -la" }), Vec::new()),
        (serde_json::json!({ "path": "/tmp/a.txt" }), Vec::new()),
    ] {
        let content = tool_call_content(map_native_event(&NativeEvent::ToolCall {
            id: "e1".to_string(),
            title: String::new(),
            kind: "edit".to_string(),
            status: "in_progress".to_string(),
            raw_input: Some(raw_input.clone()),
        }));
        assert_eq!(content, expected, "{raw_input}");
    }
}

#[test]
fn tool_call_update_lists_diffs_then_text_then_images() {
    let edit_input = serde_json::json!({
        "file_path": "/tmp/a.txt",
        "old_string": "foo",
        "new_string": "bar",
    });
    let screenshot = NativeImage {
        mime_type: "image/png".to_string(),
        data: "aGVsbG8=".to_string(),
    };
    for ((content, images, input), expected) in [
        (
            (Some("done"), Vec::new(), Some(edit_input)),
            vec![diff("/tmp/a.txt", Some("foo"), "bar"), text("done")],
        ),
        (
            (Some("shot"), vec![screenshot.clone()], None),
            vec![
                text("shot"),
                Block::Image {
                    mime_type: "image/png".to_string(),
                    uri: None,
                    data: Some("aGVsbG8=".to_string()),
                },
            ],
        ),
        ((Some("done"), Vec::new(), None), vec![text("done")]),
    ] {
        let mapped = tool_call_content(map_native_event(&NativeEvent::ToolCallUpdate {
            id: "e1".to_string(),
            status: "completed".to_string(),
            content: content.map(str::to_string),
            images,
            raw_input: input,
        }));
        assert_eq!(mapped, expected, "{content:?}");
    }
}

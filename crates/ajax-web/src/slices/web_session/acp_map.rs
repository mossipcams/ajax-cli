use super::output_content::{
    extract_output_block, extract_tool_content_item, map_output_block, map_output_block_to_tool,
    OutputContentBlockWire,
};
use super::{PlanEntry, SessionServerEvent, ToolContent};
use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, SessionNotification, SessionUpdate, ToolCall, ToolCallContent,
    ToolCallStatus, ToolCallUpdate, ToolKind, UsageUpdate,
};
use serde_json::Value;

pub fn map_acp_session_update(update: &Value) -> Vec<SessionServerEvent> {
    let Some(update_body) = update.get("update") else {
        return Vec::new();
    };
    let session_update = first_field(update_body, &["sessionUpdate", "session_update"])
        .and_then(Value::as_str)
        .unwrap_or_default();
    if let Some(role) = message_role(session_update) {
        let (text, blocks) = extract_message_payload(update_body);
        return message_event(role, text, blocks, extract_message_id(update_body));
    }

    match session_update {
        "tool_call" | "tool_call_update" => tool_call_event(update_body),
        "plan" | "plan_update" => vec![SessionServerEvent::Plan {
            entries: extract_plan_entries(update_body),
        }],
        "state_update" | "status" => status_event(update_body),
        "usage_update" => extract_usage(update_body),
        "available_commands_update"
        | "current_mode_update"
        | "config_option_update"
        | "session_info_update" => Vec::new(),
        other if !other.is_empty() => vec![SessionServerEvent::Artifact {
            kind: other.to_string(),
            title: None,
            body: serde_json::to_string_pretty(update_body).ok(),
        }],
        _ => Vec::new(),
    }
}

fn message_role(session_update: &str) -> Option<&'static str> {
    match session_update {
        "agent_message" | "agent_message_chunk" => Some("agent"),
        "user_message" | "user_message_chunk" => Some("user"),
        "thought" | "thought_chunk" => Some("thought"),
        _ => None,
    }
}

pub fn map_acp_session_notification(update: &SessionNotification) -> Vec<SessionServerEvent> {
    match &update.update {
        SessionUpdate::UserMessageChunk(chunk) => typed_message_event("user", chunk),
        SessionUpdate::AgentMessageChunk(chunk) => typed_message_event("agent", chunk),
        SessionUpdate::AgentThoughtChunk(chunk) => typed_message_event("thought", chunk),
        SessionUpdate::ToolCall(call) => typed_tool_call_event(call),
        SessionUpdate::ToolCallUpdate(call) => typed_tool_call_update_event(call),
        SessionUpdate::Plan(plan) => vec![SessionServerEvent::Plan {
            entries: plan
                .entries
                .iter()
                .filter(|entry| !entry.content.trim().is_empty())
                .map(|entry| PlanEntry {
                    content: entry.content.trim().to_string(),
                    status: plan_status(&entry.status).to_string(),
                })
                .collect(),
        }],
        SessionUpdate::CurrentModeUpdate(_) => Vec::new(),
        SessionUpdate::ConfigOptionUpdate(_) => Vec::new(),
        SessionUpdate::SessionInfoUpdate(_) => Vec::new(),
        SessionUpdate::UsageUpdate(update) => typed_usage_event(update),
        SessionUpdate::AvailableCommandsUpdate(_) => Vec::new(),
        _ => Vec::new(),
    }
}

fn typed_message_event(role: &str, chunk: &ContentChunk) -> Vec<SessionServerEvent> {
    let (text, blocks) = match &chunk.content {
        ContentBlock::Text(value) => (value.text.clone(), Vec::new()),
        other => (String::new(), map_output_block(other).into_iter().collect()),
    };
    message_event(
        role,
        text,
        blocks,
        chunk.message_id.as_ref().map(ToString::to_string),
    )
}

fn typed_usage_event(update: &UsageUpdate) -> Vec<SessionServerEvent> {
    if update.size == 0 {
        return Vec::new();
    }
    vec![SessionServerEvent::Usage {
        used: update.used,
        size: update.size,
    }]
}

fn tool_call_events(
    call_id: String,
    title: String,
    kind: &str,
    status: &str,
    locations: Vec<String>,
    raw_input: Option<&Value>,
    content: Vec<ToolContent>,
) -> Vec<SessionServerEvent> {
    vec![SessionServerEvent::ToolCall {
        call_id,
        title,
        kind: kind.to_string(),
        status: status.to_string(),
        locations: derive_tool_locations(locations, raw_input, &content),
        content,
    }]
}

fn typed_tool_call_event(call: &ToolCall) -> Vec<SessionServerEvent> {
    let content = map_tool_content(&call.content);
    tool_call_events(
        call.tool_call_id.to_string(),
        call.title.clone(),
        tool_kind(call.kind),
        tool_status(call.status),
        call.locations
            .iter()
            .map(|location| location.path.display().to_string())
            .collect(),
        call.raw_input.as_ref(),
        content,
    )
}

fn typed_tool_call_update_event(call: &ToolCallUpdate) -> Vec<SessionServerEvent> {
    let content = map_tool_content(call.fields.content.as_deref().unwrap_or_default());
    tool_call_events(
        call.tool_call_id.to_string(),
        call.fields.title.clone().unwrap_or_default(),
        call.fields.kind.map(tool_kind).unwrap_or_default(),
        call.fields.status.map(tool_status).unwrap_or_default(),
        call.fields
            .locations
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|location| location.path.display().to_string())
            .collect(),
        call.fields.raw_input.as_ref(),
        content,
    )
}

fn map_tool_content(content: &[ToolCallContent]) -> Vec<ToolContent> {
    content
        .iter()
        .filter_map(|item| match item {
            ToolCallContent::Content(block) => match &block.content {
                ContentBlock::Text(text) if !text.text.trim().is_empty() => {
                    Some(ToolContent::Text {
                        text: text.text.clone(),
                    })
                }
                other => map_output_block_to_tool(other),
            },
            ToolCallContent::Diff(diff) => Some(ToolContent::Diff {
                path: diff.path.display().to_string(),
                old_text: diff.old_text.clone(),
                new_text: diff.new_text.clone(),
            }),
            ToolCallContent::Terminal(_) => None,
            _ => None,
        })
        .collect()
}

fn tool_kind(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Delete => "delete",
        ToolKind::Move => "move",
        ToolKind::Search => "search",
        ToolKind::Execute => "execute",
        ToolKind::Think => "think",
        ToolKind::Fetch => "fetch",
        ToolKind::SwitchMode => "switch_mode",
        ToolKind::Other => "other",
        _ => "other",
    }
}

fn tool_status(status: ToolCallStatus) -> &'static str {
    match status {
        ToolCallStatus::Pending => "pending",
        ToolCallStatus::InProgress => "in_progress",
        ToolCallStatus::Completed => "completed",
        ToolCallStatus::Failed => "failed",
        _ => "pending",
    }
}

fn plan_status(status: &agent_client_protocol::v1::schema::PlanEntryStatus) -> &'static str {
    use agent_client_protocol::v1::schema::PlanEntryStatus;
    match status {
        PlanEntryStatus::Pending => "pending",
        PlanEntryStatus::InProgress => "in_progress",
        PlanEntryStatus::Completed => "completed",
        _ => "pending",
    }
}

fn tool_call_event(update_body: &Value) -> Vec<SessionServerEvent> {
    let call_id = first_field(update_body, &["toolCallId", "tool_call_id", "id"])
        .and_then(Value::as_str)
        .unwrap_or_default();
    if call_id.is_empty() {
        return Vec::new();
    }
    let content = extract_tool_content(update_body);
    tool_call_events(
        call_id.to_string(),
        text_field(update_body, "title").to_string(),
        text_field(update_body, "kind"),
        text_field(update_body, "status"),
        extract_tool_locations(update_body),
        raw_input_from_body(update_body),
        content,
    )
}

fn raw_input_from_body(update_body: &Value) -> Option<&Value> {
    first_field(update_body, &["rawInput", "raw_input"])
}

pub(super) fn derive_tool_locations(
    explicit: Vec<String>,
    raw_input: Option<&Value>,
    content: &[ToolContent],
) -> Vec<String> {
    if !explicit.is_empty() {
        return explicit;
    }
    target_from_raw_input(raw_input)
        .or_else(|| target_from_diff_content(content))
        .map(|target| vec![target])
        .unwrap_or_default()
}

fn target_from_raw_input(raw_input: Option<&Value>) -> Option<String> {
    let Value::Object(map) = raw_input? else {
        return None;
    };
    [
        "path", "query", "pattern", "glob", "toolName", "tool", "name", "command",
    ]
    .iter()
    .find_map(|key| map.get(*key).and_then(non_empty_str))
    .map(str::to_string)
}

fn target_from_diff_content(content: &[ToolContent]) -> Option<String> {
    content.iter().find_map(|item| match item {
        ToolContent::Diff { path, .. } if !path.is_empty() => Some(path.clone()),
        _ => None,
    })
}

fn non_empty_str(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn extract_tool_locations(update_body: &Value) -> Vec<String> {
    let Some(items) = update_body.get("locations").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match item {
            Value::String(path) => Some(path.clone()),
            _ => item.get("path").and_then(Value::as_str).map(str::to_string),
        })
        .collect()
}

fn extract_tool_content(update_body: &Value) -> Vec<ToolContent> {
    let Some(items) = update_body.get("content").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match item.get("type").and_then(Value::as_str) {
            Some("diff") => Some(ToolContent::Diff {
                path: text_field(item, "path").to_string(),
                old_text: optional_text_field(item, &["oldText", "old_text"]),
                new_text: optional_text_field(item, &["newText", "new_text"]).unwrap_or_default(),
            }),
            Some("terminal") => None,
            _ => extract_tool_content_item(item),
        })
        .collect()
}

fn status_event(update_body: &Value) -> Vec<SessionServerEvent> {
    let state = update_body
        .get("state")
        .or_else(|| update_body.pointer("/status/state"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    vec![SessionServerEvent::Status {
        state,
        detail: human_status_detail(update_body),
    }]
}

fn human_status_detail(update_body: &Value) -> Option<String> {
    ["detail", "label", "title", "message", "stopReason"]
        .iter()
        .find_map(|key| update_body.get(key).and_then(non_empty_str))
        .map(str::to_string)
}

fn extract_usage(update_body: &Value) -> Vec<SessionServerEvent> {
    let used = update_body.get("used").and_then(Value::as_u64);
    let size = update_body.get("size").and_then(Value::as_u64);
    match (used, size) {
        (Some(used), Some(size)) if size > 0 => vec![SessionServerEvent::Usage { used, size }],
        _ => Vec::new(),
    }
}

fn extract_plan_entries(update_body: &Value) -> Vec<PlanEntry> {
    let Some(items) = update_body.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let status = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending");
            Some(PlanEntry {
                content: item.get("content").and_then(non_empty_str)?.to_string(),
                status: status.to_string(),
            })
        })
        .collect()
}

pub fn map_acp_client_request(method: &str, params: &Value) -> Option<SessionServerEvent> {
    match method {
        "client/requestPermission" | "session/request_permission" => {
            Some(SessionServerEvent::PermissionRequest {
                request_id: first_field(params, &["requestId", "request_id", "id"])
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                title: params
                    .get("title")
                    .or_else(|| params.pointer("/toolCall/title"))
                    .or_else(|| params.pointer("/permission/title"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                detail: first_field(params, &["message", "detail"])
                    .or_else(|| params.pointer("/permission/description"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        }
        _ => None,
    }
}

pub(crate) fn message_event(
    role: &str,
    text: String,
    content_blocks: Vec<OutputContentBlockWire>,
    message_id: Option<String>,
) -> Vec<SessionServerEvent> {
    if text.is_empty() && content_blocks.is_empty() {
        return Vec::new();
    }
    vec![SessionServerEvent::Message {
        role: role.to_string(),
        text,
        content_blocks,
        item_id: String::new(),
        message_id,
        at_ms: None,
    }]
}

fn extract_message_payload(update_body: &Value) -> (String, Vec<OutputContentBlockWire>) {
    if let Some(text) = update_body.get("text").and_then(Value::as_str) {
        return (text.to_string(), Vec::new());
    }
    update_body
        .get("content")
        .or_else(|| update_body.get("message"))
        .map_or_else(|| (String::new(), Vec::new()), extract_content_payload)
}

fn extract_content_payload(content: &Value) -> (String, Vec<OutputContentBlockWire>) {
    match content {
        Value::String(text) => (text.clone(), Vec::new()),
        Value::Array(items) => {
            let mut text = String::new();
            let mut blocks = Vec::new();
            for item in items {
                if item.get("type").and_then(Value::as_str) == Some("text") {
                    if let Some(chunk) = item.get("text").and_then(Value::as_str) {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(chunk);
                    }
                } else if let Some(block) = extract_output_block(item) {
                    blocks.push(block);
                }
            }
            (text, blocks)
        }
        Value::Object(_) => {
            if content.get("type").and_then(Value::as_str) == Some("text") {
                (text_field(content, "text").to_string(), Vec::new())
            } else if let Some(block) = extract_output_block(content) {
                (String::new(), vec![block])
            } else {
                (extract_content_text(content), Vec::new())
            }
        }
        _ => (String::new(), Vec::new()),
    }
}

fn extract_message_id(update_body: &Value) -> Option<String> {
    first_field(update_body, &["messageId", "message_id"])
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_string)
}

fn extract_content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| match item.get("type").and_then(Value::as_str) {
                Some("text") => item.get("text").and_then(Value::as_str),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(_) => text_field(content, "text").to_string(),
        _ => String::new(),
    }
}

fn first_field<'a>(object: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| object.get(*key))
}

fn text_field<'a>(object: &'a Value, key: &str) -> &'a str {
    object.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn optional_text_field(object: &Value, keys: &[&str]) -> Option<String> {
    first_field(object, keys)
        .and_then(Value::as_str)
        .map(str::to_string)
}

use crate::adapters::web_session_acp::NativeEvent;

use super::acp_map::{derive_tool_locations, message_event};
use super::{PlanEntry, SessionServerEvent, ToolContent};
use serde_json::{Map, Value};

pub fn map_native_event(event: &NativeEvent) -> Vec<SessionServerEvent> {
    match event {
        NativeEvent::AgentText(text) => native_message("agent", text),
        NativeEvent::OperatorNote(text) => native_message("note", text),
        NativeEvent::AgentThought(text) => native_message("thought", text),
        NativeEvent::ToolCall {
            id,
            title,
            kind,
            status,
            raw_input,
        } => vec![native_tool_event(
            id,
            title,
            kind,
            status,
            raw_input.as_ref(),
            edit_diffs(raw_input.as_ref()),
        )],
        NativeEvent::ToolCallUpdate {
            id,
            status,
            content,
            images,
            raw_input,
        } => {
            let mut blocks = edit_diffs(raw_input.as_ref());
            if let Some(text) = content.as_deref().filter(|text| !text.trim().is_empty()) {
                blocks.push(ToolContent::Text {
                    text: text.to_string(),
                });
            }
            blocks.extend(images.iter().map(|image| ToolContent::Image {
                mime_type: image.mime_type.clone(),
                uri: None,
                data: Some(image.data.clone()),
            }));
            vec![native_tool_event(
                id,
                "",
                "",
                status,
                raw_input.as_ref(),
                blocks,
            )]
        }
        NativeEvent::Plan(entries) => vec![SessionServerEvent::Plan {
            entries: entries
                .iter()
                .filter(|(content, _)| !content.trim().is_empty())
                .map(|(content, status)| PlanEntry {
                    content: content.trim().to_string(),
                    status: status.clone(),
                })
                .collect(),
        }],
        NativeEvent::Usage { used, size } => match *size {
            0 => Vec::new(),
            size => vec![SessionServerEvent::Usage { used: *used, size }],
        },
        NativeEvent::UsageUnknown => vec![SessionServerEvent::UsageReset],
        NativeEvent::ElicitationRequest {
            request_id,
            message,
            schema,
        } => vec![SessionServerEvent::ElicitationRequest {
            request_id: request_id.clone(),
            message: message.clone(),
            schema: schema.clone(),
        }],
        NativeEvent::TurnFinished { .. }
        | NativeEvent::TurnRateLimited { .. }
        | NativeEvent::Error(_)
        | NativeEvent::RateLimited { .. }
        | NativeEvent::Exited => Vec::new(),
    }
}

fn native_message(role: &str, text: &str) -> Vec<SessionServerEvent> {
    message_event(role, text.to_string(), Vec::new(), None)
}

fn native_tool_event(
    call_id: &str,
    title: &str,
    kind: &str,
    status: &str,
    raw_input: Option<&Value>,
    content: Vec<ToolContent>,
) -> SessionServerEvent {
    SessionServerEvent::ToolCall {
        call_id: call_id.to_string(),
        title: title.to_string(),
        kind: kind.to_string(),
        status: status.to_string(),
        locations: derive_tool_locations(Vec::new(), raw_input, &content),
        content,
    }
}

fn edit_diffs(raw_input: Option<&Value>) -> Vec<ToolContent> {
    const NEW_KEYS: [&str; 4] = ["new_string", "newText", "new_text", "newString"];
    const OLD_KEYS: [&str; 4] = ["old_string", "oldText", "old_text", "oldString"];

    let Some(input) = raw_input.and_then(Value::as_object) else {
        return Vec::new();
    };
    let Some(path) = first_string(input, &["file_path", "path", "filePath"]) else {
        return Vec::new();
    };
    let diff = |old_text: Option<&str>, new_text: &str| ToolContent::Diff {
        path: path.to_string(),
        old_text: old_text.map(str::to_string),
        new_text: new_text.to_string(),
    };
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        return edits
            .iter()
            .filter_map(Value::as_object)
            .filter_map(|edit| {
                let old_text = first_string(edit, &OLD_KEYS);
                Some(diff(old_text, first_string(edit, &NEW_KEYS)?))
            })
            .collect();
    }
    first_string(input, &NEW_KEYS)
        .map(|new_text| vec![diff(first_string(input, &OLD_KEYS), new_text)])
        .or_else(|| first_string(input, &["content"]).map(|content| vec![diff(None, content)]))
        .unwrap_or_default()
}

fn first_string<'a>(input: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| input.get(*key).and_then(Value::as_str))
}

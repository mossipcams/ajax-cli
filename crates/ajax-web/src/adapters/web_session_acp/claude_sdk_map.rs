use serde_json::Value;

use super::agent_event::{AgentEvent, NativeEvent, NativeImage};
use super::rpc_session::RpcMapping;

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn content_blocks(message: &Value) -> Option<&[Value]> {
    let content = message.get("message")?.get("content")?;
    content.as_array().map(Vec::as_slice)
}

fn tool_call(id: &str, title: String, name: &str, input: Option<&Value>) -> NativeEvent {
    NativeEvent::ToolCall {
        id: id.to_string(),
        title,
        kind: tool_kind_for_name(name),
        status: "in_progress".to_string(),
        raw_input: input.cloned(),
    }
}

fn plan_event(entries: Vec<(String, String)>) -> AgentEvent {
    AgentEvent::Native(NativeEvent::Plan(entries))
}

fn elicitation_request(message: &Value) -> Option<NativeEvent> {
    let id = str_field(message, "id")?;
    let schema = message.get("schema").filter(|s| s.is_object())?;
    Some(NativeEvent::ElicitationRequest {
        request_id: id.to_string(),
        message: str_field(message, "message").unwrap_or("").to_string(),
        schema: schema.clone(),
    })
}

pub fn map_sdk_message(message: &Value, _session_id: &str) -> RpcMapping {
    let mut events = Vec::new();
    let kind = str_field(message, "type").unwrap_or("");
    let sub_agent = message
        .get("parent_tool_use_id")
        .is_some_and(|id| !id.is_null());
    let (finished, ended_aborted) = if sub_agent && !matches!(kind, "assistant" | "user") {
        (false, false)
    } else {
        match kind {
            "stream_event" => map_stream_event(message, &mut events),
            "assistant" => {
                map_synthetic_assistant_text(message, sub_agent, &mut events);
                map_assistant_tool_calls(message, sub_agent, &mut events);
                (false, false)
            }
            "user" => {
                map_user_tool_results(message, &mut events);
                (false, false)
            }
            "result" => map_result(message, &mut events),
            "elicitation_request" => {
                events.extend(elicitation_request(message).map(AgentEvent::Native));
                (false, false)
            }
            "ajax_plan" => {
                events.extend(ajax_plan_entries(message).map(plan_event));
                (false, false)
            }
            _ => (false, false),
        }
    };
    RpcMapping {
        events,
        finished,
        ended_aborted,
    }
}

fn map_stream_event(message: &Value, events: &mut Vec<AgentEvent>) -> (bool, bool) {
    if let Some(event) = message.get("event") {
        match str_field(event, "type") {
            Some("content_block_delta") => map_delta(event, events),
            Some("content_block_start") => {
                events.extend(tool_call_started(event).map(AgentEvent::Native));
            }
            _ => {}
        }
    }
    (false, false)
}

fn map_delta(event: &Value, events: &mut Vec<AgentEvent>) {
    let delta = event.get("delta");
    let Some(delta) = delta else { return };
    let (key, wrap): (&str, fn(String) -> NativeEvent) = match str_field(delta, "type") {
        Some("text_delta") => ("text", NativeEvent::AgentText),
        Some("thinking_delta") => ("thinking", NativeEvent::AgentThought),
        _ => return,
    };
    let text = str_field(delta, key).unwrap_or_default();
    if !text.is_empty() {
        events.push(AgentEvent::Native(wrap(text.to_string())));
    }
}

fn tool_call_started(event: &Value) -> Option<NativeEvent> {
    let block = event.get("content_block")?;
    if str_field(block, "type")? != "tool_use" {
        return None;
    }
    let id = str_field(block, "id")?;
    let name = str_field(block, "name").unwrap_or_default();
    Some(tool_call(id, name.to_string(), name, block.get("input")))
}

fn tool_kind_for_name(name: &str) -> String {
    let kind = match name {
        "Bash" => "execute",
        "Read" => "read",
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => "edit",
        "Glob" | "Grep" => "search",
        "WebFetch" | "WebSearch" => "fetch",
        "TodoWrite" => "think",
        _ => "other",
    };
    kind.to_string()
}

fn map_assistant_tool_calls(message: &Value, sub_agent: bool, events: &mut Vec<AgentEvent>) {
    for block in content_blocks(message).unwrap_or_default() {
        if str_field(block, "type") != Some("tool_use") {
            continue;
        }
        let Some(id) = str_field(block, "id") else {
            continue;
        };
        let name = str_field(block, "name").unwrap_or_default();
        let input = block.get("input");
        let call = tool_call(id, tool_title(name, input), name, input);
        events.push(AgentEvent::Native(call));
        if name == "TodoWrite" && !sub_agent {
            events.extend(todo_write_plan(input).map(plan_event));
        }
    }
}

fn map_synthetic_assistant_text(message: &Value, sub_agent: bool, events: &mut Vec<AgentEvent>) {
    if sub_agent || message.get("error").is_some_and(|e| !e.is_null()) {
        return;
    }
    let inner = message.get("message");
    if inner.and_then(|m| str_field(m, "model")) != Some("<synthetic>") {
        return;
    }
    let text = content_blocks(message)
        .unwrap_or_default()
        .iter()
        .filter_map(|block| str_field(block, "text"))
        .collect::<Vec<_>>()
        .join("\n");
    if !text.is_empty() {
        events.push(AgentEvent::Native(NativeEvent::AgentText(text)));
    }
}

fn todo_write_plan(input: Option<&Value>) -> Option<Vec<(String, String)>> {
    let todos = input?.get("todos")?.as_array()?;
    Some(
        todos
            .iter()
            .map(|todo| {
                (
                    str_field(todo, "content").unwrap_or("").to_string(),
                    str_field(todo, "status").unwrap_or("").to_string(),
                )
            })
            .collect(),
    )
}

fn ajax_plan_entries(message: &Value) -> Option<Vec<(String, String)>> {
    let entries = message.get("entries")?.as_array()?;
    Some(
        entries
            .iter()
            .filter_map(|entry| {
                let content = str_field(entry, "content")?;
                let status = str_field(entry, "status")?;
                Some((content.to_string(), status.to_string()))
            })
            .collect(),
    )
}

fn tool_title(name: &str, input: Option<&Value>) -> String {
    let key = match name {
        "Bash" => "command",
        "Read" | "Write" | "Edit" | "MultiEdit" => "file_path",
        "NotebookEdit" => "notebook_path",
        "Glob" | "Grep" => "pattern",
        "WebFetch" => "url",
        "WebSearch" => "query",
        "Task" => "description",
        _ => "",
    };
    match input.and_then(|input| str_field(input, key)) {
        Some(detail) if !detail.is_empty() => format!("{name}: {detail}"),
        _ => name.to_string(),
    }
}

fn map_user_tool_results(message: &Value, events: &mut Vec<AgentEvent>) {
    for block in content_blocks(message).unwrap_or_default() {
        if str_field(block, "type") != Some("tool_result") {
            continue;
        }
        let Some(id) = str_field(block, "tool_use_id") else {
            continue;
        };
        let status = if block
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            "failed".to_string()
        } else {
            "completed".to_string()
        };
        let (content, images) = tool_result_content(block);
        events.push(AgentEvent::Native(NativeEvent::ToolCallUpdate {
            id: id.to_string(),
            status,
            content: Some(content),
            images,
            raw_input: None,
        }));
    }
}

fn tool_result_content(block: &Value) -> (String, Vec<NativeImage>) {
    match block.get("content") {
        Some(Value::String(text)) => (text.clone(), Vec::new()),
        Some(Value::Array(blocks)) => (
            blocks
                .iter()
                .filter_map(|block| str_field(block, "text"))
                .collect::<Vec<_>>()
                .join("\n"),
            blocks.iter().filter_map(tool_result_image).collect(),
        ),
        _ => (String::new(), Vec::new()),
    }
}

fn tool_result_image(block: &Value) -> Option<NativeImage> {
    if str_field(block, "type") != Some("image") {
        return None;
    }
    let (mime_type, data) = match block.get("source") {
        Some(source) => (source.get("media_type"), source.get("data")),
        None => (block.get("mimeType"), block.get("data")),
    };
    let mime_type = mime_type.and_then(Value::as_str)?;
    let data = data.and_then(Value::as_str)?;
    (!mime_type.is_empty() && !data.is_empty()).then(|| NativeImage {
        data: data.to_string(),
        mime_type: mime_type.to_string(),
    })
}

const USAGE_LIMIT_ERROR_PREFIXES: [&str; 12] = [
    "You've hit your",
    "You've reached your",
    "You're out of usage credits",
    "Your org is out of usage · add funds to continue",
    "Your org is out of usage · contact your admin",
    "Your seat type doesn't include usage credits",
    "Your seat type doesn't include usage",
    "Your usage allocation has been disabled by your admin",
    "Your group's usage limit is set to $0",
    "Fable 5 requires usage credits",
    "You're out of extra usage",
    "Your seat type doesn't include extra usage",
];

fn is_usage_limit_result(message: &Value, text: &str) -> bool {
    message.get("api_error_status").and_then(Value::as_u64) == Some(429)
        || USAGE_LIMIT_ERROR_PREFIXES
            .iter()
            .any(|prefix| text.trim_start().starts_with(prefix))
}

fn map_result(message: &Value, events: &mut Vec<AgentEvent>) -> (bool, bool) {
    let subtype = str_field(message, "subtype").unwrap_or_default();
    let ended_aborted = subtype == "error_during_execution"
        && str_field(message, "terminal_reason") == Some("aborted_streaming");
    let is_error = message
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !is_error || ended_aborted {
        return (true, ended_aborted);
    }
    let result = str_field(message, "result").unwrap_or_default();
    let detail = if result.trim().is_empty() {
        subtype
    } else {
        result
    };
    let event = if is_usage_limit_result(message, result) {
        NativeEvent::RateLimited {
            message: detail.to_string(),
        }
    } else {
        NativeEvent::Error(format!("Claude run failed: {detail}"))
    };
    events.push(AgentEvent::Native(event));
    (true, ended_aborted)
}

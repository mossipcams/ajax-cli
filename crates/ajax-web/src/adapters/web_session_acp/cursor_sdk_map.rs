use serde_json::Value;

use super::agent_event::{is_limit_error_text, AgentEvent, NativeEvent};
use super::rpc_session::RpcMapping;

pub fn map_cursor_message(message: &Value, _session_id: &str) -> RpcMapping {
    let mut events = Vec::new();
    let mut result = (false, false);
    match message.get("type").and_then(Value::as_str).unwrap_or("") {
        "assistant" => map_assistant_text(message, &mut events),
        "thinking" => map_thinking(message, &mut events),
        "tool_call" => map_tool_call(message, &mut events),
        "result" => result = map_result(message, &mut events),
        _ => {}
    }
    RpcMapping {
        events,
        finished: result.0,
        ended_aborted: result.1,
    }
}

fn text_at<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn push_text(events: &mut Vec<AgentEvent>, wrap: fn(String) -> NativeEvent, text: &str) {
    if !text.is_empty() {
        events.push(AgentEvent::Native(wrap(text.to_string())));
    }
}

fn map_assistant_text(message: &Value, events: &mut Vec<AgentEvent>) {
    let blocks = message
        .pointer("/message/content")
        .and_then(Value::as_array);
    for block in blocks.into_iter().flatten() {
        if block.get("type").and_then(Value::as_str) == Some("text") {
            push_text(events, NativeEvent::AgentText, text_at(block, "text"));
        }
    }
}

fn map_thinking(message: &Value, events: &mut Vec<AgentEvent>) {
    push_text(events, NativeEvent::AgentThought, text_at(message, "text"));
}

fn map_tool_call(message: &Value, events: &mut Vec<AgentEvent>) {
    let Some(id) = message.get("call_id").and_then(Value::as_str) else {
        return;
    };
    let name = text_at(message, "name");
    let args = message.get("args");
    if normalize_tool_name(name) == "updatetodos" {
        map_todos_plan(message, events);
        return;
    }
    match text_at(message, "status") {
        "running" => events.push(AgentEvent::Native(NativeEvent::ToolCall {
            id: id.to_string(),
            title: tool_title(name, args),
            kind: tool_kind_for_name(name),
            status: "in_progress".to_string(),
            raw_input: args.cloned(),
        })),
        "completed" | "error" => {
            let result = message.get("result");
            let failed = text_at(message, "status") == "error"
                || result.and_then(|r| r.get("status")).and_then(Value::as_str) == Some("error");
            events.push(AgentEvent::Native(NativeEvent::ToolCallUpdate {
                id: id.to_string(),
                status: if failed { "failed" } else { "completed" }.to_string(),
                content: tool_update_content(result),
                images: Vec::new(),
                raw_input: args.cloned(),
            }));
        }
        _ => {}
    }
}

fn tool_kind_for_name(name: &str) -> String {
    let kind = match normalize_tool_name(name).as_str() {
        "read" => "read",
        "edit" | "write" | "delete" => "edit",
        "shell" => "execute",
        "grep" | "glob" | "ls" | "semsearch" => "search",
        _ => "other",
    };
    kind.to_string()
}

fn normalize_tool_name(name: &str) -> String {
    name.to_ascii_lowercase().replace('_', "")
}

fn tool_title(name: &str, args: Option<&Value>) -> String {
    let args = args.and_then(Value::as_object);
    ["path", "command", "pattern", "globPattern"]
        .into_iter()
        .filter_map(|key| args?.get(key).and_then(Value::as_str))
        .find(|detail| !detail.is_empty())
        .map_or_else(|| name.to_string(), |detail| format!("{name}: {detail}"))
}

fn tool_update_content(result: Option<&Value>) -> Option<String> {
    let result = result?;
    let str_at = |pointer: &str| result.pointer(pointer).and_then(Value::as_str);
    str_at("/value/content")
        .or_else(|| {
            ["/value/stdout", "/value/diffString"]
                .into_iter()
                .filter_map(str_at)
                .find(|text| !text.is_empty())
        })
        .or_else(|| str_at("/error/message"))
        .map(str::to_string)
}

fn map_todos_plan(message: &Value, events: &mut Vec<AgentEvent>) {
    let Some(todos) = message.pointer("/args/todos").and_then(Value::as_array) else {
        return;
    };
    let entries = todos.iter().map(|todo| {
        let status = match text_at(todo, "status") {
            "inProgress" => "in_progress".to_string(),
            "cancelled" => "completed".to_string(),
            other => other.to_string(),
        };
        (text_at(todo, "content").to_string(), status)
    });
    events.push(AgentEvent::Native(NativeEvent::Plan(entries.collect())));
}

fn map_result(message: &Value, events: &mut Vec<AgentEvent>) -> (bool, bool) {
    let status = message.get("status").and_then(Value::as_str);
    let ended_aborted = status == Some("cancelled");
    if status != Some("finished") && !ended_aborted {
        let text = message
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("cursor run failed");
        let limited = ["errorName", "errorCode"]
            .into_iter()
            .filter_map(|key| message.get(key).and_then(Value::as_str))
            .chain([text])
            .any(is_limit_error_text);
        events.push(AgentEvent::Native(if limited {
            NativeEvent::RateLimited {
                message: text.to_string(),
            }
        } else {
            NativeEvent::Error(text.to_string())
        }));
    }
    (true, ended_aborted)
}

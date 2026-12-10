use std::path::PathBuf;

use serde_json::Value;

use super::agent_event::{AgentEvent, NativeEvent, NativeImage};
use super::claude_sdk_map::map_sdk_message;
use super::rpc_session::RpcMapping;

const SESSION_ID: &str = "acp-session-1";

fn map(message: &Value) -> RpcMapping {
    map_sdk_message(message, SESSION_ID)
}

fn fixture(name: &str) -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/claude_sdk")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read fixture {path:?}: {e}"))
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("fixture line must be valid JSON"))
        .collect()
}

fn native(event: &AgentEvent) -> &NativeEvent {
    match event {
        AgentEvent::Native(n) => n,
        other => panic!("expected a Native event, got {other:?}"),
    }
}

fn parent_tool(parent: Option<&str>, id: &str, name: &str, input: Value) -> Value {
    serde_json::json!({
        "type": "assistant", "parent_tool_use_id": parent,
        "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": id, "name": name, "input": input}
        ]}
    })
}

fn parent_result(parent: &str, id: &str, text: &str) -> Value {
    serde_json::json!({
        "type": "user", "parent_tool_use_id": parent,
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": id, "content": text}
        ]}
    })
}

#[test]
fn jsonl_transcripts_replay_prompt_toolcall_and_interrupt() {
    let prompt: Vec<_> = fixture("prompt.jsonl").iter().map(map).collect();
    let events: Vec<_> = prompt.iter().flat_map(|m| &m.events).collect();
    let ok = events
        .iter()
        .filter_map(|e| match native(e) {
            NativeEvent::AgentText(t) => Some(t.as_str()),
            NativeEvent::AgentThought(t) => {
                assert!(!t.is_empty());
                None
            }
            NativeEvent::Usage { .. } => None,
            o => panic!("unexpected event in prompt transcript: {o:?}"),
        })
        .filter(|t| *t == "ok")
        .count();
    assert_eq!(ok, 1, "expected exactly one 'ok' text chunk");
    assert!(!events
        .iter()
        .any(|e| matches!(native(e), NativeEvent::Usage { .. })));
    assert!(prompt.iter().all(|m| !m.ended_aborted));

    let toolcall: Vec<_> = fixture("toolcall.jsonl").iter().map(map).collect();
    let events: Vec<_> = toolcall.iter().flat_map(|m| &m.events).collect();
    let pos = events
        .iter()
        .position(|e| matches!(native(e), NativeEvent::ToolCall { .. }))
        .expect("expected a ToolCall event");
    match native(events[pos]) {
        NativeEvent::ToolCall { kind, status, .. } => {
            assert_eq!(*kind, "edit");
            assert_eq!(*status, "in_progress");
        }
        o => panic!("expected a ToolCall event, got {o:?}"),
    }
    let _ = events[pos + 1..]
        .iter()
        .position(|e| match native(e) {
            NativeEvent::ToolCall {
                title, raw_input, ..
            } => {
                matches!(raw_input, Some(Value::Object(o)) if o.contains_key("file_path"))
                    && title.starts_with("Write: ")
            }
            _ => false,
        })
        .expect("expected a later ToolCall with a file_path raw_input");
    let done = events[pos + 1..]
        .iter()
        .position(|e| {
            matches!(native(e), NativeEvent::ToolCallUpdate { status, .. } if *status == "completed")
        })
        .expect("expected a completed ToolCallUpdate");
    assert!(matches!(
        native(events[pos + 1 + done]),
        NativeEvent::ToolCallUpdate {
            content: Some(c),
            ..
        } if !c.is_empty()
    ));
    assert!(!events
        .iter()
        .any(|e| matches!(native(e), NativeEvent::Usage { .. })));
    assert_eq!(toolcall.iter().filter(|m| m.finished).count(), 1);

    let records = fixture("interrupt.jsonl");
    let interrupt_maps: Vec<_> = records.iter().map(map).collect();
    let finished: Vec<_> = interrupt_maps.iter().filter(|m| m.finished).collect();
    assert_eq!(finished.len(), 2);
    assert!(finished[0].ended_aborted);
    assert!(!finished[0]
        .events
        .iter()
        .any(|e| matches!(native(e), NativeEvent::Usage { .. })));
    assert!(!finished[1].ended_aborted);
    assert!(!finished[1]
        .events
        .iter()
        .any(|e| matches!(native(e), NativeEvent::Usage { .. })));
    let interrupts: Vec<_> = records
        .iter()
        .filter(|r| r.to_string().contains("[Request interrupted by user]"))
        .collect();
    assert!(
        !interrupts.is_empty(),
        "fixture must contain the interrupt marker"
    );
    for record in interrupts {
        assert!(
            map(record).events.is_empty(),
            "interrupt user message must produce no events"
        );
    }
}

#[test]
fn sub_agent_assistant_text_produces_no_events_1342() {
    let empty = map(&serde_json::json!({
        "type": "assistant", "parent_tool_use_id": "toolu_123",
        "message": {"role": "assistant", "content": [{"type": "text", "text": "hi"}]}
    }));
    assert!(empty.events.is_empty() && !empty.finished && !empty.ended_aborted);
}

#[test]
fn sub_agent_tool_open_maps_to_tool_call_1342() {
    let open = map(&parent_tool(
        Some("toolu_task"),
        "t-sub-read",
        "Read",
        serde_json::json!({"file_path": "/work/a.rs"}),
    ));
    match native(&open.events[0]) {
        NativeEvent::ToolCall {
            id,
            title,
            status,
            raw_input,
            ..
        } => {
            assert_eq!(id, "t-sub-read");
            assert_eq!(title, "Read: /work/a.rs");
            assert_eq!(*status, "in_progress");
            assert!(raw_input.is_some());
        }
        o => panic!("{o:?}"),
    }
    assert!(!open.finished && !open.ended_aborted);
}

#[test]
fn sub_agent_tool_result_maps_to_tool_call_update_1342() {
    let done = map(&parent_result("toolu_task", "t-sub-read", "fn main() {}"));
    match native(&done.events[0]) {
        NativeEvent::ToolCallUpdate {
            id,
            status,
            content,
            ..
        } => {
            assert_eq!(id, "t-sub-read");
            assert_eq!(*status, "completed");
            assert_eq!(content.as_deref(), Some("fn main() {}"));
        }
        o => panic!("{o:?}"),
    }
    assert!(!done.finished && !done.ended_aborted);
}

#[test]
fn sub_agent_stream_and_error_result_produce_no_events_1342() {
    for message in [
        serde_json::json!({
            "type": "stream_event", "parent_tool_use_id": "toolu_task",
            "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "sub-agent prose"}}
        }),
        serde_json::json!({
            "type": "result", "parent_tool_use_id": "toolu_task",
            "subtype": "error_during_execution", "is_error": true, "result": "sub-agent failed"
        }),
    ] {
        let m = map(&message);
        assert!(m.events.is_empty() && !m.finished && !m.ended_aborted);
    }
}

#[test]
fn sub_agent_tools_preserve_call_and_update_order_1342() {
    let mappings: Vec<_> = [
        parent_tool(
            Some("toolu_task"),
            "t-a",
            "Grep",
            serde_json::json!({"pattern": "alpha"}),
        ),
        parent_tool(
            Some("toolu_task"),
            "t-b",
            "Bash",
            serde_json::json!({"command": "ls"}),
        ),
        parent_result("toolu_task", "t-b", "listing"),
        parent_result("toolu_task", "t-a", "match"),
    ]
    .iter()
    .map(map)
    .collect();
    let ids: Vec<_> = mappings
        .iter()
        .flat_map(|m| &m.events)
        .map(|e| match native(e) {
            NativeEvent::ToolCall { id, status, .. }
            | NativeEvent::ToolCallUpdate { id, status, .. } => (id.as_str(), status.as_str()),
            o => panic!("{o:?}"),
        })
        .collect();
    assert_eq!(
        ids,
        vec![
            ("t-a", "in_progress"),
            ("t-b", "in_progress"),
            ("t-b", "completed"),
            ("t-a", "completed"),
        ]
    );
    assert!(mappings.iter().all(|m| !m.finished));
}

#[test]
fn sub_agent_todo_write_emits_tool_call_not_plan_1342() {
    let sub_todo = map(&parent_tool(
        Some("toolu_task"),
        "t-sub-todo",
        "TodoWrite",
        serde_json::json!({"todos": [
            {"content": "sub step", "status": "in_progress", "activeForm": "Doing sub step"}
        ]}),
    ));
    assert!(!sub_todo
        .events
        .iter()
        .any(|e| matches!(native(e), NativeEvent::Plan(_))));
    assert_eq!(sub_todo.events.len(), 1);
    match native(&sub_todo.events[0]) {
        NativeEvent::ToolCall { id, title, .. } => {
            assert_eq!(id, "t-sub-todo");
            assert_eq!(title, "TodoWrite");
        }
        o => panic!("{o:?}"),
    }
}

#[test]
fn main_loop_todo_write_emits_plan_1342() {
    let main_todo = map(&serde_json::json!({
        "type": "assistant", "parent_tool_use_id": null,
        "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": "t-main-todo", "name": "TodoWrite",
             "input": {"todos": [
                 {"content": "main step", "status": "pending", "activeForm": "Doing main step"}
             ]}}
        ]}
    }));
    assert!(main_todo.events.iter().any(|e| matches!(
        native(e),
        NativeEvent::Plan(p) if p == &vec![("main step".to_string(), "pending".to_string())]
    )));
}

#[test]
fn main_loop_tool_call_maps_bash_title_1342() {
    match native(
        &map(&parent_tool(
            None,
            "t-main",
            "Bash",
            serde_json::json!({"command": "ls"}),
        ))
        .events[0],
    ) {
        NativeEvent::ToolCall { id, title, .. } => {
            assert_eq!(id, "t-main");
            assert_eq!(title, "Bash: ls");
        }
        o => panic!("{o:?}"),
    }
}

#[test]
fn main_loop_stream_event_maps_agent_text_1342() {
    assert!(matches!(
        map(&serde_json::json!({
            "type": "stream_event", "parent_tool_use_id": null,
            "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "main prose"}}
        }))
        .events
        .as_slice(),
        [AgentEvent::Native(NativeEvent::AgentText(t))] if t == "main prose"
    ));
}

#[test]
fn main_loop_success_result_finishes_without_events_1342() {
    let result = map(&serde_json::json!({
        "type": "result", "parent_tool_use_id": null,
        "subtype": "success", "is_error": false, "stop_reason": "end_turn"
    }));
    assert!(result.finished && !result.ended_aborted && result.events.is_empty());
}

#[test]
fn synthetic_assistant_and_ajax_plan_mapping_1359_1357() {
    match native(
        &map(&serde_json::json!({
            "type": "assistant", "parent_tool_use_id": null,
            "message": {"model": "<synthetic>", "role": "assistant", "content": [
                {"type": "text", "text": "## Context Usage"},
                {"type": "text", "text": "| Section | Tokens |"}
            ]}
        }))
        .events[0],
    ) {
        NativeEvent::AgentText(t) => assert_eq!(t, "## Context Usage\n| Section | Tokens |"),
        o => panic!("{o:?}"),
    }
    for message in [
        serde_json::json!({
            "type": "assistant", "parent_tool_use_id": null,
            "message": {"model": "claude-sonnet-4-6", "role": "assistant",
                "content": [{"type": "text", "text": "already streamed"}]}
        }),
        serde_json::json!({
            "type": "assistant", "parent_tool_use_id": "toolu_task",
            "message": {"model": "<synthetic>", "role": "assistant",
                "content": [{"type": "text", "text": "sub-agent output"}]}
        }),
        serde_json::json!({
            "type": "assistant", "error": "rate_limit", "parent_tool_use_id": null,
            "message": {"model": "<synthetic>", "role": "assistant",
                "content": [{"type": "text", "text": "You've hit your session limit"}]}
        }),
    ] {
        assert!(map(&message).events.is_empty());
    }
    match native(
        &map(&serde_json::json!({
            "type": "assistant", "parent_tool_use_id": null,
            "message": {"model": "<synthetic>", "role": "assistant", "content": [
                {"type": "tool_use", "id": "t-syn", "name": "Bash", "input": {"command": "ls"}}
            ]}
        }))
        .events[0],
    ) {
        NativeEvent::ToolCall { id, title, .. } => {
            assert_eq!(id, "t-syn");
            assert_eq!(title, "Bash: ls");
        }
        o => panic!("{o:?}"),
    }

    let plan = |entries: Value| serde_json::json!({"type": "ajax_plan", "entries": entries});
    match native(
        &map(&plan(serde_json::json!([
            {"content": "alpha", "status": "completed"},
            {"content": "beta", "status": "pending"}
        ])))
        .events[0],
    ) {
        NativeEvent::Plan(p) => assert_eq!(
            p,
            &vec![
                ("alpha".to_string(), "completed".to_string()),
                ("beta".to_string(), "pending".to_string())
            ]
        ),
        o => panic!("{o:?}"),
    }
    match native(&map(&plan(serde_json::json!([]))).events[0]) {
        NativeEvent::Plan(p) => assert!(p.is_empty()),
        o => panic!("{o:?}"),
    }
    match native(
        &map(&plan(serde_json::json!([
            {"content": "gamma"}, {"status": "pending"},
            {"content": 1, "status": "pending"},
            {"content": "delta", "status": "in_progress"}
        ])))
        .events[0],
    ) {
        NativeEvent::Plan(p) => {
            assert_eq!(p, &vec![("delta".to_string(), "in_progress".to_string())])
        }
        o => panic!("{o:?}"),
    }
    for message in [
        serde_json::json!({"type": "ajax_plan"}),
        serde_json::json!({"type": "ajax_plan", "entries": {"content": "x", "status": "y"}}),
    ] {
        assert!(map(&message).events.is_empty());
    }
}

#[test]
fn tool_results_map_status_content_and_images() {
    match native(
        &map(&serde_json::json!({
            "type": "user", "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": "boom"}
            ]}
        }))
        .events[0],
    ) {
        NativeEvent::ToolCallUpdate {
            id,
            status,
            content,
            raw_input,
            ..
        } => {
            assert_eq!(*id, "t1");
            assert_eq!(status.as_str(), "failed");
            assert_eq!(content.as_deref(), Some("boom"));
            assert!(raw_input.is_none());
        }
        o => panic!("{o:?}"),
    }
    match native(
        &map(&serde_json::json!({
            "type": "user", "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t2",
                 "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]}
            ]}
        }))
        .events[0],
    ) {
        NativeEvent::ToolCallUpdate {
            id,
            status,
            content,
            ..
        } => {
            assert_eq!(*id, "t2");
            assert_eq!(status.as_str(), "completed");
            assert_eq!(content.as_deref(), Some("a\nb"));
        }
        o => panic!("{o:?}"),
    }

    let png = NativeImage {
        data: "aGVsbG8=".to_string(),
        mime_type: "image/png".to_string(),
    };
    let jpeg = NativeImage {
        data: "ZGF0YQ==".to_string(),
        mime_type: "image/jpeg".to_string(),
    };
    let with_img = |content: Value| {
        serde_json::json!({
            "type": "user", "parent_tool_use_id": null,
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t-img", "content": content}
            ]}
        })
    };
    for (content, text, images, status) in [
        (
            serde_json::json!([
                {"type": "text", "text": "screenshot taken"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "aGVsbG8="}}
            ]),
            Some("screenshot taken"),
            vec![png],
            Some("completed"),
        ),
        (
            serde_json::json!([{"type": "image", "mimeType": "image/jpeg", "data": "ZGF0YQ=="}]),
            Some(""),
            vec![jpeg],
            None,
        ),
        (
            serde_json::json!([
                {"type": "image", "source": {"type": "base64", "media_type": "image/png"}},
                {"type": "image", "mimeType": "image/png"},
                {"type": "image", "source": {"type": "base64", "data": "aGVsbG8="}},
                {"type": "image", "mimeType": "image/png", "data": ""},
                {"type": "image"},
                {"type": "text", "text": "still here"}
            ]),
            Some("still here"),
            vec![],
            None,
        ),
        (
            serde_json::json!("plain output"),
            Some("plain output"),
            vec![],
            None,
        ),
    ] {
        match native(&map(&with_img(content)).events[0]) {
            NativeEvent::ToolCallUpdate {
                id,
                status: st,
                content: c,
                images: im,
                ..
            } => {
                assert_eq!(id, "t-img");
                if let Some(s) = status {
                    assert_eq!(st, s);
                }
                assert_eq!(c.as_deref(), text);
                assert_eq!(im, &images);
            }
            o => panic!("{o:?}"),
        }
    }
}

#[test]
fn meaningless_and_non_object_messages_map_to_empty() {
    let schema = serde_json::json!({"questions": [{"id": "q1"}]});
    let valid = map(&serde_json::json!({
        "type": "elicitation_request", "id": "req-1234",
        "message": "Confirm the action?", "schema": schema
    }));
    assert_eq!(valid.events.len(), 1);
    assert!(!valid.finished && !valid.ended_aborted);
    match native(&valid.events[0]) {
        NativeEvent::ElicitationRequest {
            request_id,
            message,
            schema: s,
        } => {
            assert_eq!(request_id, "req-1234");
            assert_eq!(message, "Confirm the action?");
            assert_eq!(*s, schema);
        }
        o => panic!("{o:?}"),
    }
    for message in [
        serde_json::json!({"type": "elicitation_request", "message": "hi", "schema": {"questions": []}}),
        serde_json::json!({"type": "elicitation_request", "id": "req-9", "message": "hi", "schema": [1, 2]}),
        serde_json::json!({"type": "unknown_type"}),
        serde_json::json!({"type": "system", "subtype": "init", "cwd": "/work/path"}),
        serde_json::json!({"type": "rate_limit_event"}),
        Value::String("not an object".into()),
        Value::Number(42.into()),
        Value::Null,
    ] {
        let m = map(&message);
        assert!(
            m.events.is_empty() && !m.finished && !m.ended_aborted,
            "expected no events for {message:?}"
        );
    }
}

#[test]
fn result_error_and_rate_outcomes() {
    let max_turns = map(&serde_json::json!({
        "type": "result", "subtype": "error_max_turns", "is_error": true, "stop_reason": null
    }));
    assert!(max_turns.finished && !max_turns.ended_aborted && max_turns.events.len() == 1);
    assert!(
        matches!(&max_turns.events[0], AgentEvent::Native(NativeEvent::Error(t)) if t.contains("error_max_turns"))
    );

    match native(
        &map(&serde_json::json!({
            "type": "result", "subtype": "success", "is_error": true, "api_error_status": 429,
            "result": "API Error: 429 Too Many Requests"
        }))
        .events[0],
    ) {
        NativeEvent::RateLimited { message } => {
            assert_eq!(message, "API Error: 429 Too Many Requests")
        }
        o => panic!("{o:?}"),
    }
    match native(
        &map(&serde_json::json!({
            "type": "result", "subtype": "error_during_execution", "is_error": true,
            "api_error_status": 500, "result": "internal failure"
        }))
        .events[0],
    ) {
        NativeEvent::Error(t) => assert_eq!(t, "Claude run failed: internal failure"),
        o => panic!("{o:?}"),
    }
    for result in [
        Value::Null,
        serde_json::json!(42),
        serde_json::json!(" \n\t"),
    ] {
        let m = map(&serde_json::json!({
            "type": "result", "subtype": "error_max_turns", "is_error": true, "result": result
        }));
        assert!(m.finished && !m.ended_aborted && m.events.len() == 1);
        assert!(matches!(
            native(&m.events[0]),
            NativeEvent::Error(t) if t == "Claude run failed: error_max_turns"
        ));
    }

    let silent = map(&serde_json::json!({
        "type": "result", "subtype": "success", "is_error": false, "stop_reason": "end_turn"
    }));
    assert!(silent.finished && !silent.ended_aborted && silent.events.is_empty());
    for (subtype, is_error, terminal_reason, aborted) in [
        ("success", false, "completed", false),
        ("error_during_execution", true, "aborted_streaming", true),
    ] {
        let m = map(&serde_json::json!({
            "type": "result", "subtype": subtype, "is_error": is_error,
            "terminal_reason": terminal_reason, "result": "provider text"
        }));
        assert!(m.finished && m.ended_aborted == aborted && m.events.is_empty());
    }

    let assistant = map(&serde_json::json!({
        "type": "assistant", "error": "rate_limit", "parent_tool_use_id": null,
        "message": {"role": "assistant", "model": "<synthetic>", "stop_reason": "stop_sequence",
            "content": [{"type": "text", "text": "You've hit your session limit · resets 6:30pm (America/Chicago)"}]}
    }));
    assert!(assistant.events.is_empty() && !assistant.finished && !assistant.ended_aborted);
    match native(
        &map(&serde_json::json!({
            "type": "result", "subtype": "success", "is_error": true,
            "result": "You've hit your session limit · resets 6:30pm (America/Chicago)",
            "usage": {"input_tokens": 3, "cache_creation_input_tokens": 0,
                "cache_read_input_tokens": 459829, "output_tokens": 0},
            "modelUsage": {"claude-sonnet-4-6": {"contextWindow": 1000000}},
            "stop_reason": null
        }))
        .events[0],
    ) {
        NativeEvent::RateLimited { message } => {
            assert_eq!(
                message,
                "You've hit your session limit · resets 6:30pm (America/Chicago)"
            );
            assert!(message.contains("You've hit your session limit"));
        }
        o => panic!("{o:?}"),
    }
}

#[test]
fn result_with_summed_usage_emits_no_usage_event_1334() {
    let usage = map(&serde_json::json!({
        "type": "result", "subtype": "success", "is_error": false, "stop_reason": "end_turn",
        "usage": {"input_tokens": 3, "cache_creation_input_tokens": 0,
            "cache_read_input_tokens": 459829, "output_tokens": 1200},
        "modelUsage": {"claude-sonnet-4-6": {"contextWindow": 1000000}}
    }));
    assert!(usage.finished && !usage.ended_aborted);
    assert!(!usage
        .events
        .iter()
        .any(|e| matches!(native(e), NativeEvent::Usage { .. })));
}

#[test]
fn todo_write_assistant_message_emits_plan_1338_and_tool_titles_1339() {
    let todo_only = map(&serde_json::json!({
        "type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": "toolu_todo_1", "name": "TodoWrite", "input": {"todos": [
                {"content": "first step", "status": "completed", "activeForm": "Finishing first step"},
                {"content": "second step", "status": "in_progress", "activeForm": "Doing second step"},
                {"content": "third step", "status": "pending", "activeForm": "Doing third step"}
            ]}}
        ]}
    }));
    assert_eq!(todo_only.events.len(), 2);
    match native(&todo_only.events[0]) {
        NativeEvent::ToolCall {
            id,
            title,
            kind,
            status,
            raw_input,
        } => {
            assert_eq!(id, "toolu_todo_1");
            assert_eq!(title, "TodoWrite");
            assert_eq!(*kind, "think");
            assert_eq!(*status, "in_progress");
            let todos = raw_input
                .as_ref()
                .and_then(Value::as_object)
                .and_then(|o| o.get("todos"));
            assert!(matches!(todos, Some(Value::Array(a)) if a.len() == 3));
        }
        o => panic!("{o:?}"),
    }
    match native(&todo_only.events[1]) {
        NativeEvent::Plan(p) => assert_eq!(
            p,
            &vec![
                ("first step".to_string(), "completed".to_string()),
                ("second step".to_string(), "in_progress".to_string()),
                ("third step".to_string(), "pending".to_string())
            ]
        ),
        o => panic!("{o:?}"),
    }
    let m = map(&serde_json::json!({
        "type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": "t-bash", "name": "Bash", "input": {"command": "ls -la /work"}},
            {"type": "tool_use", "id": "t-read", "name": "Read", "input": {"file_path": "/work/src/main.rs"}},
            {"type": "tool_use", "id": "t-grep", "name": "Grep", "input": {"pattern": "fn main"}},
            {"type": "tool_use", "id": "t-fetch", "name": "WebFetch", "input": {"url": "https://example.com/docs"}},
            {"type": "tool_use", "id": "t-task", "name": "Task",
                "input": {"description": "Explore layout", "prompt": "list the crates"}}
        ]}
    }));
    assert_eq!(m.events.len(), 5);
    for (e, (id, title, kind)) in m.events.iter().zip([
        ("t-bash", "Bash: ls -la /work", "execute"),
        ("t-read", "Read: /work/src/main.rs", "read"),
        ("t-grep", "Grep: fn main", "search"),
        ("t-fetch", "WebFetch: https://example.com/docs", "fetch"),
        ("t-task", "Task: Explore layout", "other"),
    ]) {
        match native(e) {
            NativeEvent::ToolCall {
                id: i,
                title: t,
                kind: k,
                status,
                raw_input,
            } => {
                assert_eq!(i, id);
                assert_eq!(t, title);
                assert_eq!(k, kind);
                assert_eq!(*status, "in_progress");
                assert!(raw_input.is_some(), "raw input must be carried: {e:?}");
            }
            o => panic!("{o:?}"),
        }
    }
    match native(
        &map(&serde_json::json!({
            "type": "assistant", "message": {"role": "assistant", "content": [
                {"type": "tool_use", "id": "t-bare", "name": "Task", "input": {"prompt": "go"}}
            ]}
        }))
        .events[0],
    ) {
        NativeEvent::ToolCall { title, .. } => assert_eq!(title, "Task"),
        o => panic!("{o:?}"),
    }
}

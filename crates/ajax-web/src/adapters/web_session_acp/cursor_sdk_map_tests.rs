use serde_json::Value;

use super::agent_event::{AgentEvent, NativeEvent};
use super::cursor_sdk_map::map_cursor_message;

const SESSION_ID: &str = "cursor-session-1";

fn map(message: &Value) -> super::rpc_session::RpcMapping {
    map_cursor_message(message, SESSION_ID)
}

fn native(event: &AgentEvent) -> &NativeEvent {
    match event {
        AgentEvent::Native(n) => n,
        other => panic!("expected a Native event, got {other:?}"),
    }
}

fn msg(json: &str) -> Value {
    serde_json::from_str(json).expect("fixture json")
}

fn tool(id: &str, name: &str, status: &str, args: &str) -> Value {
    serde_json::json!({
        "type": "tool_call",
        "call_id": id,
        "name": name,
        "status": status,
        "args": serde_json::from_str::<Value>(args).expect("tool args json"),
    })
}

#[test]
fn map_cursor_content_and_tools() {
    let assistant = msg(
        r#"{"type":"assistant","agent_id":"a1","run_id":"r1","message":{"role":"assistant","content":[{"type":"text","text":"first"},{"type":"text","text":""},{"type":"tool_use","id":"x","name":"read"},{"type":"text","text":"second"}]}}"#,
    );
    let assistant_map = map(&assistant);
    let texts: Vec<_> = assistant_map
        .events
        .iter()
        .map(|e| match native(e) {
            NativeEvent::AgentText(t) => t.as_str(),
            o => panic!("unexpected event: {o:?}"),
        })
        .collect();
    assert_eq!(texts, vec!["first", "second"]);

    match native(
        &map(&msg(
            r#"{"type":"thinking","text":"pondering","thinking_duration_ms":1}"#,
        ))
        .events[0],
    ) {
        NativeEvent::AgentThought(t) => assert_eq!(t, "pondering"),
        o => panic!("expected AgentThought, got {o:?}"),
    }
    assert!(map(&msg(r#"{"type":"thinking","text":""}"#))
        .events
        .is_empty());

    for (call_id, name, args, kind, title) in [
        (
            "call-1\nfc_1",
            "Read",
            r#"{"path":"/tmp/file.txt"}"#,
            "read",
            "Read: /tmp/file.txt",
        ),
        ("c1", "Read", r#"{"path":"f.rs"}"#, "read", "Read: f.rs"),
        ("c1", "Edit", r#"{"path":"f.rs"}"#, "edit", "Edit: f.rs"),
        ("c1", "Write", r#"{"path":""}"#, "edit", "Write"),
        ("c1", "Delete", "null", "edit", "Delete"),
        (
            "c1",
            "Shell",
            r#"{"command":"ls -la"}"#,
            "execute",
            "Shell: ls -la",
        ),
        (
            "c1",
            "Grep",
            r#"{"pattern":"fn main"}"#,
            "search",
            "Grep: fn main",
        ),
        (
            "c1",
            "Glob",
            r#"{"globPattern":"*.rs"}"#,
            "search",
            "Glob: *.rs",
        ),
        ("c1", "Ls", "null", "search", "Ls"),
        ("c1", "SemSearch", "null", "search", "SemSearch"),
        (
            "c1",
            "MysteryTool",
            r#"{"path":"/x"}"#,
            "other",
            "MysteryTool: /x",
        ),
    ] {
        match native(&map(&tool(call_id, name, "running", args)).events[0]) {
            NativeEvent::ToolCall {
                id,
                kind: got_kind,
                status,
                title: got_title,
                ..
            } => {
                assert_eq!(id, call_id);
                assert_eq!(got_kind, kind);
                assert_eq!(status, "in_progress");
                assert_eq!(got_title, title);
            }
            o => panic!("expected ToolCall for {name}, got {o:?}"),
        }
    }
}

#[test]
fn map_cursor_tool_updates_and_todos() {
    for (json, id, status, content, raw) in [
        (
            r#"{"type":"tool_call","call_id":"c1","name":"Read","status":"completed","args":{"path":"/tmp/file.txt"},"result":{"status":"success","value":{"content":"file body"}}}"#,
            "c1",
            "completed",
            Some("file body"),
            true,
        ),
        (
            r#"{"type":"tool_call","call_id":"c2","name":"Shell","status":"error","args":{"command":"false"},"result":{"status":"success","value":{"stdout":""}}}"#,
            "c2",
            "failed",
            None,
            false,
        ),
        (
            r#"{"type":"tool_call","call_id":"c3","name":"Shell","status":"completed","args":{"command":"echo hi"},"result":{"status":"success","value":{"stdout":"hi\n"}}}"#,
            "c3",
            "completed",
            Some("hi\n"),
            false,
        ),
        (
            r#"{"type":"tool_call","call_id":"c4","name":"Shell","status":"completed","args":{"command":"nope"},"result":{"status":"error","error":{"message":"boom"}}}"#,
            "c4",
            "failed",
            Some("boom"),
            false,
        ),
        (
            r#"{"type":"tool_call","call_id":"c5","name":"Edit","status":"completed","args":{"path":"/tmp/file.txt"},"result":{"status":"success","value":{"diffString":"--- a\n+++ b\n-old\n+new"}}}"#,
            "c5",
            "completed",
            Some("--- a\n+++ b\n-old\n+new"),
            false,
        ),
        (
            r#"{"type":"tool_call","call_id":"c6","name":"Edit","status":"completed","args":{"path":"/tmp/file.txt"},"result":{"status":"success","value":{"content":"edited","diffString":"--- a\n+++ b"}}}"#,
            "c6",
            "completed",
            Some("edited"),
            false,
        ),
    ] {
        let mapping = map(&msg(json));
        assert_eq!(mapping.events.len(), 1);
        match native(&mapping.events[0]) {
            NativeEvent::ToolCallUpdate {
                id: got_id,
                status: got_status,
                content: got_content,
                raw_input,
                ..
            } => {
                assert_eq!(got_id, id);
                assert_eq!(got_status, status);
                assert_eq!(got_content.as_deref(), content);
                if raw {
                    assert!(raw_input.is_some());
                }
            }
            o => panic!("expected ToolCallUpdate, got {o:?}"),
        }
    }

    let todos_args = r#"{"todos":[{"content":"do the thing","status":"inProgress"},{"content":"later thing","status":"pending"},{"content":"done thing","status":"completed"},{"content":"dropped thing","status":"cancelled"}]}"#;
    let expected = [
        ("do the thing".to_string(), "in_progress".to_string()),
        ("later thing".to_string(), "pending".to_string()),
        ("done thing".to_string(), "completed".to_string()),
        ("dropped thing".to_string(), "completed".to_string()),
    ];
    for status in ["running", "completed"] {
        let events = map(&tool("c5", "updateTodos", status, todos_args)).events;
        assert_eq!(events.len(), 1, "one Plan per {status} line");
        match native(&events[0]) {
            NativeEvent::Plan(entries) => assert_eq!(entries.as_slice(), &expected),
            o => panic!("expected Plan, got {o:?}"),
        }
    }
}

#[test]
fn map_cursor_ignored_and_results() {
    for json in [
        r#"{"type":"tool_call","name":"Read","status":"running"}"#,
        r#"{"type":"tool_call","call_id":42,"name":"Read","status":"running"}"#,
        r#"{"type":"usage","usage":{"inputTokens":1}}"#,
        r#"{"type":"status","status":"RUNNING","message":""}"#,
        r#"{"type":"task"}"#,
        r#"{"type":"system"}"#,
        r#"{"type":"user"}"#,
        r#"{"type":"request"}"#,
        r#"{"type":"totally_unknown"}"#,
        "null",
        r#""a line""#,
        "{}",
    ] {
        let mapping = map(&msg(json));
        assert!(mapping.events.is_empty(), "{json} must map to nothing");
        assert!(!mapping.finished);
        assert!(!mapping.ended_aborted);
    }

    for (json, finished, ended_aborted, expect) in [
        (
            r#"{"type":"result","status":"finished","usage":{"inputTokens":1,"outputTokens":2,"totalTokens":3}}"#,
            true,
            false,
            0u8,
        ),
        (r#"{"type":"result","status":"cancelled"}"#, true, true, 0),
        (
            r#"{"type":"result","status":"error","error":"run exploded"}"#,
            true,
            false,
            1,
        ),
        (r#"{"type":"result","status":"error"}"#, true, false, 2),
        (r#"{"type":"result","status":"weird"}"#, true, false, 3),
        (r#"{"type":"result"}"#, true, false, 2),
        (
            r#"{"type":"result","status":7,"error":"boom"}"#,
            true,
            false,
            4,
        ),
        (
            r#"{"type":"result","status":"error","error":"slow down","errorName":"RateLimitError"}"#,
            true,
            false,
            5,
        ),
        (
            r#"{"type":"result","status":"error","error":"Too many requests: usage limits exceeded"}"#,
            true,
            false,
            6,
        ),
        (
            r#"{"type":"result","status":"error","error":"529 overloaded","errorName":"Error"}"#,
            true,
            false,
            7,
        ),
    ] {
        let mapping = map(&msg(json));
        assert_eq!(mapping.finished, finished);
        assert_eq!(mapping.ended_aborted, ended_aborted);
        match expect {
            0 => assert!(mapping.events.is_empty()),
            1 => match &mapping.events[0] {
                AgentEvent::Native(NativeEvent::Error(t)) => assert_eq!(t, "run exploded"),
                o => panic!("expected Error, got {o:?}"),
            },
            2 => match &mapping.events[0] {
                AgentEvent::Native(NativeEvent::Error(t)) => assert_eq!(t, "cursor run failed"),
                o => panic!("expected Error, got {o:?}"),
            },
            3 => assert_eq!(
                mapping.events.len(),
                1,
                "unrecognized status must be treated as an error"
            ),
            4 => match &mapping.events[0] {
                AgentEvent::Native(NativeEvent::Error(t)) => assert_eq!(t, "boom"),
                o => panic!("expected Error, got {o:?}"),
            },
            5 => match mapping.events.as_slice() {
                [AgentEvent::Native(NativeEvent::RateLimited { message })] => {
                    assert_eq!(message, "slow down");
                }
                o => panic!("expected RateLimited, got {o:?}"),
            },
            6 => match mapping.events.as_slice() {
                [AgentEvent::Native(NativeEvent::RateLimited { message })] => {
                    assert_eq!(message, "Too many requests: usage limits exceeded");
                }
                o => panic!("expected RateLimited, got {o:?}"),
            },
            7 => match mapping.events.as_slice() {
                [AgentEvent::Native(NativeEvent::Error(t))] => assert_eq!(t, "529 overloaded"),
                o => panic!("expected Error, got {o:?}"),
            },
            _ => panic!("bad expect code {expect}"),
        }
    }
}

use std::path::PathBuf;

use serde_json::{json, Value};

use super::agent_event::{AgentEvent, NativeEvent};
use super::pi_rpc_map::{map_record, run_error};
use super::rpc_session::fold_pending_error;

const SID: &str = "acp-session-1";

fn fixture(name: &str) -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/pi_rpc")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read {path:?}: {e}"))
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("json"))
        .collect()
}

fn replay(records: &[Value]) -> (Vec<AgentEvent>, bool, bool) {
    let mut events = Vec::new();
    let mut finished = false;
    let mut ended_aborted = false;
    for record in records {
        let m = map_record(record, SID);
        events.extend(m.events);
        finished |= m.finished;
        ended_aborted |= m.ended_aborted;
    }
    (events, finished, ended_aborted)
}

fn nat(e: &AgentEvent) -> &NativeEvent {
    match e {
        AgentEvent::Native(n) => n,
        o => panic!("native expected, got {o:?}"),
    }
}

fn sole_error(es: &[AgentEvent]) -> &str {
    match es {
        [AgentEvent::Native(NativeEvent::Error(t))] => t.as_str(),
        o => panic!("one Error expected, got {o:?}"),
    }
}

fn thoughts(es: &[AgentEvent], end: usize) -> String {
    es[..end]
        .iter()
        .map(|e| match nat(e) {
            NativeEvent::AgentThought(t) => t.as_str(),
            o => panic!("thought expected, got {o:?}"),
        })
        .collect()
}

fn from_line(line: &str) -> Value {
    serde_json::from_str(line).expect(line)
}

fn ev(line: &str) -> Vec<AgentEvent> {
    map_record(&from_line(line), SID).events
}

fn check_compaction(label: &str, record: &Value, want: &str) {
    let m = map_record(record, SID);
    if want == "empty" {
        assert!(m.events.is_empty(), "{label}");
    } else if let Some(msg) = want.strip_prefix("error:") {
        assert_eq!(sole_error(&m.events), msg, "{label}");
    } else if let Some(msg) = want.strip_prefix("text:") {
        assert!(
            matches!(
                m.events.as_slice(),
                [AgentEvent::Native(NativeEvent::AgentText(t))] if t == msg
            ),
            "{label}"
        );
    } else {
        panic!("{want}");
    }
    assert!(!m.finished, "{label}");
    if label == "manual_compaction_end_failure_emits_nothing_1360" {
        assert_eq!(run_error(record), None, "{label}");
    }
}

#[test]
fn jsonl_transcripts_finish_flags_and_ignored_records() {
    let (events, finished, ended_aborted) = replay(&fixture("prompt.jsonl"));
    assert_eq!(events.len(), 1);
    assert!(matches!(nat(&events[0]), NativeEvent::AgentText(t) if t == "ok"));
    assert!(finished && !ended_aborted);

    let (events, finished, ended_aborted) = replay(&fixture("toolcall.jsonl"));
    assert_eq!(events.len(), 8);
    assert_eq!(thoughts(&events, 4), "The user wants me");
    assert!(matches!(
        nat(&events[4]),
        NativeEvent::ToolCall { id, title, kind, status, raw_input }
            if id == "chatcmpl-tool-be93830d9b11882f"
            && title == "bash: echo hi"
            && kind == "execute"
            && status == "in_progress"
            && raw_input.as_ref().and_then(|v| v.get("command")).and_then(Value::as_str) == Some("echo hi")
    ));
    for (i, st, body) in [(5, "in_progress", "hi\n"), (6, "completed", "hi\n")] {
        assert!(matches!(
            nat(&events[i]),
            NativeEvent::ToolCallUpdate { id, status, content, .. }
                if id == "chatcmpl-tool-be93830d9b11882f" && status == st && content.as_deref() == Some(body)
        ));
    }
    assert!(matches!(nat(&events[7]), NativeEvent::AgentText(t) if t == "done"));
    assert!(finished && !ended_aborted);

    let (events, finished, ended_aborted) = replay(&fixture("abort.jsonl"));
    assert_eq!(events.len(), 6);
    assert_eq!(thoughts(&events, 3), "A writing task");
    let msg: String = events[3..]
        .iter()
        .map(|e| match nat(e) {
            NativeEvent::AgentText(t) => t.as_str(),
            o => panic!("text expected, got {o:?}"),
        })
        .collect();
    assert_eq!(msg, "# Ocean T");
    assert!(finished && ended_aborted);

    let (events, finished, _) = replay(&[serde_json::json!({
        "type": "tool_execution_end",
        "toolCallId": "chatcmpl-tool-be93830d9b11882f",
        "toolName": "bash",
        "result": { "content": [{ "type": "text", "text": "boom\n" }] },
        "isError": true,
    })]);
    assert!(matches!(
        nat(&events[0]),
        NativeEvent::ToolCallUpdate { status, content, .. }
            if status == "failed" && content.as_deref() == Some("boom\n")
    ));
    assert!(!finished);

    assert!(replay(&[serde_json::json!({ "type": "agent_settled" })]).1);
    let aborted_end = fixture("abort.jsonl")
        .into_iter()
        .find(|r| {
            r.get("type").and_then(Value::as_str) == Some("message_end")
                && r.pointer("/message/stopReason").and_then(Value::as_str) == Some("aborted")
        })
        .expect("aborted message_end");
    let (events, finished, ended_aborted) = replay(&[aborted_end]);
    assert!(ended_aborted && !finished && events.is_empty());

    let prompt = fixture("prompt.jsonl");
    let ignored: Vec<_> = prompt
        .iter()
        .filter(|r| {
            matches!(
                r.get("type").and_then(Value::as_str),
                Some("response") | Some("extension_ui_request")
            )
        })
        .collect();
    assert!(!ignored.is_empty(), "fixture lost its non-adapter records");
    let mut records: Vec<Value> = ignored.into_iter().cloned().collect();
    records.extend([
        serde_json::json!({ "type": "something_new", "data": 1 }),
        serde_json::json!({ "type": "message_start", "message": { "role": "system" } }),
        serde_json::json!({ "type": "turn_start" }),
    ]);
    for record in &records {
        let m = map_record(record, SID);
        assert!(
            m.events.is_empty() && !m.finished && !m.ended_aborted,
            "{record}"
        );
    }
    for line in [
        "null",
        "{}",
        r#"{"type":42}"#,
        r#"{"type":"message_update"}"#,
        r#"{"type":"message_update","assistantMessageEvent":"nope"}"#,
        r#"{"type":"message_update","assistantMessageEvent":{"type":7,"delta":1}}"#,
        r#"{"type":"tool_execution_start","toolCallId":null}"#,
        r#"{"type":"tool_execution_update","toolCallId":9,"partialResult":"x"}"#,
        r#"{"type":"tool_execution_end"}"#,
        r#"{"type":"tool_execution_end","toolCallId":[1],"result":{"content":3}}"#,
        r#"{"type":"message_end","message":{"stopReason":[]}}"#,
        r#""just a string""#,
        "[1,2,3]",
    ] {
        let record = from_line(line);
        let m = map_record(&record, SID);
        assert!(!m.finished || record.get("type").and_then(Value::as_str) == Some("agent_settled"));
    }
}

#[test]
fn extension_ui_notify_is_surfaced_1361() {
    let ui_confirm = r#"{"type":"extension_ui_request","id":"ui-1","method":"confirm","message":"Delete branch?"}"#;
    assert!(matches!(
        nat(&ev(ui_confirm)[0]),
        NativeEvent::ElicitationRequest { request_id, message, schema }
            if request_id == "ui-1"
            && message == "Delete branch?"
            && schema["properties"]["confirmed"]["type"] == "boolean"
            && schema["required"].as_array().unwrap().iter().any(|v| v == "confirmed")
    ));
    let ui_select = json!({
        "type": "extension_ui_request",
        "id": "ui-2",
        "method": "select",
        "title": "Pick target",
        "options": ["a", "b"],
    });
    assert!(matches!(
        nat(&map_record(&ui_select, SID).events[0]),
        NativeEvent::ElicitationRequest { request_id, message, schema }
            if request_id == "ui-2"
            && message == "Pick target"
            && schema["properties"]["value"]["type"] == "string"
            && schema["properties"]["value"]["enum"].as_array().unwrap().len() == 2
            && schema["properties"]["value"]["enum"][0] == "a"
            && schema["properties"]["value"]["enum"][1] == "b"
    ));
    for line in [
        r#"{"type":"extension_ui_request","id":"ui-3","method":"setStatus","message":"hello"}"#,
        r#"{"type":"extension_ui_request","id":"ui-3","method":"setWidget","message":"hello"}"#,
        r#"{"type":"extension_ui_request","id":"ui-3","method":"setTitle","message":"hello"}"#,
        r#"{"type":"extension_ui_request","method":"confirm","message":"hello"}"#,
    ] {
        assert!(ev(line).is_empty(), "{line}");
    }
    for record in [
        json!({
            "type": "extension_ui_request",
            "id": "u5",
            "method": "notify",
            "message": "3 extensions loaded",
        }),
        json!({
            "type": "extension_ui_request",
            "id": "u5",
            "method": "notify",
            "message": "3 extensions loaded",
            "notifyType": "info",
        }),
        json!({
            "type": "extension_ui_request",
            "id": "u5",
            "method": "notify",
            "message": "3 extensions loaded",
            "notifyType": "warning",
        }),
    ] {
        let m = map_record(&record, SID);
        assert_eq!(m.events.len(), 1);
        assert!(
            matches!(nat(&m.events[0]), NativeEvent::OperatorNote(t) if t == "3 extensions loaded")
        );
        assert!(!m.finished);
    }
    let ui_err = json!({
        "type": "extension_ui_request",
        "id": "u5",
        "method": "notify",
        "message": "3 extensions loaded",
        "notifyType": "error",
    });
    assert!(matches!(
        nat(&map_record(&ui_err, SID).events[0]),
        NativeEvent::Error(t) if t == "3 extensions loaded"
    ));
    let ui_empty = r#"{"type":"extension_ui_request","id":"u5","method":"notify","message":"","notifyType":"error"}"#;
    assert!(ev(ui_empty).is_empty());
}

#[test]
fn auto_retry_fold_and_extension_error_paths_1335() {
    let overloaded = json!({
        "type": "message_end",
        "message": {
            "role": "assistant",
            "stopReason": "error",
            "errorMessage": "529 overloaded",
        },
    });
    let held = map_record(&overloaded, SID);
    assert!(held.events.is_empty() && !held.finished && !held.ended_aborted);
    for line in [
        r#"{"type":"auto_retry_start","attempt":1,"maxAttempts":3,"delayMs":2000,"errorMessage":"529 overloaded"}"#,
        r#"{"type":"auto_retry_end","success":true,"attempt":2}"#,
    ] {
        assert!(ev(line).is_empty(), "{line}");
    }
    let retry_fail = json!({
        "type": "auto_retry_end",
        "success": false,
        "attempt": 3,
        "finalError": "529 overloaded after 3 attempts",
    });
    assert_eq!(
        sole_error(&map_record(&retry_fail, SID).events),
        "529 overloaded after 3 attempts"
    );
    let rate_limited = json!({
        "type": "auto_retry_end",
        "success": false,
        "attempt": 3,
        "finalError": "429 Too Many Requests: rate limit exceeded",
    });
    assert!(matches!(
        map_record(&rate_limited, SID).events.as_slice(),
        [AgentEvent::Native(NativeEvent::RateLimited { message })]
            if message == "429 Too Many Requests: rate limit exceeded"
    ));
    let err = json!({
        "type": "message_end",
        "message": {
            "role": "assistant",
            "stopReason": "error",
            "errorMessage": "Monthly usage limit reached",
        },
    });
    let settled = from_line(r#"{"type":"agent_settled"}"#);
    let mut pending = None;
    let mut out = Vec::new();
    for record in [&err, &settled] {
        let mut m = map_record(record, SID);
        fold_pending_error(&mut pending, record, &mut m);
        out.extend(m.events);
    }
    assert!(matches!(
        out.as_slice(),
        [AgentEvent::Native(NativeEvent::RateLimited { message })]
            if message == "Monthly usage limit reached"
    ));
    let ext_err = ev(
        r#"{"type":"extension_error","extensionPath":"/p/ext.ts","event":"tool_call","error":"boom"}"#,
    );
    let ext = sole_error(&ext_err);
    assert!(ext.contains("boom") && ext.contains("/p/ext.ts"), "{ext}");
}

#[test]
fn compaction_end_outcomes_1335_1360() {
    for (label, record, want) in [
        (
            "aborted_compaction_emits_nothing_1335",
            json!({
                "type": "compaction_end",
                "reason": "overflow",
                "aborted": true,
                "willRetry": false,
                "errorMessage": "cancelled by user",
            }),
            "empty",
        ),
        (
            "manual_compaction_end_failure_emits_nothing_1360",
            json!({
                "type": "compaction_end",
                "reason": "manual",
                "aborted": false,
                "willRetry": false,
                "errorMessage": "Compaction failed: Nothing to compact (session too small)",
            }),
            "empty",
        ),
        (
            "threshold_compaction_end_failure_still_emits_error_1360",
            json!({
                "type": "compaction_end",
                "reason": "threshold",
                "aborted": false,
                "willRetry": false,
                "errorMessage": "compaction model unavailable",
            }),
            "error:compaction model unavailable",
        ),
        (
            "compaction_end_error_emits_error_1335",
            json!({
                "type": "compaction_end",
                "reason": "overflow",
                "aborted": false,
                "willRetry": false,
                "errorMessage": "compaction model unavailable",
            }),
            "error:compaction model unavailable",
        ),
        (
            "manual_compaction_success_confirms_token_counts_1360",
            json!({
                "type": "compaction_end",
                "reason": "manual",
                "aborted": false,
                "willRetry": false,
                "result": {
                    "summary": "...",
                    "tokensBefore": 150000,
                    "estimatedTokensAfter": 32000,
                },
            }),
            "text:Context compacted: 150000 \u{2192} 32000 tokens.\n",
        ),
        (
            "manual_compaction_success_without_counts_confirms_1360",
            json!({
                "type": "compaction_end",
                "reason": "manual",
                "aborted": false,
                "willRetry": false,
            }),
            "text:Context compacted.\n",
        ),
        (
            "non_manual_compaction_success_emits_nothing_1360",
            json!({
                "type": "compaction_end",
                "reason": "threshold",
                "aborted": false,
                "willRetry": false,
                "result": {
                    "tokensBefore": 150000,
                    "estimatedTokensAfter": 32000,
                },
            }),
            "empty",
        ),
    ] {
        check_compaction(label, &record, want);
    }
}

#[test]
fn tool_kind_and_title_map_by_tool_name_1339() {
    for (case, name, args, want_kind, want_title) in [
        (
            "read",
            "read",
            r#"{"path":"/tmp/a.txt"}"#,
            "read",
            "read: /tmp/a.txt",
        ),
        (
            "edit",
            "edit",
            r#"{"path":"/tmp/b.rs","oldText":"x","newText":"y"}"#,
            "edit",
            "edit: /tmp/b.rs",
        ),
        (
            "write",
            "write",
            r#"{"path":"/tmp/c.md","content":"hello"}"#,
            "edit",
            "write: /tmp/c.md",
        ),
        (
            "grep",
            "grep",
            r#"{"pattern":"foo"}"#,
            "search",
            "grep: foo",
        ),
        (
            "grep_path",
            "grep",
            r#"{"pattern":"TODO","path":"src"}"#,
            "search",
            "grep: TODO",
        ),
        (
            "find",
            "find",
            r#"{"pattern":"*.rs"}"#,
            "search",
            "find: *.rs",
        ),
        ("ls", "ls", r#"{"path":"."}"#, "search", "ls: ."),
        (
            "bash",
            "bash",
            r#"{"command":"echo hi"}"#,
            "execute",
            "bash: echo hi",
        ),
        ("bash_bare", "bash", "", "execute", "bash"),
        (
            "mystery_tool",
            "mystery_tool",
            "{}",
            "other",
            "mystery_tool",
        ),
    ] {
        let mut record = serde_json::json!({
            "type": "tool_execution_start",
            "toolCallId": "call-1",
            "toolName": name,
        });
        if case != "bash_bare" {
            record["args"] = serde_json::from_str::<Value>(args).expect(case);
        }
        let m = map_record(&record, SID);
        assert_eq!(m.events.len(), 1, "{case}");
        assert!(
            matches!(
                nat(&m.events[0]),
                NativeEvent::ToolCall { title, kind, status, .. }
                    if title == want_title && kind == want_kind && status == "in_progress"
            ),
            "{case}"
        );
    }
}

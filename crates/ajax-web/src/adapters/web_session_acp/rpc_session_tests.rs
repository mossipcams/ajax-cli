use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use super::agent_event::{AgentEvent, NativeEvent};
use super::jsonl_process::JsonlProcess;
use super::pi_rpc_handshake::handshake;
use super::pi_rpc_map::map_record;
use serde_json::{json, Value};

use super::rpc_session::{carry_tool_inputs, fold_pending_error, RpcSession, RpcStep};

const T10: Duration = Duration::from_secs(10);
const T500: Duration = Duration::from_millis(500);

fn session(flags: &[&str], close_stdin: bool) -> RpcSession {
    let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut args = vec![cwd
        .join("tests/fixtures/fake_pi_rpc.js")
        .to_string_lossy()
        .into_owned()];
    args.extend(flags.iter().map(|s| (*s).to_string()));
    let mut process = JsonlProcess::spawn(Path::new("node"), &args, cwd).expect("spawn");
    let hs = handshake(&mut process, T10).expect("handshake");
    if close_stdin {
        process.close_stdin();
    }
    RpcSession::new(process, hs, map_record)
}

fn has_text(events: &[AgentEvent]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, AgentEvent::Native(NativeEvent::AgentText(_))))
}

#[test]
fn unprompted_agent_text_finishes_turn_but_idle_startup_settled_does_not() {
    let mut run = session(&[], false);
    assert!(!run.run_active());

    let text = json!({
        "type": "message_update",
        "assistantMessageEvent": { "type": "text_delta", "delta": "wake" },
    });
    assert!(matches!(
        run.apply_record_for_test(&text),
        Some(RpcStep::Events(events)) if has_text(&events)
    ));
    assert!(
        run.abortable(),
        "busy agent text must mark an unprompted turn"
    );

    let settled = json!({ "type": "agent_settled", "aborted": false });
    assert!(matches!(
        run.apply_record_for_test(&settled),
        Some(RpcStep::RunFinished { aborted: false })
    ));
    assert!(!run.run_active());
    assert!(!run.abortable());

    let mut idle = session(&[], false);
    let note = json!({
        "type": "extension_ui_request",
        "method": "notify",
        "message": "log_cleanup: removed 1 daily logs",
    });
    assert!(matches!(
        idle.apply_record_for_test(&note),
        Some(RpcStep::Events(events)) if events.iter().all(|event| matches!(
            event,
            AgentEvent::Native(NativeEvent::OperatorNote(_))
        ))
    ));
    assert!(
        !idle.abortable(),
        "operator notes must not open an unprompted turn"
    );

    assert!(
        idle.apply_record_for_test(&settled).is_none(),
        "settled with no unprompted turn must not emit RunFinished"
    );
}

#[test]
fn pi_startup_notify_before_prompt_does_not_finish_a_phantom_turn_issue_1840() {
    let mut session = session(&["--startup-notify"], false);
    assert!(!session.run_active());
    assert!(!session.abortable());
    let deadline = std::time::Instant::now() + T10;
    loop {
        match session.next_step(Duration::from_millis(100)) {
            RpcStep::Events(events) => {
                assert!(
                    events.iter().all(|event| matches!(
                        event,
                        AgentEvent::Native(NativeEvent::OperatorNote(_))
                    )),
                    "startup chatter must not become agent prose: {events:?}"
                );
                assert!(!session.abortable(), "notes must not mark the session busy");
            }
            RpcStep::RunFinished { .. } => panic!("unprompted agent_settled must not finish a run"),
            RpcStep::Idle if std::time::Instant::now() >= deadline => break,
            RpcStep::Idle => {}
            other => panic!("unexpected step: {other:?}"),
        }
    }
}

#[test]
fn issue_1272_and_1360_prompt_command_guard_and_edge_steps() {
    let mut run = session(&[], false);
    assert_eq!(run.session_id(), "fake-pi-rpc-session-1");
    assert!(!run.run_active());
    run.begin_prompt("hello fake pi").expect("prompt");
    assert!(run.run_active());
    assert!(matches!(
        run.next_step(T10),
        RpcStep::Events(e) if has_text(&e)
    ));
    assert!(matches!(
        run.next_step(T10),
        RpcStep::RunFinished { aborted: false }
    ));
    assert!(!run.run_active());

    let mut hold = session(&["--hold-run"], false);
    hold.begin_prompt("hello fake pi").expect("prompt");
    assert!(matches!(hold.next_step(T10), RpcStep::Events(e) if has_text(&e)));
    hold.abort().expect("abort");
    assert!(matches!(
        hold.next_step(T10),
        RpcStep::RunFinished { aborted: true }
    ));
    assert!(!hold.run_active());

    let mut dup = session(&[], false);
    dup.begin_prompt("first").expect("first");
    assert!(dup
        .begin_prompt("second")
        .unwrap_err()
        .to_lowercase()
        .contains("active"));
    assert!(dup.run_active());

    let mut idle = session(&[], false);
    assert!(idle.abort().unwrap_err().to_lowercase().contains("active"));
    idle.begin_prompt("hello fake pi").expect("begin");
    idle.abort().expect("active abort");

    let mut bad = session(&["--reject-prompt"], false);
    bad.begin_prompt("nope").expect("prompt");
    assert!(matches!(
        bad.next_step(T10),
        RpcStep::PromptRejected(d) if d == "rejected for test"
    ));
    assert!(!bad.run_active());

    let mut pending = session(&["--interleave-text"], false);
    assert!(matches!(
        pending.next_step(T10),
        RpcStep::Events(e) if e.iter().find_map(|ev| match ev {
            AgentEvent::Native(NativeEvent::AgentText(t)) => Some(t.as_str()),
            _ => None,
        }) == Some("pending-text")
    ));
    assert!(matches!(pending.next_step(T500), RpcStep::Idle));

    let mut exited = session(&[], true);
    assert!(matches!(exited.next_step(T10), RpcStep::Exited));
    assert!(!exited.run_active());

    let mut ok = session(&[], false);
    ok.begin_command("compact", json!({})).expect("command");
    let id = ok.prompt_id.clone().expect("id");
    assert!(matches!(
        ok.prompt_response_step(
            &json!({"id":id,"type":"response","command":"compact","success":true,"data":{}})
        ),
        Some(RpcStep::RunFinished { aborted: false })
    ));
    assert!(!ok.run_active() && ok.prompt_id.is_none());

    let mut fail = session(&[], false);
    fail.begin_command("compact", json!({})).expect("command");
    let id = fail.prompt_id.clone().expect("id");
    let reject = json!({
        "id": id,
        "type": "response",
        "command": "compact",
        "success": false,
        "error": "Nothing to compact (session too small)",
    });
    assert!(matches!(
        fail.prompt_response_step(&reject),
        Some(RpcStep::PromptRejected(d)) if d == "Nothing to compact (session too small)"
    ));
    assert!(!fail.run_active());

    let mut started = session(&[], false);
    started.begin_prompt("hello fake pi").expect("prompt");
    let id = started.prompt_id.clone().expect("id");
    assert!(started
        .prompt_response_step(
            &json!({"id":id,"type":"response","command":"prompt","success":true,"data":{"disposition":"started"}})
        )
        .is_none());
    assert!(started.run_active());
}
fn adopted_like() -> RpcSession {
    let mut run = session(&[], false);
    run.begin_prompt("hello fake pi").expect("prompt");
    run.prompt_id = None;
    run
}

#[test]
fn adopted_turn_ignores_replies_to_other_requests_1867() {
    for command in [
        "set_model",
        "set_thinking_level",
        "get_session_stats",
        "get_context_usage",
        "elicitation_response",
        "abort",
    ] {
        for (success, error) in [(true, None), (false, Some("boom"))] {
            let mut run = adopted_like();
            let mut record = json!({"id": "other", "type": "response", "command": command, "success": success, "data": {}});
            if let Some(error) = error {
                record["error"] = json!(error);
            }
            assert!(
                run.prompt_response_step(&record).is_none(),
                "{command} success={success}"
            );
            assert!(run.run_active(), "{command} success={success}");
        }
    }
    let mut compact = adopted_like();
    assert!(matches!(
        compact.prompt_response_step(&json!({"id": "other", "type": "response", "command": "compact", "success": true, "data": {}})),
        Some(RpcStep::RunFinished { aborted: false })
    ));
    let mut rejected = adopted_like();
    assert!(matches!(
        rejected.prompt_response_step(&json!({"id": "other", "type": "response", "command": "prompt", "success": false, "error": "nope", "data": {}})),
        Some(RpcStep::PromptRejected(_))
    ));
}

fn tu(id: &str, st: &str, raw: Option<Value>) -> AgentEvent {
    AgentEvent::Native(NativeEvent::ToolCallUpdate {
        id: id.into(),
        status: st.into(),
        content: Some("tool output".into()),
        images: Vec::new(),
        raw_input: raw,
    })
}

fn tc(id: &str, raw: Option<Value>) -> AgentEvent {
    AgentEvent::Native(NativeEvent::ToolCall {
        id: id.into(),
        title: "Edit file".into(),
        kind: "edit".into(),
        status: "in_progress".into(),
        raw_input: raw,
    })
}

fn raw(e: &AgentEvent) -> Option<Value> {
    match e {
        AgentEvent::Native(NativeEvent::ToolCallUpdate { raw_input, .. }) => raw_input.clone(),
        o => panic!("ToolCallUpdate expected, got {o:?}"),
    }
}

fn fold(records: &[Value]) -> Vec<AgentEvent> {
    let mut pending = None;
    let mut out = Vec::new();
    for record in records {
        let mut m = map_record(record, "acp-session-1");
        fold_pending_error(&mut pending, record, &mut m);
        out.extend(m.events);
    }
    out
}

fn err_events(es: &[AgentEvent]) -> Vec<&str> {
    es.iter()
        .filter_map(|e| match e {
            AgentEvent::Native(NativeEvent::Error(t)) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

fn aerr(msg: &str) -> Value {
    json!({
        "type": "message_end",
        "message": { "role": "assistant", "stopReason": "error", "errorMessage": msg },
    })
}

fn astop(msg: &str) -> Value {
    json!({
        "type": "message_end",
        "message": { "role": "assistant", "stopReason": "stop", "content": [{ "type": "text", "text": msg }] },
    })
}

#[test]
fn carry_tool_inputs_attaches_prunes_and_ignores_invalid_inputs() {
    let input = json!({ "path": "src/a.rs", "old_text": "x" });
    let mut memo = HashMap::new();
    let mut ev = vec![
        tc("c1", Some(input.clone())),
        tu("c1", "in_progress", None),
        tu("c1", "completed", None),
    ];
    carry_tool_inputs(&mut memo, &mut ev);
    assert_eq!(raw(&ev[1]), Some(input.clone()));
    assert_eq!(raw(&ev[2]), Some(input));
    assert!(memo.is_empty());

    let mut memo = HashMap::new();
    let mut ev = vec![
        tc("c1", Some(json!({ "path": "src/a.rs" }))),
        tu("c1", "completed", None),
        tu("c1", "completed", None),
    ];
    carry_tool_inputs(&mut memo, &mut ev);
    assert_eq!(raw(&ev[2]), None);
    assert!(memo.is_empty());

    let second = json!({ "path": "src/b.rs" });
    let mut memo = HashMap::new();
    let mut ev = vec![
        tc("c1", Some(json!({ "path": "src/a.rs" }))),
        tu("c1", "in_progress", Some(second.clone())),
        tu("c1", "completed", None),
    ];
    carry_tool_inputs(&mut memo, &mut ev);
    assert_eq!(raw(&ev[1]), Some(second.clone()));
    assert_eq!(raw(&ev[2]), Some(second));

    let keep = json!({ "path": "src/a.rs" });
    let mut memo = HashMap::new();
    let mut ev = vec![
        tc("c1", Some(json!(42))),
        tu("c1", "completed", None),
        tc("c2", Some(keep.clone())),
        tu("c9", "completed", None),
    ];
    carry_tool_inputs(&mut memo, &mut ev);
    assert_eq!(raw(&ev[1]), None);
    assert_eq!(raw(&ev[3]), None);
    assert_eq!(memo.len(), 1);
    assert_eq!(memo.get("c2"), Some(&keep));
}

#[test]
fn fold_pending_error_sequences_1335() {
    let once = fold(&[
        aerr("401 invalid api key"),
        json!({ "type": "agent_settled", "aborted": false }),
    ]);
    assert_eq!(err_events(&once), vec!["401 invalid api key"]);
    assert!(matches!(
        once.last(),
        Some(AgentEvent::Native(NativeEvent::Error(_)))
    ));

    for silent in [
        fold(&[
            aerr("529 overloaded"),
            json!({
                "type": "auto_retry_start",
                "attempt": 1,
                "maxAttempts": 3,
                "delayMs": 2000,
                "errorMessage": "529 overloaded",
            }),
            astop("ok"),
            json!({"type":"auto_retry_end","success":true,"attempt":1}),
            json!({"type":"agent_settled","aborted":false}),
        ]),
        fold(&[
            aerr("prompt is too long"),
            json!({"type":"compaction_start","reason":"overflow"}),
            json!({"type":"compaction_end","reason":"overflow","aborted":false,"willRetry":true}),
            astop("ok"),
            json!({"type":"agent_settled","aborted":false}),
        ]),
        fold(&[
            json!({"type":"message_end","message":{"role":"assistant","stopReason":"aborted","content":[]}}),
            json!({"type":"agent_settled","aborted":true}),
        ]),
    ] {
        assert!(err_events(&silent).is_empty(), "{silent:?}");
    }

    let end = fold(&[
        aerr("529 overloaded"),
        json!({"type":"auto_retry_start","attempt":1,"maxAttempts":3,"delayMs":2000,"errorMessage":"529 overloaded"}),
        aerr("529 overloaded"),
        json!({"type":"auto_retry_start","attempt":2,"maxAttempts":3,"delayMs":4000,"errorMessage":"529 overloaded"}),
        aerr("529 overloaded"),
        json!({"type":"auto_retry_end","success":false,"attempt":3,"finalError":"529 overloaded after 3 attempts"}),
        json!({"type":"agent_settled","aborted":false}),
    ]);
    assert_eq!(err_events(&end), vec!["529 overloaded after 3 attempts"]);

    let folded = fold(&[
        aerr("500 internal"),
        json!({"type":"extension_error","extensionPath":"/p/ext.ts","event":"tool_call","error":"boom"}),
        json!({"type":"agent_settled","aborted":false}),
    ]);
    let texts = err_events(&folded);
    assert_eq!(texts.len(), 2);
    assert!(texts[0].contains("boom") && texts[0].contains("/p/ext.ts"));
    assert_eq!(texts[1], "500 internal");
}

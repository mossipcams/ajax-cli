use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::jsonl_process::{JsonlProcess, JsonlRecord};

const T: Duration = Duration::from_secs(10);

fn spawn(extra: &[&str]) -> JsonlProcess {
    let cwd = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut args = vec![cwd
        .join("tests/fixtures/fake_pi_rpc.js")
        .to_string_lossy()
        .into_owned()];
    args.extend(extra.iter().map(|a| (*a).to_owned()));
    JsonlProcess::spawn(Path::new("node"), &args, &cwd).expect("node fixture")
}

fn recv(p: &JsonlProcess) -> JsonlRecord {
    let end = Instant::now() + T;
    loop {
        match p.try_recv() {
            Ok(r) => return r,
            Err(mpsc::TryRecvError::Empty) => {
                if Instant::now() >= end {
                    panic!("timeout {T:?}");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(mpsc::TryRecvError::Disconnected) => panic!("disconnected"),
        }
    }
}

fn rec(r: JsonlRecord) -> Value {
    match r {
        JsonlRecord::Record(v) => v,
        o => panic!("expected record, got {o:?}"),
    }
}

fn exit(p: &mut JsonlProcess) {
    p.close_stdin();
    assert!(matches!(recv(p), JsonlRecord::Exited));
}

#[test]
fn jsonl_get_state_returns_unique_response_ids() {
    let mut s = spawn(&[]);
    let id = s.send("get_state", json!({})).expect("get_state");
    let v = rec(recv(&s));
    assert_eq!(v.get("id").and_then(Value::as_str), Some(id.as_str()));
    assert_eq!(v.get("type").and_then(Value::as_str), Some("response"));
    assert_eq!(v.get("success"), Some(&Value::Bool(true)));
    assert_eq!(
        v.get("data")
            .and_then(|d| d.get("sessionId"))
            .and_then(Value::as_str),
        Some("fake-pi-rpc-session-1")
    );
    let id2 = s.send("get_state", json!({})).expect("get_state");
    assert_ne!(id, id2);
    assert_eq!(
        rec(recv(&s)).get("id").and_then(Value::as_str),
        Some(id2.as_str())
    );
}

#[test]
fn jsonl_abort_emits_response_message_end_and_agent_settled() {
    let mut a = spawn(&[]);
    let aid = a.send("abort", json!({})).expect("abort");
    let v = rec(recv(&a));
    assert_eq!(v.get("type").and_then(Value::as_str), Some("response"));
    assert_eq!(v.get("id").and_then(Value::as_str), Some(aid.as_str()));
    assert_eq!(v.get("command").and_then(Value::as_str), Some("abort"));
    assert_eq!(v.get("success"), Some(&Value::Bool(true)));
    let end = rec(recv(&a));
    assert_eq!(end.get("type").and_then(Value::as_str), Some("message_end"));
    assert_eq!(
        end.get("stopReason").and_then(Value::as_str),
        Some("aborted")
    );
    assert_eq!(
        rec(recv(&a)).get("type").and_then(Value::as_str),
        Some("agent_settled")
    );
}

#[test]
fn jsonl_prompt_emits_agent_start_through_settled() {
    let mut p = spawn(&[]);
    let pid = p
        .send("prompt", json!({ "message": "say ok" }))
        .expect("prompt");
    let v = rec(recv(&p));
    assert_eq!(v.get("type").and_then(Value::as_str), Some("response"));
    assert_eq!(v.get("id").and_then(Value::as_str), Some(pid.as_str()));
    assert_eq!(v.get("command").and_then(Value::as_str), Some("prompt"));
    assert_eq!(v.get("success"), Some(&Value::Bool(true)));
    assert_eq!(
        v.get("data")
            .and_then(|d| d.get("disposition"))
            .and_then(Value::as_str),
        Some("started")
    );
    for want in [
        "agent_start",
        "message_update",
        "agent_end",
        "agent_settled",
    ] {
        let v = rec(recv(&p));
        assert_eq!(
            v.get("type").and_then(Value::as_str).unwrap_or_default(),
            want
        );
        if want == "message_update" {
            assert_eq!(
                v.get("assistantMessageEvent")
                    .and_then(|e| e.get("type"))
                    .and_then(Value::as_str),
                Some("text_delta")
            );
        }
    }
}

#[test]
fn jsonl_u2028_arrives_intact_in_one_record() {
    let mut u = spawn(&["--emit-u2028"]);
    let v = rec(recv(&u));
    assert_eq!(v.get("type").and_then(Value::as_str), Some("note"));
    assert_eq!(
        v.get("text").and_then(Value::as_str),
        Some("one\u{2028}two"),
        "U+2028 inside a JSON string must arrive intact within ONE record"
    );
    exit(&mut u);
}

#[test]
fn jsonl_garbage_line_emits_error_record() {
    let mut g = spawn(&["--emit-garbage"]);
    match recv(&g) {
        JsonlRecord::Error(t) => assert_eq!(t, "this line is not json"),
        o => panic!("expected error record: {o:?}"),
    }
    exit(&mut g);
}

#[test]
fn jsonl_close_stdin_emits_single_exited_record() {
    let mut q = spawn(&[]);
    q.close_stdin();
    let end = Instant::now() + T;
    let (mut exited, mut other) = (0, 0);
    loop {
        match q.try_recv() {
            Ok(JsonlRecord::Exited) => exited += 1,
            Ok(_) => other += 1,
            Err(mpsc::TryRecvError::Disconnected) => break,
            Err(mpsc::TryRecvError::Empty) => {
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    assert_eq!(other, 0);
    assert_eq!(exited, 1);
    assert!(q.recv().is_err());
}

#[test]
fn jsonl_stderr_tail_captures_fixture_output() {
    for (f, needle, head, cap, chk) in [
        (
            &["--emit-stderr"][..],
            "fake pi rpc stderr noise",
            None,
            None,
            true,
        ),
        (
            &["--emit-stderr-noise"][..],
            "STDERR-TAIL-END",
            Some("STDERR-HEAD-BEGIN"),
            Some(4 * 1024),
            false,
        ),
    ] {
        let mut p = spawn(f);
        exit(&mut p);
        if chk {
            assert!(p.recv().is_err());
        }
        let stop = Instant::now() + T;
        let tail = loop {
            let t = p.stderr_tail();
            if t.contains(needle) {
                break t;
            }
            if Instant::now() >= stop {
                panic!("stderr timeout");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        if let Some(cap) = cap {
            assert!(tail.contains(needle));
            assert!(head.is_none_or(|h| !tail.contains(h)));
            assert!(tail.len() <= cap);
        } else {
            assert_eq!(tail.trim_end(), needle);
        }
    }
}

#[test]
fn jsonl_drop_kills_child_process() {
    let mut r = spawn(&[]);
    let id = r.send("get_state", json!({})).expect("get_state");
    assert_eq!(
        rec(recv(&r)).get("id").and_then(Value::as_str),
        Some(id.as_str())
    );
    exit(&mut r);
    let pid = r.child_id();
    drop(r);
    assert!(!Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .status()
        .expect("kill -0")
        .success());
}

#[test]
fn jsonl_send_with_id_round_trips_through_stdin() {
    let cwd = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut cat = JsonlProcess::spawn(Path::new("cat"), &[], &cwd).expect("cat");
    cat.send_with_id(
        "extension_ui_response",
        "ui-1",
        json!({ "confirmed": true }),
    )
    .expect("send_with_id");
    assert_eq!(
        rec(recv(&cat)),
        json!({ "type": "extension_ui_response", "id": "ui-1", "confirmed": true })
    );
}

use std::path::Path;
use std::time::Duration;

use serde_json::json;

use super::agent_event::{AgentEvent, NativeEvent};
use super::jsonl_process::JsonlProcess;
use super::pi_rpc_handshake::handshake;
use super::pi_rpc_map::map_record;
use super::rpc_session::{RpcSession, RpcStep};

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

#[test]
fn request_payload_timeout_exit_and_interleave_behaviour() {
    let mut s = session(&[], false);
    let stats = s
        .request("get_session_stats", json!({}), T10)
        .expect("get_session_stats must succeed");
    assert_eq!(
        stats
            .pointer("/contextUsage/contextWindow")
            .and_then(serde_json::Value::as_u64),
        Some(1_000_000),
        "context window must be 1000000: {stats:?}"
    );
    assert_eq!(
        stats.get("sessionId").and_then(|v| v.as_str()),
        Some("fake-pi-rpc-session-1"),
    );
    let model = s
        .request(
            "set_model",
            json!({ "provider": "opencode-go", "modelId": "glm-5.2" }),
            T10,
        )
        .expect("set_model must succeed");
    assert_eq!(model.get("id").and_then(|v| v.as_str()), Some("glm-5.2"));
    let err = s
        .request(
            "set_model",
            json!({ "provider": "opencode-go", "modelId": "does-not-exist" }),
            T10,
        )
        .expect_err("unknown model must fail");
    assert!(err.contains("Model not found"), "error text: {err}");
    let level = s
        .request("set_thinking_level", json!({ "level": "high" }), T10)
        .expect("set_thinking_level must succeed");
    assert!(level.is_null(), "no-data response maps to Null: {level:?}");

    let mut hold = session(&["--hold-run"], false);
    hold.begin_prompt("hi").expect("begin_prompt");
    let data = hold
        .request("get_session_stats", json!({}), T10)
        .expect("stats request must succeed");
    assert_eq!(data.get("totalMessages").and_then(|v| v.as_u64()), Some(3));
    let step = hold.next_step(T10);
    assert!(matches!(step, RpcStep::Events(_)), "events kept: {step:?}");
    if let RpcStep::Events(events) = step {
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0],
            AgentEvent::Native(NativeEvent::AgentText(_))
        ));
    }
    hold.abort().expect("abort");

    let mut silent = session(&["--silent-stats"], false);
    let err = silent
        .request("get_session_stats", json!({}), T500)
        .expect_err("silence must time out");
    assert!(
        err.contains("get_session_stats"),
        "error names the command: {err}"
    );

    let mut dead = session(&[], true);
    let err = dead
        .request("get_session_stats", json!({}), T10)
        .expect_err("a dead child must not answer");
    assert!(
        err.to_lowercase().contains("closed"),
        "a closed child cannot be sent to: {err}"
    );
    assert!(matches!(dead.next_step(T10), RpcStep::Exited));
    assert!(matches!(dead.next_step(T500), RpcStep::Idle));
}

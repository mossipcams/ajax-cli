use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::jsonl_process::JsonlProcess;
use super::pi_rpc_handshake::handshake;
use super::rpc_handshake::RpcHandshake;

const HS: Duration = Duration::from_secs(10);
const DEAD: Duration = Duration::from_millis(1_500);

fn spawn_pi(f: &[&str]) -> JsonlProcess {
    let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut args = vec![cwd
        .join("tests/fixtures/fake_pi_rpc.js")
        .to_string_lossy()
        .into_owned()];
    args.extend(f.iter().copied().map(str::to_owned));
    JsonlProcess::spawn(Path::new("node"), &args, cwd).expect("spawn")
}

#[test]
fn handshake_success_degrade_pending_and_pi_issue_1276_1277() {
    let started = Instant::now();
    let hs: RpcHandshake = handshake(&mut spawn_pi(&[]), HS).expect("handshake");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(hs.session_id, "fake-pi-rpc-session-1");
    assert!(hs
        .session_file
        .as_deref()
        .is_some_and(|f| f.contains("2026-01-01T00-00-00Z")));
    assert_eq!(hs.model_id.as_deref(), Some("fake-model"));
    assert_eq!(hs.thinking_level.as_deref(), Some("medium"));
    assert_eq!(hs.context_window, Some(131_072));
    assert_eq!(hs.models.len(), 2);
    assert_eq!(hs.models[0].id, "fake-model");
    assert_eq!(hs.models[0].name, "Fake Model");
    assert_eq!(hs.models[0].provider, "fake-provider");
    assert!(hs.models[0].reasoning && !hs.models[1].reasoning);
    assert_eq!(hs.thinking_levels, vec!["off", "low", "medium", "high"]);
    assert_eq!(hs.commands.len(), 2);
    assert_eq!(hs.commands[0].name, "compact");
    assert_eq!(
        hs.commands[0].description.as_deref(),
        Some("Compact the conversation")
    );
    assert_eq!(hs.commands[1].name, "extensions");
    assert!(hs.commands[1].description.is_none() && hs.pending.is_empty());

    let inter = handshake(&mut spawn_pi(&["--interleave-event"]), HS).expect("handshake");
    assert_eq!(inter.session_id, "fake-pi-rpc-session-1");
    assert_eq!(inter.pending.len(), 1);
    assert_eq!(
        inter.pending[0].get("type").and_then(Value::as_str),
        Some("extension_ui_request")
    );
    assert_eq!(
        inter.pending[0]
            .pointer("/payload/items/0")
            .and_then(Value::as_str),
        Some("a")
    );
    let deg = handshake(&mut spawn_pi(&["--degrade-optionals"]), HS).expect("handshake");
    assert_eq!(deg.session_id, "fake-pi-rpc-session-1");
    assert!(deg.models.is_empty() && deg.thinking_levels.is_empty() && deg.commands.is_empty());

    for f in ["--state-fail", "--no-session-id", "--exit-after-state"] {
        let t0 = Instant::now();
        let err = handshake(&mut spawn_pi(&[f]), HS).expect_err("fail");
        assert!(t0.elapsed() < Duration::from_secs(5));
        match f {
            "--state-fail" => assert!(err.contains("fake pi state failure"), "{err}"),
            "--no-session-id" => assert!(err.to_lowercase().contains("sessionid"), "{err}"),
            "--exit-after-state" => assert!(err.contains("exited"), "{err}"),
            _ => unreachable!(),
        }
    }
    let err =
        handshake(&mut spawn_pi(&["--silent-state", "--emit-stderr"]), DEAD).expect_err("timeout");
    assert!(
        err.contains("timed out") && err.contains("fake pi rpc stderr noise"),
        "{err}"
    );

    let mut chatter = spawn_pi(&["--chatter-state"]);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let s = Instant::now();
        let _ = tx.send((handshake(&mut chatter, DEAD), s.elapsed()));
    });
    let (r, el) = rx.recv_timeout(Duration::from_secs(10)).expect("return");
    let err = r.expect_err("timeout");
    assert!(
        err.contains("timed out") && el < Duration::from_secs(5),
        "{err} {el:?}"
    );
}

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::agent_event::AgentEvent;
use super::client::AcpClientEvent;
use super::jsonl_process::JsonlProcess;
use super::pi_rpc_handshake::handshake;
use super::rpc_session::{RecordMapper, RpcMapping, RpcSession, RpcStep};

const T: Duration = Duration::from_secs(10);

fn mk(mapper: RecordMapper) -> RpcSession {
    let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
    let arg = cwd
        .join("tests/fixtures/fake_pi_rpc.js")
        .to_string_lossy()
        .into_owned();
    let mut p = JsonlProcess::spawn(Path::new("node"), &[arg], cwd).expect("spawn");
    let hs = handshake(&mut p, T).expect("handshake");
    RpcSession::new(p, hs, mapper)
}

#[test]
fn injected_mapper_finish_idle_and_event_ordering() {
    let finish_on_start = |r: &Value, _: &str| RpcMapping {
        events: Vec::new(),
        finished: r["type"] == "agent_start",
        ended_aborted: false,
    };
    let ignore_all = |_: &Value, _: &str| RpcMapping {
        events: Vec::new(),
        finished: false,
        ended_aborted: false,
    };
    let usage_then_finish = |r: &Value, _: &str| {
        if r["type"] == "agent_start" {
            RpcMapping {
                events: vec![AgentEvent::Acp(AcpClientEvent::Error(
                    "usage-and-finish".into(),
                ))],
                finished: true,
                ended_aborted: false,
            }
        } else {
            RpcMapping {
                events: Vec::new(),
                finished: false,
                ended_aborted: false,
            }
        }
    };
    for (mapper, case) in [
        (finish_on_start as RecordMapper, 0u8),
        (ignore_all as RecordMapper, 1),
        (usage_then_finish as RecordMapper, 2),
    ] {
        let mut s = mk(mapper);
        s.begin_prompt("hello").expect("prompt");
        match case {
            0 => {
                assert!(matches!(
                    s.next_step(T),
                    RpcStep::RunFinished { aborted: false }
                ));
                assert!(!s.run_active());
            }
            1 => {
                assert!(matches!(s.next_step(Duration::from_secs(1)), RpcStep::Idle));
                assert!(s.run_active());
            }
            2 => {
                match s.next_step(T) {
                    RpcStep::Events(ev) => match &ev[0] {
                        AgentEvent::Acp(AcpClientEvent::Error(t)) => {
                            assert_eq!(t, "usage-and-finish")
                        }
                        o => panic!("expected Error, got {o:?}"),
                    },
                    o => panic!("expected Events, got {o:?}"),
                }
                assert!(s.run_active());
                assert!(matches!(
                    s.next_step(T),
                    RpcStep::RunFinished { aborted: false }
                ));
                assert!(!s.run_active());
            }
            _ => unreachable!(),
        }
    }
    let _: RecordMapper = super::claude_sdk_map::map_sdk_message;
    let _: RecordMapper = super::pi_rpc_map::map_record;
}

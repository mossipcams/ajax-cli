use std::path::Path;
use std::time::{Duration, Instant};

use super::agent_event::{AgentEvent, NativeEvent};
use super::pi_rpc_client::PiRpcClient;

const T: Duration = Duration::from_secs(10);

fn spawn(extra: &[&str]) -> PiRpcClient {
    let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
    let args: Vec<_> = extra.iter().map(|a| (*a).to_string()).collect();
    PiRpcClient::spawn(
        &cwd.join("tests/fixtures/fake_pi_rpc.js"),
        &args,
        cwd,
        None,
        T,
    )
    .expect("spawn")
}

#[test]
fn usage_around_turn_finish() {
    for (extra, cancel, usage, stop, err) in [
        (
            &[][..],
            false,
            Some((10362, 1000000)),
            Some("end_turn"),
            false,
        ),
        (
            &["--silent-stats"][..],
            false,
            None,
            Some("end_turn"),
            false,
        ),
        (
            &["--hold-run"][..],
            true,
            Some((10362, 1000000)),
            Some("cancelled"),
            false,
        ),
        (&["--reject-prompt"][..], false, None, None, true),
    ] {
        let c = spawn(extra);
        let id = c.core().begin_prompt("hello").expect("prompt");
        if cancel {
            let end = Instant::now() + T;
            while !c.core().prompt_in_flight() {
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(50));
            }
            c.core().cancel().expect("cancel");
        }
        let mut e = Vec::new();
        loop {
            let ev = c.core().wait_event(T).expect("event");
            let done = matches!(ev, AgentEvent::Native(NativeEvent::TurnFinished { .. }));
            e.push(ev);
            if done {
                break;
            }
        }
        let f = e
            .iter()
            .rposition(|x| matches!(x, AgentEvent::Native(NativeEvent::TurnFinished { .. })))
            .expect("finish");
        assert_eq!(f, e.len() - 1, "{e:?}");
        let u: Vec<_> = e
            .iter()
            .enumerate()
            .filter(|(_, x)| matches!(x, AgentEvent::Native(NativeEvent::Usage { .. })))
            .map(|(i, _)| i)
            .collect();
        if let Some(pair) = usage {
            assert_eq!(u, vec![f - 1], "{e:?}");
            assert_eq!(
                match &e[u[0]] {
                    AgentEvent::Native(NativeEvent::Usage { used, size }) => (*used, *size),
                    _ => unreachable!(),
                },
                pair,
                "{e:?}"
            );
            assert!(e
                .iter()
                .take(u[0])
                .any(|x| { matches!(x, AgentEvent::Native(NativeEvent::AgentText(_))) }));
        } else {
            assert!(u.is_empty(), "{e:?}");
        }
        if let Some(s) = stop {
            assert_eq!(
                match &e[f] {
                    AgentEvent::Native(NativeEvent::TurnFinished { result: Ok(r), .. }) =>
                        Some(r.as_str()),
                    _ => None,
                },
                Some(s)
            );
        }
        assert!(matches!(
            &e[f],
            AgentEvent::Native(NativeEvent::TurnFinished {
                request_id: rid,
                result: r
            }) if *rid == id && if err { r.is_err() } else { r.is_ok() }
        ));
    }
}

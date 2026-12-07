use std::path::Path;
use std::time::Duration;

use super::agent_event::{AgentEvent, NativeEvent, NativeImage};
use super::pi_rpc_client::{builtin_command, PiRpcClient};
use super::session_client::SessionClient;

use serde_json::json;

const TIMEOUT: Duration = Duration::from_secs(10);

fn client(extra: &[&str], session: Option<&str>) -> PiRpcClient {
    let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
    let args: Vec<_> = extra.iter().map(|a| (*a).to_string()).collect();
    PiRpcClient::spawn(
        &cwd.join("tests/fixtures/fake_pi_rpc.js"),
        &args,
        cwd,
        session,
        TIMEOUT,
    )
    .expect("spawn")
}

fn drain(c: &PiRpcClient, want: u64) -> (Vec<AgentEvent>, NativeEvent) {
    let mut events = Vec::new();
    loop {
        let event = c.core().wait_event(TIMEOUT).expect("event");
        if let AgentEvent::Native(NativeEvent::TurnFinished { request_id, .. }) = &event {
            if *request_id == want {
                let AgentEvent::Native(finished) = event else {
                    unreachable!()
                };
                events.push(AgentEvent::Native(finished.clone()));
                return (events, finished);
            }
        }
        events.push(event);
        if events.len() > 64 {
            panic!("no TurnFinished for request_id {want}");
        }
    }
}

#[test]
fn issue_1283_resume_of_a_session_pi_never_persisted_keeps_that_id() {
    let c = client(&[], None);
    assert_eq!(c.core().session_id(), "fake-pi-rpc-session-1");
    let cmds = c.core().take_available_commands();
    assert_eq!(cmds.len(), 2);
    assert_eq!(cmds[0].name, "compact");
    assert_eq!(cmds[0].description, "Compact the conversation");
    assert_eq!(cmds[0].input_hint, None);
    assert_eq!(cmds[1].name, "extensions");
    assert_eq!(cmds[1].description, "");
    assert_eq!(cmds[1].input_hint, None);
    assert!(c.core().take_available_commands().is_empty());
    assert!(client(&["--degrade-optionals"], None)
        .core()
        .take_available_commands()
        .is_empty());
    assert_eq!(
        client(&[], Some("resumed-session-9")).core().session_id(),
        "resumed-session-9"
    );
    let never = client(&[], Some("never-persisted-1283"));
    assert_eq!(never.core().session_id(), "never-persisted-1283");
    never
        .core()
        .shutdown()
        .expect("shutdown after resume returns the session id");
    let s = client(&[], None);
    let id = s.core().session_id();
    assert_eq!(s.core().shutdown().expect("shutdown"), id);
    assert!(s.core().host_exited());
    assert_eq!(s.core().shutdown(), None);
}

#[test]
fn issue_1272_prompt_flows_complete_with_cancel_and_image_variants() {
    let img = NativeImage {
        data: "AAAA".into(),
        mime_type: "image/png".into(),
    };
    for (extra, images, hold, text, stop, err, second) in [
        (
            &[][..],
            false,
            false,
            true,
            Some("end_turn"),
            None,
            Some(2_u64),
        ),
        (&[][..], true, false, true, Some("end_turn"), None, None),
        (
            &["--reject-prompt"][..],
            false,
            false,
            false,
            None,
            Some("rejected for test"),
            None,
        ),
        (
            &["--hold-run"][..],
            false,
            true,
            false,
            Some("cancelled"),
            None,
            None,
        ),
    ] {
        let c = client(extra, None);
        let id = if images {
            c.begin_prompt_with_images("look", std::slice::from_ref(&img))
                .expect("prompt")
        } else {
            c.core().begin_prompt("hello").expect("prompt")
        };
        if extra.is_empty() && !images {
            assert_eq!(id, 1);
        }
        assert!(c.core().prompt_in_flight());
        if hold {
            assert!(matches!(
                c.core().wait_event(TIMEOUT).expect("event"),
                AgentEvent::Native(NativeEvent::AgentText(_))
            ));
            c.core().cancel().expect("cancel");
        }
        let (events, finished) = drain(&c, id);
        let NativeEvent::TurnFinished { request_id, result } = finished else {
            panic!("no finish");
        };
        assert_eq!(request_id, if images { id } else { 1 });
        if let Some(s) = stop {
            assert_eq!(result.as_ref().ok().map(String::as_str), Some(s));
        }
        if let Some(m) = err {
            assert_eq!(result.expect_err("err"), m);
        } else {
            result.expect("ok");
        }
        if text {
            assert!(events.iter().any(|e| {
                matches!(e,
                    AgentEvent::Native(NativeEvent::AgentText(t))
                        if !images || t == "images=1:image/image/png")
            }));
        }
        assert!(!c.core().prompt_in_flight());
        if let Some(n) = second {
            assert_eq!(c.core().begin_prompt("hello").expect("second"), n);
            drain(&c, n);
        }
    }
}

#[test]
fn issue_1272_rejects_duplicate_and_empty_prompt() {
    let busy = client(&["--hold-run"], None);
    busy.core().begin_prompt("hello").expect("first");
    assert!(!busy
        .core()
        .begin_prompt("hello")
        .expect_err("dup")
        .is_empty());
    assert!(!client(&[], None)
        .core()
        .begin_prompt("")
        .expect_err("empty")
        .is_empty());
}

#[test]
fn issue_1272_idle_cancel_returns_empty_permissions() {
    let idle = client(&[], None);
    assert!(!idle.core().cancel().expect_err("idle").is_empty());
    let o = SessionClient::from_pi(idle).cancel().expect("cancel");
    assert!(o.permissions.is_empty() && o.elicitations.is_empty());
}

#[test]
fn issue_1360_builtin_command_parsing() {
    assert_eq!(builtin_command("/compact"), Some(("compact", json!({}))));
    assert_eq!(
        builtin_command("  /compact focus on tests "),
        Some(("compact", json!({ "customInstructions": "focus on tests" })))
    );
    assert_eq!(builtin_command("/compact   "), Some(("compact", json!({}))));
    assert_eq!(
        builtin_command("/name probe"),
        Some(("set_session_name", json!({ "name": "probe" })))
    );
    assert_eq!(
        builtin_command("  /name   spaced name  "),
        Some(("set_session_name", json!({ "name": "spaced name" })))
    );
    for m in [
        "/name",
        "/name   ",
        "/compacted",
        "/extensions",
        "/skill:x",
        "hello world",
        "run /compact please",
    ] {
        assert_eq!(builtin_command(m), None, "{m}");
    }
}

#[test]
fn issue_1360_slash_commands_run_builtin_through_prompt() {
    for (slash, want) in [
        (
            "/compact focus on tests",
            vec!["Context compacted: 100 → 40 tokens.\n"],
        ),
        ("/name probe", Vec::<&str>::new()),
    ] {
        let c = client(&[], None);
        let id = c.begin_prompt_with_images(slash, &[]).expect("slash");
        let (events, finished) = drain(&c, id);
        let NativeEvent::TurnFinished { request_id, result } = finished else {
            panic!("finish");
        };
        assert_eq!(request_id, id);
        result.expect("ok");
        let texts: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Native(NativeEvent::AgentText(t)) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, want, "{slash}");
    }
}

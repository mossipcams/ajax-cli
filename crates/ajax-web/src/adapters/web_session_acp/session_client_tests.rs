use std::path::Path;
use std::time::Duration;

use agent_client_protocol::v1::schema::{ContentBlock, ImageContent, ResourceLink, TextContent};

use super::agent_event::NativeEvent;
use super::pi_rpc_client::PiRpcClient;
use super::session_client::{prompt_text, SessionClient};
use super::{AgentEvent, SessionConfigValue};

const WAIT: Duration = Duration::from_secs(10);

fn spawn_pi(extra: &[String]) -> SessionClient {
    let m = Path::new(env!("CARGO_MANIFEST_DIR"));
    SessionClient::from_pi(
        PiRpcClient::spawn(
            &m.join("tests/fixtures/fake_pi_rpc.js"),
            extra,
            m,
            None,
            WAIT,
        )
        .expect("fake_pi_rpc.js fixture should spawn"),
    )
}

fn txt(text: &str) -> ContentBlock {
    ContentBlock::Text(TextContent::new(text))
}

fn wait_turn(s: &mut SessionClient, id: u64, stop: Option<&str>) {
    loop {
        match s.wait_event(WAIT).expect("event") {
            AgentEvent::Native(NativeEvent::Usage { .. }) => {}
            AgentEvent::Native(NativeEvent::TurnFinished {
                request_id, result, ..
            }) => {
                assert_eq!(request_id, id);
                if let Some(needle) = stop {
                    assert!(
                        result
                            .as_ref()
                            .expect("held run should finish with a result")
                            .contains(needle),
                        "stop reason should be {needle}, got {result:?}"
                    );
                }
                break;
            }
            AgentEvent::Native(NativeEvent::AgentText(_)) => {}
            other => panic!("expected TurnFinished, got {other:?}"),
        }
    }
}

#[test]
fn pi_variant_identity_prompt_and_issue_1272_cancel_variants() {
    let mut s = spawn_pi(&[]);
    assert_eq!(s.session_id(), "fake-pi-rpc-session-1");
    assert_eq!(
        s.session_new_result()["sessionId"],
        serde_json::json!("fake-pi-rpc-session-1")
    );
    let id = s
        .begin_prompt(&[txt("hello fake pi")])
        .expect("begin_prompt should succeed");
    assert!(matches!(
        s.wait_event(WAIT).expect("first event should arrive"),
        AgentEvent::Native(NativeEvent::AgentText(_))
    ));
    wait_turn(&mut s, id, None);
    s.shutdown();

    let mut s = spawn_pi(&[]);
    assert!(!s.prompt_in_flight());
    let o = s.cancel().expect("idle cancel must succeed");
    assert!(o.permissions.is_empty() && o.elicitations.is_empty());
    assert!(!s.prompt_in_flight() && !s.host_exited());
    s.shutdown();

    let mut s = spawn_pi(&["--hold-run".to_string()]);
    let id = s
        .begin_prompt(&[txt("please hold")])
        .expect("begin_prompt should succeed");
    assert!(s.prompt_in_flight());
    let o = s.cancel().expect("cancel should succeed");
    assert!(o.permissions.is_empty() && o.elicitations.is_empty());
    wait_turn(&mut s, id, Some("cancelled"));
    s.shutdown();
}

#[test]
fn pi_variant_dialog_model_config_issue_1273_teardown_and_prompt_text() {
    let mut s = spawn_pi(&[]);
    assert_eq!(
        s.respond_client_request(&serde_json::json!("req-1"), serde_json::json!({}))
            .expect_err("respond_client_request should be unsupported"),
        "Pi RPC mode has no permission or elicitation requests"
    );
    assert_eq!(
        s.respond_elicitation("elicit-1", "accept", None)
            .expect_err("accept without an answer should be rejected"),
        "Pi dialog answer needs `confirmed` or `value`"
    );
    s.respond_elicitation("elicit-1", "decline", None)
        .expect("decline should resolve the dialog as cancelled");
    let outcome = s
        .apply_model_pin("fake-provider/fake-model|thought_level=high")
        .expect("apply_model_pin should apply the pin");
    assert!(outcome.error.is_none());
    match outcome
        .config_options
        .as_deref()
        .and_then(|o| o.iter().find(|x| x.id == "thought_level"))
        .map(|o| &o.kind)
        .expect("thought_level option must be advertised")
    {
        super::NeutralConfigKind::Select { current_value, .. } => {
            assert_eq!(current_value.as_str(), "high");
        }
        other => panic!("expected a select thought_level option, got {other:?}"),
    }
    let outcome = s
        .apply_config_option(
            "model",
            SessionConfigValue::Select("fake-provider/does-not-exist".to_string()),
        )
        .expect("apply_config_option should report rather than fail");
    let error = outcome
        .error
        .as_deref()
        .expect("the model failure must be reported");
    assert!(
        error.contains("Model not found"),
        "expected a Pi model error, got {error}"
    );
    s.shutdown();

    for detach in [false, true] {
        let mut s = spawn_pi(&[]);
        let sid = s.session_id().to_string();
        assert_eq!(
            if detach { s.detach() } else { s.shutdown() },
            None,
            "successful teardown must not report an error"
        );
        assert!(s.host_exited());
        assert_eq!(s.session_id(), sid);
        assert_eq!(s.shutdown(), None);
        assert_eq!(s.detach(), None);
        assert!(s.cancel().is_err(), "a shut-down transport is unavailable");
    }

    assert_eq!(prompt_text(&[]), "");
    assert_eq!(
        prompt_text(&[
            ContentBlock::Text(TextContent::new("one")),
            ContentBlock::ResourceLink(ResourceLink::new("f", "file:///a.rs")),
            ContentBlock::Image(ImageContent::new("aGVsbG8=", "image/png")),
            ContentBlock::Text(TextContent::new("two")),
        ]),
        "one\n\nfile:///a.rs\n\n[image omitted]\n\ntwo"
    );
}

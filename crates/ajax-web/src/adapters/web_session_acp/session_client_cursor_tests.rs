use std::path::PathBuf;
use std::time::Duration;

use agent_client_protocol::v1::schema::{ContentBlock, ImageContent, TextContent};

use super::agent_event::{AgentEvent, NativeEvent};
use super::cursor_sdk_spawn::{spawn_cursor_sdk, with_test_cursor_sdk_module};
use super::session_client::SessionClient;
use super::SessionConfigValue;

const T: Duration = Duration::from_secs(10);

fn session() -> SessionClient {
    let fake = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_cursor_sdk.mjs");
    let cwd = std::env::temp_dir().join(format!(
        "ajax-web-cursor-sdk-test-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .replace(' ', "_"),
    ));
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).expect("temp cwd must be creatable");
    with_test_cursor_sdk_module(&fake, || match spawn_cursor_sdk(&cwd, "", None) {
        Ok((client, _)) => SessionClient::from_cursor(client),
        Err(_) => panic!("cursor sdk session must spawn against the fake"),
    })
}

fn img() -> ContentBlock {
    ContentBlock::Image(ImageContent::new(
        "aGk=".to_string(),
        "image/png".to_string(),
    ))
}

fn wait_echo(c: &mut SessionClient, blocks: &[ContentBlock], needles: &[&str]) {
    let id = c.begin_prompt(blocks).expect("begin_prompt");
    let mut echo = false;
    loop {
        match c.wait_event(T).expect("event before turn finish") {
            AgentEvent::Native(NativeEvent::AgentText(text))
                if needles.iter().all(|n| text.contains(n)) =>
            {
                echo = true;
            }
            AgentEvent::Native(NativeEvent::TurnFinished { request_id, .. }) => {
                assert_eq!(request_id, id);
                break;
            }
            _ => {}
        }
    }
    assert!(echo, "expected echo matching {needles:?}");
}

#[test]
fn cursor_session_identity_config_prompt_and_rejections() {
    let mut c = session();
    assert_eq!(c.session_id(), "agent-fake-1");
    assert!(c.child_pid().is_some(), "child pid must be live");
    assert_eq!(c.session_new_result()["sessionId"], "agent-fake-1");
    let err = c
        .respond_client_request(&serde_json::json!(1), serde_json::json!({}))
        .expect_err("respond_client_request must be rejected");
    assert!(
        err.contains("Cursor SDK mode"),
        "rejection must name the Cursor SDK mode: {err:?}"
    );

    for (key, val, model) in [
        ("model", "grok-4.6", Some("grok-4.6|effort=high")),
        ("effort", "low", Some("grok-4.6|effort=low")),
        ("mode", "plan", None),
    ] {
        let o = c
            .apply_config_option(key, SessionConfigValue::Select(val.to_string()))
            .expect("apply config");
        assert!(o.error.is_none(), "error: {:?}", o.error);
        if let Some(want) = model {
            assert_eq!(o.applied_model, want);
        }
    }
    let o = c
        .apply_config_option("effort", SessionConfigValue::Select("bogus".to_string()))
        .expect("apply bogus effort must be an outcome error, not a failure");
    assert!(
        o.error.is_some(),
        "invalid option value must yield an error"
    );

    let o = c
        .apply_model_pin("cursor-grok-4.6-low")
        .expect("apply_model_pin");
    assert!(o.error.is_none(), "error: {:?}", o.error);
    assert_eq!(o.applied_model, "grok-4.6|effort=low");
    assert_eq!(
        c.shutdown(),
        None,
        "successful teardown must not report an error"
    );
    assert!(c.child_pid().is_none(), "pid must be gone after shutdown");

    for (blocks, needles, check_in_flight) in [
        (
            vec![ContentBlock::Text(TextContent::new("hi"))],
            &["echo[default]: hi"][..],
            true,
        ),
        (
            vec![ContentBlock::Text(TextContent::new("look")), img()],
            &["echo[default]: look", "images=1"][..],
            false,
        ),
        (vec![img()], &["images=1"][..], false),
    ] {
        let mut c = session();
        wait_echo(&mut c, &blocks, needles);
        if check_in_flight {
            assert!(!c.prompt_in_flight(), "prompt must no longer be in flight");
        }
        let _ = c.shutdown();
    }
}

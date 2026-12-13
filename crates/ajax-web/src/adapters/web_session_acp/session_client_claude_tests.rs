use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_client_protocol::v1::schema::{ContentBlock, ImageContent, TextContent};
use ajax_core::adapters::HarnessTransport;
use ajax_core::models::AgentClient;

use super::agent_event::{AgentEvent, NativeEvent};
use super::claude_sdk_spawn::with_test_claude_sdk_module;
use super::client::{AcpSpawnError, RestoreFailure};
use super::session_client::SessionClient;
use super::{LaunchPolicy, SessionConfigValue};

const T: Duration = Duration::from_secs(10);

fn with_fake<R>(f: impl FnOnce() -> R) -> R {
    with_test_claude_sdk_module(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_claude_sdk.mjs"),
        f,
    )
}

fn spawn() -> (SessionClient, super::SessionSpawnReport) {
    SessionClient::spawn_with_operator_pin(
        AgentClient::Claude,
        Path::new(env!("CARGO_MANIFEST_DIR")),
        "default",
        None,
        LaunchPolicy::default(),
    )
    .expect("spawn")
}

fn txt(s: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text(TextContent::new(s))]
}

#[test]
fn spawn_resume_prompt_and_image_variants() {
    with_fake(|| {
        let (client, report) = spawn();
        assert!(!client.session_id().is_empty());
        let ids: Vec<&str> = report
            .config_options
            .as_ref()
            .expect("config")
            .iter()
            .map(|o| o.id.as_str())
            .collect();
        assert!(ids.contains(&"model") && ids.contains(&"effort"), "{ids:?}");
        assert!(
            super::session_client::transport_for(AgentClient::Cursor)
                != HarnessTransport::ClaudeSdk
        );
        match SessionClient::spawn_with_operator_pin(
            AgentClient::Claude,
            Path::new(env!("CARGO_MANIFEST_DIR")),
            "default",
            Some("missing-1"),
            LaunchPolicy::default(),
        ) {
            Err(AcpSpawnError::Restore(RestoreFailure::Rejected { session_id, .. })) => {
                assert_eq!(session_id, "missing-1");
            }
            Err(other) => panic!("restore rejection expected, got {other}"),
            Ok(_) => panic!("restore rejection expected success"),
        }

        let (mut c, _) = spawn();
        let id = c.begin_prompt(&txt("hello")).expect("prompt");
        let mut chunk = false;
        let mut usage = false;
        loop {
            let e = c.wait_event(T).expect("event");
            match &e {
                AgentEvent::Native(NativeEvent::AgentText(t)) => {
                    assert_eq!(t, "ok");
                    chunk = true;
                }
                AgentEvent::Native(NativeEvent::Usage { .. }) => usage = true,
                AgentEvent::Native(NativeEvent::TurnFinished {
                    request_id, result, ..
                }) => {
                    assert_eq!(*request_id, id);
                    assert_eq!(result.as_ref().expect("ok"), "end_turn");
                    break;
                }
                _ => {}
            }
        }
        assert!(chunk && usage);

        let (mut c, report) = spawn();
        assert!(report.prompt_capabilities.image);
        let id = c
            .begin_prompt(&[
                ContentBlock::Text(TextContent::new("look")),
                ContentBlock::Image(ImageContent::new("AAAA", "image/png")),
            ])
            .expect("image prompt");
        let mut echo = false;
        loop {
            let e = c.wait_event(T).expect("event");
            match &e {
                AgentEvent::Native(NativeEvent::AgentText(t))
                    if t.contains("images=1:image/png") =>
                {
                    echo = true;
                }
                AgentEvent::Native(NativeEvent::TurnFinished { request_id, .. }) => {
                    assert_eq!(*request_id, id);
                    break;
                }
                _ => {}
            }
        }
        assert!(echo);
    });
}

#[test]
fn issue_1272_config_request_and_issue_1273_teardown_through_the_enum() {
    with_fake(|| {
        let (mut c, _) = spawn();
        assert!(!c.prompt_in_flight());
        let o = c.cancel().expect("idle cancel");
        assert!(o.permissions.is_empty() && o.elicitations.is_empty());
        assert!(!c.prompt_in_flight() && !c.host_exited());
        let id = c.begin_prompt(&txt("please SLOW down")).expect("prompt");
        loop {
            if matches!(
                c.wait_event(T).expect("event"),
                AgentEvent::Native(NativeEvent::AgentText(_))
            ) {
                break;
            }
        }
        let o = c.cancel().expect("cancel");
        assert!(o.permissions.is_empty() && o.elicitations.is_empty());
        loop {
            if let AgentEvent::Native(NativeEvent::TurnFinished {
                request_id, result, ..
            }) = c.wait_event(T).expect("event")
            {
                assert_eq!(request_id, id);
                assert_eq!(result.as_ref().expect("ok"), "cancelled");
                break;
            }
        }
        assert!(!c.prompt_in_flight());
        let o = c.cancel().expect("idle cancel");
        assert!(o.permissions.is_empty() && o.elicitations.is_empty());
        assert!(!c.host_exited());

        let (mut c, _) = spawn();
        c.respond_client_request(&serde_json::json!(1), serde_json::json!({}))
            .expect_err("reject client request");
        c.respond_elicitation("r-1", "bogus", None)
            .expect_err("reject bogus");
        assert_eq!(
            c.respond_elicitation("r-1", "bogus", None).unwrap_err(),
            "unsupported elicitation action"
        );
        c.respond_elicitation("r-1", "decline", None)
            .expect("decline");

        let (c, _) = spawn();
        let o = c.apply_model_pin("haiku|effort=high").expect("pin");
        assert!(o.error.is_none() && o.applied_model == "haiku");
        let o = c
            .apply_config_option("effort", SessionConfigValue::Select("low".into()))
            .expect("effort");
        assert!(o.error.is_none());
        let cur = o
            .config_options
            .as_ref()
            .unwrap()
            .iter()
            .find(|x| x.id == "effort")
            .expect("effort");
        let super::NeutralConfigKind::Select { current_value, .. } = &cur.kind else {
            panic!("select");
        };
        assert_eq!(current_value.as_str(), "low");
        let o = c
            .apply_config_option("model", SessionConfigValue::Select("not-a-model".into()))
            .expect("model");
        assert!(o
            .error
            .as_ref()
            .is_some_and(|e| e.contains("unknown model")));
        assert!(c
            .apply_config_option("nope", SessionConfigValue::Select("x".into()))
            .expect("nope")
            .error
            .is_some());

        for detach in [false, true] {
            let (mut c, _) = spawn();
            let sid = c.session_id().to_string();
            assert_eq!(if detach { c.detach() } else { c.shutdown() }, None);
            assert!(c.host_exited() && c.session_id() == sid);
            assert_eq!(c.shutdown(), None);
            assert_eq!(c.detach(), None);
            assert!(c.cancel().is_err());
        }
    });
}

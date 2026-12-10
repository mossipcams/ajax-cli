use std::path::Path;
use std::time::Duration;

use agent_client_protocol::v1::schema::{ContentBlock, ImageContent, TextContent};

use super::agent_event::{AgentEvent, NativeEvent};
use super::client::AcpSpawnError;
use super::session_client::{transport_for, with_test_pi_program, SessionClient};
use ajax_core::adapters::HarnessTransport;
use ajax_core::models::AgentClient;

const T: Duration = Duration::from_secs(10);

fn spawn(
    resume: Option<&str>,
) -> Result<(SessionClient, super::SessionSpawnReport), AcpSpawnError> {
    SessionClient::spawn_with_operator_pin(
        AgentClient::Pi,
        Path::new(env!("CARGO_MANIFEST_DIR")),
        "default",
        resume,
    )
}

#[test]
fn pi_spawn_resume_image_prompt_and_restore_rejection() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_pi_rpc.js");
    with_test_pi_program(&fixture, &[], || {
        let (client, r) = spawn(None).expect("fake pi rpc spawn must succeed");
        assert!(matches!(client, SessionClient::Pi(_)));
        assert!(r.load_session_advertised && r.restore_advertised);
        assert!(!r.close_advertised && !r.resumed);
        assert_eq!(r.applied_model, "fake-provider/fake-model");
        assert!(r.model_apply_error.is_none());
        let o = r.config_options.expect("pi rpc advertises config options");
        assert!(o.iter().any(|x| x.id == "model") && o.iter().any(|x| x.id == "thought_level"));

        let (client, r) = spawn(Some("resumed-1")).expect("fake pi rpc resume must succeed");
        assert!(r.resumed);
        assert_eq!(client.session_id(), "resumed-1");

        let (mut client, r) = spawn(None).expect("fake pi rpc spawn must succeed");
        assert!(r.prompt_capabilities.image);
        let id = client
            .begin_prompt(&[
                ContentBlock::Text(TextContent::new("look")),
                ContentBlock::Image(ImageContent::new("AAAA", "image/png")),
            ])
            .expect("begin_prompt");
        let mut echo = false;
        loop {
            match client.wait_event(T).expect("event before turn finish") {
                AgentEvent::Native(NativeEvent::AgentText(text))
                    if text.contains("images=1:image/image/png") =>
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
        assert!(
            echo,
            "the fake echo must surface: \"images=1:image/image/png\""
        );
    });

    with_test_pi_program(&fixture, &["--ignore-session"], || {
        match spawn(Some("resumed-1")) {
            Err(AcpSpawnError::Restore(super::client::RestoreFailure::Rejected {
                session_id,
                ..
            })) => assert_eq!(session_id, "resumed-1"),
            Err(_) | Ok(_) => panic!("expected a Rejected restore failure"),
        }
    });

    assert!(
        transport_for(AgentClient::Pi) != HarnessTransport::PiRpc,
        "production gating: pi rpc stays off without the test override"
    );
    with_test_pi_program(&fixture, &[], || {
        assert_eq!(transport_for(AgentClient::Pi), HarnessTransport::PiRpc);
        assert_ne!(
            transport_for(AgentClient::Cursor),
            HarnessTransport::PiRpc,
            "the override must not switch other agents to the pi path"
        );
    });
    assert_ne!(
        transport_for(AgentClient::Pi),
        HarnessTransport::PiRpc,
        "the override must be cleared after with_test_pi_program returns"
    );
}

use super::prompt_content::PromptContentBlockWire;
use super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::{apply_client_message, SessionClientMessage, SessionServerEvent};
use crate::adapters::web_session_acp::{
    prompt_capability_descriptor, with_test_acp_extra_args, with_test_acp_program, AcpStdioClient,
    PromptCapabilityDescriptor,
};
use agent_client_protocol::v1::schema::PromptCapabilities as Caps;
use ajax_core::models::AgentClient;

const ADVERTISED: &[&str] = &["--prompt-capabilities"];
const PNG: &str = "iVBORw0KGgo=";

fn with_capability_fixture<R>(
    slug: &str,
    extra_args: &[&str],
    run: impl FnOnce(&BlockingSessionDirectory, &str, &std::path::Path) -> R,
) -> R {
    let (dir, handle) = (scratch_dir(slug), format!("web/{slug}"));
    let directory = BlockingSessionDirectory::new(dir.clone());
    let script = fake_acp_fixture();
    let result = with_test_acp_program(&script, || {
        with_test_acp_extra_args(extra_args, || run(&directory, &handle, &dir))
    });
    let _ = std::fs::remove_dir_all(dir);
    result
}

fn attach_capabilities(slug: &str, extra_args: &[&str]) -> PromptCapabilityDescriptor {
    with_capability_fixture(slug, extra_args, |directory, handle, dir| {
        let acquired = directory.acquire(handle, dir, "auto", AgentClient::Cursor);
        acquired.expect("acquire");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let session = directory.inner();
        let attach = runtime.block_on(session.attach_snapshot(handle, "auto".to_string(), None));
        let capabilities = attach.snapshot.prompt_capabilities;
        capabilities.expect("prompt capabilities")
    })
}

#[test]
fn attach_snapshot_includes_initialize_prompt_capabilities() {
    let actual = attach_capabilities("attach-prompt-caps", ADVERTISED);
    assert_eq!((actual.image, actual.embedded_context), (true, true));
}

#[test]
fn attach_without_advertised_prompt_capabilities_exposes_defaults() {
    let actual = attach_capabilities("prompt-caps-default", &[]);
    assert_eq!((actual.image, actual.embedded_context), (false, false));
}

#[test]
fn rich_prompt_records_attachment_summary_without_base64() {
    with_capability_fixture("rich-prompt", ADVERTISED, |directory, handle, dir| {
        let acquired = directory.acquire(handle, dir, "auto", AgentClient::Cursor);
        acquired.expect("acquire");
        let mut generation = 0;
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let prompt = runtime.block_on(apply_client_message(
            directory.inner(),
            handle,
            dir,
            SessionClientMessage::Prompt {
                text: "see this".to_string(),
                content_blocks: vec![
                    PromptContentBlockWire::ResourceLink {
                        name: "notes.md".to_string(),
                        uri: "file:///tmp/notes.md".to_string(),
                        mime_type: Some("text/markdown".to_string()),
                        title: None,
                        description: None,
                    },
                    PromptContentBlockWire::Image {
                        data: PNG.to_string(),
                        mime_type: "image/png".to_string(),
                    },
                ],
                client_message_id: "cm-rich".to_string(),
            },
            &mut generation,
            None,
        ));
        prompt.expect("prompt");
        directory.pump(handle);
        let (events, _) = directory.read_from(handle, 0);
        assert!(events.iter().any(|event| matches!(
            event,
            SessionServerEvent::Message { role, text, ..  }
                if role == "user" && text.contains("[attached:") && !text.contains(PNG)
        )));
    });
}

#[test]
fn spawn_report_reflects_initialize_prompt_capabilities() {
    with_capability_fixture("spawn-prompt-caps", ADVERTISED, |_, _, dir| {
        let (_client, report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("spawn");
        let expected =
            prompt_capability_descriptor(&Caps::new().image(true).embedded_context(true));
        assert_eq!(report.prompt_capabilities, expected);
    });
}

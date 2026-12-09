use super::prompt_content::{
    build_prompt_payload, default_prompt_capabilities, reject_disallowed_wire_blocks,
    PromptContentBlockWire, MAX_IMAGE_BLOCKS, MAX_PROMPT_FRAME_BYTES,
};
use crate::adapters::web_session_acp::{prompt_capability_descriptor, PromptCapabilityDescriptor};
use agent_client_protocol::v1::schema::{ContentBlock, PromptCapabilities};

const PNG_B64: &str = "iVBORw0KGgo=";

fn caps(image: bool, embedded_context: bool) -> PromptCapabilityDescriptor {
    PromptCapabilityDescriptor {
        image,
        embedded_context,
    }
}

fn image_block(data: impl Into<String>, mime_type: &str) -> PromptContentBlockWire {
    PromptContentBlockWire::Image {
        data: data.into(),
        mime_type: mime_type.to_string(),
    }
}

#[test]
fn prompt_text_and_resource_link_set_transcript_and_blocks() {
    let link = PromptContentBlockWire::ResourceLink {
        name: "notes.md".to_string(),
        uri: "file:///tmp/notes.md".to_string(),
        mime_type: Some("text/markdown".to_string()),
        title: None,
        description: None,
    };
    let cases: [(&str, &[PromptContentBlockWire], &str, usize); 2] = [
        ("hello", &[], "hello", 1),
        ("see file", &[link], "see file\n\n[attached: notes.md]", 2),
    ];
    for (text, blocks, transcript, count) in cases {
        let payload = build_prompt_payload(text, blocks, &default_prompt_capabilities()).unwrap();
        assert_eq!(payload.transcript_text, transcript);
        assert_eq!(payload.blocks.len(), count);
        assert!(matches!(&payload.blocks[0], ContentBlock::Text(block) if block.text == text));
    }
}

#[test]
fn image_prompt_omits_empty_text_and_requires_capability() {
    let blocks = [image_block(PNG_B64, "image/png")];
    assert!(reject_disallowed_wire_blocks(&blocks, &caps(false, false)).is_err());
    let payload = build_prompt_payload("", &blocks, &caps(true, false)).unwrap();
    assert_eq!(payload.transcript_text, "[attached: image (png)]");
    assert!(matches!(&payload.blocks[..], [ContentBlock::Image(_)]));
    let with_text = build_prompt_payload("photo", &blocks, &caps(true, false)).unwrap();
    assert!(matches!(
        &with_text.blocks[..],
        [ContentBlock::Text(_), ContentBlock::Image(_)]
    ));
}

#[test]
fn embedded_resource_requires_advertised_capability() {
    let blocks = [PromptContentBlockWire::Resource {
        uri: "file:///tmp/readme.txt".to_string(),
        mime_type: Some("text/plain".to_string()),
        text: Some("hello".to_string()),
        blob: None,
    }];
    assert!(reject_disallowed_wire_blocks(&blocks, &caps(false, false)).is_err());
    let payload = build_prompt_payload("context", &blocks, &caps(false, true)).unwrap();
    assert!(matches!(&payload.blocks[1], ContentBlock::Resource(_)));
}

#[test]
fn prompt_capability_descriptor_reflects_initialize_response() {
    let advertised = PromptCapabilities::new().image(true).embedded_context(true);
    let descriptor = prompt_capability_descriptor(&advertised);
    assert!(descriptor.image);
    assert!(descriptor.embedded_context);
}

#[test]
fn bounded_frame_limit_is_8_mib() {
    assert_eq!(MAX_PROMPT_FRAME_BYTES, 8 * 1024 * 1024);
    assert_eq!(MAX_IMAGE_BLOCKS, 8);
}

#[test]
fn prompt_validation_errors_are_rejected() {
    let images = |data: &str, mime: &str| vec![image_block(data, mime)];
    let unsupported = &["unsupported image mimeType"];
    let oversized = "a".repeat(MAX_PROMPT_FRAME_BYTES);
    let too_many = vec![image_block(PNG_B64, "image/png"); MAX_IMAGE_BLOCKS + 1];
    let cases = [
        (vec![], &["required"]),
        (images(&oversized, "image/jpeg"), &["frame too large"]),
        (images("!!!not-base64!!!", "image/png"), &["valid base64"]),
        (images(PNG_B64, "image/bmp"), unsupported),
        (too_many, &["image blocks"]),
        (images(PNG_B64, "image/jpeg"), &["do not match mimeType"]),
    ];
    for (blocks, [needle]) in cases {
        let err = build_prompt_payload("", &blocks, &caps(true, false)).unwrap_err();
        assert!(err.contains(needle), "{err}");
    }
}

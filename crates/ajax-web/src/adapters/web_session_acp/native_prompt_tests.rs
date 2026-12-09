use agent_client_protocol::v1::schema::{
    BlobResourceContents, ContentBlock, EmbeddedResource, EmbeddedResourceResource,
    TextResourceContents,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};

use super::agent_event::NativeImage;
use super::native_prompt::prompt_parts;

fn embedded(resource: EmbeddedResourceResource) -> ContentBlock {
    ContentBlock::Resource(EmbeddedResource::new(resource))
}

fn blob(bytes: &[u8], mime_type: &str) -> ContentBlock {
    embedded(EmbeddedResourceResource::BlobResourceContents(
        BlobResourceContents::new(STANDARD.encode(bytes), "file:///notes.bin").mime_type(mime_type),
    ))
}

#[test]
fn a_text_resource_is_inlined_into_the_prompt_text() {
    let block = embedded(EmbeddedResourceResource::TextResourceContents(
        TextResourceContents::new("hello", "file:///notes.txt").mime_type("text/plain"),
    ));

    let (text, images) = prompt_parts(&[block], false).expect("text resource inlines");

    assert_eq!(text, "<file uri=\"file:///notes.txt\">\nhello\n</file>");
    assert!(images.is_empty());
}

#[test]
fn a_utf8_blob_is_inlined_like_a_text_resource() {
    let block = blob(b"hello", "text/plain");

    let (text, images) = prompt_parts(&[block], false).expect("utf-8 blob inlines");

    assert_eq!(text, "<file uri=\"file:///notes.bin\">\nhello\n</file>");
    assert!(images.is_empty());
}

#[test]
fn a_pdf_blob_passes_through_when_the_agent_accepts_pdf() {
    let bytes: &[u8] = b"%PDF-1.4 \xff\xfe binary pdf bytes";
    let block = blob(bytes, "application/pdf");

    let (text, images) = prompt_parts(&[block], true).expect("pdf blob accepted");

    assert!(text.is_empty());
    assert_eq!(
        images,
        vec![NativeImage {
            data: STANDARD.encode(bytes),
            mime_type: "application/pdf".to_string(),
        }]
    );
}
#[test]
fn an_ascii_pdf_blob_passes_through_when_the_agent_accepts_pdf() {
    let bytes: &[u8] = b"%PDF-1.4 ascii only";
    let block = blob(bytes, "application/pdf");

    let (text, images) = prompt_parts(&[block], true).expect("ascii pdf blob accepted");

    assert!(text.is_empty());
    assert_eq!(
        images,
        vec![NativeImage {
            data: STANDARD.encode(bytes),
            mime_type: "application/pdf".to_string(),
        }]
    );
}

#[test]
fn a_pdf_blob_is_rejected_when_the_agent_does_not_accept_pdf() {
    let block = blob(b"%PDF-1.4 \xff\xfe binary pdf bytes", "application/pdf");

    let error = prompt_parts(&[block], false).expect_err("pdf blob rejected");

    assert_eq!(error, "This agent cannot read application/pdf attachments");
}

#[test]
fn a_non_utf8_non_pdf_blob_is_rejected() {
    let block = blob(&[0xff, 0xfe, 0x00, 0x01], "application/octet-stream");

    let error = prompt_parts(&[block], false).expect_err("binary blob rejected");

    assert_eq!(
        error,
        "This agent cannot read application/octet-stream attachments"
    );
}

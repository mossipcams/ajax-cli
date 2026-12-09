use super::output_content::{
    extract_output_block, extract_tool_content_item, map_output_block, map_output_block_to_tool,
};
use agent_client_protocol::v1::schema::{
    ContentBlock, EmbeddedResource, EmbeddedResourceResource, ImageContent, ResourceLink,
    TextResourceContents,
};
use serde_json::{json, to_value};

#[test]
fn map_images_to_wire_blocks_keeping_uri_or_data() {
    let uri = "https://example.com/screenshot.png";
    let with_uri = ContentBlock::Image(ImageContent::new("aGVsbG8=", "image/png").uri(uri));
    let with_data = ContentBlock::Image(ImageContent::new("aGVsbG8=", "image/png"));
    let expected = json!({"type": "image", "mimeType": "image/png", "uri": uri});
    assert_eq!(to_value(map_output_block(&with_uri)).unwrap(), expected);
    let expected = json!({"type": "image", "mimeType": "image/png", "data": "aGVsbG8="});
    assert_eq!(to_value(map_output_block(&with_data)).unwrap(), expected);
}

#[test]
fn map_resource_link_and_embedded_resource() {
    let uri = "file:///notes.txt";
    let link = ContentBlock::ResourceLink(ResourceLink::new("README.md", "file:///README.md"));
    let embedded = ContentBlock::Resource(EmbeddedResource::new(
        EmbeddedResourceResource::TextResourceContents(
            TextResourceContents::new("hello", uri).mime_type("text/plain"),
        ),
    ));
    let expected =
        json!({"type": "resource_link", "name": "README.md", "uri": "file:///README.md"});
    assert_eq!(to_value(map_output_block(&link)).unwrap(), expected);
    let expected =
        json!({"type": "resource", "uri": uri, "mimeType": "text/plain", "text": "hello"});
    assert_eq!(to_value(map_output_block(&embedded)).unwrap(), expected);
}

#[test]
fn skip_terminal_items_and_map_image_items() {
    let terminal = json!({"type": "terminal", "terminalId": "term-1"});
    let uri = "https://example.com/a.png";
    let item = json!({
        "type": "content",
        "content": {"type": "image", "mimeType": "image/png", "uri": uri},
    });
    let expected = json!({"type": "image", "mimeType": "image/png", "uri": uri});
    assert!(extract_tool_content_item(&terminal).is_none());
    let actual = to_value(extract_tool_content_item(&item)).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn map_typed_tool_image_block() {
    let block = ContentBlock::Image(ImageContent::new("ZGF0YQ==", "image/jpeg"));
    let expected = json!({"type": "image", "mimeType": "image/jpeg", "data": "ZGF0YQ=="});
    let actual = to_value(map_output_block_to_tool(&block)).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn extract_untyped_resource_link() {
    let uri = "file:///tmp/diagram.png";
    let link = json!({
        "type": "resource_link", "name": "diagram.png", "uri": uri, "mimeType": "image/png",
    });
    assert_eq!(to_value(extract_output_block(&link)).unwrap(), link);
}

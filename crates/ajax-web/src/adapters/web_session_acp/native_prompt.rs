use agent_client_protocol::v1::schema::{ContentBlock, EmbeddedResourceResource};
use base64::{engine::general_purpose::STANDARD, Engine as _};

use super::agent_event::NativeImage;

pub(super) fn prompt_parts(
    blocks: &[ContentBlock],
    accepts_pdf: bool,
) -> Result<(String, Vec<NativeImage>), String> {
    let mut parts: Vec<String> = Vec::new();
    let mut images = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Text(tc) => parts.push(tc.text.clone()),
            ContentBlock::ResourceLink(rl) => parts.push(rl.uri.clone()),
            ContentBlock::Image(image) => images.push(NativeImage {
                data: image.data.clone(),
                mime_type: image.mime_type.clone(),
            }),
            ContentBlock::Resource(resource) => match &resource.resource {
                EmbeddedResourceResource::TextResourceContents(text) => {
                    parts.push(file_text(&text.uri, &text.text));
                }
                EmbeddedResourceResource::BlobResourceContents(blob) => {
                    let mime = blob
                        .mime_type
                        .as_deref()
                        .unwrap_or("application/octet-stream");
                    let decoded = STANDARD.decode(&blob.blob).map_err(|_| cannot_read(mime))?;
                    if mime == "application/pdf" {
                        if accepts_pdf {
                            images.push(NativeImage {
                                data: blob.blob.clone(),
                                mime_type: "application/pdf".to_string(),
                            })
                        } else {
                            return Err(cannot_read(mime));
                        }
                    } else {
                        match String::from_utf8(decoded) {
                            Ok(text) => parts.push(file_text(&blob.uri, &text)),
                            Err(_) => return Err(cannot_read(mime)),
                        }
                    }
                }
                _ => parts.push("[attachment omitted]".to_string()),
            },
            _ => parts.push("[attachment omitted]".to_string()),
        }
    }
    Ok((parts.join("\n\n"), images))
}

fn file_text(uri: &str, text: &str) -> String {
    format!("<file uri=\"{uri}\">\n{text}\n</file>")
}

fn cannot_read(mime: &str) -> String {
    format!("This agent cannot read {mime} attachments")
}

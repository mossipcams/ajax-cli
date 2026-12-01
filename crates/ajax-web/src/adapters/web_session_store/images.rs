use base64::Engine;
use std::path::{Path, PathBuf};

use super::{encode_handle, WEB_SESSION_DIR};

fn images_dir(state_dir: &Path, handle: &str) -> PathBuf {
    state_dir
        .join(WEB_SESSION_DIR)
        .join(format!("{}.images", encode_handle(handle)))
}

fn mime_to_ext(mime_type: &str) -> Option<&'static str> {
    match mime_type {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

fn ext_to_content_type(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("image/png"),
        "jpg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

pub(crate) fn is_valid_image_file_name(file_name: &str) -> bool {
    let Some((hex, ext)) = file_name.split_once('.') else {
        return false;
    };
    hex.len() == 32
        && hex.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        && matches!(ext, "png" | "jpg" | "gif" | "webp")
}

pub(crate) fn image_file_path(state_dir: &Path, handle: &str, file_name: &str) -> Option<PathBuf> {
    if !is_valid_image_file_name(file_name) {
        return None;
    }
    Some(images_dir(state_dir, handle).join(file_name))
}

pub(crate) fn image_content_type(file_name: &str) -> Option<&'static str> {
    let (_, ext) = file_name.split_once('.')?;
    if !is_valid_image_file_name(file_name) {
        return None;
    }
    ext_to_content_type(ext)
}

pub(crate) fn load_session_image(
    state_dir: &Path,
    handle: &str,
    file_name: &str,
) -> Option<(Vec<u8>, &'static str)> {
    let path = image_file_path(state_dir, handle, file_name)?;
    let content_type = image_content_type(file_name)?;
    let bytes = std::fs::read(path).ok()?;
    Some((bytes, content_type))
}

fn random_file_name(ext: &str) -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("{hex}.{ext}"))
}

pub(crate) fn image_uri_for(handle: &str, file_name: &str) -> String {
    format!("/api/tasks/{handle}/session/images/{file_name}")
}

pub(crate) fn try_store_inline_image(
    state_dir: &Path,
    handle: &str,
    mime_type: &str,
    b64: &str,
) -> Option<String> {
    let ext = mime_to_ext(mime_type)?;
    let decoded = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let file_name = random_file_name(ext)?;
    let dir = images_dir(state_dir, handle);
    std::fs::create_dir_all(&dir)
        .map_err(|error| {
            tracing::warn!(%error, handle, "failed to create web session images directory");
            error
        })
        .ok()?;
    let path = dir.join(&file_name);
    std::fs::write(&path, &decoded)
        .map_err(|error| {
            tracing::warn!(%error, handle, "failed to write web session image file");
            error
        })
        .ok()?;
    Some(file_name)
}

pub(crate) fn delete_images_dir(state_dir: &Path, handle: &str) -> bool {
    let path = images_dir(state_dir, handle);
    match std::fs::remove_dir_all(&path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            tracing::warn!(%error, handle, "failed to delete web session images directory");
            false
        }
    }
}

use super::images::{
    delete_images_dir, image_content_type, image_file_path, image_uri_for,
    is_valid_image_file_name, try_store_inline_image,
};
use super::{delete_session, encode_handle, WEB_SESSION_DIR};
use ajax_core::registry::SqliteRegistryStore;
use base64::Engine;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn scratch_dir(label: &str) -> PathBuf {
    let dir = PathBuf::from("target").join(format!(
        "ajax-web-images-tests-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn png_inline_image_is_stored_with_uri_path() {
    let dir = scratch_dir("png-offload");
    let handle = "repo/task";
    let bytes = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let file_name = try_store_inline_image(&dir, handle, "image/png", &b64).unwrap();
    assert!(is_valid_image_file_name(&file_name));
    let uri = image_uri_for(handle, &file_name);
    assert_eq!(
        uri,
        format!("/api/tasks/{handle}/session/images/{file_name}")
    );
    let file_path = dir
        .join(WEB_SESSION_DIR)
        .join(format!("{}.images", encode_handle(handle)))
        .join(&file_name);
    assert_eq!(std::fs::read(&file_path).unwrap(), bytes);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn svg_mime_is_not_stored() {
    let dir = scratch_dir("svg-inline");
    let handle = "web/task";
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"<svg/>");
    assert!(try_store_inline_image(&dir, handle, "image/svg+xml", &b64).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn invalid_base64_is_not_stored() {
    let dir = scratch_dir("bad-b64");
    let handle = "web/task";
    assert!(try_store_inline_image(&dir, handle, "image/png", "not!!!valid-base64").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn file_name_validator_rejects_invalid_names() {
    assert!(!is_valid_image_file_name("../x.png"));
    assert!(!is_valid_image_file_name(
        "ABCDEF0123456789ABCDEF0123456789.png"
    ));
    assert!(!is_valid_image_file_name("abc.png"));
    assert!(!is_valid_image_file_name(
        "0123456789abcdef0123456789abcdef.svg"
    ));
    assert!(is_valid_image_file_name(
        "0123456789abcdef0123456789abcdef.png"
    ));
}

#[test]
fn image_file_path_and_content_type_require_valid_names() {
    let dir = scratch_dir("validator");
    let handle = "web/task";
    assert!(image_file_path(&dir, handle, "../x.png").is_none());
    assert!(image_content_type("../x.png").is_none());
    let valid = "0123456789abcdef0123456789abcdef.jpg";
    let path = image_file_path(&dir, handle, valid).unwrap();
    assert_eq!(
        path,
        dir.join(WEB_SESSION_DIR)
            .join(format!("{}.images", encode_handle(handle)))
            .join(valid)
    );
    assert_eq!(image_content_type(valid), Some("image/jpeg"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn delete_session_removes_images_directory() {
    let dir = scratch_dir("delete-images");
    let handle = "web/fix-login";
    let images = dir
        .join(WEB_SESSION_DIR)
        .join(format!("{}.images", encode_handle(handle)));
    std::fs::create_dir_all(&images).unwrap();
    std::fs::write(images.join("0123456789abcdef0123456789abcdef.png"), b"png").unwrap();
    assert!(images.is_dir());
    let store = SqliteRegistryStore::new(dir.join("ajax.db"));
    assert!(delete_session(&store, &dir, handle));
    assert!(!images.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn delete_images_dir_reports_success_only_when_present() {
    let dir = scratch_dir("delete-images-dir");
    let handle = "web/a";
    assert!(!delete_images_dir(&dir, handle));
    let images = dir
        .join(WEB_SESSION_DIR)
        .join(format!("{}.images", encode_handle(handle)));
    std::fs::create_dir_all(&images).unwrap();
    assert!(delete_images_dir(&dir, handle));
    assert!(!images.exists());
    let _ = std::fs::remove_dir_all(dir);
}

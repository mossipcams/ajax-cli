use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::client::AcpSpawnError;
use super::cursor_sdk_spawn::*;

fn fake_sdk() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fake_cursor_sdk.mjs")
        .to_path_buf()
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn fresh_temp_dir() -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("ajax-cursor-sdk-spawn-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp worktree");
    dir
}

#[test]
fn cursor_sdk_spawn_surface_table() {
    for ok in ["v22.13.0", "v22.23.3", "v24.0.1", "22.13.0\n"] {
        assert!(node_version_ok(ok), "{ok} should meet the floor");
    }
    for bad in ["v22.12.9", "v20.19.0", "", "garbage"] {
        assert!(!node_version_ok(bad), "{bad} should not meet the floor");
    }

    let root = fresh_temp_dir();
    assert!(sdk_module_from_npm_root(&root).is_none());
    let expected = root
        .join("@cursor")
        .join("sdk")
        .join("dist")
        .join("esm")
        .join("index.js");
    std::fs::create_dir_all(expected.parent().expect("parent dir")).expect("mkdir parents");
    std::fs::write(&expected, "// fake sdk entry\n").expect("write fake module");
    assert_eq!(sdk_module_from_npm_root(&root), Some(expected));

    let worktree = fresh_temp_dir();
    with_test_cursor_sdk_module(&fake_sdk(), || {
        for (pin, applied, expect_error) in [
            ("cursor-grok-4.6-low", "grok-4.6|effort=low", false),
            ("grok-4.6|effort=low", "grok-4.6|effort=low", false),
            ("nope-model", "default", true),
            ("", "default", false),
        ] {
            let (client, report) =
                spawn_cursor_sdk(&worktree, pin, None).expect("spawn with pin {pin}");
            if expect_error {
                let error = report.model_apply_error.expect("pin error reported");
                assert!(error.contains("unknown model"), "{error}");
            } else {
                assert!(report.model_apply_error.is_none());
            }
            assert_eq!(report.applied_model, applied, "pin {pin}");
            if pin == "cursor-grok-4.6-low" {
                assert!(!report.resumed);
                let options = report.config_options.expect("config options advertised");
                assert!(!options.is_empty());
                assert!(report.prompt_capabilities.image);
            }
            client.core().shutdown();
        }
        assert!(matches!(
            spawn_cursor_sdk(&worktree, "", Some("agent-missing")),
            Err(AcpSpawnError::Restore(_))
        ));
    });

    match spawn_error("Authentication required".to_string(), None) {
        AcpSpawnError::Message(text) => {
            assert!(text.contains("Settings > Cursor"), "{text}");
            assert!(text.starts_with("Authentication required"), "{text}")
        }
        other => panic!("expected a message, got: {other:?}"),
    }
    match spawn_error("boom".to_string(), None) {
        AcpSpawnError::Message(text) => assert_eq!(text, "boom"),
        other => panic!("expected a message, got: {other:?}"),
    }
}

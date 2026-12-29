use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn note(text: &str) -> serde_json::Value {
    serde_json::json!({"type": "message", "role": "agent", "text": text})
}

fn scratch(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ajax-web-session-store-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn db(dir: &std::path::Path) -> SqliteRegistryStore {
    SqliteRegistryStore::new(dir.join("ajax.db"))
}

fn rm(dir: std::path::PathBuf) {
    let _ = std::fs::remove_dir_all(dir);
}

fn write_rows(dir: &std::path::Path, handle: &str, rows: &[&str]) {
    let path = session_path(dir, handle);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, rows.join("\n") + "\n").unwrap();
}

const META_ROW: &str = r#"{"kind":"meta","v":1,"acp_session_id":"sess-abc","model":"auto"}"#;
const EVENT_ROW: &str = r#"{"kind":"event","event":{"type":"message","role":"agent","text":"x"}}"#;

#[test]
fn load_round_trips_events_and_meta() {
    let dir = scratch("round-trip");
    let handle = "web/fix-login";
    let events = vec![note("one"), note("two")];
    append_events(&dir, handle, &events);
    save_meta(&dir, handle, Some("sess-abc"), "composer-2.5");
    let loaded: StoredSession<serde_json::Value> = load(&dir, handle);
    assert_eq!(loaded.acp_session_id.as_deref(), Some("sess-abc"));
    assert_eq!(loaded.model, "composer-2.5");
    assert_eq!(loaded.events, events);
    rm(dir);
}

#[test]
fn load_missing_file_returns_default_session() {
    let dir = scratch("missing");
    assert_eq!(
        load::<serde_json::Value>(&dir, "web/none"),
        StoredSession::default()
    );
    rm(dir);
}

#[test]
fn load_keeps_events_before_torn_final_row() {
    let dir = scratch("torn");
    let path = session_path(&dir, "web/fix-login");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        format!(
            "{{\"kind\":\"event\",\"event\":{}}}\n{{\"kind\":\"event\",\"event\":{{\"type\":\"mess",
            serde_json::to_string(&note("kept")).unwrap()
        ),
    )
    .unwrap();
    assert_eq!(
        load::<serde_json::Value>(&dir, "web/fix-login").events,
        vec![note("kept")]
    );
    rm(dir);
}

#[test]
fn slashy_handle_round_trips_through_encoded_path() {
    let dir = scratch("encode");
    let handle = "web/fix/login";
    let path = session_path(&dir, handle);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        format!(
            "{{\"kind\":\"event\",\"event\":{}}}\n",
            serde_json::to_string(&note("ok")).unwrap()
        ),
    )
    .unwrap();
    assert_eq!(
        path,
        dir.join("web-session").join("web%2Ffix%2Flogin.jsonl")
    );
    assert_eq!(
        load::<serde_json::Value>(&dir, handle).events,
        vec![note("ok")]
    );
    rm(dir);
}

#[test]
fn append_events_caps_at_max_and_reports_dropped_count() {
    let dir = scratch("cap");
    let handle = "web/fix-login";
    let events: Vec<_> = (0..MAX_LOG_EVENTS + 5)
        .map(|i| note(&i.to_string()))
        .collect();
    append_events(&dir, handle, &events);
    let loaded: StoredSession<serde_json::Value> = load(&dir, handle);
    assert_eq!(loaded.events.len(), MAX_LOG_EVENTS);
    assert_eq!(loaded.dropped, 5);
    assert_eq!(loaded.events[0], note("5"));
    assert_eq!(
        loaded.events[MAX_LOG_EVENTS - 1],
        note(&(MAX_LOG_EVENTS + 4).to_string())
    );
    rm(dir);
}
#[test]
fn chat_of_7500_events_loads_with_first_event_present() {
    let dir = scratch("long-chat");
    let handle = "web/fix-login";
    let events: Vec<_> = (0..7_500).map(|i| note(&i.to_string())).collect();
    append_events(&dir, handle, &events);
    let loaded: StoredSession<serde_json::Value> = load(&dir, handle);
    assert_eq!(loaded.events.len(), 7_500);
    assert_eq!(loaded.dropped, 0);
    assert_eq!(loaded.events[0], note("0"));
    assert_eq!(loaded.events[7_499], note("7499"));
    rm(dir);
}

#[test]
fn incremental_appends_keep_earlier_events_in_order() {
    let dir = scratch("append-identity");
    let handle = "web/fix-login";
    append_events(&dir, handle, &[note("one")]);
    append_events(&dir, handle, &[note("two")]);
    let loaded = load::<serde_json::Value>(&dir, handle);
    assert_eq!(loaded.events, vec![note("one"), note("two")]);
    assert_eq!(loaded.dropped, 0);
    rm(dir);
}

#[test]
fn delete_session_removes_transcript_and_is_idempotent() {
    let dir = scratch("delete");
    let path = session_path(&dir, "web/fix-login");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, format!("{EVENT_ROW}\n")).unwrap();
    let registry = db(&dir);
    assert!(delete_session(&registry, &dir, "web/fix-login"));
    assert!(!path.exists());
    assert!(!delete_session(&registry, &dir, "web/fix-login"));
    rm(dir);
}

#[test]
fn delete_session_removes_migrated_files_for_that_handle_only() {
    let dir = scratch("delete-migrated");
    let session_dir = dir.join(WEB_SESSION_DIR);
    std::fs::create_dir_all(&session_dir).unwrap();
    let enc_a = encode_handle("web/a");
    let enc_ab = encode_handle("web/ab");
    for name in [
        format!("{enc_a}.jsonl.migrated"),
        format!("{enc_a}.jsonl.migrated.1"),
        format!("{enc_a}.jsonl.migrated.2"),
        format!("{enc_ab}.jsonl.migrated"),
    ] {
        std::fs::write(session_dir.join(name), EVENT_ROW).unwrap();
    }
    assert!(delete_session(&db(&dir), &dir, "web/a"));
    for n in ["migrated", "migrated.1", "migrated.2"] {
        assert!(!session_dir.join(format!("{enc_a}.jsonl.{n}")).exists());
    }
    assert!(session_dir
        .join(format!("{enc_ab}.jsonl.migrated"))
        .exists());
    rm(dir);
}

#[test]
fn delete_session_still_removes_files_when_the_database_delete_fails() {
    let dir = scratch("delete-db-fail");
    std::fs::create_dir_all(dir.join("ajax.db")).unwrap();
    let path = session_path(&dir, "web/a");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let migrated = path.with_extension("jsonl.migrated");
    std::fs::write(&migrated, EVENT_ROW).unwrap();
    assert!(!delete_session(&db(&dir), &dir, "web/a"));
    assert!(!migrated.exists());
    rm(dir);
}

#[test]
fn list_persisted_handles_returns_sorted_session_handles() {
    let dir = scratch("list");
    append_events(&dir, "web/fix/login", &[note("ok")]);
    append_events(&dir, "web/other", &[note("also")]);
    let mut handles = list_persisted_handles(&db(&dir), &dir);
    handles.sort();
    assert_eq!(
        handles,
        vec!["web/fix/login".to_string(), "web/other".to_string()]
    );
    rm(dir);
}

#[test]
fn list_persisted_handles_includes_migrated_sessions() {
    let dir = scratch("list-migrated");
    let session_dir = dir.join(WEB_SESSION_DIR);
    std::fs::create_dir_all(&session_dir).unwrap();
    let enc = encode_handle("web/x");
    std::fs::write(
        session_dir.join(format!("{enc}.jsonl.migrated.3")),
        EVENT_ROW,
    )
    .unwrap();
    assert_eq!(list_persisted_handles(&db(&dir), &dir), vec!["web/x"]);
    rm(dir);
}

#[test]
fn try_save_meta_updates_harness_and_native_session_id_in_place() {
    let dir = scratch("save-harness");
    let handle = "web/save-harness";
    let registry = db(&dir);
    try_save_meta(
        &registry,
        &dir,
        handle,
        "claude",
        Some("claude-session"),
        "auto",
    )
    .unwrap();
    let original = registry.latest_run_for_task(handle).unwrap().unwrap();
    try_save_meta(
        &registry,
        &dir,
        handle,
        "codex",
        Some("codex-session"),
        "auto",
    )
    .unwrap();
    let updated = registry.latest_run_for_task(handle).unwrap().unwrap();
    assert_eq!(updated.run_id, original.run_id);
    assert_eq!(updated.harness, "codex");
    assert_eq!(updated.native_session_id.as_deref(), Some("codex-session"));
    rm(dir);
}

#[test]
fn try_save_meta_surfaces_forced_write_failures_without_losing_meta() {
    let dir = scratch("forced-meta-fail");
    let handle = "web/forced";
    save_meta(&dir, handle, Some("sess-old"), "auto");
    set_force_meta_write_fail(true);
    let registry = db(&dir);
    assert!(try_save_meta(&registry, &dir, handle, "unknown", Some("sess-new"), "auto").is_err());
    assert!(clear_acp_session_id(&registry, &dir, handle, "unknown").is_err());
    set_force_meta_write_fail(false);
    assert_eq!(
        load::<serde_json::Value>(&dir, handle)
            .acp_session_id
            .as_deref(),
        Some("sess-old")
    );
    rm(dir);
}

#[test]
fn issue_1228_unreadable_file_is_an_error_not_an_empty_session() {
    let dir = scratch("unreadable-1228");
    let handle = "web/unreadable";
    let registry = db(&dir);
    assert!(try_load::<serde_json::Value>(&registry, &dir, handle, "unknown").is_ok());
    let path = session_path(&dir, handle);
    std::fs::create_dir_all(&path).unwrap();
    assert!(try_load::<serde_json::Value>(&registry, &dir, handle, "unknown").is_err());
    assert!(try_save_meta(&registry, &dir, handle, "unknown", Some("sess-new"), "auto").is_err());
    assert!(clear_acp_session_id(&registry, &dir, handle, "unknown").is_err());
    assert!(!path.with_extension("jsonl.tmp").exists());
    rm(dir);
}

#[test]
fn issue_1240_interior_corrupt_rows_are_counted_and_survive_rewrite() {
    let dir = scratch("corrupt-1240");
    let handle = "web/corrupt";
    let registry = db(&dir);
    write_rows(
        &dir,
        handle,
        &[META_ROW, EVENT_ROW, "{\"kind\":\"event\",\"eve", EVENT_ROW],
    );
    let loaded = try_load::<serde_json::Value>(&registry, &dir, handle, "unknown").unwrap();
    assert_eq!(loaded.events.len(), 2);
    assert_eq!(loaded.corrupt_lines, 1);
    try_save_meta(&registry, &dir, handle, "unknown", Some("sess-abc"), "auto").unwrap();
    let rewritten = try_load::<serde_json::Value>(&registry, &dir, handle, "unknown").unwrap();
    assert_eq!(rewritten.events.len(), 2);
    assert_eq!(
        rewritten.corrupt_lines, 1,
        "the rewrite drops the bad row, so the count must be stored"
    );
    rm(dir);
}

#[test]
fn issue_1240_truncated_final_row_is_not_corruption() {
    let dir = scratch("truncated-tail-1240");
    let handle = "web/truncated-tail";
    let registry = db(&dir);
    write_rows(
        &dir,
        handle,
        &[META_ROW, EVENT_ROW, "{\"kind\":\"event\",\"eve"],
    );
    let loaded = try_load::<serde_json::Value>(&registry, &dir, handle, "unknown").unwrap();
    assert_eq!(loaded.events.len(), 1);
    assert_eq!(loaded.corrupt_lines, 0);
    rm(dir);
}

#[test]
fn import_is_not_repeated_when_the_run_already_exists() {
    let dir = scratch("no-reimport");
    let handle = "web/no-reimport";
    let registry = db(&dir);
    write_rows(&dir, handle, &[META_ROW, EVENT_ROW]);
    assert_eq!(
        try_load::<serde_json::Value>(&registry, &dir, handle, "unknown")
            .unwrap()
            .events
            .len(),
        1
    );
    let path = session_path(&dir, handle);
    assert!(!path.exists());
    assert!(path.with_extension("jsonl.migrated").exists());
    write_rows(&dir, handle, &[META_ROW, EVENT_ROW]);
    assert_eq!(
        try_load::<serde_json::Value>(&registry, &dir, handle, "unknown")
            .unwrap()
            .events
            .len(),
        1
    );
    assert!(!path.exists());
    assert!(path.with_extension("jsonl.migrated").exists());
    assert!(path.with_extension("jsonl.migrated.1").exists());
    rm(dir);
}

#[test]
#[cfg(unix)]
fn migrated_session_file_permissions_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("owner-only-migrated");
    let handle = "web/owner-only";
    write_rows(&dir, handle, &[META_ROW, EVENT_ROW]);
    std::fs::set_permissions(
        session_path(&dir, handle),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let registry = db(&dir);
    try_load::<serde_json::Value>(&registry, &dir, handle, "unknown").unwrap();
    let migrated = session_path(&dir, handle).with_extension("jsonl.migrated");
    assert!(migrated.exists());
    assert_eq!(
        std::fs::metadata(&migrated).unwrap().permissions().mode() & 0o777,
        0o600
    );
    rm(dir);
}

#[test]
fn record_child_identity_round_trips_and_clears() {
    let dir = scratch("child-identity");
    let handle = "web/child-identity";
    let registry = db(&dir);
    record_child_identity(
        &registry,
        &dir,
        handle,
        "unknown",
        Some((4242, "Mon Oct 12 10:00:00 2026".to_string())),
        "boot-a",
    )
    .unwrap();
    let run = registry.latest_run_for_task(handle).unwrap().unwrap();
    assert_eq!(run.child, Some((4242, 4242)));
    assert_eq!(
        run.child_started,
        Some("Mon Oct 12 10:00:00 2026".to_string())
    );
    assert_eq!(run.owner_boot_id, Some("boot-a".to_string()));
    record_child_identity(&registry, &dir, handle, "unknown", None, "boot-a").unwrap();
    let run = registry.latest_run_for_task(handle).unwrap().unwrap();
    assert_eq!(run.child, None);
    assert_eq!(run.child_started, None);
    assert_eq!(run.owner_boot_id, Some("boot-a".to_string()));
    rm(dir);
}

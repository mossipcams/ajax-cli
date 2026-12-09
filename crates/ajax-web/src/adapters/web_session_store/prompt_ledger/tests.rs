use super::*;
use crate::adapters::web_session_store::{
    load as load_session, try_append_events, try_append_events_with_rewrites,
    try_load as try_load_session, MAX_LOG_EVENTS,
};
use ajax_core::registry::SqliteRegistryStore;
use std::time::{SystemTime, UNIX_EPOCH};

fn scratch_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ajax-web-prompt-ledger-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_ledger_sidecar(dir: &std::path::Path, handle: &str, body: &str) {
    let path = ledger_path(dir, handle);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn queued_ledger(transcript: &str, prompt: &str) -> PromptLedger {
    let mut ledger = PromptLedger::default();
    ledger.upsert_queued(
        "p1".to_string(),
        transcript.to_string(),
        prompt.to_string(),
        Vec::new(),
    );
    ledger
}

#[test]
fn persist_round_trip_persists_and_loads_ledger_with_private_db_permissions() {
    let dir = scratch_dir("round-trip");
    let handle = "web/fix-login";
    let ledger = queued_ledger("hello (1 attachment)", "hello");
    persist(&dir, handle, &ledger).expect("persist");
    assert_eq!(load(&dir, handle).expect("load"), ledger);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("ajax.db"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn persist_with_events_round_trips_paired_events() {
    let dir = scratch_dir("persist-with-events");
    let handle = "web/fix-login";
    let store = ajax_core::registry::SqliteRegistryStore::new(dir.join("ajax.db"));
    let ledger = queued_ledger("hello", "hello");
    let paired: [serde_json::Value; 2] = [
        serde_json::json!({"type": "delta", "text": "a"}),
        serde_json::json!({"type": "done"}),
    ];
    try_persist_with_events(&store, &dir, handle, &ledger, &paired).expect("persist");
    assert!(load(&dir, handle).expect("ledger").owns_prompt("p1"));
    assert_eq!(
        super::super::load::<serde_json::Value>(&dir, handle).events,
        paired.into_iter().collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn persist_with_events_after_ledger_persists_events_alone() {
    let dir = scratch_dir("events-alone");
    let handle = "web/fix-login";
    let store = ajax_core::registry::SqliteRegistryStore::new(dir.join("ajax.db"));
    let ledger = queued_ledger("one", "one");
    persist(&dir, handle, &ledger).expect("first persist");
    persist(&dir, handle, &ledger).expect("second persist");
    let solo: [serde_json::Value; 1] = [serde_json::json!({"type": "delta", "text": "solo"})];
    try_persist_with_events(&store, &dir, handle, &ledger, &solo).expect("events-only");
    assert_eq!(
        super::super::load::<serde_json::Value>(&dir, handle).events,
        solo.into_iter().collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failed_ledger_commit_writes_no_events() {
    let dir = scratch_dir("ledger-events-fail");
    let handle = "web/fix-login";
    let store = ajax_core::registry::SqliteRegistryStore::new(dir.join("ajax.db"));
    persist(&dir, handle, &queued_ledger("one", "one")).expect("persist p1");
    persist(&dir, handle, &PromptLedger::default()).expect("cancel p1");
    let events: [serde_json::Value; 1] = [serde_json::json!({"type": "delta"})];
    assert!(try_persist_with_events(
        &store,
        &dir,
        handle,
        &queued_ledger("again", "again"),
        &events,
    )
    .is_err());
    assert!(super::super::load::<serde_json::Value>(&dir, handle)
        .events
        .is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn persist_failure_surfaces_error() {
    let dir = scratch_dir("persist-fail");
    let handle = "web/fix-login";
    let _fail = ForcePersistFailGuard::enable();
    assert!(persist(&dir, handle, &PromptLedger::default()).is_err());
    drop(_fail);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn recover_after_restart_interrupts_dispatching_and_keeps_queued() {
    let mut ledger = PromptLedger::default();
    ledger.upsert_queued(
        "queued".to_string(),
        "queued".to_string(),
        "queued".to_string(),
        Vec::new(),
    );
    ledger.upsert_queued(
        "orphan".to_string(),
        "orphan".to_string(),
        "orphan".to_string(),
        Vec::new(),
    );
    assert!(ledger.mark_dispatching("orphan"));
    let (queued, interrupted) = ledger.recover_after_restart();
    assert_eq!(interrupted, vec!["orphan".to_string()]);
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].client_message_id, "queued");
    assert_eq!(
        ledger.entry("orphan").map(|entry| entry.phase),
        Some(PromptPhase::Interrupted)
    );
}

#[test]
fn owns_prompt_tracks_queued_completed_tombstones() {
    let mut ledger = PromptLedger::default();
    assert!(!ledger.owns_prompt("p1"));
    ledger.upsert_queued(
        "p1".to_string(),
        "one".to_string(),
        "one".to_string(),
        Vec::new(),
    );
    assert!(ledger.owns_prompt("p1"));
    ledger.mark_completed("p1");
    assert!(ledger.owns_prompt("p1"));
    let entry = ledger.entry("p1").expect("tombstone");
    assert_eq!(entry.phase, PromptPhase::Completed);
    assert!(entry.transcript_text.is_empty());
    assert!(entry.prompt_text.is_empty());
    assert!(entry.content_blocks.is_empty());
}

#[test]
fn load_rejects_malformed_unsupported_and_wrong_kind_sidecars() {
    let dir = scratch_dir("load-reject");
    let handle = "web/fix-login";
    write_ledger_sidecar(&dir, handle, "{not json");
    assert_eq!(load(&dir, handle), Err(LedgerLoadError::Malformed));
    write_ledger_sidecar(
        &dir,
        handle,
        r#"{"kind":"prompt_ledger","v":99,"entries":[]}"#,
    );
    assert_eq!(
        load(&dir, handle),
        Err(LedgerLoadError::UnsupportedVersion { found: 99 })
    );
    write_ledger_sidecar(&dir, handle, r#"{"kind":"other","v":1,"entries":[]}"#);
    assert!(matches!(
        load(&dir, handle),
        Err(LedgerLoadError::WrongKind { .. })
    ));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn delete_ledger_removes_sidecar_file() {
    let dir = scratch_dir("delete-ledger");
    let handle = "web/fix-login";
    write_ledger_sidecar(
        &dir,
        handle,
        r#"{"kind":"prompt_ledger","v":1,"entries":[]}"#,
    );
    assert!(ledger_path(&dir, handle).is_file());
    assert!(delete_ledger(&dir, handle));
    assert!(!ledger_path(&dir, handle).exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn load_imports_legacy_sidecar_into_database_and_reload_is_stable() {
    let dir = scratch_dir("load-reject");
    let handle = "web/fix-login";
    let path = ledger_path(&dir, handle);
    let legacy_row = concat!(
        r#"{"kind":"prompt_ledger","v":1,"entries":[{"#,
        r#""clientMessageId":"p1","phase":"queued","#,
        r#""transcript_text":"hi","prompt_text":"hi"}]}"#,
    );
    write_ledger_sidecar(&dir, handle, legacy_row);
    let loaded = load(&dir, handle).expect("load");
    assert_eq!(loaded.entries.len(), 1);
    assert_eq!(loaded.entries[0].client_message_id, "p1");
    assert_eq!(loaded.entries[0].phase, PromptPhase::Queued);
    assert_eq!(loaded.entries[0].prompt_text, "hi");
    let base = path.file_name().unwrap().to_str().unwrap();
    let migrated = path.with_file_name(format!("{base}.migrated"));
    assert!(!path.exists());
    assert!(
        !migrated.exists(),
        "an imported legacy ledger is durable in the database and must be deleted"
    );
    assert_eq!(load(&dir, handle).expect("reload"), loaded);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn load_prefers_database_ledger_over_sidecar_and_marks_it_migrated() {
    let dir = scratch_dir("load-reject");
    let handle = "web/fix-login";
    persist(&dir, handle, &queued_ledger("one (1 attachment)", "one")).expect("persist p1");
    let sidecar_row = concat!(
        r#"{"kind":"prompt_ledger","v":1,"entries":[{"#,
        r#""clientMessageId":"p2","phase":"queued","#,
        r#""transcript_text":"two","prompt_text":"two"}]}"#,
    );
    write_ledger_sidecar(&dir, handle, sidecar_row);
    let path = ledger_path(&dir, handle);
    let loaded = load(&dir, handle).expect("load");
    assert_eq!(loaded.entries.len(), 1);
    assert_eq!(loaded.entries[0].client_message_id, "p1");
    let base = path.file_name().unwrap().to_str().unwrap();
    assert!(!path.exists());
    assert!(path.with_file_name(format!("{base}.migrated")).is_file());
    let _ = std::fs::remove_dir_all(dir);
}

fn evt(text: &str) -> serde_json::Value {
    serde_json::json!({"type": "message", "role": "agent", "text": text})
}

#[test]
fn append_rewrites_preserve_cursors_before_and_after_pruning() {
    for padding in [0, MAX_LOG_EVENTS + 5] {
        let dir = scratch_dir("rewrite-cursors");
        let registry = SqliteRegistryStore::new(dir.join("ajax.db"));
        let handle = "web/rewrite-cursors";
        let v1 = serde_json::json!({"type":"message","role":"agent","itemId":"i1","text":"v1"});
        let v2 = serde_json::json!({"type":"message","role":"agent","itemId":"i1","text":"v2"});
        let marker = serde_json::json!({"type":"message","role":"agent","itemId":"i1","text":"","contentBlocks":[]});
        let mut initial = vec![evt("padding"); padding];
        initial.push(v1.clone());
        try_append_events(&registry, &dir, handle, "unknown", &initial).unwrap();
        let before =
            try_load_session::<serde_json::Value>(&registry, &dir, handle, "unknown").unwrap();
        assert_eq!(before.dropped, (padding + 1).saturating_sub(MAX_LOG_EVENTS));
        assert_eq!(before.events.last(), Some(&v1));
        try_append_events_with_rewrites(
            &registry,
            &dir,
            handle,
            "unknown",
            std::slice::from_ref(&v2),
            &[(padding, marker.clone())],
        )
        .unwrap();
        let loaded =
            try_load_session::<serde_json::Value>(&registry, &dir, handle, "unknown").unwrap();
        assert_eq!(loaded.events.len(), (padding + 2).min(MAX_LOG_EVENTS));
        assert_eq!(loaded.dropped, (padding + 2).saturating_sub(MAX_LOG_EVENTS));
        assert_eq!(loaded.events[padding - loaded.dropped], marker);
        assert_eq!(loaded.events.last(), Some(&v2));
        assert_eq!(loaded.corrupt_lines, 0);
        let run = registry.latest_run_for_task(handle).unwrap().unwrap();
        assert_eq!(
            registry
                .execution_events_since(&run.run_id, padding as u64)
                .unwrap()
                .iter()
                .map(|(seq, _)| *seq)
                .collect::<Vec<_>>(),
            vec![padding as u64 + 1, padding as u64 + 2]
        );
        try_append_events_with_rewrites(
            &registry,
            &dir,
            handle,
            "unknown",
            &[],
            &[(padding + 1, marker.clone())],
        )
        .unwrap();
        let rewritten =
            try_load_session::<serde_json::Value>(&registry, &dir, handle, "unknown").unwrap();
        assert_eq!(rewritten.events.len(), loaded.events.len());
        assert_eq!(rewritten.dropped, loaded.dropped);
        assert_eq!(rewritten.events.last(), Some(&marker));
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn ledger_rewrites_commit_with_changed_and_unchanged_ledgers() {
    let dir = scratch_dir("ledger-rewrites");
    let registry = SqliteRegistryStore::new(dir.join("ajax.db"));
    let handle = "web/ledger-rewrites";
    let mut ledger = PromptLedger::default();
    try_append_events(&registry, &dir, handle, "unknown", &[evt("v1")]).unwrap();
    ledger.upsert_queued("p1".into(), "prompt".into(), "prompt".into(), vec![]);
    for cursor in 0..2 {
        try_persist_with_events_and_rewrites(
            &registry,
            &dir,
            handle,
            &ledger,
            &[evt("new version")],
            &[(cursor, evt(""))],
        )
        .unwrap();
        let loaded =
            try_load_session::<serde_json::Value>(&registry, &dir, handle, "unknown").unwrap();
        assert_eq!(loaded.events[cursor], evt(""));
        assert_eq!(loaded.events.last(), Some(&evt("new version")));
        assert_eq!(loaded.events.len(), cursor + 2);
    }
    try_persist_with_events_and_rewrites(&registry, &dir, handle, &ledger, &[], &[(2, evt(""))])
        .unwrap();
    assert_eq!(
        load_session::<serde_json::Value>(&dir, handle).events,
        vec![evt(""); 3]
    );
    assert_eq!(super::try_load(&registry, &dir, handle).unwrap(), ledger);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn fenced_append_and_ledger_commits_leave_old_versions_intact() {
    let dir = scratch_dir("fenced-rewrites");
    let registry = SqliteRegistryStore::new(dir.join("ajax.db"));
    let handle = "web/fenced-rewrites";
    try_append_events(&registry, &dir, handle, "unknown", &[evt("v1")]).unwrap();
    let fenced = SqliteRegistryStore::new(dir.join("ajax.db")).with_owner_fence("stale-owner");
    assert!(try_append_events_with_rewrites(
        &fenced,
        &dir,
        handle,
        "unknown",
        &[evt("v2")],
        &[(0, evt(""))],
    )
    .is_err());
    let mut ledger = PromptLedger::default();
    for changed in [false, true] {
        if changed {
            ledger.upsert_queued("p1".into(), "prompt".into(), "prompt".into(), vec![]);
        }
        assert!(try_persist_with_events_and_rewrites(
            &fenced,
            &dir,
            handle,
            &ledger,
            &[evt("v2")],
            &[(0, evt(""))],
        )
        .is_err());
        assert_eq!(
            load_session::<serde_json::Value>(&dir, handle).events,
            vec![evt("v1")]
        );
        assert_eq!(
            super::try_load(&registry, &dir, handle).unwrap(),
            PromptLedger::default()
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

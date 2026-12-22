use super::test_support::{
    fake_acp_fixture, has_message, pump_until, scratch_dir, BlockingSessionDirectory,
};
use super::ws_bridge::{should_send_keepalive, MAX_SESSION_FRAME_BYTES, SESSION_PING_INTERVAL};
use super::{
    apply_client_message, ApplyClientMessageOutcome, PersistSessionModel, SessionClientMessage,
    SessionServerEvent, SessionSnapshot,
};
use crate::adapters::web_session_acp::{
    with_test_acp_extra_args, with_test_acp_program, SessionConfigValue,
};
use ajax_core::adapters::cursor_catalog_to_acp_in_band_token;
use ajax_core::models::AgentClient::{self, Claude, Codex, Cursor};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

type RecordedModel = Arc<Mutex<Option<String>>>;

struct SessionFixture {
    dir: PathBuf,
    handle: String,
    directory: BlockingSessionDirectory,
    rt: tokio::runtime::Runtime,
}

impl SessionFixture {
    fn new(handle: &str) -> Self {
        Self::reusing_dir(scratch_dir(handle.trim_start_matches("web/")), handle)
    }

    fn reusing_dir(dir: PathBuf, handle: &str) -> Self {
        let rt = tokio::runtime::Runtime::new().expect("test runtime");
        let directory = BlockingSessionDirectory::new(dir.clone());
        Self {
            dir,
            handle: handle.to_string(),
            directory,
            rt,
        }
    }

    fn acquire(&self, model: &str, agent: AgentClient) {
        let acquired = self
            .directory
            .acquire(&self.handle, &self.dir, model, agent);
        acquired.expect("acquire");
    }

    fn acquire_live(&self, model: &str, agent: AgentClient) -> (u32, u64) {
        self.acquire(model, agent);
        let child = self.child_id().expect("child");
        (child, self.directory.generation(&self.handle))
    }

    fn apply(
        &self,
        message: SessionClientMessage,
        generation: &mut u64,
        persist: Option<PersistSessionModel>,
    ) -> Result<ApplyClientMessageOutcome, String> {
        let sessions = self.directory.inner();
        let handle = self.handle.as_str();
        let applied =
            apply_client_message(sessions, handle, &self.dir, message, generation, persist);
        self.rt.block_on(applied)
    }

    fn apply_ok(&self, message: SessionClientMessage, generation: &mut u64) {
        self.apply(message, generation, None).expect("apply");
    }

    fn apply_persist(
        &self,
        message: SessionClientMessage,
        generation: &mut u64,
        persist: PersistSessionModel,
    ) -> ApplyClientMessageOutcome {
        let applied = self.apply(message, generation, Some(persist));
        applied.expect("apply with persist")
    }

    fn attach(&self, model: &str) -> super::task_session::AttachSnapshot {
        let inner = self.directory.inner().clone();
        let attached = inner.attach_snapshot(&self.handle, model.to_string(), None);
        self.rt.block_on(attached)
    }

    fn reset_harness(&self, agent: AgentClient) {
        let inner = self.directory.inner().clone();
        let reset = inner.reset_harness_context(&self.handle, &self.dir, agent, "auto");
        self.rt.block_on(reset).expect("cross-harness reset");
    }

    fn child_id(&self) -> Option<u32> {
        self.directory.child_id(&self.handle)
    }

    fn events(&self) -> Vec<SessionServerEvent> {
        self.directory.read_from(&self.handle, 0).0
    }

    fn pump(&self) {
        self.directory.pump(&self.handle);
    }

    fn wait_until(&self, done: impl FnMut(&[SessionServerEvent]) -> bool) {
        pump_until(&self.directory, &self.handle, Duration::from_secs(5), done);
    }
}

impl Drop for SessionFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn select(value: &str) -> SessionConfigValue {
    SessionConfigValue::Select(value.to_string())
}

fn config_message(config_id: &str, value: SessionConfigValue) -> SessionClientMessage {
    SessionClientMessage::SetConfigOption {
        config_id: config_id.to_string(),
        value,
    }
}

fn model_config_message(model: &str) -> SessionClientMessage {
    config_message("model", select(model))
}

fn prompt_message(text: &str, client_message_id: &str) -> SessionClientMessage {
    SessionClientMessage::Prompt {
        text: text.to_string(),
        content_blocks: vec![],
        client_message_id: client_message_id.to_string(),
    }
}

fn recording_persist() -> (RecordedModel, PersistSessionModel) {
    let recorded: RecordedModel = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&recorded);
    let persist: PersistSessionModel = Arc::new(move |model: &str| {
        *sink.lock().unwrap() = Some(model.to_string());
        Ok(())
    });
    (recorded, persist)
}

fn recorded(recorded: &RecordedModel) -> Option<String> {
    recorded.lock().unwrap().clone()
}

fn session_acp_id(dir: &Path, handle: &str) -> Option<String> {
    crate::adapters::web_session_store::load::<SessionServerEvent>(dir, handle).acp_session_id
}

fn with_fixture(handle: &str, body: impl FnOnce(&SessionFixture)) {
    with_fixture_args(handle, &[], body);
}

fn with_fixture_args(handle: &str, args: &[&str], body: impl FnOnce(&SessionFixture)) {
    let fixture = SessionFixture::new(handle);
    with_test_acp_program(&fake_acp_fixture(), || {
        with_test_acp_extra_args(args, || body(&fixture));
    });
}

fn with_cursor_sdk_fixture(script: &str, handle: &str, body: impl FnOnce(&SessionFixture)) {
    let fixture = SessionFixture::new(handle);
    let module = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(script);
    crate::adapters::web_session_acp::with_test_cursor_sdk_module(&module, || body(&fixture));
}

fn snapshot_option(snapshot: &SessionSnapshot, id: &str) -> serde_json::Value {
    let options = snapshot
        .session_config_options
        .as_ref()
        .expect("config options");
    let option = options.iter().find(|option| option.id == id);
    option
        .map(|option| option.current_value.clone())
        .unwrap_or_default()
}

fn assert_advertised_pin(snapshot: &SessionSnapshot, model: &str, effort: &str, fast: bool) {
    assert_eq!(snapshot_option(snapshot, "model"), json!(model));
    assert_eq!(snapshot_option(snapshot, "effort"), json!(effort));
    assert_eq!(snapshot_option(snapshot, "fast"), json!(fast));
}

fn events_contain_text(events: &[SessionServerEvent], needle: &str) -> bool {
    events.iter().any(|event| match event {
        SessionServerEvent::Message { text, .. } => text.contains(needle),
        _ => false,
    })
}

#[test]
fn max_session_frame_bytes_is_8_mib() {
    assert_eq!(MAX_SESSION_FRAME_BYTES, 8 * 1024 * 1024);
}

#[test]
fn keepalive_waits_for_silence_then_pings() {
    assert!(!should_send_keepalive(Duration::ZERO));
    let just_below = SESSION_PING_INTERVAL - Duration::from_millis(1);
    assert!(!should_send_keepalive(just_below));
    assert!(should_send_keepalive(SESSION_PING_INTERVAL));
    assert!(should_send_keepalive(SESSION_PING_INTERVAL * 3));
}

#[test]
fn set_config_option_accepts_only_string_or_boolean_values() {
    let parse = |json: &str| serde_json::from_str::<SessionClientMessage>(json).is_ok();
    assert!(parse(
        r#"{"type":"set_config_option","configId":"model","value":"composer-2.5"}"#
    ));
    assert!(parse(
        r#"{"type":"set_config_option","configId":"fast","value":true}"#
    ));
    let wrapped =
        r#"{"type":"set_config_option","configId":"fast","value":{"type":"boolean","value":true}}"#;
    assert!(!parse(wrapped));
}

#[test]
fn apply_client_message_rejects_legacy_set_model_wire() {
    let json = r#"{"type":"set_model","model":"composer-2.5"}"#;
    assert!(serde_json::from_str::<SessionClientMessage>(json).is_err());
}

#[test]
fn apply_client_message_prompt_records_user_message_immediately() {
    with_fixture("prompt-flush", |fixture| {
        let (_, mut generation) = fixture.acquire_live("auto", Cursor);
        fixture.apply_ok(prompt_message("hello", "prompt-1"), &mut generation);
        assert!(has_message(&fixture.events(), "user", "hello"));
    });
}

#[test]
fn apply_client_message_set_config_option_persists_after_in_band_apply() {
    with_fixture("set-model", |fixture| {
        let (before, mut generation) = fixture.acquire_live("auto", Cursor);
        let session = session_acp_id(&fixture.dir, &fixture.handle);
        let (persisted, persist) = recording_persist();
        let model = model_config_message("composer-2.5");
        fixture.apply_persist(model, &mut generation, persist);
        assert_eq!(recorded(&persisted).as_deref(), Some("composer-2.5"));
        assert_eq!(fixture.child_id(), Some(before));
        assert_eq!(session_acp_id(&fixture.dir, &fixture.handle), session);
        fixture.wait_until(|events| {
            events.iter().any(|event| {
                matches!(event, SessionServerEvent::Message { text, ..  }
                if text.contains("model:session/set_config_option:composer-2.5"))
            })
        });
    });
}

#[test]
fn apply_client_message_set_config_option_persists_cursor_sdk_effort_without_respawn() {
    with_cursor_sdk_fixture("fake_cursor_sdk.mjs", "sdk-effort", |fixture| {
        let (before, mut generation) = fixture.acquire_live("grok-4.6", Cursor);
        let (persisted, persist) = recording_persist();
        let effort = config_message("effort", select("low"));
        fixture.apply_persist(effort, &mut generation, persist);
        assert_eq!(recorded(&persisted).as_deref(), Some("grok-4.6|effort=low"));
        assert_eq!(fixture.child_id(), Some(before));
    });
}

#[test]
fn apply_client_message_set_config_option_persists_cursor_sdk_fast_toggle_without_respawn() {
    with_cursor_sdk_fixture("fake_cursor_sdk_fast.mjs", "sdk-fast", |fixture| {
        let (before, mut generation) = fixture.acquire_live("grok-4.6", Cursor);
        let (persisted, persist) = recording_persist();
        let effort = config_message("effort", select("low"));
        fixture.apply_persist(effort, &mut generation, Arc::clone(&persist));
        let pinned = recorded(&persisted);
        assert_eq!(pinned.as_deref(), Some("grok-4.6|effort=low|fast=false"));
        let fast = config_message("fast", select("true"));
        fixture.apply_persist(fast, &mut generation, persist);
        let pinned = recorded(&persisted);
        assert_eq!(pinned.as_deref(), Some("grok-4.6|effort=low|fast=true"));
        assert_eq!(fixture.child_id(), Some(before));
    });
}

#[test]
fn apply_client_message_set_config_option_leaves_child_unchanged_when_persist_fails() {
    with_fixture("set-model-fail", |fixture| {
        let (before, mut generation) = fixture.acquire_live("auto", Cursor);
        let fail = |_model: &str| Err("registry write failed".to_string());
        let persist: PersistSessionModel = Arc::new(fail);
        let model = model_config_message("composer-2.5");
        let outcome = fixture.apply(model, &mut generation, Some(persist));
        let warning = "Model changed but could not save to task — registry write failed";
        let expected = ApplyClientMessageOutcome::ModelChanged {
            persist_warning: Some(warning.to_string()),
        };
        let outcome = outcome.expect("apply succeeds even when persist fails");
        assert_eq!(outcome, expected);
        assert_eq!(fixture.child_id(), Some(before));
        fixture.pump();
        let events = fixture.events();
        assert!(!events.iter().any(|event| matches!(
            event,
            SessionServerEvent::Error { message } if message.contains("could not save to task")
        )));
    });
}

#[test]
fn apply_client_message_set_config_option_surfaces_worker_stop_without_respawn_issue_962() {
    with_fixture("set-model-worker-stop", |fixture| {
        fixture.acquire("auto", Cursor);
        let mut generation = fixture.directory.generation(&fixture.handle);
        let generation_before = generation;
        fixture.directory.drop_session(&fixture.handle);
        let persist: PersistSessionModel = Arc::new(|_model: &str| Ok(()));
        let model = model_config_message("composer-2.5");
        let error = fixture
            .apply(model, &mut generation, Some(persist))
            .unwrap_err();
        assert!(
            error.contains("session slot missing"),
            "unexpected error: {error}"
        );
        assert_eq!(generation, generation_before);
    });
}

#[test]
fn apply_client_message_set_config_option_keeps_host_model_after_prompt_issue_942() {
    with_fixture("set-model-prompt", |fixture| {
        let (before, mut generation) = fixture.acquire_live("auto", Cursor);
        fixture.apply_ok(model_config_message("composer-2.5"), &mut generation);
        assert_eq!(fixture.child_id(), Some(before));
        let attach = fixture.attach("composer-2.5");
        assert_eq!(attach.snapshot.model, "composer-2.5");
        assert_eq!(attach.generation, generation);
        fixture.apply_ok(prompt_message("hello", "prompt-942"), &mut generation);
        let done = |event: &SessionServerEvent| match event {
            SessionServerEvent::TurnEnd { .. } => true,
            SessionServerEvent::Message { text, .. } => text == "pong",
            _ => false,
        };
        fixture.wait_until(|events| events.iter().any(done));
        let after_prompt = fixture.attach("composer-2.5");
        assert_eq!(after_prompt.snapshot.model, "composer-2.5");
    });
}

#[test]
fn apply_client_message_set_config_option_grok_high_keeps_child_alive_issue_979() {
    let catalog_id = "cursor-grok-4.6-high";
    let mapped = cursor_catalog_to_acp_in_band_token(catalog_id);
    let args = ["--cursor-models", "--cli-default-model"];
    with_fixture_args("set-model-grok-high", &args, |fixture| {
        let (before, mut generation) = fixture.acquire_live("auto", Cursor);
        let model = model_config_message(&mapped);
        fixture.apply_ok(model, &mut generation);
        assert_eq!(fixture.child_id(), Some(before));
        fixture.pump();
        let attach = fixture.attach(catalog_id);
        assert_eq!(attach.snapshot.model, mapped);
        assert_ne!(attach.snapshot.model, "composer-2.5[fast=true]");
    });
}

#[test]
fn apply_client_message_set_config_option_refusal_keeps_child_alive() {
    let args = ["--refuse-in-band-once", "--cursor-models"];
    with_fixture_args("set-model-respawn", &args, |fixture| {
        let (before, mut generation) = fixture.acquire_live("auto", Cursor);
        let generation_before = generation;
        let model = model_config_message("composer-2.5");
        assert!(fixture.apply(model, &mut generation, None).is_err());
        assert_eq!(fixture.child_id(), Some(before));
        assert_eq!(generation, generation_before);
    });
}

#[test]
fn attach_snapshot_reports_applied_model_not_desired_pin_issue_952() {
    let args = ["--model-refuse"];
    with_fixture_args("snapshot-applied", &args, |fixture| {
        fixture.acquire("composer-2.5", Cursor);
        let model = fixture.attach("composer-2.5").snapshot.model;
        assert_eq!(model, "harness-default");
        assert_ne!(model, "composer-2.5");
        let events = fixture.events();
        assert!(events.iter().any(|event| matches!(
            event,
            SessionServerEvent::Error { message }
                if message.contains("session model") && message.contains("composer-2.5")
        )));
    });
}

#[test]
fn apply_client_message_set_config_option_respawns_dead_child_issue_989() {
    let grok = cursor_catalog_to_acp_in_band_token("cursor-grok-4.6-high");
    let cursor_args = [
        "--exclusive-session-new",
        "--cursor-models",
        "--cli-default-model",
    ];
    let codex_args = ["--exclusive-session-new"];
    let cases = [
        ("web/respawn-989", Cursor, &cursor_args[..], grok),
        (
            "web/codex-respawn-989",
            Codex,
            &codex_args[..],
            "composer-2.5".to_string(),
        ),
    ];
    for (handle, agent, args, model) in cases {
        with_fixture_args(handle, args, |fixture| {
            let lock = fixture.dir.join(".fake-acp-exclusive-lock");
            let _ = std::fs::remove_file(lock);
            let (before, mut generation) = fixture.acquire_live("auto", agent);
            fixture.directory.kill_host_for_test(&fixture.handle);
            let config = model_config_message(&model);
            fixture.apply_ok(config, &mut generation);
            assert_ne!(fixture.child_id(), Some(before));
            assert!(fixture.directory.inner().has_live_entry(&fixture.handle));
        });
    }
}

#[test]
fn swap_resets_context_only_for_cross_harness() {
    use super::model_change::swap_resets_harness_context;

    assert!(!swap_resets_harness_context(Cursor, "cursor"));
    assert!(!swap_resets_harness_context(Codex, "codex"));
    assert!(swap_resets_harness_context(Cursor, "claude"));
    assert!(swap_resets_harness_context(Codex, "pi"));
}

#[test]
fn product_flow_create_live_switch_keeps_child_session_and_transcript() {
    let nonce = format!("nonce-prove-task-model-mvp-{}", std::process::id());
    let create_pin = "grok-4.6|effort=medium|fast=false";
    let args = ["--cursor-parameterized-models"];
    with_fixture_args("product-flow", &args, |fixture| {
        let (child, mut generation) = fixture.acquire_live(create_pin, Cursor);
        let session = session_acp_id(&fixture.dir, &fixture.handle);
        let created = fixture.attach(create_pin).snapshot;
        assert_advertised_pin(&created, "grok-4.6", "medium", false);
        fixture.apply_ok(prompt_message(&nonce, "prompt-nonce"), &mut generation);
        fixture.pump();
        let events = fixture.events();
        assert!(events_contain_text(&events, &nonce), "missing: {events:?}");
        let (persisted, persist) = recording_persist();
        let effort = config_message("effort", select("low"));
        fixture.apply_persist(effort, &mut generation, Arc::clone(&persist));
        let fast = config_message("fast", SessionConfigValue::Boolean(true));
        fixture.apply_persist(fast, &mut generation, Arc::clone(&persist));
        let model = model_config_message("gpt-5.6-sol");
        fixture.apply_persist(model, &mut generation, persist);
        assert_eq!(fixture.child_id(), Some(child));
        assert_eq!(session_acp_id(&fixture.dir, &fixture.handle), session);
        let pin = "gpt-5.6-sol|effort=low|fast=true";
        assert_eq!(recorded(&persisted).as_deref(), Some(pin));
        let live = fixture.attach(pin).snapshot;
        assert_advertised_pin(&live, "gpt-5.6-sol", "low", true);
        assert!(events_contain_text(&fixture.events(), &nonce));
    });
}

#[test]
fn product_flow_reload_and_cross_harness_keep_pin_and_transcript() {
    let nonce = format!("nonce-reload-task-model-mvp-{}", std::process::id());
    let pin = "gpt-5.6-sol|effort=low|fast=true";
    let args = ["--cursor-parameterized-models"];
    with_fixture_args("product-flow-reload", &args, |fixture| {
        let (child, mut generation) = fixture.acquire_live(pin, Cursor);
        fixture.apply_ok(prompt_message(&nonce, "prompt-nonce"), &mut generation);
        fixture.pump();
        assert!(events_contain_text(&fixture.events(), &nonce));
        fixture.directory.kill_host_for_test(&fixture.handle);
        fixture.acquire(pin, Cursor);
        let restarted = fixture.attach(pin).snapshot;
        assert_advertised_pin(&restarted, "gpt-5.6-sol", "low", true);
        assert!(events_contain_text(&fixture.events(), &nonce));
        fixture.reset_harness(Claude);
        fixture.pump();
        let swapped = fixture.events();
        assert!(events_contain_text(&swapped, &nonce));
        let notice = "Client switched harness. Context reset.";
        assert!(events_contain_text(&swapped, notice));
        assert_ne!(fixture.child_id(), Some(child));
        let mut generation = fixture.directory.generation(&fixture.handle);
        let after = format!("{nonce}-after-swap");
        fixture.apply_ok(prompt_message(&after, "prompt-after-swap"), &mut generation);
        fixture.pump();
        assert!(events_contain_text(&fixture.events(), &after));
    });
}

#[test]
fn apply_client_message_clear_resets_context_and_keeps_transcript() {
    with_fixture("clear-context", |fixture| {
        let (child, mut generation) = fixture.acquire_live("auto", Cursor);
        let generation_before = generation;
        let nonce = "before-clear-nonce";
        fixture.apply_ok(prompt_message(nonce, "prompt-before"), &mut generation);
        fixture.pump();
        fixture.apply_ok(SessionClientMessage::Clear, &mut generation);
        fixture.pump();
        let events = fixture.events();
        assert!(events_contain_text(&events, nonce));
        assert!(events_contain_text(&events, "Context cleared."));
        assert!(!events.iter().any(|event| matches!(
            event,
            SessionServerEvent::Message { role, text, ..  }
                if role == "user" && text == "/clear"
        )));
        assert_ne!(fixture.child_id(), Some(child));
        assert!(generation > generation_before);
        let after = format!("{nonce}-after-clear");
        fixture.apply_ok(prompt_message(&after, "prompt-after"), &mut generation);
        fixture.pump();
        assert!(events_contain_text(&fixture.events(), &after));
    });
}

#[test]
fn detached_attach_snapshot_serves_stored_transcript_while_restore_pending_issue_1356() {
    let handle = "web/early-snapshot-1356";
    let seed = SessionFixture::new(handle);
    with_test_acp_program(&fake_acp_fixture(), || {
        seed.acquire("auto", Cursor);
        let seeded = SessionServerEvent::Message {
            role: "user".into(),
            text: "seed".into(),
            content_blocks: Vec::new(),
            item_id: "seed-user".into(),
            message_id: None,
            at_ms: None,
        };
        seed.directory.record(handle, seeded);
        seed.directory.kill_host_for_test(handle);
        let args = ["--resume", "--resume-delay=250", "--load-delay=250"];
        with_test_acp_extra_args(&args, || {
            let fixture = SessionFixture::reusing_dir(seed.dir.clone(), handle);
            let inner = Arc::clone(fixture.directory.inner());
            let runtime = fixture.directory.runtime_handle();
            let worktree = fixture.dir.clone();
            let restore = runtime
                .spawn(async move { inner.acquire_typed(handle, &worktree, "auto", Cursor).await });
            let started = Instant::now();
            let inner = fixture.directory.inner();
            let attached = inner.detached_attach_snapshot(handle, "auto".into(), None);
            assert!(started.elapsed() < Duration::from_millis(300));
            assert!(!restore.is_finished(), "restore must still be pending");
            let transcript = attached
                .snapshot
                .transcript
                .expect("inline transcript tail");
            assert!(attached.snapshot.reset);
            assert!(transcript.iter().any(|envelope| matches!(
                &envelope.payload,
                SessionServerEvent::Message { text, ..  } if text == "seed"
            )));
            let restored = runtime.block_on(restore).expect("restore task");
            restored.expect("delayed restore must succeed");
            let holders = fixture.directory.eviction_snapshot(handle).unwrap().holders;
            assert_eq!(holders, 1);
            fixture.directory.release(handle);
            let released = fixture.directory.eviction_snapshot(handle).unwrap().holders;
            assert_eq!(released, 0);
        });
    });
}

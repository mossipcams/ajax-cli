use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ajax_core::models::AgentClient;
use ajax_core::registry::SqliteRegistryStore;
use serde_json::{json, Value};

use super::process_identity::start_token;
use super::task_session_adopt::{adoptable_handles, REFUSED_ATTACH_FOR_TEST};
use super::test_support::{fake_acp_fixture, pump_until, BlockingSessionDirectory};
use super::{run_headless_dispatch, HeadlessTarget, SessionServerEvent};
use crate::adapters::session_shim::shim_paths;
use crate::adapters::session_shim::spawn::{probe_live, spawn_test_shim};
use crate::adapters::web_session_acp::with_test_acp_program;
use crate::adapters::web_session_store::prompt_ledger::{self, PromptLedger, PromptPhase};
use crate::adapters::web_session_store::{self, record_child_identity};

const SCRATCH_ROOT: &str = "../../target/web-adopt-directory-tests";
const INTERRUPTED_NOTE: &str = "was interrupted by host restart";
const WAIT: Duration = Duration::from_secs(5);

fn wait_until(mut ready: impl FnMut() -> bool, message: &str) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "{message}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn with_fake_acp<T>(run: impl FnOnce() -> T) -> T {
    with_test_acp_program(&fake_acp_fixture(), run)
}

fn count_events(
    directory: &BlockingSessionDirectory,
    handle: &str,
    matches: impl Fn(&SessionServerEvent) -> bool,
) -> usize {
    let (events, _) = directory.read_from(handle, 0);
    events.iter().filter(|event| matches(event)).count()
}

fn message(role: &str, text: &str, item_id: &str) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: role.to_string(),
        text: text.to_string(),
        content_blocks: Vec::new(),
        item_id: item_id.to_string(),
        message_id: None,
        at_ms: None,
    }
}

fn is_text(event: &SessionServerEvent, role: &str, expected: &str) -> bool {
    matches!(
        event,
        SessionServerEvent::Message { role: actual, text, ..  }
            if actual == role && text == expected
    )
}

fn chunk_line() -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "sess-1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "hello" }
            }
        }
    })
}

fn stop_line() -> Value {
    json!({ "jsonrpc": "2.0", "id": 0, "result": { "stopReason": "end_turn" } })
}

fn refuse_attach(worktree: &Path) {
    REFUSED_ATTACH_FOR_TEST
        .lock()
        .expect("refusal list lock")
        .push(worktree.to_string_lossy().into_owned());
}

fn accept_attach(worktree: &Path) {
    let key = worktree.to_string_lossy();
    REFUSED_ATTACH_FOR_TEST
        .lock()
        .expect("refusal list lock")
        .retain(|refused| refused != &key);
}

struct LiveShim {
    state_dir: PathBuf,
    worktree: String,
    serve: Option<JoinHandle<io::Result<i32>>>,
}

impl LiveShim {
    fn start(state_dir: &Path, worktree: &str) -> Self {
        let serve = spawn_test_shim(state_dir, worktree);
        wait_until(
            || probe_live(state_dir, Path::new(worktree)),
            "shim never listened",
        );
        Self {
            state_dir: state_dir.to_path_buf(),
            worktree: worktree.to_owned(),
            serve: Some(serve),
        }
    }

    fn log_len(&self) -> u64 {
        std::fs::metadata(shim_paths(&self.state_dir, &self.worktree).log)
            .map_or(0, |metadata| metadata.len())
    }

    fn seed_outbound(&self, lines: &[Value]) {
        let socket = shim_paths(&self.state_dir, &self.worktree).socket;
        let mut stream = UnixStream::connect(socket).expect("connect writer");
        stream.write_all(b"REPLAY 0\n").expect("write hello");
        let mut expected = 0;
        for line in lines {
            let text = format!("{line}\n");
            expected += text.len() as u64;
            stream.write_all(text.as_bytes()).expect("write line");
        }
        drop(stream);
        wait_until(|| self.log_len() >= expected, "harness output never logged");
    }
}

impl Drop for LiveShim {
    fn drop(&mut self) {
        let Some(serve) = self.serve.take() else {
            return;
        };
        let socket = shim_paths(&self.state_dir, &self.worktree).socket;
        if let Ok(mut stream) = UnixStream::connect(socket) {
            let _ = stream.set_read_timeout(Some(WAIT));
            if stream.write_all(b"REPLAY 0\nSHUTDOWN\n").is_ok() {
                let _ = stream.read_to_end(&mut Vec::new());
            }
        }
        let _ = serve.join();
    }
}

struct SleepChild {
    child: Child,
}

impl SleepChild {
    fn spawn() -> Self {
        let child = Command::new("sleep")
            .arg("60")
            .stdin(Stdio::null())
            .spawn()
            .expect("spawn sleep helper");
        Self { child }
    }

    fn pid(&self) -> i64 {
        i64::from(self.child.id())
    }
}

impl Drop for SleepChild {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Scratch {
    dir: PathBuf,
    worktree: PathBuf,
    store: SqliteRegistryStore,
    handle: String,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn scratch(label: &str) -> Scratch {
    let dir = PathBuf::from(SCRATCH_ROOT).join(format!("{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let worktree = std::env::current_dir().expect("cwd").join(&dir);
    let store = SqliteRegistryStore::new(dir.join("ajax.db"));
    let mut task = crate::test_support::fix_login_task();
    task.worktree_path = worktree.clone();
    let handle = task.qualified_handle();
    let registry = crate::test_support::context_with_tasks(&["web"], vec![task]).registry;
    store.save(&registry).expect("seed registry");
    Scratch {
        dir,
        worktree,
        store,
        handle,
    }
}

impl Scratch {
    fn persist_dispatching(&self) {
        self.persist_ledger(false);
    }

    fn persist_ledger(&self, with_queued_p2: bool) {
        let mut ledger = PromptLedger::default();
        ledger.upsert_queued(
            "p1".to_owned(),
            "transcript p1".to_owned(),
            "prompt p1".to_owned(),
            Vec::new(),
        );
        assert!(ledger.mark_dispatching("p1"));
        ledger.record_dispatch_marks("p1", Some(0), 1);
        if with_queued_p2 {
            ledger.upsert_queued(
                "p2".to_owned(),
                "queued p2".to_owned(),
                "prompt p2".to_owned(),
                Vec::new(),
            );
        }
        prompt_ledger::try_persist(&self.store, &self.dir, &self.handle, &ledger)
            .expect("persist ledger");
    }

    fn transcript(&self) -> Vec<SessionServerEvent> {
        web_session_store::try_load::<SessionServerEvent>(
            &self.store,
            &self.dir,
            &self.handle,
            "codex",
        )
        .expect("load transcript")
        .events
    }

    fn transcript_count(&self, matches: impl Fn(&SessionServerEvent) -> bool) -> usize {
        self.transcript()
            .iter()
            .filter(|event| matches(event))
            .count()
    }

    fn interruption_notes(&self) -> usize {
        let session =
            web_session_store::try_load::<Value>(&self.store, &self.dir, &self.handle, "cursor")
                .expect("load transcript");
        session
            .events
            .iter()
            .filter(|event| event.to_string().contains(INTERRUPTED_NOTE))
            .count()
    }
}

struct Live {
    directory: BlockingSessionDirectory,
    shim: Option<LiveShim>,
    child: Option<SleepChild>,
    scratch: Scratch,
}

impl std::ops::Deref for Live {
    type Target = Scratch;

    fn deref(&self) -> &Scratch {
        &self.scratch
    }
}

impl Live {
    fn new(label: &str) -> Self {
        let scratch = scratch(label);
        let worktree = scratch.worktree.to_str().expect("utf-8 path");
        let shim = LiveShim::start(&scratch.dir, worktree);
        let directory = BlockingSessionDirectory::new(scratch.dir.clone());
        Self {
            directory,
            shim: Some(shim),
            child: None,
            scratch,
        }
    }

    fn with_child(mut self) -> Self {
        self.child = Some(SleepChild::spawn());
        self
    }

    fn child_pid(&self) -> i64 {
        self.child.as_ref().expect("sleep helper").pid()
    }

    fn drop_child(&mut self) {
        self.child = None;
    }

    fn shim(&self) -> &LiveShim {
        self.shim.as_ref().expect("live shim")
    }

    fn stop_shim(&mut self) {
        self.shim = None;
    }

    fn shim_listening(&self) -> bool {
        probe_live(&self.dir, &self.worktree)
    }

    fn acquire(&self, agent: AgentClient) -> Result<(), String> {
        self.directory
            .acquire(&self.handle, &self.worktree, "auto", agent)
    }

    fn append(&self, events: &[SessionServerEvent]) {
        web_session_store::try_append_events(&self.store, &self.dir, &self.handle, "codex", events)
            .expect("commit event after cursor");
    }

    fn seed_session(&self) {
        self.seed_events("sess-1");
    }

    fn seed_turn(&self) {
        self.seed_events("fake-sess-1");
        std::fs::write(
            self.worktree.join(".fake-acp-sessions"),
            r#"["fake-sess-1"]"#,
        )
        .expect("fixture knows the stored session");
        self.persist_dispatching();
    }

    fn seed_events(&self, session_id: &str) {
        for (text, item_id) in [("seed", "seed-agent"), ("hello", "chunk-after-cursor")] {
            self.append(&[message("agent", text, item_id)]);
        }
        web_session_store::try_save_meta(
            &self.store,
            &self.dir,
            &self.handle,
            "codex",
            Some(session_id),
            "auto",
        )
        .expect("save session");
        let pid = self.child_pid();
        record_child_identity(
            &self.store,
            &self.dir,
            &self.handle,
            "codex",
            start_token(pid).map(|token| (pid, token)),
            "foreign-boot",
        )
        .expect("record shim identity");
    }

    fn pump_until_turn_end(&self) {
        pump_until(&self.directory, &self.handle, WAIT, |events| {
            events
                .iter()
                .any(|event| matches!(event, SessionServerEvent::TurnEnd { .. }))
        });
    }

    fn pump_until_phase(&self, id: &str, phase: PromptPhase) {
        pump_until(&self.directory, &self.handle, WAIT, |_| {
            self.phase(id) == Some(phase)
        });
    }

    fn phase(&self, id: &str) -> Option<PromptPhase> {
        prompt_ledger::try_load(&self.store, &self.dir, &self.handle)
            .expect("load ledger")
            .entry(id)
            .map(|entry| entry.phase)
    }

    fn session_new_count(&self) -> usize {
        std::fs::read_to_string(self.worktree.join(".fake-acp-session-new-count"))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0)
    }

    fn agent_text_count(&self, needle: &str) -> usize {
        count_events(
            &self.directory,
            &self.handle,
            |event| matches!(event, SessionServerEvent::Message { text, ..  } if text == needle),
        )
    }

    fn event_text_count(&self, needle: &str) -> usize {
        count_events(&self.directory, &self.handle, |event| {
            format!("{event:?}").contains(needle)
        })
    }

    fn child_id(&self) -> Option<u32> {
        self.directory.child_id(&self.handle)
    }
}

#[test]
fn live_shim_is_adopted_not_interrupted() {
    let live = Live::new("adopt-ok").with_child();
    live.seed_session();
    live.persist_dispatching();
    live.shim().seed_outbound(&[chunk_line(), stop_line()]);
    let log_before = live.shim().log_len();

    with_fake_acp(|| live.acquire(AgentClient::Codex)).expect("acquire adopts the live shim");
    live.pump_until_turn_end();

    assert_eq!(live.session_new_count(), 0, "adoption must not spawn");
    assert_eq!(
        live.shim().log_len(),
        log_before,
        "adoption must not write a prompt"
    );
    assert_eq!(live.agent_text_count("hello"), 1);
    assert_eq!(live.agent_text_count("seed"), 1);
    assert_eq!(live.phase("p1"), Some(PromptPhase::Completed));
}

#[test]
fn adoption_failure_interrupts_like_today() {
    let live = Live::new("adopt-fail");
    live.persist_dispatching();

    with_fake_acp(|| live.acquire(AgentClient::Cursor))
        .expect("acquire falls back to the normal spawn path");

    wait_until(|| !live.shim_listening(), "shim was not told to shut down");
    assert_eq!(live.phase("p1"), Some(PromptPhase::Interrupted));
    assert_eq!(live.interruption_notes(), 1);
    assert_eq!(live.session_new_count(), 1, "normal spawn continued");
}

#[test]
fn queued_prompt_user_message_survives_adoption_rollback() {
    let live = Live::new("adopt-queued").with_child();
    live.seed_session();
    live.append(&[
        message("user", "queued p2", "u:p2"),
        SessionServerEvent::PromptAccepted {
            client_message_id: "p2".to_owned(),
        },
    ]);
    live.persist_ledger(true);
    live.shim().seed_outbound(&[chunk_line(), stop_line()]);

    with_fake_acp(|| live.acquire(AgentClient::Codex)).expect("acquire adopts the live shim");
    assert_eq!(
        live.transcript_count(|event| is_text(event, "user", "queued p2")),
        1,
        "rollback must keep the queued prompt's user message"
    );
    live.pump_until_turn_end();

    assert_eq!(
        live.transcript_count(|event| is_text(event, "user", "queued p2")),
        1,
        "dispatching the queued prompt must not duplicate its user message"
    );
    assert_eq!(
        live.transcript_count(|event| matches!(
            event,
            SessionServerEvent::PromptAccepted { client_message_id } if client_message_id == "p2"
        )),
        1
    );
}

#[test]
fn permission_decision_after_cursor_survives_adoption_rollback() {
    let live = Live::new("adopt-permission").with_child();
    live.seed_session();
    live.append(&[SessionServerEvent::PermissionResolved {
        request_id: "perm-1".to_owned(),
        approved: true,
    }]);
    live.persist_dispatching();
    live.shim().seed_outbound(&[chunk_line(), stop_line()]);

    with_fake_acp(|| live.acquire(AgentClient::Codex)).expect("acquire adopts the live shim");
    live.pump_until_turn_end();

    assert_eq!(
        live.transcript_count(|event| matches!(
            event,
            SessionServerEvent::PermissionResolved { request_id, approved: true }
                if request_id == "perm-1"
        )),
        1,
        "rollback must keep the user's permission decision"
    );
}

#[test]
fn kept_permission_resolution_leaves_no_pending_permission_after_adoption() {
    let live = Live::new("adopt-perm-pending").with_child();
    live.seed_session();
    live.append(&[
        SessionServerEvent::PermissionRequest {
            request_id: "perm-1".to_owned(),
            title: Some("Run?".to_owned()),
            detail: None,
        },
        SessionServerEvent::PermissionResolved {
            request_id: "perm-1".to_owned(),
            approved: true,
        },
    ]);
    live.persist_dispatching();
    live.shim().seed_outbound(&[chunk_line(), stop_line()]);

    with_fake_acp(|| live.acquire(AgentClient::Codex)).expect("acquire adopts the live shim");
    live.pump_until_turn_end();

    assert_eq!(
        live.transcript_count(|event| matches!(
            event,
            SessionServerEvent::PermissionResolved { request_id, .. } if request_id == "perm-1"
        )),
        1,
        "rollback must keep the user's permission decision"
    );
    assert_eq!(
        live.transcript_count(|event| matches!(
            event,
            SessionServerEvent::PermissionRequest { .. }
        )),
        0,
        "the request after the cursor must not survive the rollback"
    );
    let attach = live
        .directory
        .runtime_handle()
        .block_on(
            live.directory
                .inner()
                .attach_snapshot(&live.handle, "auto".to_string(), None),
        );
    assert!(
        attach.snapshot.pending_permission.is_none(),
        "a resolved request must not be reported as pending"
    );
}

#[test]
fn adoption_failure_after_attach_leaves_transcript_untouched() {
    let live = Live::new("adopt-after-attach").with_child();
    live.seed_session();
    live.persist_dispatching();
    let before = live.transcript();

    web_session_store::set_force_child_identity_write_fail(true);
    with_fake_acp(|| live.acquire(AgentClient::Codex))
        .expect_err("cold spawn also cannot record its child identity");
    web_session_store::set_force_child_identity_write_fail(false);

    assert_eq!(live.phase("p1"), Some(PromptPhase::Interrupted));
    let after = live.transcript();
    assert!(
        before.iter().all(|event| after.contains(event)),
        "a failed adoption must not roll back the transcript; before={before:?} after={after:?}"
    );
    assert_eq!(
        live.transcript_count(|event| is_text(event, "agent", "hello")),
        1,
        "the event after the cursor must survive"
    );
}

#[test]
fn adopted_turn_end_shuts_shim_then_next_acquire_resumes() {
    let mut live = Live::new("adopt-release").with_child();
    live.seed_turn();
    live.shim().seed_outbound(&[chunk_line(), stop_line()]);

    with_fake_acp(|| live.acquire(AgentClient::Codex)).expect("acquire adopts the live shim");
    live.pump_until_turn_end();

    assert_eq!(
        live.child_id(),
        None,
        "the adopted slot must be empty once its turn ends"
    );
    wait_until(|| !live.shim_listening(), "shim never received SHUTDOWN");
    live.drop_child();
    for needle in ["interrupted", "ACP process exited", "Model context reset"] {
        assert_eq!(
            live.event_text_count(needle),
            0,
            "release must not write a `{needle}` note"
        );
    }

    let spawned_before = live.session_new_count();
    with_fake_acp(|| live.acquire(AgentClient::Codex))
        .expect("next acquire resumes the stored session");
    assert_eq!(
        live.session_new_count(),
        spawned_before,
        "the next prompt must resume, not start a new session"
    );
    assert!(live.child_id().is_some());
}

#[test]
fn adopted_eof_mid_turn_interrupts() {
    let mut live = Live::new("adopt-eof").with_child();
    live.seed_turn();
    live.shim().seed_outbound(&[chunk_line()]);

    with_fake_acp(|| live.acquire(AgentClient::Codex)).expect("acquire adopts the live shim");
    live.stop_shim();
    live.pump_until_phase("p1", PromptPhase::Interrupted);

    assert_eq!(
        live.event_text_count("was interrupted because the ACP process exited"),
        1
    );
}

#[test]
fn adoption_attach_failure_keeps_transcript() {
    let mut live = Live::new("adopt-attach-refused").with_child();
    live.seed_turn();
    live.drop_child();
    refuse_attach(&live.worktree);

    with_fake_acp(|| live.acquire(AgentClient::Codex))
        .expect("acquire falls back to the normal resume path");
    accept_attach(&live.worktree);

    assert_eq!(live.phase("p1"), Some(PromptPhase::Interrupted));
    assert_eq!(live.event_text_count(INTERRUPTED_NOTE), 1);
    assert_eq!(
        live.event_text_count("hello"),
        1,
        "events committed after the cursor must survive a failed attach"
    );
}

#[test]
fn adoptable_handles_lists_only_live_dispatching_handles() {
    let mut live = Live::new("adoptable-handles");
    let mut queued_only = PromptLedger::default();
    queued_only.upsert_queued(
        "p1".to_owned(),
        "transcript p1".to_owned(),
        "prompt p1".to_owned(),
        Vec::new(),
    );
    prompt_ledger::try_persist(&live.store, &live.dir, &live.handle, &queued_only)
        .expect("persist queued ledger");
    assert!(
        adoptable_handles(&live.store, &live.dir).is_empty(),
        "a queued prompt has no dispatch offsets to adopt from"
    );

    live.persist_dispatching();
    assert_eq!(
        adoptable_handles(&live.store, &live.dir),
        vec![live.handle.clone()]
    );

    live.stop_shim();
    assert!(
        adoptable_handles(&live.store, &live.dir).is_empty(),
        "a shim that stopped listening is not adoptable"
    );
}

#[test]
fn startup_dispatch_finishes_adopted_turn_without_a_browser() {
    let live = Live::new("adopt-startup").with_child();
    live.seed_turn();
    live.shim().seed_outbound(&[chunk_line(), stop_line()]);

    let targets = adoptable_handles(&live.store, &live.dir)
        .iter()
        .map(|handle| HeadlessTarget {
            handle: handle.clone(),
            worktree_path: live.worktree.clone(),
            model: "auto".to_owned(),
            agent: AgentClient::Codex,
        })
        .collect();
    let results = with_fake_acp(|| {
        live.directory
            .runtime_handle()
            .block_on(run_headless_dispatch(live.directory.inner(), targets, WAIT))
    });

    assert_eq!(results.len(), 1);
    assert!(results[0].1.is_ok(), "startup dispatch failed: {results:?}");
    assert_eq!(live.phase("p1"), Some(PromptPhase::Completed));
    assert_eq!(live.agent_text_count("hello"), 1);
    assert_eq!(
        live.session_new_count(),
        0,
        "startup adoption must not spawn"
    );

    live.directory.drop_session(&live.handle);
}

#[test]
fn adopted_turn_with_queued_prompt_dispatches_after_release() {
    let live = Live::new("adopt-queued").with_child();
    live.seed_turn();
    live.shim().seed_outbound(&[chunk_line(), stop_line()]);

    with_fake_acp(|| {
        live.acquire(AgentClient::Codex)
            .expect("acquire adopts the live shim");
        live.directory
            .submit_prompt_with_id(&live.handle, "p2".to_owned(), "queued prompt".to_owned())
            .expect("queue a prompt behind the adopted turn");
        let spawned_before = live.session_new_count();
        live.pump_until_phase("p2", PromptPhase::Completed);
        assert_eq!(
            live.session_new_count(),
            spawned_before,
            "the queued prompt must resume the stored session, not start a new one"
        );
        assert!(live.child_id().is_some());
    });
    assert_eq!(live.phase("p1"), Some(PromptPhase::Completed));

    live.directory.drop_session(&live.handle);
}

#[test]
fn adopted_turn_end_then_submit_resumes_attached_session() {
    let live = Live::new("adopt-attached-submit").with_child();
    live.seed_turn();
    live.shim().seed_outbound(&[chunk_line(), stop_line()]);

    with_fake_acp(|| {
        live.acquire(AgentClient::Codex)
            .expect("acquire adopts the live shim");
        live.pump_until_turn_end();
        let spawned_before = live.session_new_count();
        live.directory
            .submit_prompt_with_id(&live.handle, "p2".to_owned(), "next prompt".to_owned())
            .expect("an attached holder submits after its adopted turn ended");
        live.pump_until_phase("p2", PromptPhase::Completed);
        assert_eq!(live.session_new_count(), spawned_before);
        assert!(live.child_id().is_some());
    });
}

#[test]
fn second_viewer_after_adopted_agent_release_is_counted_1912() {
    let live = Live::new("adopt-second-viewer").with_child();
    live.seed_turn();
    live.shim().seed_outbound(&[chunk_line(), stop_line()]);
    let holders = || {
        live.directory
            .eviction_snapshot(&live.handle)
            .unwrap()
            .holders
    };

    with_fake_acp(|| live.acquire(AgentClient::Codex)).expect("first viewer adopts the agent");
    live.pump_until_turn_end();
    assert_eq!(live.child_id(), None);
    assert_eq!(holders(), 1);

    with_fake_acp(|| live.acquire(AgentClient::Codex)).expect("second viewer attaches");
    assert_eq!(holders(), 2);

    live.directory.release(&live.handle);
    assert_eq!(holders(), 1, "one viewer is still attached");
}

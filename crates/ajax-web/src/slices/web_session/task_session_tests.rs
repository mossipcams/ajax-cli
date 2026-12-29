use super::test_support::{
    agent_pong_count, fake_acp_fixture, has_message, note, pump_until, scratch_dir,
    BlockingSessionDirectory,
};
use super::{SessionServerEvent, MAX_QUEUED_PROMPTS};
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use crate::adapters::web_session_store::{
    self,
    prompt_ledger::{self, PromptLedger, PromptPhase as Phase},
};
use ajax_core::models::AgentClient;
use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

struct Session {
    dir: PathBuf,
    handle: String,
    directory: BlockingSessionDirectory,
}

impl Session {
    fn new(label: &str) -> Self {
        let dir = scratch_dir(label);
        Self {
            handle: format!("web/{label}"),
            directory: BlockingSessionDirectory::new(dir.clone()),
            dir,
        }
    }

    fn with_acp(label: &str, extra_args: &[&str], body: impl FnOnce(&Session)) {
        let session = Self::new(label);
        with_test_acp_program(&fake_acp_fixture(), || {
            with_test_acp_extra_args(extra_args, || body(&session))
        });
    }

    fn acquire(&self) {
        self.directory
            .acquire(&self.handle, &self.dir, "auto", AgentClient::Cursor)
            .expect("acquire");
    }

    fn start(&self, text: &str) {
        self.acquire();
        self.submit(text);
    }

    fn submit(&self, text: &str) {
        self.directory
            .submit_prompt(&self.handle, text.to_string())
            .expect("submit");
    }

    fn submit_with_id(&self, client_message_id: &str, text: &str) {
        self.try_submit_with_id(client_message_id, text)
            .expect("submit");
    }

    fn try_submit_with_id(&self, client_message_id: &str, text: &str) -> Result<(), String> {
        self.directory.submit_prompt_with_id(
            &self.handle,
            client_message_id.to_string(),
            text.to_string(),
        )
    }

    fn cancel(&self, keep_queue: bool) {
        self.directory
            .cancel(&self.handle, keep_queue)
            .expect("cancel");
    }

    fn read(&self) -> Vec<SessionServerEvent> {
        self.directory.read_from(&self.handle, 0).0
    }

    fn pump<F>(&self, done: F)
    where
        F: FnMut(&[SessionServerEvent]) -> bool,
    {
        self.pump_until(Duration::from_secs(5), done);
    }

    fn pump_until<F>(&self, timeout: Duration, done: F)
    where
        F: FnMut(&[SessionServerEvent]) -> bool,
    {
        pump_until(&self.directory, &self.handle, timeout, done);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn user_messages(events: &[SessionServerEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionServerEvent::Message { role, text, .. } if role == "user" => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn has_turn_end(events: &[SessionServerEvent]) -> bool {
    events
        .iter()
        .any(|event| matches!(event, SessionServerEvent::TurnEnd { .. }))
}

fn has_cancelled_turn_end(events: &[SessionServerEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            SessionServerEvent::TurnEnd {
                stop_reason: Some(reason)
            } if reason == "cancelled"
        )
    })
}

fn acquired_directory(dir: &Path, handle: &str) -> BlockingSessionDirectory {
    let directory = BlockingSessionDirectory::new(dir.to_path_buf());
    directory
        .acquire(handle, dir, "auto", AgentClient::Cursor)
        .expect("acquire");
    directory
}

fn ledger_with(client_message_id: &str, text: &str) -> PromptLedger {
    let mut ledger = PromptLedger::default();
    ledger.upsert_queued(
        client_message_id.to_string(),
        text.to_string(),
        text.to_string(),
        Vec::new(),
    );
    ledger
}

fn has_permission_request(events: &[SessionServerEvent]) -> bool {
    events
        .iter()
        .any(|event| matches!(event, SessionServerEvent::PermissionRequest { .. }))
}

fn ledger_phase(session: &Session, client_message_id: &str) -> Option<Phase> {
    prompt_ledger::load(&session.dir, &session.handle)
        .ok()?
        .entry(client_message_id)
        .map(|entry| entry.phase)
}

fn assert_phase(session: &Session, client_message_id: &str, expected: Phase) {
    assert_eq!(ledger_phase(session, client_message_id), Some(expected));
}

#[test]
fn release_is_noop_when_handle_missing() {
    let session = Session::new("release");
    session.directory.release(&session.handle);
    assert_eq!(
        session.directory.read_from(&session.handle, 0),
        (Vec::new(), 0)
    );
}

#[test]
fn reading_an_unknown_handle_loads_persisted_events_and_keeps_cursor_when_empty() {
    for (persist, cursor, expected_next) in [(true, 0, 1), (false, 7, 7)] {
        let session = Session::new("disk-read");
        let persisted = vec![note("persisted")];
        if persist {
            web_session_store::append_events(&session.dir, &session.handle, &persisted);
        }
        let (loaded, next) = session.directory.read_from(&session.handle, cursor);
        assert_eq!(loaded, if persist { persisted } else { Vec::new() });
        assert_eq!(next, expected_next);
    }
}

#[test]
fn submit_prompt_records_user_message_and_starts_when_idle() {
    Session::with_acp("submit-idle", &[], |session| {
        session.start("hello");
        session.pump(|events| has_message(events, "agent", "pong"));
        assert!(has_message(&session.read(), "user", "hello"));
    });
}

#[test]
fn prompt_submitted_while_busy_runs_after_active_prompt() {
    Session::with_acp("submit-queue", &["--hold-prompt"], |session| {
        session.acquire();
        session.submit("first");
        session.submit("second");
        session.cancel(true);
        session.pump(|events| {
            user_messages(events).len() >= 2 && has_message(events, "agent", "pong")
        });
        assert_eq!(user_messages(&session.read()), ["first", "second"]);
    });
}

#[test]
fn queued_prompts_continue_after_operator_disconnects() {
    Session::with_acp("background-pump", &[], |session| {
        session.acquire();
        session.submit("first");
        session.submit("second");
        session.directory.release(&session.handle);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut events = session.read();
        while agent_pong_count(&events) < 2 {
            assert!(
                Instant::now() < deadline,
                "queued prompt stalled: {events:?}"
            );
            thread::sleep(Duration::from_millis(20));
            events = session.read();
        }
    });
}

#[test]
fn submit_prompt_cap_rejects_without_dropping_acknowledged_queue() {
    Session::with_acp("submit-cap", &["--hold-prompt"], |session| {
        session.start("hold");
        for i in 0..MAX_QUEUED_PROMPTS {
            session.submit_with_id(&format!("queued-{i}"), &format!("q{i}"));
        }
        let overflow = session.try_submit_with_id("overflow", "overflow");
        assert_eq!(overflow, Err("prompt queue is full".to_string()));
        session.cancel(true);
        session.pump_until(Duration::from_secs(15), |events| {
            agent_pong_count(events) >= MAX_QUEUED_PROMPTS
        });
        let events = session.read();
        assert!(has_message(&events, "user", "q0"));
        assert_eq!(agent_pong_count(&events), MAX_QUEUED_PROMPTS);
    });
}

#[test]
fn cancel_can_discard_queued_prompts() {
    Session::with_acp("cancel-clear", &["--hold-prompt"], |session| {
        session.acquire();
        session.submit("first");
        session.submit("queued");
        session.cancel(false);
        session.submit("after");
        session.pump(|events| agent_pong_count(events) >= 1);
        assert_eq!(
            agent_pong_count(&session.read()),
            1,
            "queued prompt must not run after cancel cleared the queue"
        );
    });
}

#[test]
fn cancel_can_preserve_queued_prompts() {
    Session::with_acp("cancel-keep", &["--hold-prompt"], |session| {
        session.acquire();
        session.submit("first");
        session.submit("kept");
        session.cancel(true);
        session.pump(|events| has_message(events, "agent", "pong"));
        assert!(has_message(&session.read(), "user", "kept"));
    });
}

#[test]
fn duplicate_prompt_id_runs_once_from_transcript_and_ledger_state() {
    for (seed_ledger, retry_text) in [(false, "duplicate"), (true, "retry")] {
        Session::with_acp("ledger-dedupe", &[], |session| {
            session.acquire();
            session.submit_with_id("prompt-1", "first");
            session.pump(|events| agent_pong_count(events) == 1);
            if seed_ledger {
                let mut ledger = ledger_with("prompt-1", "first");
                ledger.mark_completed("prompt-1");
                prompt_ledger::persist(&session.dir, &session.handle, &ledger).expect("ledger");
            }
            session.submit_with_id("prompt-1", retry_text);
            session.pump_until(Duration::from_secs(2), |_| true);
            let events = session.read();
            assert_eq!(agent_pong_count(&events), 1);
            assert_eq!(user_messages(&events), ["first"]);
        });
    }
}

#[test]
fn answer_permission_records_resolved_when_acp_request_is_gone_issue_1018() {
    Session::with_acp("permission-stale-answer", &[], |session| {
        session.acquire();
        session.directory.record(
            &session.handle,
            SessionServerEvent::PermissionRequest {
                request_id: "p1".to_string(),
                title: Some("Run?".to_string()),
                detail: None,
            },
        );
        let rt = tokio::runtime::Runtime::new().unwrap();
        let inner = session.directory.inner();
        rt.block_on(inner.answer_permission(&session.handle, "p1", true, None))
            .expect("stale permission answer should succeed");
        let events = session.read();
        assert!(events.iter().any(|event| matches!(
            event,
            SessionServerEvent::PermissionResolved {
                request_id,
                approved: true,
            } if request_id == "p1"
        )));
        let attach = rt.block_on(inner.attach_snapshot(&session.handle, "auto".to_string(), None));
        assert!(attach.snapshot.pending_permission.is_none());
    });
}

#[test]
fn auto_approved_permission_never_surfaces_and_cancel_ends_held_turn() {
    for (extra_args, held) in [
        (&["--permission"][..], false),
        (&["--permission", "--permission-hold"][..], true),
    ] {
        Session::with_acp("permission-auto", extra_args, |session| {
            session.start("permission");
            if held {
                session
                    .pump(|events| has_message(events, "agent", "permission:selected:allow-once"));
                session.cancel(false);
                session.pump(has_cancelled_turn_end);
            } else {
                session.pump(has_turn_end);
            }
            let events = session.read();
            assert!(
                !has_permission_request(&events),
                "auto-approved permission must not surface: {events:?}"
            );
        });
    }
}

#[test]
fn recover_queued_prompts_after_session_recreation() {
    let dir = scratch_dir("ledger-recover-queued");
    let handle = "web/ledger-recover-queued";
    with_test_acp_program(&fake_acp_fixture(), || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            let directory = acquired_directory(&dir, handle);
            directory
                .submit_prompt_with_id(handle, "in-flight".to_string(), "hold".to_string())
                .expect("hold");
            directory
                .submit_prompt_with_id(handle, "queued-1".to_string(), "recovered".to_string())
                .expect("queue");
            directory.release(handle);
            drop(directory);
        });
        let ledger = prompt_ledger::load(&dir, handle).expect("load ledger");
        assert!(ledger.entry("queued-1").is_some());
        let directory = acquired_directory(&dir, handle);
        pump_until(&directory, handle, Duration::from_secs(10), |events| {
            agent_pong_count(events) >= 1 && has_message(events, "user", "recovered")
        });
        let (events, _) = directory.read_from(handle, 0);
        assert_eq!(agent_pong_count(&events), 1);
        let _ = std::fs::remove_dir_all(dir);
    });
}

#[test]
fn recover_dispatching_prompt_is_interrupted_without_retry() {
    let dir = scratch_dir("ledger-recover-dispatching");
    let handle = "web/ledger-recover-dispatching";
    let mut ledger = ledger_with("dispatching-1", "orphan");
    assert!(ledger.mark_dispatching("dispatching-1"));
    prompt_ledger::persist(&dir, handle, &ledger).expect("seed ledger");
    with_test_acp_program(&fake_acp_fixture(), || {
        let directory = acquired_directory(&dir, handle);
        let (events, _) = directory.read_from(handle, 0);
        assert!(events.iter().any(|event| matches!(
            event,
            SessionServerEvent::Error { message }
                if message.contains("dispatching-1") && message.contains("interrupted")
        )));
        assert_eq!(
            prompt_ledger::load(&dir, handle)
                .expect("load ledger")
                .entry("dispatching-1")
                .map(|entry| entry.phase),
            Some(Phase::Interrupted)
        );
        let _ = std::fs::remove_dir_all(dir);
    });
}

#[test]
fn thought_tool_and_no_agent_text_turns_complete_from_command_result() {
    for (extra_arg, prompt_id, text, thought_message) in [
        ("--thought-only", "thought", "think", Some("thinking-only")),
        ("--tool-only", "tools", "tools", None),
        ("--no-agent-text", "empty", "silent", None),
    ] {
        Session::with_acp("turn-completes", &[extra_arg], |session| {
            session.acquire();
            session.submit_with_id(prompt_id, text);
            session.pump(has_turn_end);
            if let Some(thought_message) = thought_message {
                assert!(has_message(&session.read(), "thought", thought_message));
            }
            assert_phase(session, prompt_id, Phase::Completed);
        });
    }
}

#[test]
fn terminal_prompt_rpc_error_marks_interrupted_and_blocks_retry() {
    Session::with_acp("prompt-fail", &["--prompt-fail"], |session| {
        session.acquire();
        session.submit_with_id("fail-1", "boom");
        session.pump(|events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    SessionServerEvent::Error { message } if message.contains("prompt failed")
                )
            })
        });
        assert_phase(session, "fail-1", Phase::Interrupted);
        let retry = session.try_submit_with_id("fail-1", "retry");
        assert!(retry.is_err());
        assert!(retry
            .unwrap_err()
            .contains("interrupted and was not executed"));
    });
}

#[test]
fn cancel_finalizes_active_prompt_once_and_advances_queue_in_order() {
    Session::with_acp("cancel-ledger-order", &["--hold-prompt"], |session| {
        session.acquire();
        session.submit_with_id("active-1", "hold");
        session.submit_with_id("queued-1", "next");
        session.cancel(true);
        session
            .pump(|events| has_message(events, "user", "next") && has_cancelled_turn_end(events));
        assert_phase(session, "active-1", Phase::Completed);
        session.directory.pump(&session.handle);
        session.directory.pump(&session.handle);
        assert_eq!(
            ledger_phase(session, "active-1"),
            Some(Phase::Completed),
            "duplicate terminal transition must not rewrite ledger"
        );
    });
}

#[test]
fn hold_unsent_prompt_persists_before_acquire_and_dispatches_on_start() {
    Session::with_acp("unsent-hold", &[], |session| {
        session
            .directory
            .hold_unsent_prompt(&session.handle, "req-1", "hello", "agent failed")
            .expect("hold unsent prompt");
        assert_phase(session, "req-1", Phase::Queued);
        let events = session.read();
        assert!(has_message(&events, "user", "hello"));
        assert!(events.iter().any(|event| matches!(
            event,
            SessionServerEvent::Error { message }
                if message
                    == "The agent couldn't start: agent failed. Your message is saved and will be sent when it starts."
        )));
        session.acquire();
        session.pump(|events| has_message(events, "agent", "pong"));
        assert_eq!(agent_pong_count(&session.read()), 1);
    });
}

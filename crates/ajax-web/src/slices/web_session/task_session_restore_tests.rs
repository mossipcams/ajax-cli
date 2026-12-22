use super::test_support::{fake_acp_fixture, pump_until, scratch_dir, BlockingSessionDirectory};
use super::{SessionError, SessionServerEvent};
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use crate::adapters::web_session_store;
use ajax_core::models::AgentClient;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const CONTEXT_RESET_NOTE: &str =
    "Model context reset after restart. Prior turns are still visible here.";
const CONTEXT_CLEARED_NOTE: &str = "Context cleared.";

fn is_pong_or_turn_end(event: &SessionServerEvent) -> bool {
    match event {
        SessionServerEvent::TurnEnd { .. } => true,
        SessionServerEvent::Message { text, .. } => text == "pong",
        _ => false,
    }
}

fn session_new_count(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join(".fake-acp-session-new-count"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

fn stored_event_json(dir: &Path, handle: &str) -> Vec<String> {
    web_session_store::load::<SessionServerEvent>(dir, handle)
        .events
        .iter()
        .map(|event| serde_json::to_string(event).expect("serialize stored event"))
        .collect()
}

struct Harness {
    dir: PathBuf,
    handle: String,
    child: BlockingSessionDirectory,
}

impl Harness {
    fn open(dir: PathBuf, handle: String) -> Self {
        let child = BlockingSessionDirectory::new(dir.clone());
        Self { dir, handle, child }
    }

    fn with_session(label: &str, body: impl FnOnce(&Self)) {
        let session = Self::open(scratch_dir(label), format!("web/{label}"));
        let script = fake_acp_fixture();
        with_test_acp_program(&script, || body(&session));
        let _ = std::fs::remove_dir_all(&session.dir);
    }

    fn acquire(&self, model: &str) {
        self.child
            .acquire(&self.handle, &self.dir, model, AgentClient::Cursor)
            .expect("acquire");
    }

    fn restarted(&self) -> Self {
        Self::open(self.dir.clone(), self.handle.clone())
    }

    fn load_fail(&self) -> SessionError {
        with_test_acp_extra_args(&["--load-fail"], || {
            self.child
                .acquire_typed(&self.handle, &self.dir, "auto", AgentClient::Cursor)
                .expect_err("restore must fail")
        })
    }

    fn stored_id(&self) -> Option<String> {
        web_session_store::load::<SessionServerEvent>(&self.dir, &self.handle).acp_session_id
    }

    fn record(&self, role: &str, text: &str) {
        let event = SessionServerEvent::Message {
            role: role.to_string(),
            text: text.to_string(),
            content_blocks: Vec::new(),
            item_id: format!("{text}-{role}"),
            message_id: None,
            at_ms: None,
        };
        self.child.record(&self.handle, event);
    }

    fn start_fresh(&self) {
        self.child
            .start_fresh(&self.handle, &self.dir)
            .expect("start fresh");
    }

    fn holders(&self) -> usize {
        self.child.eviction_snapshot(&self.handle).unwrap().holders
    }

    fn messages_with(&self, needle: &str) -> usize {
        let (events, _) = self.child.read_from(&self.handle, 0);
        let mentions = |event: &&SessionServerEvent| match event {
            SessionServerEvent::Message { text, .. } => text.contains(needle),
            _ => false,
        };
        events.iter().filter(mentions).count()
    }
}

#[test]
fn g1_respawns_after_child_death_and_prompt_works() {
    Harness::with_session("g1-respawn", |session| {
        session.acquire("auto");
        let pid1 = session.child.child_id(&session.handle).expect("pid1");
        session.child.kill_host_for_test(&session.handle);

        session.acquire("auto");
        assert_ne!(pid1, session.child.child_id(&session.handle).expect("pid2"));
        session
            .child
            .submit_prompt(&session.handle, "hi".to_string())
            .expect("submit_prompt");
        pump_until(
            &session.child,
            &session.handle,
            Duration::from_secs(5),
            |events| events.iter().any(is_pong_or_turn_end),
        );
        assert!(session.child.generation(&session.handle) > 0);
    });
}

#[test]
fn g1_load_fail_fails_closed_and_keeps_stored_session_issue_1151() {
    Harness::with_session("g1-load-fail", |session| {
        session.acquire("auto");
        session.record("user", "seed");
        session.child.kill_host_for_test(&session.handle);

        let error = session.load_fail();
        assert!(error.is_restore_unavailable(), "restore failure: {error}");

        session.acquire("auto");
        assert_eq!(session.messages_with(CONTEXT_RESET_NOTE), 0);
    });
}

#[test]
fn start_fresh_after_restore_failure_is_explicit_and_single() {
    Harness::with_session("start-fresh-after-restore-failure", |session| {
        session.acquire("auto");
        let stored_id = session.stored_id();
        session.child.kill_host_for_test(&session.handle);

        session.load_fail();
        assert_eq!(session.stored_id(), stored_id);
        session.start_fresh();

        assert_eq!(session_new_count(&session.dir), 2);
        assert_eq!(session.messages_with(CONTEXT_CLEARED_NOTE), 1);
    });
}

fn restore_transcript(label: &str, pump_after_attach: bool) {
    Harness::with_session(label, |session| {
        session.acquire("auto");
        session.record("user", "seed");
        session.record("agent", "prior");
        session.child.kill_host_for_test(&session.handle);

        session.acquire("auto");
        if pump_after_attach {
            session.child.pump(&session.handle);
        }

        assert_eq!(
            session.messages_with("replayed"),
            0,
            "replay reached the transcript"
        );
        assert_eq!(session.messages_with(CONTEXT_RESET_NOTE), 0);
    });
}

#[test]
fn issue_1031_load_replay_not_in_transcript_after_attach_pump() {
    restore_transcript("issue-1031-load-pump", true);
}

#[test]
fn g1_successful_load_drains_replay_from_transcript() {
    restore_transcript("g1-load-drain", false);
}

enum BreakMode {
    Restart,
    Reconnect { kill_child: bool },
}

fn connect_after_break(label: &str, first_model: &str, seed: bool, break_mode: BreakMode) {
    Harness::with_session(label, |session| {
        session.acquire(first_model);
        let pid = session.child.child_id(&session.handle).expect("pid");
        if seed {
            session.record("user", "seed");
        }
        let stored_id = session.stored_id();
        let restarted = match break_mode {
            BreakMode::Restart => {
                session.child.detach_session(&session.handle);
                Some(session.restarted())
            }
            BreakMode::Reconnect { kill_child } => {
                session.child.release(&session.handle);
                if kill_child {
                    session.child.kill_host_for_test(&session.handle);
                }
                None
            }
        };
        let restored = restarted.as_ref().unwrap_or(session);
        restored.acquire("auto");
        if matches!(break_mode, BreakMode::Reconnect { kill_child: false }) {
            let leased = restored.child.child_id(&restored.handle).expect("pid");
            assert_eq!(leased, pid, "live child must be leased, not replaced");
        }
        assert_eq!(restored.stored_id(), stored_id);
        assert_eq!(restored.messages_with(CONTEXT_RESET_NOTE), 0);
        assert_eq!(session_new_count(&restored.dir), 1);
    });
}

#[test]
fn issue_1179_ajax_web_restart_restores_without_context_reset_note() {
    connect_after_break("issue-1179-restart", "auto", true, BreakMode::Restart);
}

#[test]
fn issue_1179_reconnect_after_child_death_restores_without_context_reset_note() {
    let reconnect = BreakMode::Reconnect { kill_child: true };
    connect_after_break("issue-1179-reconnect", "auto", true, reconnect);
}

#[test]
fn issue_1179_live_child_model_mismatch_leases_without_context_reset_note() {
    let live = BreakMode::Reconnect { kill_child: false };
    connect_after_break("issue-1179-live-lease", "composer-2.5", false, live);
}

#[test]
fn issue_1179_reconnect_model_mismatch_still_restores_without_context_reset_note() {
    let reconnect = BreakMode::Reconnect { kill_child: true };
    connect_after_break("issue-1179-model-mismatch", "composer-2.5", true, reconnect);
}

#[test]
fn start_fresh_after_dead_slot_restore_failure_holds_the_slot_until_release() {
    Harness::with_session("start-fresh-dead-slot-holder", |session| {
        session.acquire("auto");
        session.child.release(&session.handle);
        session.child.kill_host_for_test(&session.handle);

        session.load_fail();
        assert_eq!(session.holders(), 0);

        session.start_fresh();
        assert_eq!(
            session.holders(),
            1,
            "start fresh must hold the slot while the socket is attached"
        );

        session.child.release(&session.handle);
        assert_eq!(session.holders(), 0);
    });
}

#[test]
fn start_fresh_after_cold_restore_failure_keeps_stored_history_issue_1432() {
    Harness::with_session("start-fresh-cold-restore-failure", |session| {
        session.acquire("auto");
        for index in 0..3 {
            session.record("user", &format!("stored {index}"));
        }
        let stored_before = stored_event_json(&session.dir, &session.handle);
        assert_eq!(stored_before.len(), 3, "three stored rows seeded");
        session.child.detach_session(&session.handle);

        let restarted = session.restarted();
        restarted.load_fail();
        restarted.start_fresh();

        let stored_after = stored_event_json(&restarted.dir, &restarted.handle);
        assert!(stored_after.len() > stored_before.len());
        assert_eq!(
            stored_after[..stored_before.len()],
            stored_before[..],
            "stored rows before the context-cleared note must not be rewritten"
        );

        let (visible, _) = restarted.child.read_from(&restarted.handle, 0);
        assert_eq!(visible.len(), stored_before.len() + 1 + 1);
        assert!(matches!(
            &visible[3],
            SessionServerEvent::Message { text, ..  } if text == CONTEXT_CLEARED_NOTE
        ));
        assert_eq!(
            restarted.holders(),
            1,
            "start fresh must hold the session while it is shown"
        );
    });
}

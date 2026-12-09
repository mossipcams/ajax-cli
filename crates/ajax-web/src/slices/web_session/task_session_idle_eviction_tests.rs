use super::session_activity_directory_tests::{record_activities, wait_for_last_activity};
use super::task_session_outbound::disk_read_from;
use super::test_support::{
    fake_acp_fixture, has_message, note, pump_until, scratch_dir, BlockingSessionDirectory,
};
use super::transcript::{with_test_idle_release_grace, MAX_IDLE_SESSIONS};
use super::transcript_backlog_tests::{
    make_transcript_unreadable, restore_registry_files, snapshot_registry_files,
};
use super::{SessionActivity, SessionServerEvent};
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use crate::adapters::web_session_store;
use ajax_core::models::AgentClient;
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

const CONTEXT_RESET_NOTE: &str =
    "Model context reset after restart. Prior turns are still visible here.";
const WAIT: Duration = Duration::from_secs(5);

struct EvictionRig {
    dir: PathBuf,
    directory: BlockingSessionDirectory,
    script: PathBuf,
    handle: String,
}

impl EvictionRig {
    fn new(label: &str) -> Self {
        let dir = scratch_dir(label);
        let directory = BlockingSessionDirectory::new(dir.clone());
        Self {
            script: fake_acp_fixture(),
            handle: format!("web/{label}"),
            dir,
            directory,
        }
    }

    fn acquire(&self) {
        self.acquire_handle(&self.handle);
    }

    fn acquire_handle(&self, handle: &str) {
        self.directory
            .acquire(handle, &self.dir, "auto", AgentClient::Cursor)
            .expect("acquire");
    }

    fn release(&self) {
        self.directory.release(&self.handle);
    }

    fn acquire_release(&self) {
        self.acquire();
        self.release();
    }

    fn submit_prompt(&self, text: &str) {
        self.directory
            .submit_prompt(&self.handle, text.to_string())
            .expect("prompt");
    }

    fn cancel(&self, keep_queue: bool) {
        self.directory
            .cancel(&self.handle, keep_queue)
            .expect("cancel");
    }

    fn ping_and_release(&self) {
        self.acquire();
        self.submit_prompt("ping");
        self.release();
    }

    fn child_id(&self) -> u32 {
        self.directory.child_id(&self.handle).expect("child id")
    }

    fn snapshot(&self) -> super::task_session::EvictionSnapshot {
        self.directory
            .eviction_snapshot(&self.handle)
            .expect("snapshot")
    }

    fn idle_marked(&self) -> Option<bool> {
        self.directory.is_marked_idle_release(&self.handle)
    }

    fn idle_slots(&self, prefix: &str, fill: bool) {
        for i in 0..MAX_IDLE_SESSIONS {
            let handle = format!("{prefix}-idle-{i}");
            if fill {
                self.acquire_handle(&handle);
            }
            self.directory.release(&handle);
        }
    }

    fn cap_pressure(&self, prefix: &str) {
        self.idle_slots(prefix, true);
        let trigger = format!("{prefix}-trigger");
        self.acquire_handle(&trigger);
        self.directory.release(&trigger);
    }

    fn cap_pressure_replaces(&self, prefix: &str, message: &str) {
        let child_before = self.child_id();
        self.cap_pressure(prefix);
        self.acquire();
        self.assert_evicted(child_before, message);
    }

    fn cap_pressure_keeps(&self, prefix: &str, message: &str) {
        let child_before = self.child_id();
        self.cap_pressure(prefix);
        self.acquire();
        self.assert_kept(child_before, message);
    }

    fn wait_turn_end(&self, with_pong: bool) {
        pump_until(&self.directory, &self.handle, WAIT, |events| {
            events.iter().any(|event| match event {
                SessionServerEvent::TurnEnd { .. } => true,
                SessionServerEvent::Message { text, .. } => with_pong && text == "pong",
                _ => false,
            })
        });
    }

    fn wait_evictable(&self, evictable: bool) {
        pump_until(&self.directory, &self.handle, WAIT, |_| {
            self.directory
                .eviction_snapshot(&self.handle)
                .is_some_and(|snapshot| snapshot.evictable == evictable)
        });
    }

    fn exited_error_count(&self) -> usize {
        let (events, _) = disk_read_from(&self.dir, &self.handle, 0);
        events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    SessionServerEvent::Error { message } if message == "ACP process exited"
                )
            })
            .count()
    }

    fn wait_host_exit_recorded(&self) {
        let deadline = Instant::now() + WAIT;
        while self.exited_error_count() == 0 {
            assert!(
                Instant::now() < deadline,
                "poll loop must drain host exit while idle disconnected"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn assert_kept(&self, before: u32, message: &str) {
        let child = self.directory.child_id(&self.handle);
        assert_eq!(child, Some(before), "{message}");
    }

    fn assert_evicted(&self, before: u32, message: &str) {
        assert_ne!(before, self.child_id(), "{message}");
    }

    fn assert_message(&self, role: &str, text: &str, message: &str) {
        let (events, _) = self.directory.read_from(&self.handle, 0);
        assert!(has_message(&events, role, text), "{message}");
    }

    fn assert_no_message(&self, needle: &str) {
        let (events, _) = self.directory.read_from(&self.handle, 0);
        assert!(!events.iter().any(|event| match event {
            SessionServerEvent::Message { text, .. } => text.contains(needle),
            _ => false,
        }));
    }
}

impl Drop for EvictionRig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn with_idle_eviction<F, R>(grace: Duration, rig: &EvictionRig, args: &[&str], f: F) -> R
where
    F: FnOnce() -> R,
{
    with_test_idle_release_grace(grace, || {
        with_test_acp_program(&rig.script, || with_test_acp_extra_args(args, f))
    })
}

#[test]
fn idle_eviction_preserves_slots_with_in_flight_turn() {
    let rig = EvictionRig::new("evict-inflight");

    with_idle_eviction(Duration::ZERO, &rig, &["--hold-prompt"], || {
        rig.acquire();
        rig.submit_prompt("first");
        rig.release();
        rig.cap_pressure_keeps("web/evict-inflight", "in-flight slot must survive eviction");
        rig.assert_message("user", "first", "in-flight turn must be replayed");
        rig.cancel(true);
        rig.wait_turn_end(false);
    });
}

#[test]
fn idle_eviction_preserves_slots_with_queued_prompts() {
    let rig = EvictionRig::new("evict-queue");

    with_idle_eviction(Duration::ZERO, &rig, &["--hold-prompt"], || {
        rig.acquire();
        rig.submit_prompt("first");
        rig.submit_prompt("kept");
        rig.release();
        rig.cap_pressure_keeps("web/evict-queue", "queued prompt kept");
        rig.cancel(true);
        rig.wait_turn_end(true);
        rig.assert_message("user", "kept", "queued prompt must still be delivered");
    });
}

#[test]
fn idle_eviction_reclaims_finished_disconnected_sessions() {
    let rig = EvictionRig::new("evict-finished");

    with_idle_eviction(Duration::ZERO, &rig, &[], || {
        rig.ping_and_release();
        rig.wait_turn_end(true);
        rig.wait_evictable(true);
        rig.cap_pressure_replaces("web/evict-finished", "finished session evicted");
        rig.assert_message("user", "ping", "transcript reloads on re-acquire");
    });
}

#[test]
fn idle_session_with_unsaved_backlog_is_not_evicted_1558() {
    let rig = EvictionRig::new("evict-unsaved-backlog-1558");
    let pool = "web/evict-unsaved-backlog-1558";

    with_idle_eviction(Duration::ZERO, &rig, &[], || {
        rig.acquire();
        rig.submit_prompt("ping");
        rig.wait_turn_end(false);
        let child_before = rig.child_id();
        rig.idle_slots(pool, true);
        let saved = snapshot_registry_files(&rig.dir);
        make_transcript_unreadable(&rig.dir);
        rig.directory.record(&rig.handle, note("backlog-a"));
        rig.release();
        rig.idle_slots(pool, false);
        restore_registry_files(&rig.dir, saved);
        let stored = web_session_store::load::<SessionServerEvent>(&rig.dir, &rig.handle);
        let unsaved = !has_message(&stored.events, "agent", "backlog-a");
        assert!(unsaved, "backlog must be unsaved when the idle cap runs");
        let trigger = format!("{pool}-trigger");
        rig.acquire_handle(&trigger);
        rig.assert_kept(child_before, "unsaved backlog must not be evicted");
        pump_until(&rig.directory, &rig.handle, WAIT, |events| {
            has_message(events, "agent", "backlog-a")
        });
        rig.wait_evictable(true);
    });
}

#[test]
fn idle_eviction_preserves_recently_released_during_grace() {
    let rig = EvictionRig::new("evict-grace");

    with_idle_eviction(Duration::from_secs(3600), &rig, &[], || {
        rig.ping_and_release();
        rig.wait_turn_end(true);
        rig.cap_pressure_keeps("web/evict-grace", "grace keeps the released child");
    });
}

#[test]
fn acquire_clears_directory_idle_release_marker() {
    let rig = EvictionRig::new("acquire-clear-released");

    with_idle_eviction(Duration::ZERO, &rig, &[], || {
        rig.acquire_release();
        assert_eq!(rig.idle_marked(), Some(true), "release marks slot idle");
        rig.acquire();
        assert_eq!(rig.idle_marked(), Some(false), "acquire claims the slot");
    });
}

#[test]
fn idle_disconnected_slot_pumps_host_exit_without_holder() {
    let rig = EvictionRig::new("idle-pump-exit");

    with_idle_eviction(Duration::from_secs(3600), &rig, &[], || {
        rig.ping_and_release();
        rig.wait_turn_end(true);
        rig.wait_evictable(true);
        let child_before = rig.child_id();
        rig.directory.kill_host_for_test(&rig.handle);
        rig.wait_host_exit_recorded();
        assert_eq!(rig.exited_error_count(), 1, "host exit recorded once");
        thread::sleep(Duration::from_millis(300));
        assert_eq!(rig.exited_error_count(), 1, "no duplicate exit errors");
        rig.acquire();
        rig.assert_evicted(child_before, "re-acquire respawns after host exit");
    });
}

#[test]
fn issue_1181_non_restore_harness_survives_idle_cap_pressure() {
    let rig = EvictionRig::new("issue-1181-no-restore");

    with_idle_eviction(Duration::ZERO, &rig, &[], || {
        with_test_acp_extra_args(&["--no-load-session"], || rig.acquire_release());
        rig.wait_evictable(false);
        let stored = web_session_store::load::<SessionServerEvent>(&rig.dir, &rig.handle);
        assert!(stored.acp_session_id.is_some(), "session id persisted");
        rig.cap_pressure_keeps("web/issue-1181-no-restore", "non-restore child survives");
        rig.assert_no_message(CONTEXT_RESET_NOTE);
    });
}

#[test]
fn reattached_session_survives_idle_cap_while_held() {
    let rig = EvictionRig::new("reattach-survives");

    with_idle_eviction(Duration::ZERO, &rig, &[], || {
        rig.acquire_release();
        rig.acquire();
        assert_eq!(rig.idle_marked(), Some(false), "reattached not idle");
        let child_before = rig.child_id();
        rig.cap_pressure("web/reattach-survives");
        rig.assert_kept(child_before, "held reattach keeps its child");
        rig.submit_prompt("ping");
    });
}

#[test]
fn in_session_clear_does_not_leak_a_holder() {
    let rig = EvictionRig::new("evict-clear-holder");

    with_idle_eviction(Duration::ZERO, &rig, &[], || {
        rig.acquire();
        rig.directory
            .runtime_handle()
            .block_on(rig.directory.inner().clear_context(&rig.handle, &rig.dir))
            .expect("in-session clear");
        assert_eq!(rig.snapshot().holders, 1);
        rig.release();
        assert_eq!(rig.snapshot().holders, 0);
        assert!(rig.snapshot().evictable, "cleared slot evictable");
    });
}

#[test]
fn issue_1439_actor_with_background_work_survives_idle_cap() {
    let rig = EvictionRig::new("issue-1439-background");
    let reported = record_activities(&rig.directory);

    with_idle_eviction(Duration::ZERO, &rig, &[], || {
        with_test_acp_extra_args(&["--background-shell"], || {
            rig.acquire();
            rig.submit_prompt("start background work");
        });
        wait_for_last_activity(&reported, SessionActivity::BackgroundRunning);
        rig.release();
        rig.cap_pressure_keeps("web/issue-1439-background", "background work kept");
    });
}

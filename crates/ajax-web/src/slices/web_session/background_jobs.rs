use super::delegate_runs::has_active_runs;
use super::process_tree::{self, container_table, has_container_background_shell};
use super::task_session::TaskSessionState;
use crate::adapters::program;
use ajax_core::adapters::docker_sandbox::task_key;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

pub(super) const END_DEBOUNCE: Duration = Duration::from_secs(5);

pub(super) const SCAN_TTL: Duration = Duration::from_secs(30);

pub(super) const POLL_EVERY: Duration = Duration::from_secs(2);

pub(super) const IDLE_POLL_EVERY: Duration = Duration::from_secs(5);

pub(super) const PROBE_MAX_AGE: Duration = Duration::from_millis(250);

pub(super) const POLL_MAX_AGE: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Skip,
    Clear,
    Poll(u32),
}

#[derive(Debug, Default)]
pub(super) struct BackgroundLevel {
    last_seen: Option<Instant>,
    last_good_scan: Option<Instant>,
    last_poll: Option<Instant>,
}

impl BackgroundLevel {
    pub(super) fn step(
        &mut self,
        root: Option<u32>,
        turn_finished: bool,
        held: bool,
        now: Instant,
    ) -> Step {
        let Some(pid) = root.filter(|_| turn_finished) else {
            return if held { Step::Clear } else { Step::Skip };
        };
        let spacing = if held { POLL_EVERY } else { IDLE_POLL_EVERY };
        if self
            .last_poll
            .is_some_and(|last| now.saturating_duration_since(last) < spacing)
        {
            return Step::Skip;
        }
        self.last_poll = Some(now);
        Step::Poll(pid)
    }

    pub(super) fn record_turn_end(&mut self, read: Option<bool>, now: Instant) {
        self.observe(read, now);
    }

    pub(super) fn record_poll(&mut self, read: Option<bool>, held: bool, now: Instant) -> bool {
        self.observe(read, now);
        let (mark, window) = match read {
            Some(true) => return true,
            Some(false) => (self.last_seen, END_DEBOUNCE),
            None => (self.last_good_scan, SCAN_TTL),
        };
        held && mark.is_some_and(|at| now.saturating_duration_since(at) < window)
    }

    fn observe(&mut self, read: Option<bool>, now: Instant) {
        if let Some(found) = read {
            self.last_seen = found.then_some(now).or(self.last_seen);
            self.last_good_scan = Some(now);
        }
    }
}

pub(super) fn hold_with_active_runs(processes: Option<bool>, runs_active: bool) -> Option<bool> {
    runs_active.then_some(true).or(processes)
}

pub(super) fn probe(root: Option<u32>, max_age: Duration) -> Option<bool> {
    let Some(root) = root else {
        return Some(false);
    };
    let table = process_tree::snapshot_cached(max_age)?;
    Some(process_tree::has_background_shell(&table, root))
}

fn probe_containers(server: &str, key: &str) -> Option<bool> {
    let table = container_table(&program::sandbox_docker_probe, server, key)?;
    Some(has_container_background_shell(&table))
}

pub(super) fn read_background(
    pid: Option<u32>,
    worktree: Option<&Path>,
    max_age: Duration,
) -> Option<bool> {
    let Some(pid) = pid else {
        return Some(false);
    };
    let server = worktree.map_or_else(
        program::sandbox_docker_server,
        program::sandbox_docker_server_for,
    );
    let Some(server) = server else {
        return probe(Some(pid), max_age);
    };
    probe_containers(&server, &worktree.map(task_key)?)
}

impl TaskSessionState {
    pub(super) async fn poll_background_jobs(&mut self) {
        let root = self
            .acp
            .agent
            .client()
            .and_then(|client| client.child_pid());
        let now = Instant::now();
        let turn_finished = self.evidence.activity_reporter.turn_finished();
        let held = self.evidence.activity_reporter.background_held();
        let (level, at) = match self.background.step(root, turn_finished, held, now) {
            Step::Skip => return,
            Step::Clear => (false, SystemTime::now()),
            Step::Poll(pid) => {
                let max_age = if held { POLL_MAX_AGE } else { IDLE_POLL_EVERY };
                let worktree = self.worktree_path.clone();
                let read = tokio::task::spawn_blocking(move || {
                    read_background(Some(pid), worktree.as_deref(), max_age)
                })
                .await
                .ok()
                .flatten();
                let read = hold_with_active_runs(
                    read,
                    has_active_runs(&self.storage, &self.qualified_handle),
                );
                let next = self.background.record_poll(read, held, now);
                if next == held {
                    return;
                }
                (next, SystemTime::now())
            }
        };
        if let Some(activity) = self.evidence.activity_reporter.set_background(level, at) {
            self.evidence.report(&self.qualified_handle, activity);
        }
    }
}

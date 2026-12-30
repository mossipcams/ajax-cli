use std::time::{Duration, Instant};

pub(super) fn off_worker<T>(blocking: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(blocking)
        }
        _ => blocking(),
    }
}

const BACKLOG_RETRY_INITIAL_DELAY: Duration = Duration::from_secs(2);
const BACKLOG_RETRY_MAX_DELAY: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct BacklogRetryBackoff {
    delay: Option<Duration>,
    next_attempt: Option<Instant>,
}

impl BacklogRetryBackoff {
    pub(super) fn is_due(&self, now: Instant) -> bool {
        self.next_attempt.is_none_or(|next| now >= next)
    }

    pub(super) fn record_failure(&mut self, now: Instant) {
        let delay = self.delay.map_or(BACKLOG_RETRY_INITIAL_DELAY, |delay| {
            (delay * 2).min(BACKLOG_RETRY_MAX_DELAY)
        });
        self.delay = Some(delay);
        self.next_attempt = Some(now + delay);
    }

    pub(super) fn record_failure_if_unscheduled(&mut self, now: Instant) {
        if self.next_attempt.is_none() {
            self.record_failure(now);
        }
    }

    pub(super) fn record_success(&mut self) {
        *self = Self::default();
    }
}

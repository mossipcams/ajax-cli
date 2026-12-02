use super::acp_drain::PromptTerminal;
use super::QueuedPrompt;
use crate::adapters::web_session_store::prompt_ledger::PromptLedger;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub(super) struct PendingExitInterruption {
    pub client_message_id: String,
    pub persist_error_reported: bool,
    pub interruption_error_reported: bool,
}

pub(crate) struct ActivePrompt {
    request_id: u64,
    pub(super) client_message_id: Option<String>,
    pub(super) terminal: Option<PromptTerminal>,
    pub(super) persist_error_reported: bool,
    cancel_requested: bool,
    stop_deadline: Option<Instant>,
}

impl ActivePrompt {
    pub(crate) fn new(request_id: u64, client_message_id: Option<String>) -> Self {
        Self {
            request_id,
            client_message_id,
            terminal: None,
            persist_error_reported: false,
            cancel_requested: false,
            stop_deadline: None,
        }
    }

    pub(super) fn mark_cancel_requested(&mut self) {
        self.cancel_requested = true;
    }

    pub(super) fn arm_stop_deadline(&mut self, grace: Duration) {
        self.stop_deadline.get_or_insert(Instant::now() + grace);
    }

    pub(super) fn take_overdue_stop(&mut self) -> bool {
        let overdue = self.terminal.is_none()
            && self
                .stop_deadline
                .is_some_and(|deadline| Instant::now() >= deadline);
        if overdue {
            self.stop_deadline = None;
        }
        overdue
    }

    pub(super) fn drain_cancel_context(&self) -> (u64, bool) {
        (self.request_id, self.cancel_requested)
    }

    pub(super) fn capture_terminal(&mut self, terminal: PromptTerminal) -> bool {
        if terminal.request_id != self.request_id || self.terminal.is_some() {
            return false;
        }
        self.terminal = Some(terminal);
        true
    }

    #[cfg(test)]
    pub(super) fn has_pending_terminal(&self) -> bool {
        self.terminal.is_some()
    }

    #[cfg(test)]
    pub(super) fn request_id(&self) -> u64 {
        self.request_id
    }
}

pub(super) struct PromptQueue {
    pub prompt_ledger: PromptLedger,
    pub active_prompt: Option<ActivePrompt>,
    pub queued: VecDeque<QueuedPrompt>,
    pub queue_persist_error_reported: bool,
    pub ledger_unusable: Option<String>,
    pub pending_exit_interruption: Option<PendingExitInterruption>,
    pub suppress_exit_evidence: bool,
    pub child_exit_reconciled: bool,
}

impl PromptQueue {
    pub(super) fn busy(&self, client_prompt_in_flight: bool) -> bool {
        self.active_prompt.is_some() || !self.queued.is_empty() || client_prompt_in_flight
    }
}

use super::acp_drain::{PromptTerminal, PromptTerminalOutcome};
use super::{QueuedPrompt, SessionServerEvent};
use crate::adapters::web_session_store::prompt_ledger::PromptLedger;
use std::collections::VecDeque;
use std::time::Instant;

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
    cut_off_by_release: bool,
}

impl ActivePrompt {
    pub(crate) fn new(request_id: u64, client_message_id: Option<String>) -> Self {
        Self {
            request_id,
            client_message_id,
            terminal: None,
            persist_error_reported: false,
            cancel_requested: false,
            cut_off_by_release: false,
        }
    }

    pub(super) fn mark_cancel_requested(&mut self) {
        self.cancel_requested = true;
    }

    pub(super) fn mark_released(&mut self) {
        if self.terminal.is_none() && !self.cancel_requested {
            self.cut_off_by_release = true;
        }
        self.cancel_requested = true;
    }

    pub(super) fn was_cut_off(&self) -> bool {
        if !self.cut_off_by_release {
            return false;
        }
        let Some(terminal) = self.terminal.as_ref() else {
            return false;
        };
        match terminal.outcome {
            PromptTerminalOutcome::Cancelled => true,
            PromptTerminalOutcome::Success => terminal.events.iter().any(|event| {
                matches!(
                    event,
                    SessionServerEvent::TurnEnd { stop_reason: Some(reason) }
                        if reason.eq_ignore_ascii_case("cancelled")
                            || reason.eq_ignore_ascii_case("canceled")
                )
            }),
            PromptTerminalOutcome::Failed => false,
        }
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
    pub stop_deadline: Option<Instant>,
}

impl PromptQueue {
    pub(super) fn busy(&self, client_prompt_in_flight: bool) -> bool {
        self.active_prompt.is_some() || !self.queued.is_empty() || client_prompt_in_flight
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(outcome: PromptTerminalOutcome, events: Vec<SessionServerEvent>) -> PromptTerminal {
        PromptTerminal {
            request_id: 7,
            outcome,
            events,
        }
    }

    fn turn_end(stop_reason: Option<&str>) -> SessionServerEvent {
        SessionServerEvent::TurnEnd {
            stop_reason: stop_reason.map(str::to_string),
        }
    }

    fn released_with(
        outcome: PromptTerminalOutcome,
        events: Vec<SessionServerEvent>,
    ) -> ActivePrompt {
        let mut active = ActivePrompt::new(7, Some("msg".to_string()));
        active.mark_released();
        assert!(active.capture_terminal(terminal(outcome, events)));
        active
    }

    #[test]
    fn was_cut_off_released_cancelled_outcome() {
        assert!(released_with(PromptTerminalOutcome::Cancelled, vec![]).was_cut_off());
    }

    #[test]
    fn was_cut_off_released_success_with_cancelled_turn_end() {
        assert!(released_with(
            PromptTerminalOutcome::Success,
            vec![turn_end(Some("cancelled"))]
        )
        .was_cut_off());
    }

    #[test]
    fn was_cut_off_released_success_with_end_turn() {
        assert!(!released_with(
            PromptTerminalOutcome::Success,
            vec![turn_end(Some("end_turn"))]
        )
        .was_cut_off());
    }

    #[test]
    fn was_cut_off_released_failed() {
        assert!(!released_with(PromptTerminalOutcome::Failed, vec![]).was_cut_off());
    }

    #[test]
    fn was_cut_off_user_stopped_before_release() {
        let mut active = ActivePrompt::new(7, Some("msg".to_string()));
        active.mark_cancel_requested();
        active.mark_released();
        assert!(active.capture_terminal(terminal(PromptTerminalOutcome::Cancelled, vec![])));
        assert!(!active.was_cut_off());
    }

    #[test]
    fn was_cut_off_terminal_before_release() {
        let mut active = ActivePrompt::new(7, Some("msg".to_string()));
        assert!(active.capture_terminal(terminal(
            PromptTerminalOutcome::Success,
            vec![turn_end(Some("cancelled"))]
        )));
        active.mark_released();
        assert!(!active.was_cut_off());
    }

    #[test]
    fn was_cut_off_never_released() {
        let mut active = ActivePrompt::new(7, Some("msg".to_string()));
        assert!(active.capture_terminal(terminal(PromptTerminalOutcome::Cancelled, vec![])));
        assert!(!active.was_cut_off());
    }
}

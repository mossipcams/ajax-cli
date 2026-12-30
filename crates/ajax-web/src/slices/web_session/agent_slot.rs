use crate::adapters::web_session_acp::SessionClient;
use std::time::Instant;

#[derive(Default)]
pub(super) enum AgentSlot {
    #[default]
    Absent,
    Spawning(SessionClient),
    Live(SessionClient),
    Exited(SessionClient),
}

impl AgentSlot {
    pub(super) fn client(&self) -> Option<&SessionClient> {
        match self {
            Self::Absent => None,
            Self::Spawning(client) | Self::Live(client) | Self::Exited(client) => Some(client),
        }
    }

    pub(super) fn client_mut(&mut self) -> Option<&mut SessionClient> {
        match self {
            Self::Absent => None,
            Self::Spawning(client) | Self::Live(client) | Self::Exited(client) => Some(client),
        }
    }

    pub(super) fn take_client(&mut self) -> Option<SessionClient> {
        match std::mem::take(self) {
            Self::Absent => None,
            Self::Spawning(client) | Self::Live(client) | Self::Exited(client) => Some(client),
        }
    }

    pub(super) fn install(&mut self, client: SessionClient) {
        *self = Self::Spawning(client);
    }

    pub(super) fn mark_live(&mut self) {
        *self = match std::mem::take(self) {
            Self::Spawning(client) | Self::Exited(client) => Self::Live(client),
            other => other,
        };
    }

    pub(super) fn mark_exited(&mut self) {
        *self = match std::mem::take(self) {
            Self::Spawning(client) | Self::Live(client) => Self::Exited(client),
            other => other,
        };
    }

    pub(super) fn is_live(&self) -> bool {
        matches!(self, Self::Live(_))
    }
}

#[derive(Default)]
pub(super) struct AgentLifecycle {
    releasing: bool,
    exit_reconciled: bool,
    stop_deadline: Option<Instant>,
}

impl AgentLifecycle {
    pub(super) fn installed(&mut self) {
        self.exit_reconciled = false;
        self.stop_deadline = None;
    }

    pub(super) fn begin_release(&mut self) {
        self.releasing = true;
    }

    pub(super) fn end_release(&mut self, released: bool) {
        self.releasing = false;
        self.exit_reconciled |= released;
    }

    pub(super) fn reconcile_exit(&mut self) -> bool {
        !std::mem::replace(&mut self.exit_reconciled, true)
    }

    pub(super) fn request_stop(&mut self, deadline: Instant) {
        self.stop_deadline.get_or_insert(deadline);
    }

    pub(super) fn turn_ended(&mut self) {
        self.stop_deadline = None;
    }

    pub(super) fn take_overdue_stop(&mut self, now: Instant) -> bool {
        self.stop_deadline
            .take_if(|deadline| now >= *deadline)
            .is_some()
    }

    pub(super) fn is_releasing(&self) -> bool {
        self.releasing
    }

    pub(super) fn exit_reconciled(&self) -> bool {
        self.exit_reconciled
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentLifecycle, AgentSlot};
    use std::time::{Duration, Instant};

    #[test]
    fn absent_slot_holds_no_client_and_is_not_live() {
        let mut slot = AgentSlot::default();

        assert!(slot.client().is_none());
        assert!(slot.client_mut().is_none());
        assert!(!slot.is_live());
        assert!(slot.take_client().is_none());
        assert!(matches!(slot, AgentSlot::Absent));
    }

    #[test]
    fn transitions_leave_absent_slot_absent() {
        let mut slot = AgentSlot::Absent;

        slot.mark_live();
        assert!(matches!(slot, AgentSlot::Absent));
        slot.mark_exited();
        assert!(matches!(slot, AgentSlot::Absent));
        assert!(!slot.is_live());
    }

    #[test]
    fn a_failed_release_leaves_the_exit_unreconciled() {
        let mut lifecycle = AgentLifecycle::default();
        lifecycle.begin_release();
        lifecycle.end_release(false);
        assert!(!lifecycle.exit_reconciled());
    }

    #[test]
    fn an_exit_is_reconciled_once_until_the_next_install() {
        let mut lifecycle = AgentLifecycle::default();
        assert!(lifecycle.reconcile_exit());
        assert!(!lifecycle.reconcile_exit());
        lifecycle.installed();
        assert!(lifecycle.reconcile_exit());
    }

    #[test]
    fn a_second_stop_keeps_the_first_deadline() {
        let t0 = Instant::now();
        let mut lifecycle = AgentLifecycle::default();
        lifecycle.request_stop(t0 + Duration::from_secs(1));
        lifecycle.request_stop(t0 + Duration::from_secs(10));
        assert!(lifecycle.take_overdue_stop(t0 + Duration::from_secs(2)));
        assert!(!lifecycle.take_overdue_stop(t0 + Duration::from_secs(20)));
    }
}

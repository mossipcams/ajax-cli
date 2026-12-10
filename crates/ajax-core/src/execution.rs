pub const CHECKPOINT_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionState {
    Pending,
    Running,
    Waiting,
    Completing,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl ExecutionState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Completing => "completing",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "waiting" => Some(Self::Waiting),
            "completing" => Some(Self::Completing),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidTransition {
    Disallowed(ExecutionState, ExecutionState),
}

pub fn transition(from: ExecutionState, to: ExecutionState) -> Result<(), InvalidTransition> {
    let allowed = matches!(
        (from, to),
        (
            ExecutionState::Pending,
            ExecutionState::Running | ExecutionState::Cancelled
        ) | (
            ExecutionState::Running,
            ExecutionState::Waiting
                | ExecutionState::Completing
                | ExecutionState::Failed
                | ExecutionState::Cancelled
                | ExecutionState::Interrupted
        ) | (
            ExecutionState::Waiting,
            ExecutionState::Running
                | ExecutionState::Failed
                | ExecutionState::Cancelled
                | ExecutionState::Interrupted
        ) | (
            ExecutionState::Completing,
            ExecutionState::Completed | ExecutionState::Failed | ExecutionState::Interrupted
        ) | (
            ExecutionState::Interrupted,
            ExecutionState::Pending | ExecutionState::Cancelled | ExecutionState::Failed
        )
    );
    if allowed {
        Ok(())
    } else {
        Err(InvalidTransition::Disallowed(from, to))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ReplayPolicy {
    Safe,
    #[default]
    Unsafe,
    Reconcile,
}

impl ReplayPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Unsafe => "unsafe",
            Self::Reconcile => "reconcile",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "safe" => Self::Safe,
            "reconcile" => Self::Reconcile,
            _ => Self::Unsafe,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    SessionStart,
    SessionRestore,
    StateQuery,
    HistoryFetch,
    PromptDispatch,
    PermissionAnswer,
    Cancel,
}

impl Operation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "session_start",
            Self::SessionRestore => "session_restore",
            Self::StateQuery => "state_query",
            Self::HistoryFetch => "history_fetch",
            Self::PromptDispatch => "prompt_dispatch",
            Self::PermissionAnswer => "permission_answer",
            Self::Cancel => "cancel",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "session_start" => Some(Self::SessionStart),
            "session_restore" => Some(Self::SessionRestore),
            "state_query" => Some(Self::StateQuery),
            "history_fetch" => Some(Self::HistoryFetch),
            "prompt_dispatch" => Some(Self::PromptDispatch),
            "permission_answer" => Some(Self::PermissionAnswer),
            "cancel" => Some(Self::Cancel),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnfinishedCheckpoint {
    pub operation: Option<Operation>,
    pub policy: ReplayPolicy,
    pub schema_version: u32,
    pub has_result: bool,
}

pub fn children_allow_completion(children: &[ExecutionState]) -> bool {
    !children.iter().any(|state| !state.is_terminal())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_STATES: [ExecutionState; 8] = [
        ExecutionState::Pending,
        ExecutionState::Running,
        ExecutionState::Waiting,
        ExecutionState::Completing,
        ExecutionState::Completed,
        ExecutionState::Failed,
        ExecutionState::Cancelled,
        ExecutionState::Interrupted,
    ];

    const ALLOWED: [[bool; 8]; 8] = [
        [false, true, false, false, false, false, true, false],
        [false, false, true, true, false, true, true, true],
        [false, true, false, false, false, true, true, true],
        [false, false, false, false, true, true, false, true],
        [false; 8],
        [false; 8],
        [false; 8],
        [true, false, false, false, false, true, true, false],
    ];

    #[test]
    fn transition_matches_the_allowed_table_exactly() {
        for (from_row, from) in ALL_STATES.into_iter().enumerate() {
            for (to_col, to) in ALL_STATES.into_iter().enumerate() {
                let expected = ALLOWED[from_row][to_col];
                let is_ok = transition(from, to).is_ok();
                assert_eq!(
                    is_ok, expected,
                    "transition {from:?} -> {to:?}: expected allowed={expected}, got ok={is_ok}"
                );
            }
        }
    }

    #[test]
    fn rejected_transitions_report_the_pair() {
        assert_eq!(
            transition(ExecutionState::Pending, ExecutionState::Pending),
            Err(InvalidTransition::Disallowed(
                ExecutionState::Pending,
                ExecutionState::Pending
            ))
        );
        assert_eq!(
            transition(ExecutionState::Completed, ExecutionState::Running),
            Err(InvalidTransition::Disallowed(
                ExecutionState::Completed,
                ExecutionState::Running
            ))
        );
    }

    #[test]
    fn execution_state_wire_names_round_trip() {
        let wire = [
            "pending",
            "running",
            "waiting",
            "completing",
            "completed",
            "failed",
            "cancelled",
            "interrupted",
        ];
        for (state, name) in ALL_STATES.iter().zip(wire) {
            assert_eq!(state.as_str(), name);
            assert_eq!(ExecutionState::parse(name), Some(*state));
        }
        assert_eq!(ExecutionState::parse("done"), None);
    }

    #[test]
    fn is_terminal_covers_completed_failed_cancelled_only() {
        for (state, name) in ALL_STATES
            .iter()
            .zip(["p", "r", "w", "c", "d", "f", "x", "i"])
        {
            let expected = matches!(
                state,
                ExecutionState::Completed | ExecutionState::Failed | ExecutionState::Cancelled
            );
            assert_eq!(state.is_terminal(), expected, "{name}");
        }
    }

    #[test]
    fn replay_policy_defaults_to_unsafe() {
        assert_eq!(ReplayPolicy::default(), ReplayPolicy::Unsafe);
        assert_eq!(ReplayPolicy::parse("safe"), ReplayPolicy::Safe);
        assert_eq!(ReplayPolicy::parse("reconcile"), ReplayPolicy::Reconcile);
        assert_eq!(ReplayPolicy::parse("unsafe"), ReplayPolicy::Unsafe);
    }

    #[test]
    fn unknown_replay_policy_strings_parse_to_unsafe() {
        for value in ["", "S", "SAFE", "safety", "reconciliation", "yes"] {
            assert_eq!(ReplayPolicy::parse(value), ReplayPolicy::Unsafe, "{value}");
        }
    }

    #[test]
    fn operation_wire_names_round_trip() {
        let wire = [
            ("session_start", Operation::SessionStart),
            ("session_restore", Operation::SessionRestore),
            ("state_query", Operation::StateQuery),
            ("history_fetch", Operation::HistoryFetch),
            ("prompt_dispatch", Operation::PromptDispatch),
            ("permission_answer", Operation::PermissionAnswer),
            ("cancel", Operation::Cancel),
        ];
        for (name, op) in wire {
            assert_eq!(op.as_str(), name);
            assert_eq!(Operation::parse(name), Some(op));
        }
        assert_eq!(Operation::parse("prompt_send"), None);
    }

    #[test]
    fn children_allow_completion_requires_all_terminal() {
        let terminal = ExecutionState::Completed;
        assert!(children_allow_completion(&[]));
        assert!(children_allow_completion(&[
            terminal,
            ExecutionState::Failed
        ]));
        assert!(!children_allow_completion(&[
            terminal,
            ExecutionState::Interrupted
        ]));
        assert!(!children_allow_completion(&[ExecutionState::Running]));
    }
}

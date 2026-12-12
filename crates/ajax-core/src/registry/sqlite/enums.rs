use super::super::{RegistryEventKind, RegistrySnapshotError};
use crate::models::{
    AgentClient, AgentRuntimeStatus, LifecycleStatus, LiveStatusKind, RuntimeHealth,
    RuntimeObservationSource, SideFlag, StepReceiptStatus, TaskOperationKind,
};

macro_rules! string_codec {
    ($to:ident, $from:ident, $ty:ty, $label:literal, [$($variant:ident),+ $(,)?]) => {
        pub(crate) fn $to(value: $ty) -> &'static str {
            match value {
                $(<$ty>::$variant => stringify!($variant),)+
            }
        }

        pub(crate) fn $from(value: &str) -> Result<$ty, RegistrySnapshotError> {
            $(if value == stringify!($variant) {
                return Ok(<$ty>::$variant);
            })+
            Err(RegistrySnapshotError::Decode(format!(
                concat!("unknown ", $label, ": {}"),
                value
            )))
        }
    };
}

string_codec!(
    agent_client_name,
    parse_agent_client,
    AgentClient,
    "agent client",
    [Claude, Codex, Cursor, Pi, Other,]
);

string_codec!(
    lifecycle_status_name,
    parse_lifecycle_status,
    LifecycleStatus,
    "lifecycle status",
    [
        Created,
        Provisioning,
        Active,
        Waiting,
        Reviewable,
        Mergeable,
        Merged,
        Cleanable,
        Removing,
        TeardownIncomplete,
        Removed,
        Orphaned,
        Error,
    ]
);

string_codec!(
    agent_runtime_status_name,
    parse_agent_runtime_status,
    AgentRuntimeStatus,
    "agent runtime status",
    [NotStarted, Running, Waiting, Blocked, Dead, Done, Unknown,]
);

string_codec!(
    side_flag_name,
    parse_side_flag,
    SideFlag,
    "side flag",
    [
        Dirty,
        AgentRunning,
        AgentDead,
        NeedsInput,
        TestsFailed,
        TmuxMissing,
        WorktreeMissing,
        TaskWindowMissing,
        BranchMissing,
        Stale,
        Conflicted,
        Unpushed,
    ]
);

string_codec!(
    live_status_kind_name,
    parse_live_status_kind,
    LiveStatusKind,
    "live status kind",
    [
        WorktreeMissing,
        TmuxMissing,
        TaskWindowMissing,
        ShellIdle,
        CommandRunning,
        TestsRunning,
        AgentRunning,
        WaitingForApproval,
        WaitingForInput,
        Blocked,
        RateLimited,
        AuthRequired,
        MergeConflict,
        CiFailed,
        CiPending,
        ContextLimit,
        CommandFailed,
        Done,
        Unknown,
    ]
);

pub(crate) fn parse_runtime_health(value: &str) -> Result<RuntimeHealth, RegistrySnapshotError> {
    RuntimeHealth::from_label(value)
        .ok_or_else(|| RegistrySnapshotError::Decode(format!("unknown runtime health: {value}")))
}

pub(crate) fn parse_runtime_observation_source(
    value: &str,
) -> Result<RuntimeObservationSource, RegistrySnapshotError> {
    RuntimeObservationSource::from_label(value).ok_or_else(|| {
        RegistrySnapshotError::Decode(format!("unknown runtime observation source: {value}"))
    })
}

string_codec!(
    registry_event_kind_name,
    parse_registry_event_kind,
    RegistryEventKind,
    "registry event kind",
    [TaskCreated, LifecycleChanged, SubstrateChanged, UserNote,]
);

pub(crate) fn parse_task_operation_kind(
    value: &str,
) -> Result<TaskOperationKind, RegistrySnapshotError> {
    TaskOperationKind::from_label(value).ok_or_else(|| {
        RegistrySnapshotError::Decode(format!("unknown task operation kind: {value}"))
    })
}

pub(crate) fn parse_step_receipt_status(
    value: &str,
) -> Result<StepReceiptStatus, RegistrySnapshotError> {
    StepReceiptStatus::from_label(value).ok_or_else(|| {
        RegistrySnapshotError::Decode(format!("unknown step receipt status: {value}"))
    })
}

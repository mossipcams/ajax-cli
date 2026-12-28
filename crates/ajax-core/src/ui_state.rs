use crate::models::{
    AgentRuntimeStatus, LifecycleStatus, LiveObservation, LiveStatusClass, LiveStatusKind,
    RuntimeHealth, SideFlag, Task,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Running,
    Waiting,
    Idle,
    Error,
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AttentionBand {
    NeedsYou,
    Review,
    Active,
    Idle,
}

fn is_review_boundary(lifecycle: LifecycleStatus) -> bool {
    matches!(
        lifecycle,
        LifecycleStatus::Reviewable | LifecycleStatus::Mergeable
    )
}

pub fn attention_band(status: &OperatorStatus, lifecycle: LifecycleStatus) -> AttentionBand {
    if status.status == TaskStatus::Error {
        return AttentionBand::NeedsYou;
    }
    if status.status == TaskStatus::Waiting && status.actionable {
        return AttentionBand::NeedsYou;
    }
    if is_review_boundary(lifecycle) {
        return AttentionBand::Review;
    }
    if matches!(status.status, TaskStatus::Running | TaskStatus::Waiting) {
        return AttentionBand::Active;
    }
    AttentionBand::Idle
}

impl TaskStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Waiting => "Waiting",
            Self::Idle => "Idle",
            Self::Error => "Error",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperatorStatus {
    pub status: TaskStatus,
    pub explanation: Option<String>,
    pub actionable: bool,
}

fn status(status: TaskStatus, actionable: bool, explanation: impl Into<String>) -> OperatorStatus {
    OperatorStatus {
        status,
        explanation: Some(explanation.into()),
        actionable,
    }
}

fn plain(status: TaskStatus) -> OperatorStatus {
    OperatorStatus {
        status,
        explanation: None,
        actionable: false,
    }
}

pub fn derive_operator_status(task: &Task) -> OperatorStatus {
    if task.lifecycle_status == LifecycleStatus::TeardownIncomplete {
        return status(TaskStatus::Error, true, "Teardown incomplete");
    }

    let resources_expected = !matches!(
        task.lifecycle_status,
        LifecycleStatus::Merged
            | LifecycleStatus::Cleanable
            | LifecycleStatus::Removing
            | LifecycleStatus::Removed
    );

    if resources_expected {
        if let Some(explanation) = missing_substrate_explanation(task) {
            return status(TaskStatus::Error, true, explanation);
        }
        if task.runtime_projection.observation_error.is_some() {
            return status(TaskStatus::Error, true, "Status unavailable");
        }
        if let Some(explanation) = canonical_checkout_mismatch_explanation(task) {
            return status(TaskStatus::Error, true, explanation);
        }
    }

    if let Some(live) = task.live_status.as_ref() {
        if let Some(explanation) = canonical_error_explanation(live.kind) {
            return status(TaskStatus::Error, true, explanation);
        }
    }
    if task.has_side_flag(SideFlag::TestsFailed) {
        return status(TaskStatus::Error, true, "Tests failed");
    }
    if task.has_side_flag(SideFlag::Conflicted) {
        return status(TaskStatus::Error, true, "Merge conflict");
    }
    if task.has_side_flag(SideFlag::AgentDead) || task.agent_status == AgentRuntimeStatus::Dead {
        return status(TaskStatus::Error, true, "Agent unavailable");
    }
    if task.lifecycle_status == LifecycleStatus::Error {
        if let Some(explanation) = task.start_failure_explanation() {
            return status(TaskStatus::Error, true, explanation);
        }
        return status(TaskStatus::Error, true, "Task failed");
    }

    if let Some(explanation) = task.live_status.as_ref().and_then(live_running_explanation) {
        return status(TaskStatus::Running, false, explanation);
    }
    if task.agent_status == AgentRuntimeStatus::Running
        || task.has_side_flag(SideFlag::AgentRunning)
    {
        return status(TaskStatus::Running, false, "Agent working");
    }

    if !resources_expected {
        return plain(TaskStatus::Idle);
    }

    let live_acknowledged = live_evidence_is_acknowledged(task);
    if !live_acknowledged {
        if let Some(live) = task.live_status.as_ref() {
            if let Some(explanation) =
                crate::agent_status::operator_explanation_for_summary(&live.summary)
            {
                return status(TaskStatus::Waiting, false, explanation);
            }
            if let Some((explanation, actionable)) = canonical_waiting_explanation(live.kind) {
                return status(TaskStatus::Waiting, actionable, explanation);
            }
        }
    }

    if is_review_boundary(task.lifecycle_status) && !workflow_boundary_is_acknowledged(task) {
        return status(TaskStatus::Waiting, false, "Ready for review");
    }
    if !live_acknowledged
        && (task.has_side_flag(SideFlag::NeedsInput)
            || task.agent_status == AgentRuntimeStatus::Waiting)
    {
        return status(TaskStatus::Waiting, true, "Waiting for input");
    }
    if !live_acknowledged && task.agent_status == AgentRuntimeStatus::Blocked {
        return status(TaskStatus::Error, true, "Agent blocked");
    }
    if !live_acknowledged && task.agent_status == AgentRuntimeStatus::Done {
        return status(TaskStatus::Waiting, false, SUMMARY_RESPONSE_READY);
    }

    if matches!(
        task.lifecycle_status,
        LifecycleStatus::Active | LifecycleStatus::Waiting
    ) && has_no_status_evidence(task)
    {
        if task.skip_interactive_agent() {
            return plain(TaskStatus::Idle);
        }
        return plain(TaskStatus::Unknown);
    }

    plain(TaskStatus::Idle)
}

pub const AGENT_PROCESS_ALIVE_KEY: &str = "agent_process_alive_at";

pub fn agent_process_is_alive(task: &Task) -> bool {
    task.metadata.contains_key(AGENT_PROCESS_ALIVE_KEY)
}

fn has_no_status_evidence(task: &Task) -> bool {
    task.live_status.is_none()
        && task.agent_status == AgentRuntimeStatus::NotStarted
        && !task.has_side_flag(SideFlag::AgentRunning)
        && !task.has_side_flag(SideFlag::NeedsInput)
        && !agent_process_is_alive(task)
}

fn live_evidence_is_acknowledged(task: &Task) -> bool {
    let Some(live) = task.live_status.as_ref() else {
        return false;
    };
    if live.kind.class() != LiveStatusClass::Waiting {
        return false;
    }
    matches!(
        (task.live_status_observed_at, task.attention_acknowledged_at),
        (Some(observed_at), Some(acknowledged_at)) if observed_at <= acknowledged_at
    )
}

fn workflow_boundary_is_acknowledged(task: &Task) -> bool {
    task.attention_acknowledged_at
        .is_some_and(|acknowledged_at| acknowledged_at >= task.last_activity_at)
}

pub const SUMMARY_BACKGROUND_WORK_RUNNING: &str = "Background work running";
pub const SUMMARY_RESPONSE_READY: &str = "Response ready";
pub const SUMMARY_ASKED_QUESTION: &str = "Asked you a question";

fn live_running_explanation(live: &LiveObservation) -> Option<&'static str> {
    if live.kind == LiveStatusKind::AgentRunning
        && live.summary.trim() == SUMMARY_BACKGROUND_WORK_RUNNING
    {
        return Some(SUMMARY_BACKGROUND_WORK_RUNNING);
    }
    canonical_running_explanation(live.kind)
}

fn canonical_running_explanation(kind: LiveStatusKind) -> Option<&'static str> {
    match kind {
        LiveStatusKind::AgentRunning => Some("Agent working"),
        LiveStatusKind::CommandRunning => Some("Running command"),
        LiveStatusKind::TestsRunning => Some("Running tests"),
        LiveStatusKind::CiPending => Some("CI running"),
        _ => None,
    }
}

fn canonical_waiting_explanation(kind: LiveStatusKind) -> Option<(&'static str, bool)> {
    match kind {
        LiveStatusKind::WaitingForApproval => Some(("Waiting for approval", true)),
        LiveStatusKind::WaitingForInput => Some(("Waiting for input", true)),
        LiveStatusKind::AuthRequired => Some(("Authentication required", false)),
        LiveStatusKind::RateLimited => Some(("Rate limited", false)),
        LiveStatusKind::ContextLimit => Some(("Context limit reached", false)),
        LiveStatusKind::Done => Some((SUMMARY_RESPONSE_READY, false)),
        _ => None,
    }
}

fn canonical_error_explanation(kind: LiveStatusKind) -> Option<&'static str> {
    match kind {
        LiveStatusKind::CiFailed => Some("CI failed"),
        LiveStatusKind::MergeConflict => Some("Merge conflict"),
        LiveStatusKind::CommandFailed => Some("Command failed"),
        LiveStatusKind::Blocked => Some("Agent blocked"),
        _ => None,
    }
}

fn canonical_checkout_mismatch_explanation(task: &Task) -> Option<String> {
    if task.has_missing_substrate() {
        return None;
    }
    task.checkout_mismatch_explanation()
}

fn missing_substrate_explanation(task: &Task) -> Option<&'static str> {
    let health = task.runtime_projection.health;
    if task.has_side_flag(SideFlag::WorktreeMissing) || health == RuntimeHealth::MissingWorktree {
        return Some("Worktree missing");
    }
    if task.has_side_flag(SideFlag::BranchMissing) {
        return Some("Branch missing");
    }
    let skip_ia = task.skip_interactive_agent();
    if !skip_ia
        && (task.has_side_flag(SideFlag::TmuxMissing) || health == RuntimeHealth::MissingSession)
    {
        return Some("Tmux session missing");
    }
    if health == RuntimeHealth::WrongTaskWindowPath
        || (!skip_ia
            && (task.has_side_flag(SideFlag::TaskWindowMissing)
                || health == RuntimeHealth::MissingTaskWindow))
    {
        return Some("Task window missing");
    }
    None
}

#[cfg(test)]
mod tests;

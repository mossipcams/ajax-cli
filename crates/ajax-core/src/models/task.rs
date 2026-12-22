use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    time::SystemTime,
};

use serde::{Deserialize, Serialize};

use super::intent::{AgentClient, LifecycleStatus, TaskId, TaskIntent};
use super::observations::{
    AgentAttempt, AgentRuntimeStatus, GitStatus, LiveObservation, LiveStatusKind, SideFlag,
    TaskWindowStatus, TmuxStatus,
};
use super::projection::{Annotation, RuntimeHealth, RuntimeObservationSource, RuntimeProjection};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Task {
    pub id: TaskId,
    pub repo: String,
    pub handle: String,
    pub title: String,
    pub branch: String,
    pub base_branch: String,
    pub worktree_path: PathBuf,
    pub tmux_session: String,
    pub task_window: String,
    pub selected_agent: AgentClient,
    pub lifecycle_status: LifecycleStatus,
    pub agent_status: AgentRuntimeStatus,
    pub git_status: Option<GitStatus>,
    pub tmux_status: Option<TmuxStatus>,
    pub task_window_status: Option<TaskWindowStatus>,
    #[serde(default)]
    pub runtime_projection: RuntimeProjection,
    #[serde(default)]
    pub live_status: Option<LiveObservation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_status_observed_at: Option<SystemTime>,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    pub created_at: SystemTime,
    pub last_activity_at: SystemTime,
    pub metadata: HashMap<String, String>,
    pub agent_attempts: Vec<AgentAttempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_acknowledged_at: Option<SystemTime>,
    side_flags: BTreeSet<SideFlag>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskKind {
    Chat,
    TerminalAgent,
}

pub const SKIP_INTERACTIVE_AGENT_KEY: &str = "skip_interactive_agent";

pub const SESSION_MODEL_KEY: &str = "session_model";

pub const START_FAILED_MESSAGE_KEY: &str = "start_failed_message";

impl Task {
    #[allow(clippy::too_many_arguments, reason = "persisted fields")]
    pub fn new(
        id: TaskId,
        repo: impl Into<String>,
        handle: impl Into<String>,
        title: impl Into<String>,
        branch: impl Into<String>,
        base_branch: impl Into<String>,
        worktree_path: impl Into<PathBuf>,
        tmux_session: impl Into<String>,
        task_window: impl Into<String>,
        selected_agent: AgentClient,
    ) -> Self {
        let now = SystemTime::now();

        Self {
            id,
            repo: repo.into(),
            handle: handle.into(),
            title: title.into(),
            branch: branch.into(),
            base_branch: base_branch.into(),
            worktree_path: worktree_path.into(),
            tmux_session: tmux_session.into(),
            task_window: task_window.into(),
            selected_agent,
            lifecycle_status: LifecycleStatus::Created,
            agent_status: AgentRuntimeStatus::NotStarted,
            git_status: None,
            tmux_status: None,
            task_window_status: None,
            runtime_projection: RuntimeProjection::default(),
            live_status: None,
            live_status_observed_at: None,
            annotations: Vec::new(),
            created_at: now,
            last_activity_at: now,
            metadata: HashMap::new(),
            agent_attempts: Vec::new(),
            attention_acknowledged_at: None,
            side_flags: BTreeSet::new(),
        }
    }

    pub fn record_attention_acknowledgment(&mut self, at: SystemTime) {
        let latest = match self.attention_acknowledged_at {
            Some(existing) if existing >= at => existing,
            _ => at,
        };
        self.attention_acknowledged_at = Some(latest);
    }

    pub fn qualified_handle(&self) -> String {
        format!("{}/{}", self.repo, self.handle)
    }

    pub fn intent(&self) -> TaskIntent {
        TaskIntent {
            id: self.id.clone(),
            repo: self.repo.clone(),
            handle: self.handle.clone(),
            title: self.title.clone(),
            branch: self.branch.clone(),
            base_branch: self.base_branch.clone(),
            worktree_path: self.worktree_path.clone(),
            tmux_session: self.tmux_session.clone(),
            task_window: self.task_window.clone(),
            selected_agent: self.selected_agent,
        }
    }

    pub fn add_side_flag(&mut self, flag: SideFlag) {
        self.side_flags.insert(flag);
    }

    pub fn remove_side_flag(&mut self, flag: SideFlag) {
        self.side_flags.remove(&flag);
    }

    pub fn has_side_flag(&self, flag: SideFlag) -> bool {
        self.side_flags.contains(&flag)
    }

    pub fn side_flags(&self) -> impl Iterator<Item = SideFlag> + '_ {
        self.side_flags.iter().copied()
    }

    pub fn copy_activity_from(&mut self, other: &Task) {
        self.live_status = other.live_status.clone();
        self.live_status_observed_at = other.live_status_observed_at;
        self.agent_status = other.agent_status;
        self.last_activity_at = other.last_activity_at;
        self.agent_attempts = other.agent_attempts.clone();
        self.side_flags = other.side_flags.clone();
    }

    pub fn skip_interactive_agent(&self) -> bool {
        self.metadata
            .get(SKIP_INTERACTIVE_AGENT_KEY)
            .is_some_and(|value| value == "1")
    }

    pub fn start_failure_explanation(&self) -> Option<String> {
        self.metadata
            .get(START_FAILED_MESSAGE_KEY)
            .filter(|value| !value.trim().is_empty())
            .cloned()
    }

    pub fn kind(&self) -> TaskKind {
        if self.skip_interactive_agent() {
            TaskKind::Chat
        } else {
            TaskKind::TerminalAgent
        }
    }

    pub fn set_skip_interactive_agent(&mut self, skip: bool) {
        if skip {
            self.metadata
                .insert(SKIP_INTERACTIVE_AGENT_KEY.to_string(), "1".to_string());
            self.remove_side_flag(SideFlag::TmuxMissing);
            self.remove_side_flag(SideFlag::TaskWindowMissing);
            self.clear_live_status_if(LiveStatusKind::TmuxMissing);
            self.clear_live_status_if(LiveStatusKind::TaskWindowMissing);
            self.refresh_runtime_projection();
        } else {
            self.metadata.remove(SKIP_INTERACTIVE_AGENT_KEY);
        }
    }

    pub fn session_model(&self) -> Option<&str> {
        self.metadata
            .get(SESSION_MODEL_KEY)
            .map(String::as_str)
            .filter(|model| !model.is_empty())
    }

    pub fn set_session_model(&mut self, model: Option<&str>) {
        match model.map(str::trim).filter(|model| !model.is_empty()) {
            Some(model) => {
                self.metadata
                    .insert(SESSION_MODEL_KEY.to_string(), model.to_string());
            }
            None => {
                self.metadata.remove(SESSION_MODEL_KEY);
            }
        }
    }

    pub fn mark_resource_missing(&mut self, flag: SideFlag) {
        self.add_side_flag(flag);
        if flag.is_missing_substrate() {
            self.agent_status = AgentRuntimeStatus::Dead;
            self.remove_side_flag(SideFlag::AgentRunning);
            super::observations::sync_open_attempts(self, SystemTime::now());
        }
    }

    pub fn has_missing_substrate(&self) -> bool {
        self.has_missing_git_substrate() || self.has_missing_non_branch_substrate()
    }

    pub fn has_missing_non_branch_substrate(&self) -> bool {
        let ignores_tmux = self.skip_interactive_agent();
        self.has_missing_worktree()
            || self.side_flags().any(|flag| {
                flag != SideFlag::BranchMissing
                    && flag.is_missing_substrate()
                    && !(ignores_tmux
                        && matches!(flag, SideFlag::TmuxMissing | SideFlag::TaskWindowMissing))
            })
            || self.runtime_health_missing_substrate(ignores_tmux)
            || self.live_reports_unrefuted_missing_substrate(ignores_tmux)
    }

    pub fn has_adoptable_branch_move(&self) -> bool {
        self.git_status.as_ref().is_some_and(|status| {
            status.worktree_exists
                && status
                    .current_branch
                    .as_deref()
                    .is_some_and(|current| !current.is_empty() && current != self.branch)
        })
    }

    fn runtime_health_missing_substrate(&self, ignores_tmux: bool) -> bool {
        let health = self.runtime_projection.health;
        health.is_missing_substrate()
            && !(ignores_tmux
                && matches!(
                    health,
                    RuntimeHealth::MissingSession | RuntimeHealth::MissingTaskWindow
                ))
    }

    pub fn has_missing_worktree(&self) -> bool {
        self.has_side_flag(SideFlag::WorktreeMissing)
            || self
                .git_status
                .as_ref()
                .is_some_and(|status| !status.worktree_exists)
            || self.runtime_projection.health == RuntimeHealth::MissingWorktree
            || self.live_reports_unrefuted_worktree_missing()
    }

    pub fn has_missing_branch(&self) -> bool {
        self.has_side_flag(SideFlag::BranchMissing)
            || self
                .git_status
                .as_ref()
                .is_some_and(|status| !status.branch_exists)
    }

    pub fn has_checkout_mismatch(&self) -> bool {
        self.git_status.as_ref().is_some_and(|status| {
            status.worktree_exists && status.current_branch.as_deref() != Some(self.branch.as_str())
        })
    }

    pub fn pr_head_branch(&self) -> &str {
        self.git_status
            .as_ref()
            .and_then(|status| status.current_branch.as_deref())
            .filter(|current| {
                !current.is_empty() && *current != self.branch && *current != self.base_branch
            })
            .unwrap_or(&self.branch)
    }

    pub fn checkout_mismatch_explanation(&self) -> Option<String> {
        if !self.has_checkout_mismatch()
            && self.runtime_projection.health != RuntimeHealth::CheckoutMismatch
        {
            return None;
        }
        let expected = self.branch.as_str();
        let observed = self.git_status.as_ref().and_then(|status| {
            status
                .current_branch
                .as_deref()
                .map(|branch| format!("Worktree on {branch}; expected {expected}"))
        });
        Some(observed.unwrap_or_else(|| format!("Worktree detached; expected {expected}")))
    }

    pub fn has_missing_git_substrate(&self) -> bool {
        self.has_missing_worktree() || self.has_missing_branch()
    }

    pub fn apply_git_status(&mut self, mut status: GitStatus) {
        if let Some(current) = status
            .current_branch
            .as_deref()
            .filter(|current| {
                status.worktree_exists && !status.branch_exists && !current.is_empty()
            })
            .filter(|current| *current != self.branch && *current != self.base_branch)
        {
            self.branch = current.to_string();
            status.branch_exists = true;
        }

        if status.worktree_exists {
            self.remove_side_flag(SideFlag::WorktreeMissing);
            self.clear_live_status_if(LiveStatusKind::WorktreeMissing);
        } else {
            self.mark_resource_missing(SideFlag::WorktreeMissing);
        }

        if status.branch_exists {
            self.remove_side_flag(SideFlag::BranchMissing);
        } else {
            self.mark_resource_missing(SideFlag::BranchMissing);
        }

        if status.dirty || status.untracked_files > 0 {
            self.add_side_flag(SideFlag::Dirty);
        } else {
            self.remove_side_flag(SideFlag::Dirty);
        }

        if status.conflicted {
            self.add_side_flag(SideFlag::Conflicted);
        } else {
            self.remove_side_flag(SideFlag::Conflicted);
        }

        if status.has_unpushed_work() {
            self.add_side_flag(SideFlag::Unpushed);
        } else {
            self.remove_side_flag(SideFlag::Unpushed);
        }

        self.git_status = Some(status);
        self.refresh_runtime_projection();
    }

    pub fn apply_tmux_status(&mut self, status: Option<TmuxStatus>) {
        match status.as_ref() {
            Some(status) if status.exists => {
                self.remove_side_flag(SideFlag::TmuxMissing);
                self.clear_live_status_if(LiveStatusKind::TmuxMissing);
            }
            Some(_) | None => {
                if self.skip_interactive_agent() {
                    self.remove_side_flag(SideFlag::TmuxMissing);
                    self.clear_live_status_if(LiveStatusKind::TmuxMissing);
                } else {
                    self.mark_resource_missing(SideFlag::TmuxMissing);
                }
            }
        }

        self.tmux_status = status;
        self.refresh_runtime_projection();
    }

    pub fn apply_task_window_status(&mut self, status: Option<TaskWindowStatus>) {
        match status.as_ref() {
            Some(status) if status.exists && status.points_at_expected_path => {
                self.remove_side_flag(SideFlag::TaskWindowMissing);
                self.clear_live_status_if(LiveStatusKind::TaskWindowMissing);
            }
            Some(_) | None => {
                if self.skip_interactive_agent() {
                    self.remove_side_flag(SideFlag::TaskWindowMissing);
                    self.clear_live_status_if(LiveStatusKind::TaskWindowMissing);
                } else {
                    self.mark_resource_missing(SideFlag::TaskWindowMissing);
                }
            }
        }

        self.task_window_status = status;
        self.refresh_runtime_projection();
    }

    fn live_reports_unrefuted_missing_substrate(&self, ignores_tmux: bool) -> bool {
        let Some(live) = self.live_status.as_ref() else {
            return false;
        };
        if ignores_tmux
            && matches!(
                live.kind,
                LiveStatusKind::TmuxMissing | LiveStatusKind::TaskWindowMissing
            )
        {
            return false;
        }
        match live.kind {
            LiveStatusKind::TmuxMissing => !self.durable_tmux_present(),
            LiveStatusKind::TaskWindowMissing => !self.durable_task_window_present(),
            LiveStatusKind::WorktreeMissing => !self.durable_worktree_present(),
            other => other.is_missing_substrate(),
        }
    }

    fn live_reports_unrefuted_worktree_missing(&self) -> bool {
        self.live_status
            .as_ref()
            .is_some_and(|live| live.kind == LiveStatusKind::WorktreeMissing)
            && !self.durable_worktree_present()
    }

    fn durable_tmux_present(&self) -> bool {
        self.tmux_status
            .as_ref()
            .is_some_and(|status| status.exists)
    }

    fn durable_task_window_present(&self) -> bool {
        self.task_window_status
            .as_ref()
            .is_some_and(|status| status.exists && status.points_at_expected_path)
    }

    fn durable_worktree_present(&self) -> bool {
        self.git_status
            .as_ref()
            .is_some_and(|status| status.worktree_exists)
    }

    pub(crate) fn clear_live_status_if(&mut self, kind: LiveStatusKind) {
        if self
            .live_status
            .as_ref()
            .is_some_and(|live| live.kind == kind)
        {
            self.live_status = None;
            self.live_status_observed_at = None;
        }
    }

    pub(crate) fn refresh_runtime_projection(&mut self) {
        self.refresh_runtime_projection_from_source(RuntimeObservationSource::Unknown);
    }

    pub fn refresh_runtime_projection_from_source(&mut self, source: RuntimeObservationSource) {
        self.runtime_projection = crate::runtime::reconcile_runtime_for_task(
            &crate::runtime::ObservedTaskRuntime {
                git_status: self.git_status.clone(),
                tmux_status: self.tmux_status.clone(),
                task_window_status: self.task_window_status.clone(),
            },
            &self.branch,
            self.skip_interactive_agent(),
            SystemTime::now(),
            source,
        );
    }

    pub fn record_runtime_probe_failure(
        &mut self,
        source: RuntimeObservationSource,
        error: impl Into<String>,
    ) {
        let previous_health = self.runtime_projection.health;
        self.runtime_projection = RuntimeProjection::with_observation_error(
            previous_health,
            SystemTime::now(),
            source,
            error,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_task() -> Task {
        Task::new(
            TaskId::new("task-kind"),
            "web",
            "kind",
            "Kind task",
            "ajax/kind",
            "main",
            "/tmp/worktrees/kind",
            "ajax-web-kind",
            "task",
            AgentClient::Codex,
        )
    }

    #[test]
    fn kind_is_chat_exactly_when_interactive_agent_is_skipped() {
        let mut task = sample_task();
        assert_eq!(task.kind(), TaskKind::TerminalAgent);

        task.set_skip_interactive_agent(true);
        assert_eq!(task.kind(), TaskKind::Chat);

        task.set_skip_interactive_agent(false);
        assert_eq!(task.kind(), TaskKind::TerminalAgent);
    }

    #[test]
    fn copy_activity_from_copies_only_activity_fields() {
        let mut target = sample_task();
        let mut source = sample_task();
        source.title = "Renamed elsewhere".to_string();
        source.lifecycle_status = LifecycleStatus::Reviewable;
        source.agent_status = AgentRuntimeStatus::Running;
        source.live_status = Some(LiveObservation::new(
            LiveStatusKind::AgentRunning,
            "agent running",
        ));
        source.add_side_flag(SideFlag::AgentRunning);

        target.copy_activity_from(&source);

        assert_eq!(target.agent_status, AgentRuntimeStatus::Running);
        assert_eq!(
            target.live_status.as_ref().map(|status| status.kind),
            Some(LiveStatusKind::AgentRunning)
        );
        assert!(target.has_side_flag(SideFlag::AgentRunning));
        assert_eq!(target.title, "Kind task");
        assert_ne!(target.lifecycle_status, LifecycleStatus::Reviewable);
    }
}

use ajax_core::{
    commands::{self, CommandContext},
    models::{AgentAttempt, GitStatus, SideFlag, Task, TmuxStatus},
    output::{InboxResponse, ReposResponse, TaskCard},
    registry::Registry,
};
use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::slices::actions::{browser_actions, WebAction};

#[derive(Serialize)]
pub struct BrowserCockpitView {
    pub backend: BrowserBackend,
    pub repos: ReposResponse,
    pub cards: Vec<BrowserTaskCard>,
    pub inbox: InboxResponse,
}

#[derive(Serialize)]
pub struct BrowserBackend {
    pub authority: &'static str,
    pub control_enabled: bool,
    pub warning: Option<&'static str>,
}

#[derive(Serialize)]
pub struct BrowserTaskCard {
    pub id: String,
    pub qualified_handle: String,
    pub repo: String,
    pub title: String,
    pub status: ajax_core::ui_state::TaskStatus,
    pub status_explanation: Option<String>,
    pub attention: ajax_core::ui_state::AttentionBand,
    pub last_activity_unix_secs: u64,
    pub actions: Vec<WebAction>,
    pub session_capable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git: Option<BrowserTaskCardGit>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BrowserTaskCardGit {
    pub unpushed_commits: u32,
    pub dirty: bool,
}

pub fn browser_cockpit_json<R: Registry>(
    context: &CommandContext<R>,
) -> Result<String, serde_json::Error> {
    serde_json::to_string(&browser_cockpit_view(context))
}

pub fn browser_cockpit_view<R: Registry>(context: &CommandContext<R>) -> BrowserCockpitView {
    let view = commands::cockpit_view(context);
    BrowserCockpitView {
        backend: BrowserBackend {
            authority: "host-native",
            control_enabled: true,
            warning: None,
        },
        repos: view.repos,
        cards: view
            .cards
            .iter()
            .map(|card| browser_task_card(context, card))
            .collect(),
        inbox: view.inbox,
    }
}

fn session_capable(task: Option<&Task>) -> bool {
    task.is_some_and(|task| {
        task.skip_interactive_agent()
            && ajax_core::adapters::acp_launch_for_agent(task.selected_agent).is_some()
    })
}

fn task_card_git(task: Option<&Task>) -> Option<BrowserTaskCardGit> {
    let task = task?;
    let git = task.git_status.as_ref();
    let mut unpushed = git
        .filter(|status| status.has_unpushed_work())
        .map(|status| status.unpushed_commits.max(status.ahead).max(1))
        .unwrap_or_else(|| git.map(|status| status.unpushed_commits).unwrap_or(0));
    if task.has_side_flag(SideFlag::Unpushed) {
        unpushed = unpushed.max(1);
    }
    let mut dirty = git.is_some_and(|status| status.dirty || status.untracked_files > 0);
    if task.has_side_flag(SideFlag::Dirty) {
        dirty = true;
    }
    if unpushed == 0 && !dirty {
        return None;
    }
    Some(BrowserTaskCardGit {
        unpushed_commits: unpushed,
        dirty,
    })
}

fn browser_task_card<R: Registry>(context: &CommandContext<R>, card: &TaskCard) -> BrowserTaskCard {
    let task = context.registry.get_task(&card.id);
    BrowserTaskCard {
        session_capable: session_capable(task),
        git: task_card_git(task),
        id: card.id.as_str().to_string(),
        qualified_handle: card.qualified_handle.clone(),
        repo: repo_of_handle(&card.qualified_handle),
        title: card.title.clone(),
        status: card.status,
        status_explanation: card.status_explanation.clone(),
        attention: card.attention,
        last_activity_unix_secs: unix_secs(card.last_activity_at),
        actions: browser_actions(context, card),
    }
}

fn repo_of_handle(qualified_handle: &str) -> String {
    qualified_handle.split_once('/').map_or_else(
        || qualified_handle.to_string(),
        |(repo, _)| repo.to_string(),
    )
}

#[derive(Serialize)]
pub struct BrowserTaskDetail {
    pub qualified_handle: String,
    pub repo: String,
    pub title: String,
    pub branch: String,
    pub base_branch: String,
    pub worktree_path: String,
    pub tmux_session: String,
    pub lifecycle: String,
    pub agent: String,
    pub agent_status: String,
    pub ci_agent_delivery: Option<ajax_core::agent_notification::AgentNotificationDelivery>,
    pub status: ajax_core::ui_state::TaskStatus,
    pub status_explanation: Option<String>,
    pub runtime_observation_error: Option<String>,
    pub actions: Vec<WebAction>,
    pub live_status_kind: Option<String>,
    pub live_status_summary: Option<String>,
    pub agent_activity: Option<String>,
    pub git: Option<GitStatus>,
    pub tmux: Option<TmuxStatus>,
    pub annotations: Vec<String>,
    pub created_unix_secs: u64,
    pub last_activity_unix_secs: u64,
    pub agent_attempts: Vec<BrowserAgentAttempt>,
    pub session_capable: bool,
}

#[derive(Serialize)]
pub struct BrowserAgentAttempt {
    pub started_unix_secs: u64,
    pub completed_unix_secs: Option<u64>,
    pub outcome: String,
}

pub fn browser_task_detail_view<R: Registry>(
    context: &CommandContext<R>,
    qualified_handle: &str,
) -> Option<BrowserTaskDetail> {
    let view = commands::cockpit_view(context);
    let card = view
        .cards
        .iter()
        .find(|card| card.qualified_handle == qualified_handle)?;
    let task = context.registry.get_task(&card.id)?;
    let actions = browser_actions(context, card);

    Some(BrowserTaskDetail {
        session_capable: session_capable(Some(task)),
        qualified_handle: task.qualified_handle(),
        repo: task.repo.clone(),
        title: task.title.clone(),
        branch: task.branch.clone(),
        base_branch: task.base_branch.clone(),
        worktree_path: task.worktree_path.display().to_string(),
        tmux_session: task.tmux_session.clone(),
        lifecycle: format!("{:?}", task.lifecycle_status),
        agent: format!("{:?}", task.selected_agent),
        agent_status: format!("{:?}", task.agent_status),
        ci_agent_delivery: ajax_core::agent_notification::delivery_for_task(task),
        status: card.status,
        status_explanation: card.status_explanation.clone(),
        runtime_observation_error: task.runtime_projection.observation_error.clone(),
        actions,
        live_status_kind: task
            .live_status
            .as_ref()
            .map(|live| format!("{:?}", live.kind)),
        live_status_summary: task.live_status.as_ref().map(|live| live.summary.clone()),
        agent_activity: task.live_status.as_ref().map(|live| live.summary.clone()),
        git: task.git_status.clone(),
        tmux: task.tmux_status.clone(),
        annotations: task
            .annotations
            .iter()
            .map(|annotation| format!("{annotation:?}"))
            .collect(),
        created_unix_secs: unix_secs(task.created_at),
        last_activity_unix_secs: unix_secs(task.last_activity_at),
        agent_attempts: task
            .agent_attempts
            .iter()
            .map(browser_agent_attempt)
            .collect(),
    })
}

fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn browser_agent_attempt(attempt: &AgentAttempt) -> BrowserAgentAttempt {
    BrowserAgentAttempt {
        started_unix_secs: unix_secs(attempt.started_at),
        completed_unix_secs: attempt.finished_at.map(unix_secs),
        outcome: format!("{:?}", attempt.status),
    }
}

#[cfg(test)]
pub(crate) mod tests;

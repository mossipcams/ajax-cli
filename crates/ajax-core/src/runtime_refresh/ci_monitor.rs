use crate::{
    adapters::{
        github::{OpenPrStatus, PrMergeability},
        CiChecksObservation, CiChecksReport, CiChecksState, CommandRunner, GithubChecksAdapter,
    },
    agent_notification::{
        AgentNotification, AgentNotificationDelivery, CiFailedCheck, CI_MONITOR_STATE_KEY,
    },
    commands::CommandContext,
    diff_review::{stored_pull_requests, PullRequestRef, PullRequestState, AJAX_PULL_REQUESTS_KEY},
    models::Task,
    registry::Registry,
};
use serde::{Deserialize, Serialize};

mod delegate_groups;

use self::delegate_groups::OpenDelegateGroups;

const ACTIVE_CHECK_INTERVAL_SECS: u64 = 10;
const DISCOVERY_INTERVAL_SECS: u64 = 300;
const FOLLOW_UP_AFTER_SECS: u64 = 900;
const MAX_AUTO_PROMPTS: u32 = 4;
const FOLLOW_UP_MARKER: &str = ":follow-up-";
type RepoStatuses = std::collections::BTreeMap<String, Vec<OpenPrStatus>>;
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CiAttemptStatus {
    #[default]
    Unobserved,
    Pending,
    Failed,
    Passed,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CiMonitorState {
    pub pr_number: Option<u64>,
    pub head_sha: Option<String>,
    pub status: CiAttemptStatus,
    pub failed_checks: Vec<CiFailedCheck>,
    pub check_identities: Vec<String>,
    pub has_pending: bool,
    pub last_pr_discovery_at: Option<u64>,
    pub last_check_probe_at: Option<u64>,
    pub episode_id: Option<String>,
    pub last_failure_identities: Vec<String>,
    pub saw_pending_after_failure: bool,
    pub last_notified_failure: Option<String>,
    pub delivery: Option<AgentNotificationDelivery>,
    pub merge_conflict: bool,
    pub prompted_at: Option<u64>,
    pub prompt_streak: u32,
    pub delegate_group_open: bool,
}

pub(crate) fn load_state(task: &Task) -> CiMonitorState {
    let mut state: CiMonitorState = task
        .metadata
        .get(CI_MONITOR_STATE_KEY)
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default();
    if state.last_check_probe_at.is_none() {
        state.last_check_probe_at = task
            .metadata
            .get("ci_checks_probed_at")
            .and_then(|value| value.parse().ok());
    }
    if state.last_pr_discovery_at.is_none() {
        state.last_pr_discovery_at = state.last_check_probe_at;
    }
    if state.status == CiAttemptStatus::Unobserved
        && task
            .live_status
            .as_ref()
            .is_some_and(super::github_checks::is_github_ci_failure)
    {
        state.status = CiAttemptStatus::Failed;
    }
    state
}

pub(crate) fn store_state(task: &mut Task, state: &CiMonitorState) -> bool {
    let Ok(json) = serde_json::to_string(state) else {
        return false;
    };
    if task.metadata.get(CI_MONITOR_STATE_KEY) == Some(&json) {
        return false;
    }
    task.metadata.insert(CI_MONITOR_STATE_KEY.to_string(), json);
    true
}

pub(super) fn refresh_ci_monitor<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    now: u64,
    task_snapshots: &[Task],
    changed: &mut bool,
) {
    let github = GithubChecksAdapter::new("gh");
    let mut statuses = RepoStatuses::new();
    let delegate_groups = OpenDelegateGroups::load(&context.runtime_paths.state_db);
    for snapshot in task_snapshots {
        let Some(mut task) = context
            .registry
            .get_task_mut(&snapshot.id)
            .map(|task| task.clone())
        else {
            continue;
        };
        let previous = task.clone();
        refresh_task(
            &mut task,
            runner,
            &github,
            now,
            &mut statuses,
            &delegate_groups,
        );
        if task != previous {
            if let Some(stored) = context.registry.get_task_mut(&snapshot.id) {
                *stored = task;
                *changed = true;
            }
        }
    }
}

fn refresh_task(
    task: &mut Task,
    runner: &mut impl CommandRunner,
    github: &GithubChecksAdapter,
    now: u64,
    statuses: &mut RepoStatuses,
    delegate_groups: &OpenDelegateGroups,
) {
    if super::github_checks::github_probe_is_retired(task) {
        retire(task);
        return;
    }
    let mut state = load_state(task);
    state.delegate_group_open = delegate_groups.open_for(&task.qualified_handle());
    store_state(task, &state);
    let open_pr = discover_open_pr(task, runner, github, now, &mut state);
    reconcile_lifecycle_from_prs(task);
    let Some(pr) = open_pr else {
        retire_attempt(task, &mut state);
        store_state(task, &state);
        return;
    };
    refresh_open_pr(task, runner, github, now, &pr, state, statuses);
}

fn discover_open_pr(
    task: &mut Task,
    runner: &mut impl CommandRunner,
    github: &GithubChecksAdapter,
    now: u64,
    state: &mut CiMonitorState,
) -> Option<PullRequestRef> {
    let due = state
        .last_pr_discovery_at
        .is_none_or(|at| now.saturating_sub(at) >= DISCOVERY_INTERVAL_SECS);
    if due {
        let command = github.pr_list(
            &task.worktree_path.display().to_string(),
            task.pr_head_branch(),
        );
        match GithubChecksAdapter::parse_pr_list(&runner.run(&command)) {
            Ok(prs) => {
                task.metadata.insert(
                    AJAX_PULL_REQUESTS_KEY.to_string(),
                    serde_json::to_string(&prs).unwrap_or_else(|_| "[]".to_string()),
                );
                task.metadata
                    .remove(super::github_checks::CI_PROBE_ERROR_KEY);
            }
            Err(error) => {
                task.metadata
                    .insert(super::github_checks::CI_PROBE_ERROR_KEY.to_string(), error);
            }
        }
        state.last_pr_discovery_at = Some(now);
    }
    stored_pull_requests(task)
        .into_iter()
        .filter(|pr| pr.state == PullRequestState::Open)
        .max_by_key(|pr| pr.number)
}

fn refresh_open_pr(
    task: &mut Task,
    runner: &mut impl CommandRunner,
    github: &GithubChecksAdapter,
    now: u64,
    pr: &PullRequestRef,
    state: CiMonitorState,
    statuses: &mut RepoStatuses,
) {
    let Some(_) = pr.head_sha.as_deref().filter(|sha| !sha.trim().is_empty()) else {
        store_state(task, &state);
        return;
    };
    if !checks_due(&state, now) {
        store_state(task, &state);
        return;
    }
    let rows = match repo_statuses(task, runner, github, statuses) {
        Ok(rows) => rows,
        Err(error) => {
            let report = CiChecksReport {
                state: CiChecksState::Unobservable,
                failed_checks: Vec::new(),
                check_identities: Vec::new(),
                has_pending: false,
                error: Some(error),
            };
            let _ = reduce_report(task, pr, report, now);
            return;
        }
    };
    let Some(status) = rows
        .iter()
        .find(|status| status.pr.number == pr.number)
        .cloned()
    else {
        // The PR left the open list (merged or closed): rediscover on the next tick.
        let mut state = load_state(task);
        state.last_pr_discovery_at = None;
        state.last_check_probe_at = None;
        task.metadata.remove("ci_checks_probed_at");
        store_state(task, &state);
        return;
    };
    let _ = reduce_report(task, &status.pr, status.report, now);
    apply_mergeability(task, status.mergeable);
}

fn repo_statuses<'a>(
    task: &Task,
    runner: &mut impl CommandRunner,
    github: &GithubChecksAdapter,
    statuses: &'a mut RepoStatuses,
) -> Result<&'a [OpenPrStatus], String> {
    if !statuses.contains_key(&task.repo) {
        let command = github.open_pr_statuses(&task.worktree_path.display().to_string());
        let rows = GithubChecksAdapter::parse_open_pr_statuses(&runner.run(&command))?;
        statuses.insert(task.repo.clone(), rows);
    }
    Ok(statuses.get(&task.repo).map_or(&[], Vec::as_slice))
}

fn apply_mergeability(task: &mut Task, mergeable: PrMergeability) {
    let mut state = load_state(task);
    match mergeable {
        PrMergeability::Conflicting => state.merge_conflict = true,
        PrMergeability::Mergeable => {
            state.merge_conflict = false;
            if state.status == CiAttemptStatus::Passed {
                state.prompt_streak = 0;
            }
        }
        PrMergeability::Unknown => return,
    }
    store_state(task, &state);
}

fn checks_due(state: &CiMonitorState, now: u64) -> bool {
    if state.status == CiAttemptStatus::Unobserved && state.last_check_probe_at.is_none() {
        return true;
    }
    let interval = match state.status {
        CiAttemptStatus::Pending | CiAttemptStatus::Failed => ACTIVE_CHECK_INTERVAL_SECS,
        CiAttemptStatus::Passed | CiAttemptStatus::Unobserved => DISCOVERY_INTERVAL_SECS,
    };
    state
        .last_check_probe_at
        .is_none_or(|at| now.saturating_sub(at) >= interval)
}

fn retire(task: &mut Task) {
    let mut state = load_state(task);
    retire_attempt(task, &mut state);
    state.last_pr_discovery_at = None;
    if state == CiMonitorState::default() && !task.metadata.contains_key(CI_MONITOR_STATE_KEY) {
        return;
    }
    store_state(task, &state);
}

fn retire_attempt(task: &mut Task, state: &mut CiMonitorState) {
    let discovery = state.last_pr_discovery_at;
    *state = CiMonitorState {
        last_pr_discovery_at: discovery,
        ..CiMonitorState::default()
    };
    super::github_checks::clear_github_ci_evidence(task);
}

pub(crate) fn reduce_report(
    task: &mut Task,
    pr: &PullRequestRef,
    report: CiChecksReport,
    observed_at: u64,
) -> bool {
    let previous = load_state(task);
    let mut state = previous.clone();
    let head_sha = pr.head_sha.clone().unwrap_or_default();
    let new_attempt =
        state.pr_number != Some(pr.number) || state.head_sha.as_deref() != Some(head_sha.as_str());
    if new_attempt {
        let discovery = state.last_pr_discovery_at;
        let prompt_streak = if state.pr_number == Some(pr.number) {
            state.prompt_streak
        } else {
            0
        };
        state = CiMonitorState {
            pr_number: Some(pr.number),
            head_sha: Some(head_sha),
            last_pr_discovery_at: discovery,
            prompt_streak,
            ..CiMonitorState::default()
        };
    }
    let episode_previous = if new_attempt {
        CiMonitorState::default()
    } else {
        previous.clone()
    };
    state.last_check_probe_at = Some(observed_at);
    task.metadata
        .insert("ci_checks_probed_at".to_string(), observed_at.to_string());
    apply_report(task, &mut state, &episode_previous, report);
    store_state(task, &state) || state != previous
}

fn apply_report(
    task: &mut Task,
    state: &mut CiMonitorState,
    previous: &CiMonitorState,
    report: CiChecksReport,
) {
    if report.state == CiChecksState::Unobservable {
        if let Some(error) = report.error {
            task.metadata
                .insert(super::github_checks::CI_PROBE_ERROR_KEY.to_string(), error);
        }
        return;
    }
    task.metadata
        .remove(super::github_checks::CI_PROBE_ERROR_KEY);
    state.failed_checks = report.failed_checks;
    state.check_identities = report.check_identities;
    state.has_pending = report.has_pending;
    match report.state {
        CiChecksState::Failed => apply_failed(task, state, previous),
        CiChecksState::Pending => apply_pending(task, state),
        CiChecksState::Healthy => apply_healthy(task, state),
        CiChecksState::Unobservable => unreachable!("handled above"),
    }
}

pub(crate) fn rerun_in_progress(state: &CiMonitorState) -> bool {
    state.saw_pending_after_failure
        && (state.status == CiAttemptStatus::Pending || state.has_pending)
}

pub(crate) fn checks_in_flight(state: &CiMonitorState) -> bool {
    state.status == CiAttemptStatus::Pending || rerun_in_progress(state)
}

fn apply_failed(task: &mut Task, state: &mut CiMonitorState, previous: &CiMonitorState) {
    let summary = state
        .failed_checks
        .iter()
        .map(|check| check.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if !rerun_in_progress(state) {
        super::github_checks::apply_github_checks_observation(
            task,
            CiChecksObservation::Failed { summary },
            std::time::SystemTime::now(),
        );
    }
    state.status = CiAttemptStatus::Failed;
    if task.lifecycle_status == crate::models::LifecycleStatus::Mergeable {
        let _ = crate::lifecycle::mark_reviewable(task);
    }
    let first_episode = previous.episode_id.is_none();
    let distinct_rerun = previous.saw_pending_after_failure
        && !state.check_identities.is_empty()
        && state.check_identities != previous.last_failure_identities;
    if first_episode || (distinct_rerun && !state.has_pending) {
        start_episode(task, state);
    }
}

fn start_episode(task: &Task, state: &mut CiMonitorState) {
    let identities = if state.check_identities.is_empty() {
        state
            .failed_checks
            .iter()
            .map(|check| check.name.clone())
            .collect()
    } else {
        state.check_identities.clone()
    };
    state.episode_id = Some(format!(
        "ci-failed:{}:{}:{}:{}",
        task.id.as_str(),
        state.pr_number.unwrap_or_default(),
        state.head_sha.as_deref().unwrap_or_default(),
        identities.join(",")
    ));
    state.last_failure_identities = state.check_identities.clone();
    state.saw_pending_after_failure = false;
    state.delivery = None;
}

fn apply_pending(task: &mut Task, state: &mut CiMonitorState) {
    if state.episode_id.is_some() {
        state.saw_pending_after_failure = true;
    }
    apply_observation(
        task,
        state,
        CiAttemptStatus::Pending,
        CiChecksObservation::Pending,
    );
}

fn apply_healthy(task: &mut Task, state: &mut CiMonitorState) {
    state.has_pending = false;
    apply_observation(
        task,
        state,
        CiAttemptStatus::Passed,
        CiChecksObservation::Healthy,
    );
    if task.lifecycle_status == crate::models::LifecycleStatus::Reviewable
        && !task.has_side_flag(crate::models::SideFlag::Dirty)
        && !task.has_side_flag(crate::models::SideFlag::Conflicted)
        && !task.has_side_flag(crate::models::SideFlag::TestsFailed)
    {
        let _ = crate::lifecycle::mark_mergeable(task);
    }
}

fn reconcile_lifecycle_from_prs(task: &mut Task) {
    use crate::diff_review::{stored_pull_requests, PullRequestState};
    use crate::models::LifecycleStatus;

    let prs = stored_pull_requests(task);
    let has_merged = crate::lifecycle::current_merged_pull_request(task).is_some();
    let has_open = prs.iter().any(|pr| pr.state == PullRequestState::Open);

    if has_merged
        && !has_open
        && matches!(
            task.lifecycle_status,
            LifecycleStatus::Active | LifecycleStatus::Reviewable | LifecycleStatus::Mergeable
        )
    {
        let _ = crate::lifecycle::mark_merged(task);
        task.annotations = crate::attention::annotate(task);
        return;
    }

    if has_open
        && task.lifecycle_status == LifecycleStatus::Active
        && task.agent_status == crate::models::AgentRuntimeStatus::Done
        && !task.has_side_flag(crate::models::SideFlag::AgentRunning)
        && !task.has_side_flag(crate::models::SideFlag::NeedsInput)
    {
        let _ = crate::lifecycle::mark_reviewable(task);
        task.annotations = crate::attention::annotate(task);
    }
}

fn apply_observation(
    task: &mut Task,
    state: &mut CiMonitorState,
    status: CiAttemptStatus,
    observation: CiChecksObservation,
) {
    state.status = status;
    super::github_checks::apply_github_checks_observation(
        task,
        observation,
        std::time::SystemTime::now(),
    );
}

pub fn pending_notification(task: &Task) -> Option<AgentNotification> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    pending_notification_at(task, now)
}

fn pending_notification_at(task: &Task, now: u64) -> Option<AgentNotification> {
    let state = load_state(task);
    if state.prompt_streak >= MAX_AUTO_PROMPTS {
        return None;
    }
    let notification = current_problem(task, &state)?;
    let notified = state.last_notified_failure.as_deref().map(notified_episode);
    if notified != Some(notification.id()) {
        return Some(notification);
    }
    if state.delegate_group_open {
        return None;
    }
    let due = state
        .prompted_at
        .is_some_and(|at| now.saturating_sub(at) >= FOLLOW_UP_AFTER_SECS);
    due.then(|| AgentNotification::FollowUp {
        episode_id: format!(
            "{}{FOLLOW_UP_MARKER}{}",
            notification.id(),
            state.prompt_streak
        ),
        attempt: state.prompt_streak,
        original: Box::new(notification),
    })
}

fn notified_episode(id: &str) -> &str {
    id.split_once(FOLLOW_UP_MARKER)
        .map_or(id, |(episode, _)| episode)
}

fn current_problem(task: &Task, state: &CiMonitorState) -> Option<AgentNotification> {
    if state.merge_conflict {
        let pr_number = state.pr_number?;
        let head_sha = state.head_sha.clone()?;
        return Some(AgentNotification::MergeConflict {
            episode_id: format!("merge-conflict:{}:{pr_number}:{head_sha}", task.id.as_str()),
            task_id: task.id.clone(),
            pr_number,
            head_sha,
        });
    }
    let episode_id = state.episode_id.clone()?;
    if state.status != CiAttemptStatus::Failed || checks_in_flight(state) {
        return None;
    }
    Some(AgentNotification::CiFailed {
        episode_id,
        task_id: task.id.clone(),
        pr_number: state.pr_number?,
        head_sha: state.head_sha.clone()?,
        failed_checks: state.failed_checks.clone(),
    })
}

#[cfg(test)]
mod delegate_group_tests;
#[cfg(test)]
mod tests;

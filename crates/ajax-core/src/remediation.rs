use crate::{
    adapters::{CommandOutput, CommandRunner, TmuxAdapter},
    commands::CommandContext,
    diff_review::{stored_pull_requests, PullRequestState},
    models::{
        LifecycleStatus::{Error, Merged, Orphaned, Removed, Removing, TeardownIncomplete},
        LiveStatusClass, LiveStatusKind, SideFlag, Task, TaskKind,
    },
    operation::has_open_pull_request,
    registry::Registry,
};

pub const FIX_CI: &str = "fix-ci";
pub const RESOLVE_MERGE_CONFLICTS: &str = "resolve-merge-conflicts";
pub const CREATE_PR: &str = "create-pr";
pub const MERGE_PR: &str = "merge-pr";

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RemediationOption {
    pub id: String,
    pub label: String,
    pub skill_name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RemediationError {
    UnknownRemediation(String),
    TaskNotFound(String),
    UnsupportedCapability(&'static str),
    CommandRun(String),
}

pub fn remediations_for_task(task: &Task) -> Vec<RemediationOption> {
    [
        (
            has_merge_conflict(task),
            RESOLVE_MERGE_CONFLICTS,
            "Resolve merge conflicts",
        ),
        (has_ci_failure(task), FIX_CI, "Fix CI"),
        (offers_create_pr(task), CREATE_PR, "Create PR"),
        (
            is_open_chat_task(task) && has_open_pull_request(task),
            MERGE_PR,
            "Merge PR",
        ),
    ]
    .into_iter()
    .filter(|(offered, ..)| *offered)
    .map(|(_, id, label)| RemediationOption {
        id: id.to_string(),
        label: label.to_string(),
        skill_name: skill_name(id).unwrap_or_default().to_string(),
    })
    .collect()
}

pub fn is_remediation_action(action: &str) -> bool {
    action == FIX_CI || action == RESOLVE_MERGE_CONFLICTS || action == CREATE_PR
}

fn offers_create_pr(task: &Task) -> bool {
    is_open_chat_task(task)
        && !matches!(
            task.lifecycle_status,
            Removing | TeardownIncomplete | Error | Orphaned
        )
        && task
            .git_status
            .as_ref()
            .is_some_and(|git| git.dirty || git.has_unpushed_work())
        && !agent_is_running(task)
        && stored_pull_requests(task)
            .iter()
            .all(|pr| pr.state != PullRequestState::Open)
        && crate::lifecycle::current_merged_pull_request(task).is_none()
}

fn live_kind(task: &Task) -> Option<LiveStatusKind> {
    task.live_status.as_ref().map(|live| live.kind)
}

fn agent_is_running(task: &Task) -> bool {
    task.has_side_flag(SideFlag::AgentRunning)
        || live_kind(task).is_some_and(|kind| kind.class() == LiveStatusClass::Running)
}

fn is_open_chat_task(task: &Task) -> bool {
    task.kind() == TaskKind::Chat && !matches!(task.lifecycle_status, Merged | Removed)
}

fn has_merge_conflict(task: &Task) -> bool {
    task.has_side_flag(SideFlag::Conflicted)
        || task.git_status.as_ref().is_some_and(|s| s.conflicted)
        || live_kind(task) == Some(LiveStatusKind::MergeConflict)
}

fn has_ci_failure(task: &Task) -> bool {
    task.has_side_flag(SideFlag::TestsFailed) || live_kind(task) == Some(LiveStatusKind::CiFailed)
}

pub fn format_brief(remediation_id: &str, task: &Task, skill_path: &str) -> Option<String> {
    let handle = task.qualified_handle();
    let base = task.base_branch.as_str();
    match remediation_id {
        FIX_CI => Some(format!(
            "Use the gh-fix-ci skill at {skill_path} for task {handle}. \
             Inspect failing GitHub Actions checks for this branch's PR, summarize failures, \
             propose a fix plan, and implement only after approval."
        )),
        RESOLVE_MERGE_CONFLICTS => Some(format!(
            "Use the resolve-merge-conflicts skill at {skill_path} for task {handle} \
             (base branch {base}). Compare ancestor, ours, and theirs for each conflicted file; \
             preserve valid behavior from both sides; run project validation before finishing."
        )),
        CREATE_PR => Some(format!(
            "Create a pull request for task {handle} (base branch {base}). Commit any uncommitted \
             work on this branch, push the branch, then open a pull request for it with \
             `gh pr create`: use a conventional-commit title (type(scope): summary) and a body \
             that summarizes the change. Report the pull request URL when done."
        )),
        _ => None,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemediationOutcome {
    pub state_changed: bool,
    pub output: String,
}

pub fn chat_remediation_brief<R: Registry>(
    context: &CommandContext<R>,
    task_handle: &str,
    remediation_id: &str,
    skill_path: impl FnOnce(&str) -> Option<String>,
) -> Result<(Task, String), RemediationError> {
    let unknown = || RemediationError::UnknownRemediation(remediation_id.to_string());
    let skill = (remediation_id != CREATE_PR)
        .then(|| skill_name(remediation_id).ok_or_else(unknown))
        .transpose()?;
    let task = find_task(context, task_handle)?;
    let skill_path = match skill {
        Some(name) => skill_path(name).ok_or(RemediationError::UnsupportedCapability(
            "required agent skill is not installed on the companion host",
        ))?,
        None => String::new(),
    };
    let brief = format_brief(remediation_id, task, &skill_path).ok_or_else(unknown)?;
    Ok((task.clone(), brief))
}

fn find_task<'a, R: Registry>(
    context: &'a CommandContext<R>,
    task_handle: &str,
) -> Result<&'a Task, RemediationError> {
    context
        .registry
        .list_tasks()
        .into_iter()
        .find(|task| task.qualified_handle() == task_handle)
        .ok_or_else(|| RemediationError::TaskNotFound(task_handle.to_string()))
}

fn skill_name(remediation_id: &str) -> Option<&'static str> {
    match remediation_id {
        FIX_CI => Some("gh-fix-ci"),
        RESOLVE_MERGE_CONFLICTS => Some("resolve-merge-conflicts"),
        _ => None,
    }
}

pub fn execute_remediation<R: Registry>(
    context: &mut CommandContext<R>,
    runner: &mut impl CommandRunner,
    task_handle: &str,
    remediation_id: &str,
    skill_path: &str,
) -> Result<RemediationOutcome, RemediationError> {
    let unknown = || RemediationError::UnknownRemediation(remediation_id.to_string());
    if !is_remediation_action(remediation_id) {
        return Err(unknown());
    }

    let task = find_task(context, task_handle)?;

    let brief = format_brief(remediation_id, task, skill_path).ok_or_else(unknown)?;

    let tmux = TmuxAdapter::new("tmux");
    if !task.tmux_status.as_ref().is_some_and(|s| s.exists) {
        return Err(RemediationError::UnsupportedCapability(
            "remediation requires an active tmux task session; open the task in native Cockpit first",
        ));
    }

    let spec = tmux.send_agent_command(&task.tmux_session, &task.task_window, &brief);
    let output = runner
        .run(&spec)
        .map_err(|error| RemediationError::CommandRun(error.to_string()))?;

    Ok(RemediationOutcome {
        state_changed: false,
        output: format_remediation_output(&output, remediation_id),
    })
}

fn format_remediation_output(output: &CommandOutput, remediation_id: &str) -> String {
    let label = match remediation_id {
        FIX_CI => "Fix CI",
        RESOLVE_MERGE_CONFLICTS => "Resolve merge conflicts",
        _ => remediation_id,
    };
    let mut parts = vec![format!("{label}: sent skill brief to task agent")];
    for part in [output.stdout.as_str(), output.stderr.as_str()].map(str::trim) {
        if !part.is_empty() {
            parts.push(part.to_string());
        }
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::{
        chat_remediation_brief, execute_remediation, format_brief, remediations_for_task,
        CREATE_PR, FIX_CI, MERGE_PR, RESOLVE_MERGE_CONFLICTS,
    };
    use crate::{
        adapters::{GitAdapter, RecordingCommandRunner},
        commands::CommandContext,
        config::{Config, ManagedRepo},
        diff_review::{remember_pull_requests, PullRequestRef, PullRequestState},
        models::{
            task_fixture, GitStatus, LifecycleStatus, LiveObservation, LiveStatusKind, SideFlag,
            Task, TmuxStatus,
        },
        registry::{InMemoryRegistry, Registry},
    };

    fn context_with_task(task: Task) -> CommandContext<InMemoryRegistry> {
        let config = Config {
            repos: vec![ManagedRepo::new("web", "/repo/web", "main")],
            ..Config::default()
        };
        let mut registry = InMemoryRegistry::default();
        registry.create_task(task.clone()).unwrap();
        CommandContext::new(config, registry)
    }

    #[test]
    fn remediations_for_merge_conflict_includes_resolve_merge_conflicts_skill() {
        let mut task = task_fixture("merge");
        task.live_status = Some(LiveObservation::new(
            LiveStatusKind::MergeConflict,
            "merge conflict needs attention",
        ));
        task.add_side_flag(SideFlag::Conflicted);

        let options = remediations_for_task(&task);

        assert_eq!(options.len(), 1);
        assert_eq!(options[0].id, RESOLVE_MERGE_CONFLICTS);
        assert_eq!(options[0].skill_name, "resolve-merge-conflicts");
    }

    #[test]
    fn remediations_for_ci_failed_includes_fix_ci_skill() {
        let mut task = task_fixture("ci");
        task.live_status = Some(LiveObservation::new(LiveStatusKind::CiFailed, "ci failed"));
        task.add_side_flag(SideFlag::TestsFailed);

        let options = remediations_for_task(&task);

        assert_eq!(options.len(), 1);
        assert_eq!(options[0].id, FIX_CI);
        assert_eq!(options[0].skill_name, "gh-fix-ci");
    }

    fn git_status(dirty: bool, ahead: u32) -> GitStatus {
        GitStatus {
            worktree_exists: true,
            branch_exists: true,
            current_branch: Some("ajax/chat".to_string()),
            dirty,
            ahead,
            behind: 0,
            merged: false,
            untracked_files: 0,
            unpushed_commits: 0,
            conflicted: false,
            last_commit: None,
        }
    }

    #[test]
    fn chat_task_without_open_pr_offers_create_pr() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        task.git_status = Some(git_status(false, 1));

        let options = remediations_for_task(&task);

        let ids: Vec<&str> = options.iter().map(|option| option.id.as_str()).collect();
        assert_eq!(ids, vec![CREATE_PR]);
        assert_eq!(options[0].label, "Create PR");
    }

    #[test]
    fn probe_home_leftover_alone_does_not_offer_create_pr_but_real_untracked_file_does() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        task.git_status = Some(GitAdapter::parse_status(
            "## ajax/chat...origin/main\n?? .pi-lens-probe-home/\n",
            false,
        ));

        assert!(remediations_for_task(&task)
            .iter()
            .all(|option| option.id != CREATE_PR));

        task.git_status = Some(GitAdapter::parse_status(
            "## ajax/chat...origin/main\n?? src/new.rs\n",
            false,
        ));

        assert!(remediations_for_task(&task)
            .iter()
            .any(|option| option.id == CREATE_PR));
    }

    #[test]
    fn create_pr_is_offered_when_dirty_with_no_commits_ahead() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        task.git_status = Some(git_status(true, 0));

        assert!(remediations_for_task(&task)
            .iter()
            .any(|option| option.id == CREATE_PR));
    }

    #[test]
    fn create_pr_is_not_offered_without_git_status() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);

        assert!(remediations_for_task(&task)
            .iter()
            .all(|option| option.id != CREATE_PR));
    }

    #[test]
    fn create_pr_is_not_offered_when_clean_with_nothing_unpushed() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        task.git_status = Some(git_status(false, 0));

        assert!(remediations_for_task(&task)
            .iter()
            .all(|option| option.id != CREATE_PR));
    }

    #[test]
    fn create_pr_is_not_offered_while_agent_is_running() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        task.git_status = Some(git_status(true, 1));
        task.live_status = Some(LiveObservation::new(
            LiveStatusKind::AgentRunning,
            "agent running",
        ));

        assert!(remediations_for_task(&task)
            .iter()
            .all(|option| option.id != CREATE_PR));
    }

    #[test]
    fn chat_task_with_open_pr_does_not_offer_create_pr() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        remember_pull_requests(
            &mut task,
            &[PullRequestRef {
                number: 7,
                title: "feat(web): chat".to_string(),
                url: "https://github.com/mossipcams/ajax-cli/pull/7".to_string(),
                state: PullRequestState::Open,
                head_ref: "ajax/chat".to_string(),
                head_sha: None,
            }],
        );

        assert!(remediations_for_task(&task)
            .iter()
            .all(|option| option.id != CREATE_PR));
    }

    #[test]
    fn chat_task_with_open_pr_offers_merge_pr_regardless_of_ci() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        task.live_status = Some(LiveObservation::new(LiveStatusKind::CiFailed, "ci failed"));
        task.add_side_flag(SideFlag::TestsFailed);
        remember_pull_requests(
            &mut task,
            &[PullRequestRef {
                number: 7,
                title: "feat(web): chat".to_string(),
                url: "https://github.com/mossipcams/ajax-cli/pull/7".to_string(),
                state: PullRequestState::Open,
                head_ref: "ajax/chat".to_string(),
                head_sha: None,
            }],
        );

        let options = remediations_for_task(&task);

        assert!(options.iter().any(|option| option.id == MERGE_PR
            && option.label == "Merge PR"
            && option.skill_name.is_empty()));
        assert!(options.iter().all(|option| option.id != CREATE_PR));
    }

    #[test]
    fn restart_agent_is_never_offered() {
        let mut healthy = task_fixture("chat");
        healthy.set_skip_interactive_agent(true);
        assert!(remediations_for_task(&healthy)
            .iter()
            .all(|option| option.id != "restart-agent"));

        let mut faulted = task_fixture("faulted");
        faulted.set_skip_interactive_agent(true);
        faulted.live_status = Some(LiveObservation::new(
            LiveStatusKind::Blocked,
            "Agent stopped",
        ));
        assert!(remediations_for_task(&faulted)
            .iter()
            .all(|option| option.id != "restart-agent"));

        let mut removed = task_fixture("removed");
        removed.set_skip_interactive_agent(true);
        removed.lifecycle_status = LifecycleStatus::Removed;
        removed.live_status = Some(LiveObservation::new(
            LiveStatusKind::Blocked,
            "Agent stopped",
        ));
        assert!(remediations_for_task(&removed)
            .iter()
            .all(|option| option.id != "restart-agent"));

        assert!(remediations_for_task(&task_fixture("terminal"))
            .iter()
            .all(|option| option.id != "restart-agent"));
    }

    #[test]
    fn chat_task_without_open_pr_does_not_offer_merge_pr() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);

        assert!(remediations_for_task(&task)
            .iter()
            .all(|option| option.id != MERGE_PR));
    }

    #[test]
    fn terminal_task_never_offers_create_pr() {
        let task = task_fixture("terminal");

        assert!(remediations_for_task(&task)
            .iter()
            .all(|option| option.id != CREATE_PR));
    }

    #[test]
    fn merged_or_removed_chat_task_does_not_offer_create_pr() {
        for lifecycle in [LifecycleStatus::Merged, LifecycleStatus::Removed] {
            let mut task = task_fixture("done");
            task.set_skip_interactive_agent(true);
            task.lifecycle_status = lifecycle;

            assert!(remediations_for_task(&task)
                .iter()
                .all(|option| option.id != CREATE_PR));
        }
    }

    #[test]
    fn chat_task_whose_pr_just_merged_does_not_offer_create_pr_before_refresh() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        task.lifecycle_status = LifecycleStatus::Active;
        remember_pull_requests(
            &mut task,
            &[PullRequestRef {
                number: 7,
                title: "feat(web): chat".to_string(),
                url: "https://github.com/mossipcams/ajax-cli/pull/7".to_string(),
                state: PullRequestState::Merged,
                head_ref: "ajax/chat".to_string(),
                head_sha: None,
            }],
        );

        let options = remediations_for_task(&task);

        assert!(options.iter().all(|option| option.id != CREATE_PR));
        assert!(options.iter().all(|option| option.id != MERGE_PR));
    }

    #[test]
    fn chat_task_whose_pr_was_closed_without_merge_offers_create_pr_again() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        task.git_status = Some(git_status(false, 1));
        remember_pull_requests(
            &mut task,
            &[PullRequestRef {
                number: 7,
                title: "feat(web): chat".to_string(),
                url: "https://github.com/mossipcams/ajax-cli/pull/7".to_string(),
                state: PullRequestState::Closed,
                head_ref: "ajax/chat".to_string(),
                head_sha: None,
            }],
        );

        let options = remediations_for_task(&task);

        assert!(options.iter().any(|option| option.id == CREATE_PR));
        assert!(options.iter().all(|option| option.id != MERGE_PR));
    }

    #[test]
    fn chat_task_in_teardown_or_error_lifecycle_does_not_offer_create_pr() {
        for lifecycle in [
            LifecycleStatus::Removing,
            LifecycleStatus::TeardownIncomplete,
            LifecycleStatus::Error,
            LifecycleStatus::Orphaned,
        ] {
            let mut task = task_fixture("stuck");
            task.set_skip_interactive_agent(true);
            task.lifecycle_status = lifecycle;

            assert!(remediations_for_task(&task)
                .iter()
                .all(|option| option.id != CREATE_PR));
        }
    }

    #[test]
    fn chat_remediation_brief_for_create_pr_needs_no_skill() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        let context = context_with_task(task);

        let (_, brief) = chat_remediation_brief(&context, "web/chat", CREATE_PR, |_| None).unwrap();

        assert!(brief.contains("gh pr create"));
        assert!(brief.contains("web/chat"));
    }

    #[test]
    fn format_brief_includes_skill_path_and_handle() {
        let task = task_fixture("web/fix");

        let brief =
            format_brief(FIX_CI, &task, "/home/me/.codex/skills/gh-fix-ci/SKILL.md").unwrap();

        assert!(brief.contains("gh-fix-ci"));
        assert!(brief.contains("/home/me/.codex/skills/gh-fix-ci/SKILL.md"));
        assert!(brief.contains("web/fix"));
    }

    #[test]
    fn execute_remediation_sends_skill_brief_via_tmux() {
        let mut task = task_fixture("fix");
        task.tmux_status = Some(TmuxStatus {
            exists: true,
            session_name: task.tmux_session.clone(),
        });
        let mut context = context_with_task(task);
        let mut runner = RecordingCommandRunner::default();

        let outcome = execute_remediation(
            &mut context,
            &mut runner,
            "web/fix",
            FIX_CI,
            "/skills/gh-fix-ci/SKILL.md",
        )
        .unwrap();

        assert!(!outcome.state_changed);
        assert!(outcome.output.contains("Fix CI"));
        let commands = runner.commands();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].program, "tmux");
        assert_eq!(commands[0].args[0], "send-keys");
        assert!(commands[0].args[3].contains("gh-fix-ci"));
    }

    #[test]
    fn execute_remediation_requires_tmux_session() {
        let task = task_fixture("fix");
        let mut context = context_with_task(task);
        let mut runner = RecordingCommandRunner::default();

        let error = execute_remediation(
            &mut context,
            &mut runner,
            "web/fix",
            FIX_CI,
            "/skills/gh-fix-ci/SKILL.md",
        )
        .unwrap_err();

        assert!(matches!(
            error,
            super::RemediationError::UnsupportedCapability(_)
        ));
        assert!(runner.commands().is_empty());
    }

    #[test]
    fn chat_remediation_brief_needs_no_tmux_session() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        let context = context_with_task(task);

        let (task, brief) = chat_remediation_brief(&context, "web/chat", FIX_CI, |name| {
            assert_eq!(name, "gh-fix-ci");
            Some("/skills/gh-fix-ci/SKILL.md".to_string())
        })
        .unwrap();

        assert_eq!(task.qualified_handle(), "web/chat");
        assert_eq!(
            brief,
            format_brief(FIX_CI, &task, "/skills/gh-fix-ci/SKILL.md").unwrap()
        );
    }

    #[test]
    fn chat_remediation_brief_requires_installed_skill() {
        let context = context_with_task(task_fixture("chat"));

        let error = chat_remediation_brief(&context, "web/chat", RESOLVE_MERGE_CONFLICTS, |_| None)
            .unwrap_err();

        assert!(matches!(
            error,
            super::RemediationError::UnsupportedCapability(_)
        ));
    }

    #[test]
    fn reopened_chat_task_with_unpushed_work_offers_create_pr() {
        let mut task = task_fixture("chat");
        task.set_skip_interactive_agent(true);
        task.lifecycle_status = LifecycleStatus::Merged;
        task.git_status = Some(git_status(false, 1));
        remember_pull_requests(
            &mut task,
            &[PullRequestRef {
                number: 7,
                title: "feat(web): chat".to_string(),
                url: "https://github.com/mossipcams/ajax-cli/pull/7".to_string(),
                state: PullRequestState::Merged,
                head_ref: "ajax/chat".to_string(),
                head_sha: None,
            }],
        );
        crate::lifecycle::reopen_for_new_work(&mut task).unwrap();
        assert_eq!(task.lifecycle_status, LifecycleStatus::Active);
        assert!(remediations_for_task(&task)
            .iter()
            .any(|option| option.id == CREATE_PR));
    }
}

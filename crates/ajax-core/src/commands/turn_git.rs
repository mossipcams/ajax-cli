use crate::{
    adapters::{CommandRunner, GitAdapter},
    analysis::git_evidence::interpret_git_status,
    lifecycle::current_merged_pull_request,
    models::{GitStatus, LifecycleStatus, Task},
};

use super::{run_successful_command, CommandError};

pub fn observe_task_git_work(
    runner: &mut impl CommandRunner,
    task: &Task,
    default_branch: &str,
) -> Result<Option<GitStatus>, CommandError> {
    let worktree_path = task.worktree_path.display().to_string();
    let git = GitAdapter::new("git");
    let stdout = run_successful_command(runner, &git.status(&worktree_path))?;
    let merged = task.git_status.as_ref().is_some_and(|status| status.merged);
    let Some(mut git_status) = interpret_git_status(&stdout, task.git_status.as_ref(), merged)
    else {
        return Ok(None);
    };
    let has_upstream = stdout
        .lines()
        .any(|line| line.starts_with("## ") && line.contains("..."));
    if !has_upstream && !merged && git_status.branch_exists {
        if let Ok(count) = run_successful_command(
            runner,
            &git.count_local_only_commits(&worktree_path, default_branch),
        ) {
            if let Ok(local_only) = count.trim().parse::<u32>() {
                git_status.ahead = local_only;
                git_status.unpushed_commits = local_only;
            }
        }
    }
    Ok(Some(git_status))
}

pub fn has_work_after_merge(
    runner: &mut impl CommandRunner,
    task: &Task,
    status: &GitStatus,
    default_branch: &str,
) -> bool {
    if task.lifecycle_status != LifecycleStatus::Merged {
        return false;
    }
    let Some(pr) = current_merged_pull_request(task) else {
        return false;
    };
    let worktree_path = task.worktree_path.display().to_string();
    let git = GitAdapter::new("git");
    if status.dirty {
        if let Ok(tracked) = run_successful_command(runner, &git.tracked_changes(&worktree_path)) {
            if !tracked.trim().is_empty() {
                return true;
            }
        }
    }
    let Some(head_sha) = pr.head_sha.as_deref() else {
        return false;
    };
    if head_sha.trim().is_empty() {
        return false;
    }
    let Ok(count) = run_successful_command(
        runner,
        &git.count_commits_beyond_merge(&worktree_path, head_sha, default_branch),
    ) else {
        return false;
    };
    count.trim().parse::<u32>().is_ok_and(|count| count > 0)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use rstest::rstest;

    use super::{has_work_after_merge, observe_task_git_work};
    use crate::{
        adapters::{CommandOutput, CommandRunError, CommandRunner, CommandSpec},
        models::{AgentClient, GitStatus, Task, TaskId},
    };

    struct FakeRunner {
        commands: Vec<CommandSpec>,
        outputs: VecDeque<Result<CommandOutput, CommandRunError>>,
    }

    impl FakeRunner {
        fn new(outputs: Vec<Result<CommandOutput, CommandRunError>>) -> Self {
            Self {
                commands: Vec::new(),
                outputs: outputs.into(),
            }
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
            self.commands.push(command.clone());
            self.outputs.pop_front().unwrap_or_else(|| {
                Err(CommandRunError::SpawnFailed("no queued output".to_string()))
            })
        }
    }

    fn ok(stdout: impl Into<String>) -> Result<CommandOutput, CommandRunError> {
        Ok(CommandOutput {
            status_code: 0,
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }

    fn failed() -> Result<CommandOutput, CommandRunError> {
        Ok(CommandOutput {
            status_code: 128,
            stdout: String::new(),
            stderr: "fatal: ambiguous argument".to_string(),
        })
    }

    fn test_task() -> Task {
        Task::new(
            TaskId::new("task-1"),
            "web",
            "fix-login",
            "Fix login",
            "ajax/fix-login",
            "main",
            "/tmp/worktrees/web-fix-login",
            "ajax-web-fix-login",
            "task",
            AgentClient::Codex,
        )
    }

    struct TurnGitCase {
        porcelain: &'static str,
        count_output: Option<Result<CommandOutput, CommandRunError>>,
        dirty: bool,
        untracked_files: u32,
        ahead: u32,
        unpushed_commits: u32,
        command_count: usize,
    }

    #[rstest]
    #[case::dirty_with_upstream(TurnGitCase {
        porcelain: "## ajax/fix-login...origin/ajax/fix-login [ahead 1]\n M src/lib.rs\n?? notes.md\n",
        count_output: None,
        dirty: true,
        untracked_files: 1,
        ahead: 1,
        unpushed_commits: 1,
        command_count: 1,
    })]
    #[case::no_upstream_counts_local_only(TurnGitCase {
        porcelain: "## ajax/fix-login\n M src/lib.rs\n",
        count_output: Some(ok("2\n")),
        dirty: true,
        untracked_files: 0,
        ahead: 2,
        unpushed_commits: 2,
        command_count: 2,
    })]
    #[case::upstream_keeps_parsed_ahead(TurnGitCase {
        porcelain: "## ajax/fix-login...origin/ajax/fix-login [ahead 3]\n",
        count_output: None,
        dirty: false,
        untracked_files: 0,
        ahead: 3,
        unpushed_commits: 3,
        command_count: 1,
    })]
    #[case::count_failure_keeps_parsed_status(TurnGitCase {
        porcelain: "## ajax/fix-login\n M src/lib.rs\n?? notes.md\n",
        count_output: Some(failed()),
        dirty: true,
        untracked_files: 1,
        ahead: 0,
        unpushed_commits: 0,
        command_count: 2,
    })]
    #[case::unparsable_count_keeps_parsed_status(TurnGitCase {
        porcelain: "## ajax/fix-login\n",
        count_output: Some(ok("not-a-number\n")),
        dirty: false,
        untracked_files: 0,
        ahead: 0,
        unpushed_commits: 0,
        command_count: 2,
    })]
    fn observe_task_git_work_reports_status_and_local_only_commits(#[case] case: TurnGitCase) {
        let mut outputs = vec![ok(case.porcelain)];
        if let Some(count_output) = case.count_output {
            outputs.push(count_output);
        }
        let mut runner = FakeRunner::new(outputs);
        let task = test_task();

        let observed = observe_task_git_work(&mut runner, &task, "main")
            .expect("git observation should succeed")
            .expect("git status should produce evidence");

        assert_eq!(observed.dirty, case.dirty);
        assert_eq!(observed.untracked_files, case.untracked_files);
        assert_eq!(observed.ahead, case.ahead);
        assert_eq!(observed.unpushed_commits, case.unpushed_commits);
        assert_eq!(runner.commands.len(), case.command_count);
        assert_eq!(
            runner.commands[0],
            CommandSpec::new(
                "git",
                [
                    "-C",
                    "/tmp/worktrees/web-fix-login",
                    "status",
                    "--porcelain=v1",
                    "--branch"
                ]
            )
        );
        if case.command_count == 2 {
            assert_eq!(
                runner.commands[1],
                CommandSpec::new(
                    "git",
                    [
                        "-C",
                        "/tmp/worktrees/web-fix-login",
                        "rev-list",
                        "--count",
                        "HEAD",
                        "--not",
                        "--remotes",
                        "main"
                    ]
                )
            );
        }
    }

    fn status_with_dirty(dirty: bool) -> GitStatus {
        GitStatus {
            worktree_exists: true,
            branch_exists: true,
            current_branch: Some("ajax/fix-login".to_string()),
            dirty,
            ahead: 0,
            behind: 0,
            merged: true,
            untracked_files: 0,
            unpushed_commits: 0,
            conflicted: false,
            last_commit: None,
        }
    }

    fn merged_task_with_pr(head_sha: Option<&str>) -> Task {
        let mut task = test_task();
        crate::lifecycle::mark_active(&mut task).unwrap();
        crate::lifecycle::mark_reviewable(&mut task).unwrap();
        crate::lifecycle::mark_merged(&mut task).unwrap();
        crate::diff_review::remember_pull_requests(
            &mut task,
            &[crate::diff_review::PullRequestRef {
                number: 7,
                title: "Fix login".to_string(),
                url: "https://github.test/pull/7".to_string(),
                state: crate::diff_review::PullRequestState::Merged,
                head_ref: "ajax/fix-login".to_string(),
                head_sha: head_sha.map(str::to_string),
            }],
        );
        task
    }

    #[test]
    fn has_work_after_merge_is_false_for_non_merged_task_without_command() {
        let mut runner = FakeRunner::new(vec![]);
        assert!(!has_work_after_merge(
            &mut runner,
            &test_task(),
            &status_with_dirty(true),
            "main"
        ));
        assert!(runner.commands.is_empty());
    }

    #[test]
    fn has_work_after_merge_is_false_without_merged_pr_without_command() {
        let mut task = test_task();
        crate::lifecycle::mark_active(&mut task).unwrap();
        crate::lifecycle::mark_reviewable(&mut task).unwrap();
        crate::lifecycle::mark_merged(&mut task).unwrap();
        let mut runner = FakeRunner::new(vec![]);
        assert!(!has_work_after_merge(
            &mut runner,
            &task,
            &status_with_dirty(true),
            "main"
        ));
        assert!(runner.commands.is_empty());
    }

    #[test]
    fn has_work_after_merge_is_true_when_dirty_tracked_changes_exist() {
        let mut runner = FakeRunner::new(vec![ok(" M src/lib.rs\n")]);
        assert!(has_work_after_merge(
            &mut runner,
            &merged_task_with_pr(Some("abc123")),
            &status_with_dirty(true),
            "main"
        ));
        assert_eq!(
            runner.commands,
            vec![CommandSpec::new(
                "git",
                [
                    "-C",
                    "/tmp/worktrees/web-fix-login",
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=no"
                ]
            )]
        );
    }

    fn tracked_changes_and_count_commands() -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(
                "git",
                [
                    "-C",
                    "/tmp/worktrees/web-fix-login",
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=no",
                ],
            ),
            CommandSpec::new(
                "git",
                [
                    "-C",
                    "/tmp/worktrees/web-fix-login",
                    "rev-list",
                    "--count",
                    "HEAD",
                    "--not",
                    "abc123",
                    "origin/main",
                ],
            ),
        ]
    }

    #[test]
    fn has_work_after_merge_is_false_when_dirty_only_untracked_and_no_new_commits() {
        let mut runner = FakeRunner::new(vec![ok("\n"), ok("0\n")]);
        assert!(!has_work_after_merge(
            &mut runner,
            &merged_task_with_pr(Some("abc123")),
            &status_with_dirty(true),
            "main"
        ));
        assert_eq!(runner.commands, tracked_changes_and_count_commands());
    }

    #[test]
    fn has_work_after_merge_is_true_when_dirty_only_untracked_but_new_commits_exist() {
        let mut runner = FakeRunner::new(vec![ok(""), ok("2\n")]);
        assert!(has_work_after_merge(
            &mut runner,
            &merged_task_with_pr(Some("abc123")),
            &status_with_dirty(true),
            "main"
        ));
        assert_eq!(runner.commands, tracked_changes_and_count_commands());
    }

    #[test]
    fn has_work_after_merge_is_false_when_tracked_changes_fails_and_no_new_commits() {
        let mut runner = FakeRunner::new(vec![failed(), ok("0\n")]);
        assert!(!has_work_after_merge(
            &mut runner,
            &merged_task_with_pr(Some("abc123")),
            &status_with_dirty(true),
            "main"
        ));
        assert_eq!(runner.commands, tracked_changes_and_count_commands());
    }

    #[test]
    fn has_work_after_merge_is_false_when_head_sha_missing_or_blank_without_command() {
        for head_sha in [None, Some(""), Some("  ")] {
            let mut runner = FakeRunner::new(vec![]);
            assert!(!has_work_after_merge(
                &mut runner,
                &merged_task_with_pr(head_sha),
                &status_with_dirty(false),
                "main"
            ));
            assert!(runner.commands.is_empty());
        }
    }

    #[rstest]
    #[case::positive_count(ok("2\n"), true)]
    #[case::zero_count(ok("0\n"), false)]
    #[case::unparsable_count(ok("not-a-number\n"), false)]
    #[case::command_failure(failed(), false)]
    #[case::spawn_failure(Err(CommandRunError::SpawnFailed("no git".to_string())), false)]
    fn has_work_after_merge_counts_commits_beyond_merged_head(
        #[case] count_output: Result<CommandOutput, CommandRunError>,
        #[case] expected: bool,
    ) {
        let mut runner = FakeRunner::new(vec![count_output]);
        assert_eq!(
            has_work_after_merge(
                &mut runner,
                &merged_task_with_pr(Some("abc123")),
                &status_with_dirty(false),
                "main"
            ),
            expected
        );
        assert_eq!(
            runner.commands,
            vec![CommandSpec::new(
                "git",
                [
                    "-C",
                    "/tmp/worktrees/web-fix-login",
                    "rev-list",
                    "--count",
                    "HEAD",
                    "--not",
                    "abc123",
                    "origin/main"
                ]
            )]
        );
    }
}

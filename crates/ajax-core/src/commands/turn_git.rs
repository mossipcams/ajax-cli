use crate::{
    adapters::{CommandRunner, GitAdapter},
    analysis::git_evidence::interpret_git_status,
    models::{GitStatus, Task},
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

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use rstest::rstest;

    use super::observe_task_git_work;
    use crate::{
        adapters::{CommandOutput, CommandRunError, CommandRunner, CommandSpec},
        models::{AgentClient, Task, TaskId},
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
}

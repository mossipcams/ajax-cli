use super::*;

fn obs() -> DropObservation {
    DropObservation {
        agent: ResourceState::Absent,
        tmux_session: ResourceState::Absent,
        worktree: ResourceState::Absent,
        branch: ResourceState::Absent,
    }
}

#[test]
fn tmux_branch_decisions_on_each_pattern_and_operand() {
    let cmd = CommandSpec::new("tmux", ["kill-session", "ajax-web-fix-login"]);
    assert!(drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "can't find session: ajax-web-fix-login")
    ));
    assert!(drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "no server running on /tmp/tmux")
    ));
    assert!(drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "session not found")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "unrelated error text")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(0, "", "can't find session")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("tmux", ["list-sessions"]),
        &output(1, "", "can't find session")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("git", ["kill-session"]),
        &output(1, "", "can't find session")
    ));
}

#[test]
fn delete_branch_substrate_branch_accepts_each_git_pattern_and_rejects_other_text() {
    let cmd = CommandSpec::new("sh", ["-c", "script", "ajax-delete-branch"]);
    for text in [
        "branch ajax/fix-login not found",
        "not a branch",
        "no such branch ajax/fix-login",
        "not a valid branch name",
        "remote ref does not exist",
        "does not exist",
        "matches no refs",
    ] {
        assert!(
            drop_cleanup_resource_is_already_missing(&cmd, &output(1, "", text)),
            "expected missing branch for {text:?}"
        );
    }
    assert!(!drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "unrelated error text")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("sh", ["-c", "script", "ajax-delete-branch-other"]),
        &output(1, "", "not found")
    ));
}

#[test]
fn git_push_delete_branch_requires_push_and_delete_args() {
    let cmd = CommandSpec::new("git", ["push", "--delete", "origin", "ajax/fix-login"]);
    assert!(drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "remote ref does not exist")
    ));
    assert!(drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "does not exist")
    ));
    assert!(drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "matches no refs")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "unrelated error text")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("git", ["push", "origin", "ajax/fix-login"]),
        &output(1, "", "matches no refs")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("git", ["--delete", "origin", "ajax/fix-login"]),
        &output(1, "", "matches no refs")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("tmux", ["push", "--delete"]),
        &output(1, "", "matches no refs")
    ));
}

#[test]
fn fast_worktree_remove_branch_accepts_both_patterns() {
    let cmd = CommandSpec::new("sh", ["-c", "script", "ajax-fast-worktree-remove"]);
    assert!(drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "is not a working tree")
    ));
    assert!(drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "is not a worktree")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "unrelated error text")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("sh", ["-c", "script", "ajax-delete-branch"]),
        &output(1, "", "is not a working tree")
    ));
}

#[test]
fn git_worktree_remove_branch_accepts_each_pattern_and_operand() {
    let cmd = CommandSpec::new("git", ["worktree", "remove", "path"]);
    for text in [
        "no such file or directory",
        "is not a working tree",
        "is not a worktree",
        "does not exist",
    ] {
        assert!(
            drop_cleanup_resource_is_already_missing(&cmd, &output(1, "", text)),
            "expected missing worktree for {text:?}"
        );
    }
    assert!(!drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "unrelated error text")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("git", ["worktree", "list"]),
        &output(1, "", "no such file or directory")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("git", ["remove"]),
        &output(1, "", "no such file or directory")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("tmux", ["worktree", "remove"]),
        &output(1, "", "no such file or directory")
    ));
}

#[test]
fn git_branch_delete_branch_accepts_each_pattern_and_both_force_flags() {
    let cmd = CommandSpec::new("git", ["branch", "-d", "ajax/fix-login"]);
    for text in [
        "branch not found",
        "not a branch",
        "no such branch",
        "not a valid branch name",
    ] {
        assert!(
            drop_cleanup_resource_is_already_missing(&cmd, &output(1, "", text)),
            "expected missing branch for {text:?}"
        );
    }
    assert!(drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("git", ["branch", "-D", "ajax/fix-login"]),
        &output(1, "", "no such branch")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &cmd,
        &output(1, "", "unrelated error text")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("git", ["branch", "ajax/fix-login"]),
        &output(1, "", "not found")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("git", ["-d", "ajax/fix-login"]),
        &output(1, "", "not found")
    ));
    assert!(!drop_cleanup_resource_is_already_missing(
        &CommandSpec::new("tmux", ["branch", "-d"]),
        &output(1, "", "not found")
    ));
}

#[test]
fn worktree_missing_pattern_decisions_each_pattern_and_unrelated() {
    for text in [
        "no such file or directory",
        "is not a working tree",
        "is not a worktree",
        "does not exist",
    ] {
        assert!(
            git_error_says_worktree_missing(text),
            "expected true for {text:?}"
        );
    }
    assert!(!git_error_says_worktree_missing("unrelated error text"));
}

#[test]
fn branch_missing_pattern_decisions_each_pattern_and_unrelated() {
    for text in [
        "not found",
        "not a branch",
        "no such branch",
        "not a valid branch name",
    ] {
        assert!(
            git_error_says_branch_missing(text),
            "expected true for {text:?}"
        );
    }
    assert!(!git_error_says_branch_missing("unrelated error text"));
}

#[test]
fn remote_branch_missing_pattern_decisions_each_pattern_and_unrelated() {
    for text in [
        "remote ref does not exist",
        "does not exist",
        "matches no refs",
    ] {
        assert!(
            git_error_says_remote_branch_missing(text),
            "expected true for {text:?}"
        );
    }
    assert!(!git_error_says_remote_branch_missing(
        "unrelated error text"
    ));
}

#[test]
fn receipt_matches_present_resource_returns_false_when_absent() {
    let mut observation = obs();
    assert!(!receipt_matches_present_resource(
        "worktree_absent",
        &observation
    ));
    observation.worktree = ResourceState::Present;
    assert!(receipt_matches_present_resource(
        "worktree_absent",
        &observation
    ));
    observation = obs();
    observation.branch = ResourceState::Present;
    assert!(receipt_matches_present_resource(
        "branch_absent",
        &observation
    ));
    observation = obs();
    observation.tmux_session = ResourceState::Present;
    assert!(receipt_matches_present_resource(
        "tmux_session_absent",
        &observation
    ));
    observation.agent = ResourceState::Present;
    assert!(receipt_matches_present_resource(
        "agent_stopped",
        &observation
    ));
    observation.tmux_session = ResourceState::Absent;
    assert!(!receipt_matches_present_resource(
        "tmux_session_absent",
        &observation
    ));
    assert!(!receipt_matches_present_resource(
        "unknown_step_key",
        &observation
    ));
}

#[cfg(test)]
mod drop_step_event_tests {
    use super::*;
    use crate::adapters::trusted_git;

    struct HomeGuard(Option<std::ffi::OsString>);

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("HOME", value),
                None => std::env::remove_var("HOME"),
            }
        }
    }

    fn temp_root(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ajax-drop-step-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn context_with_task(
        repo: &std::path::Path,
        worktree: &std::path::Path,
    ) -> CommandContext<InMemoryRegistry> {
        let mut context = CommandContext::new(
            Config {
                repos: vec![ManagedRepo::new("web", repo.display().to_string(), "main")],
                ..Config::default()
            },
            InMemoryRegistry::default(),
        );
        let task = Task::new(
            TaskId::new("web/fix-login"),
            "web",
            "fix-login",
            "Fix login",
            "ajax/fix-login",
            "main",
            worktree.display().to_string(),
            "ajax-web-fix-login",
            "task",
            AgentClient::Codex,
        );
        context.registry.create_task(task).unwrap();
        context
    }

    struct WorktreeDropRunner {
        present_worktree_list_calls: usize,
        failure_stderr: Option<String>,
        failure_stdout: Option<String>,
        worktree_path: std::path::PathBuf,
    }

    impl CommandRunner for WorktreeDropRunner {
        fn run(
            &mut self,
            command: &CommandSpec,
        ) -> Result<CommandOutput, crate::adapters::CommandRunError> {
            let is_worktree_list = command.args.iter().any(|arg| arg == "worktree")
                && command.args.iter().any(|arg| arg == "list");
            if is_worktree_list {
                if self.present_worktree_list_calls > 0 {
                    self.present_worktree_list_calls -= 1;
                    Ok(CommandOutput {
                        status_code: 0,
                        stdout: format!(
                            "worktree {}\nHEAD abc123\nbranch refs/heads/ajax/fix-login\n",
                            self.worktree_path.display()
                        ),
                        stderr: String::new(),
                    })
                } else {
                    Ok(CommandOutput {
                        status_code: 0,
                        stdout: String::new(),
                        stderr: String::new(),
                    })
                }
            } else {
                let is_fast_remove = command.program == "sh"
                    && command.args.get(2).map(String::as_str) == Some("ajax-fast-worktree-remove");
                if is_fast_remove {
                    if self.failure_stderr.is_some() || self.failure_stdout.is_some() {
                        return Ok(CommandOutput {
                            status_code: 1,
                            stdout: self.failure_stdout.clone().unwrap_or_default(),
                            stderr: self.failure_stderr.clone().unwrap_or_default(),
                        });
                    }
                    return Ok(CommandOutput {
                        status_code: 0,
                        stdout: String::new(),
                        stderr: String::new(),
                    });
                }
                Ok(CommandOutput {
                    status_code: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                })
            }
        }
    }

    fn run_success_flow(
        context: &mut CommandContext<InMemoryRegistry>,
        worktree: &std::path::Path,
    ) -> Result<DropTaskCompletion, CommandError> {
        let mut runner = WorktreeDropRunner {
            present_worktree_list_calls: 2,
            failure_stderr: None,
            failure_stdout: None,
            worktree_path: worktree.to_path_buf(),
        };
        let operation = plan_drop_task_operation(context, "web/fix-login", &mut runner).unwrap();
        execute_drop_task_operation(context, "web/fix-login", operation, true, &mut runner)
            .map(|(_, completion)| completion)
    }

    #[test]
    fn unrecognized_nonzero_worktree_error_fails_drop() {
        let root = temp_root("fail");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let worktree = root.join("worktrees").join("ajax-fix-login");
        let mut context = context_with_task(&repo, &worktree);
        let mut runner = WorktreeDropRunner {
            present_worktree_list_calls: 1,
            failure_stderr: Some("boom unrecognized stderr".to_string()),
            failure_stdout: None,
            worktree_path: worktree.clone(),
        };
        let operation =
            plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();
        let result = execute_drop_task_operation(
            &mut context,
            "web/fix-login",
            operation,
            true,
            &mut runner,
        )
        .map(|(_, completion)| completion);
        let error = result.expect_err("drop must fail for an unrecognized worktree error");
        assert!(
            matches!(
                error,
                CommandError::CommandRun(crate::adapters::CommandRunError::NonZeroExit { .. })
            ),
            "got {error:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn successful_worktree_drop_records_step_event_and_forgets_trusted_worktree() {
        let root = temp_root("forget");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git_dir = repo.join(".git");
        std::fs::create_dir_all(&git_dir).unwrap();
        let worktree = root.join("worktrees").join("ajax-fix-login");
        std::fs::create_dir_all(&worktree).unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = home.join(".config/ajax/trusted-worktrees");
        let trusted = trusted_git::TrustedGit {
            git_dir: git_dir.clone(),
            common_dir: git_dir.clone(),
            work_tree: worktree.clone(),
        };
        trusted_git::record(&store, &trusted).unwrap();
        assert!(trusted_git::lookup(&store, &worktree).is_some());

        let _home = HomeGuard(std::env::var_os("HOME"));
        std::env::set_var("HOME", &home);
        let mut context = context_with_task(&repo, &worktree);
        let completion = run_success_flow(&mut context, &worktree).unwrap();

        assert!(
            trusted_git::lookup(&store, &worktree).is_none(),
            "trusted worktree must be forgotten"
        );
        let events = context
            .registry
            .events_for_task(&TaskId::new("web/fix-login"));
        assert!(
            events.iter().any(|event| {
                event.kind == RegistryEventKind::SubstrateChanged
                    && event.message == "drop step completed: remove worktree"
            }),
            "events: {events:?}"
        );
        assert!(
            matches!(completion, DropTaskCompletion::TeardownIncomplete { .. }),
            "events: {events:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn failure_with_both_stderr_and_stdout_records_stderr_text() {
        let root = temp_root("failure-both");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let worktree = root.join("worktrees").join("ajax-fix-login");
        let mut context = context_with_task(&repo, &worktree);
        let mut runner = WorktreeDropRunner {
            present_worktree_list_calls: 1,
            failure_stderr: Some("stderr text marker".to_string()),
            failure_stdout: Some("stdout text marker".to_string()),
            worktree_path: worktree.clone(),
        };
        let operation =
            plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();
        let result = execute_drop_task_operation(
            &mut context,
            "web/fix-login",
            operation,
            true,
            &mut runner,
        );
        let error = result.expect_err("drop must fail for an unrecognized worktree error");
        let error_text = format!("{error:?}");
        assert!(
            error_text.contains("stderr text marker"),
            "expected stderr text in error, got {error_text}"
        );
        assert!(
            !error_text.contains("(stdout; stderr was empty)"),
            "expected no stdout suffix in error, got {error_text}"
        );
        let events = context
            .registry
            .events_for_task(&TaskId::new("web/fix-login"));
        let failed_event = events
            .iter()
            .find(|event| {
                event.kind == RegistryEventKind::LifecycleChanged
                    && event.message.contains("drop step failed")
            })
            .expect("a drop step failed event must be recorded");
        assert!(
            failed_event.message.contains("stderr text marker"),
            "expected stderr text in failed event, got {failed_event:?}"
        );
        assert!(
            !failed_event.message.contains("(stdout; stderr was empty)"),
            "expected no stdout suffix in failed event, got {failed_event:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn failure_with_stdout_only_records_stdout_text_and_suffix() {
        let root = temp_root("failure-stdout");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let worktree = root.join("worktrees").join("ajax-fix-login");
        let mut context = context_with_task(&repo, &worktree);
        let mut runner = WorktreeDropRunner {
            present_worktree_list_calls: 1,
            failure_stderr: None,
            failure_stdout: Some("stdout only marker".to_string()),
            worktree_path: worktree.clone(),
        };
        let operation =
            plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();
        let result = execute_drop_task_operation(
            &mut context,
            "web/fix-login",
            operation,
            true,
            &mut runner,
        );
        let error = result.expect_err("drop must fail for an unrecognized worktree error");
        let error_text = format!("{error:?}");
        assert!(
            error_text.contains("stdout only marker"),
            "expected stdout text in error, got {error_text}"
        );
        assert!(
            error_text.contains("(stdout; stderr was empty)"),
            "expected stdout suffix in error, got {error_text}"
        );
        let events = context
            .registry
            .events_for_task(&TaskId::new("web/fix-login"));
        let failed_event = events
            .iter()
            .find(|event| {
                event.kind == RegistryEventKind::LifecycleChanged
                    && event.message.contains("drop step failed")
            })
            .expect("a drop step failed event must be recorded");
        assert!(
            failed_event.message.contains("stdout only marker"),
            "expected stdout text in failed event, got {failed_event:?}"
        );
        assert!(
            failed_event.message.contains("(stdout; stderr was empty)"),
            "expected stdout suffix in failed event, got {failed_event:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

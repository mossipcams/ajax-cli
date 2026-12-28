use crate::{
    runtime::{bridge::RuntimeBridge, state::WebAppState},
    slices::web_session::SessionActivity,
};
use ajax_core::{
    adapters::CommandRunner,
    commands::CommandContext,
    registry::{InMemoryRegistry, Registry as _},
};

impl<C, B> WebAppState<C, B>
where
    C: Clone + CommandRunner + Send + 'static,
    B: Clone + RuntimeBridge<C> + Send + 'static,
{
    pub(super) fn spawn_turn_git_check(&self, handle: &str, activity: SessionActivity) {
        if !matches!(
            activity,
            SessionActivity::TurnEnded | SessionActivity::TurnFailed | SessionActivity::RateLimited
        ) {
            return;
        }
        let state = self.clone();
        let handle = handle.to_string();
        std::thread::spawn(move || {
            let (mut runner, task, default_branch) = {
                let guard = state.shared();
                let Some(task) = guard
                    .context
                    .registry
                    .list_tasks()
                    .into_iter()
                    .find(|task| task.qualified_handle() == handle)
                    .cloned()
                else {
                    return;
                };
                let Some(default_branch) = guard
                    .context
                    .config
                    .repos
                    .iter()
                    .find(|repo| repo.name == task.repo)
                    .map(|repo| repo.default_branch.clone())
                else {
                    return;
                };
                (guard.runner.clone(), task, default_branch)
            };
            let status = match ajax_core::commands::observe_task_git_work(
                &mut runner,
                &task,
                &default_branch,
            ) {
                Ok(Some(status)) => status,
                Ok(None) => return,
                Err(error) => {
                    tracing::warn!(
                        target: "ajax_web",
                        handle,
                        ?error,
                        "turn git check failed"
                    );
                    return;
                }
            };
            let reopen = ajax_core::commands::has_work_after_merge(
                &mut runner,
                &task,
                &status,
                &default_branch,
            );
            if task.git_status.as_ref() == Some(&status) && !reopen {
                return;
            }
            let _lane = state.control_lane.blocking_lock();
            if let Err(_error) = state.apply_and_commit(
                "cockpit state changed while refreshing turn git status",
                false,
                git_status_mutate(task.id.clone(), status.clone(), reopen),
            ) {
                if let Err(error) = state.apply_and_commit(
                    "cockpit state changed while refreshing turn git status",
                    true,
                    git_status_mutate(task.id.clone(), status, reopen),
                ) {
                    tracing::warn!(
                        target: "ajax_web",
                        handle,
                        %error,
                        "turn git check failed"
                    );
                }
            }
        });
    }
}

fn git_status_mutate(
    task_id: ajax_core::models::TaskId,
    status: ajax_core::models::GitStatus,
    reopen: bool,
) -> impl FnOnce(&mut CommandContext<InMemoryRegistry>) -> Result<(), String> {
    move |context| {
        context
            .registry
            .update_git_status(&task_id, status)
            .map_err(|error| error.to_string())?;
        if reopen {
            if let Some(task) = context.registry.get_task_mut(&task_id) {
                if task.lifecycle_status == ajax_core::models::LifecycleStatus::Merged {
                    ajax_core::lifecycle::reopen_for_new_work(task)
                        .map_err(|error| format!("{error:?}"))?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ajax_core::{
        adapters::{CommandOutput, CommandRunError, CommandSpec},
        models::{GitStatus, LifecycleStatus, Task, TaskId},
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::{Duration, Instant};

    #[derive(Clone, Default)]
    struct CountingDirtyRunner {
        calls: Arc<AtomicUsize>,
    }

    impl CommandRunner for CountingDirtyRunner {
        fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(CommandOutput {
                status_code: 0,
                stdout: "## ajax/fix-login...origin/ajax/fix-login\n M src/lib.rs\n".to_string(),
                stderr: String::new(),
            })
        }
    }

    fn state_with_dirty_runner(
        tag: &str,
        configure: impl FnOnce(&mut Task),
    ) -> (
        WebAppState<CountingDirtyRunner, super::super::tests::TestBridge>,
        Arc<AtomicUsize>,
    ) {
        let mut task = crate::test_support::fix_login_task();
        task.set_skip_interactive_agent(true);
        configure(&mut task);
        let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
        let runner = CountingDirtyRunner::default();
        let calls = Arc::clone(&runner.calls);
        let state = WebAppState::new(
            context,
            runner,
            super::super::tests::TestBridge::default(),
            super::super::tests::scratch_dir(tag),
        );
        (state, calls)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turn_ended_refreshes_dirty_git_status_and_offers_create_pr() {
        let (state, calls) = state_with_dirty_runner("turn-git-check", |_| {});
        let state_for_report = state.clone();
        tokio::spawn(async move {
            state_for_report
                .report_task_session_activity("web/fix-login", SessionActivity::TurnEnded)
                .expect("activity report should succeed")
        })
        .await
        .expect("activity report task should join");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut dirty = false;
        while Instant::now() < deadline {
            let task = {
                let guard = state.shared();
                guard
                    .context
                    .registry
                    .get_task(&TaskId::new("web/fix-login"))
                    .cloned()
            };
            if task.is_some_and(|task| task.git_status.as_ref().is_some_and(|status| status.dirty))
            {
                dirty = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(dirty, "git status should become dirty");
        assert!(calls.load(Ordering::SeqCst) >= 1);

        let task = state
            .shared()
            .context
            .registry
            .get_task(&TaskId::new("web/fix-login"))
            .cloned()
            .expect("fix-login task should remain");
        let options = ajax_core::remediation::remediations_for_task(&task);
        assert!(
            options
                .iter()
                .any(|option| option.id == ajax_core::remediation::CREATE_PR),
            "dirty chat task should offer create-pr: {options:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn command_running_does_not_run_git_check() {
        let (state, calls) = state_with_dirty_runner("turn-git-check-idle", |_| {});
        state
            .report_task_session_activity("web/fix-login", SessionActivity::CommandRunning)
            .expect("activity report should succeed");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turn_ended_with_matching_git_status_does_not_write() {
        let (state, calls) = state_with_dirty_runner("turn-git-check-unchanged", |task| {
            task.git_status = Some(GitStatus {
                worktree_exists: true,
                branch_exists: true,
                current_branch: Some("ajax/fix-login".to_string()),
                dirty: true,
                ahead: 0,
                behind: 0,
                merged: false,
                untracked_files: 0,
                unpushed_commits: 0,
                conflicted: false,
                last_commit: None,
            });
        });
        state
            .report_task_session_activity("web/fix-login", SessionActivity::TurnEnded)
            .expect("activity report should succeed");
        let revision = state.shared().revision;
        let deadline = Instant::now() + Duration::from_secs(5);
        while calls.load(Ordering::SeqCst) < 1 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(state.shared().revision, revision);
    }

    fn configure_merged_with_pr(task: &mut Task) {
        ajax_core::lifecycle::mark_active(task).unwrap();
        ajax_core::lifecycle::mark_reviewable(task).unwrap();
        ajax_core::lifecycle::mark_merged(task).unwrap();
        ajax_core::diff_review::remember_pull_requests(
            task,
            &[ajax_core::diff_review::PullRequestRef {
                number: 7,
                title: "Fix login".to_string(),
                url: "https://github.test/pull/7".to_string(),
                state: ajax_core::diff_review::PullRequestState::Merged,
                head_ref: "ajax/fix-login".to_string(),
                head_sha: Some("abc123".to_string()),
            }],
        );
    }

    #[derive(Clone, Default)]
    struct CleanZeroRunner {
        calls: Arc<AtomicUsize>,
    }

    impl CommandRunner for CleanZeroRunner {
        fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
            let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
            Ok(CommandOutput {
                status_code: 0,
                stdout: if first {
                    "## ajax/fix-login...origin/ajax/fix-login\n".to_string()
                } else {
                    "0\n".to_string()
                },
                stderr: String::new(),
            })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turn_ended_reopens_merged_task_with_dirty_worktree() {
        let (state, _calls) = state_with_dirty_runner("turn-git-check-reopen", |task| {
            configure_merged_with_pr(task);
            task.git_status = Some(GitStatus {
                worktree_exists: true,
                branch_exists: true,
                current_branch: Some("ajax/fix-login".to_string()),
                dirty: true,
                ahead: 0,
                behind: 0,
                merged: true,
                untracked_files: 0,
                unpushed_commits: 0,
                conflicted: false,
                last_commit: None,
            });
        });
        state
            .report_task_session_activity("web/fix-login", SessionActivity::TurnEnded)
            .expect("activity report should succeed");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut reopened = false;
        while Instant::now() < deadline && !reopened {
            reopened = state
                .shared()
                .context
                .registry
                .get_task(&TaskId::new("web/fix-login"))
                .is_some_and(|task| task.lifecycle_status == LifecycleStatus::Active);
            if !reopened {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        assert!(
            reopened,
            "merged task with dirty worktree should reopen as Active"
        );
    }

    #[derive(Clone, Default)]
    struct UntrackedOnlyRunner {
        calls: Arc<AtomicUsize>,
    }

    impl CommandRunner for UntrackedOnlyRunner {
        fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let stdout = if command.args.iter().any(|arg| arg == "--untracked-files=no") {
                String::new()
            } else if command.args.iter().any(|arg| arg == "rev-list") {
                "0\n".to_string()
            } else {
                "## ajax/fix-login...origin/ajax/fix-login\n?? notes.txt\n".to_string()
            };
            Ok(CommandOutput {
                status_code: 0,
                stdout,
                stderr: String::new(),
            })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turn_ended_keeps_merged_task_merged_with_only_untracked_files() {
        let mut task = crate::test_support::fix_login_task();
        task.set_skip_interactive_agent(true);
        configure_merged_with_pr(&mut task);
        let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
        let runner = UntrackedOnlyRunner::default();
        let calls = Arc::clone(&runner.calls);
        let state = WebAppState::new(
            context,
            runner,
            super::super::tests::TestBridge::default(),
            super::super::tests::scratch_dir("turn-git-check-untracked-only"),
        );
        state
            .report_task_session_activity("web/fix-login", SessionActivity::TurnEnded)
            .expect("activity report should succeed");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut checked = false;
        while Instant::now() < deadline && !checked {
            checked = calls.load(Ordering::SeqCst) >= 3
                && state
                    .shared()
                    .context
                    .registry
                    .get_task(&TaskId::new("web/fix-login"))
                    .is_some_and(|task| task.git_status.is_some());
            if !checked {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        assert!(
            checked,
            "git check should run status, tracked changes, and commit count"
        );
        let task = state
            .shared()
            .context
            .registry
            .get_task(&TaskId::new("web/fix-login"))
            .cloned()
            .expect("fix-login task should remain");
        assert_eq!(task.lifecycle_status, LifecycleStatus::Merged);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turn_ended_keeps_merged_task_merged_when_clean() {
        let mut task = crate::test_support::fix_login_task();
        task.set_skip_interactive_agent(true);
        configure_merged_with_pr(&mut task);
        let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
        let runner = CleanZeroRunner::default();
        let calls = Arc::clone(&runner.calls);
        let state = WebAppState::new(
            context,
            runner,
            super::super::tests::TestBridge::default(),
            super::super::tests::scratch_dir("turn-git-check-clean-merged"),
        );
        state
            .report_task_session_activity("web/fix-login", SessionActivity::TurnEnded)
            .expect("activity report should succeed");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut observed = false;
        while Instant::now() < deadline && !observed {
            observed = state
                .shared()
                .context
                .registry
                .get_task(&TaskId::new("web/fix-login"))
                .is_some_and(|task| task.git_status.is_some());
            if !observed {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        assert!(observed, "clean git status should be observed");
        assert!(calls.load(Ordering::SeqCst) >= 2);
        let task = state
            .shared()
            .context
            .registry
            .get_task(&TaskId::new("web/fix-login"))
            .cloned()
            .expect("fix-login task should remain");
        assert_eq!(task.lifecycle_status, LifecycleStatus::Merged);
    }
}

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
            if task.git_status.as_ref() == Some(&status) {
                return;
            }
            let _lane = state.control_lane.blocking_lock();
            if let Err(_error) = state.apply_and_commit(
                "cockpit state changed while refreshing turn git status",
                false,
                git_status_mutate(task.id.clone(), status.clone()),
            ) {
                if let Err(error) = state.apply_and_commit(
                    "cockpit state changed while refreshing turn git status",
                    true,
                    git_status_mutate(task.id.clone(), status),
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
) -> impl FnOnce(&mut CommandContext<InMemoryRegistry>) -> Result<(), String> {
    move |context| {
        context
            .registry
            .update_git_status(&task_id, status.clone())
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ajax_core::{
        adapters::{CommandOutput, CommandRunError, CommandSpec},
        models::{GitStatus, Task, TaskId},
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
}

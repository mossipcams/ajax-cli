use super::{prepare_task_session, SessionAttachPlan, SessionRouteError};
use crate::slices::web_session::test_support::scratch_dir;
use ajax_core::{
    adapters::{CommandOutput, CommandRunError, CommandRunner, CommandSpec},
    models::{AgentClient, TaskId},
    registry::Registry as _,
};

struct PaneRunner {
    status_code: i32,
    stdout: &'static str,
}

impl CommandRunner for PaneRunner {
    fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        Ok(CommandOutput {
            status_code: self.status_code,
            stdout: self.stdout.to_string(),
            stderr: String::new(),
        })
    }
}

fn attach_codex_task(
    status_code: i32,
    stdout: &'static str,
) -> (Result<SessionAttachPlan, SessionRouteError>, bool) {
    let mut task = crate::test_support::fix_login_task();
    task.worktree_path = scratch_dir("prepare-session");
    let mut context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let mut runner = PaneRunner {
        status_code,
        stdout,
    };
    let result = prepare_task_session(&mut context, &mut runner, "web/fix-login", "auto");
    let task_id = TaskId::new("web/fix-login");
    let stored = context.registry.get_task(&task_id).expect("task");
    (result, stored.skip_interactive_agent())
}

#[test]
fn prepare_task_session_promotes_dead_pane_codex_issue_1092() {
    let (result, skip) = attach_codex_task(0, "zsh\n");
    assert_eq!(result.expect("promote-on-attach").agent, AgentClient::Codex);
    assert!(skip, "promote sets provisioned bit");
}

#[test]
fn prepare_task_session_promotes_when_tmux_probe_fails_issue_1092() {
    let (result, skip) = attach_codex_task(1, "");
    assert_eq!(result.expect("attach").agent, AgentClient::Codex);
    assert!(skip);
}

#[test]
fn prepare_task_session_keeps_409_when_live_codex_pane_issue_1092() {
    let (result, skip) = attach_codex_task(0, "codex\n");
    assert_eq!(result.unwrap_err(), SessionRouteError::NotOrchestrationChat);
    assert!(!skip, "live pane must not promote");
}

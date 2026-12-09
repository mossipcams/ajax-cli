use std::collections::{BTreeSet, VecDeque};

use super::*;
use crate::{
    adapters::{CommandOutput, CommandRunError},
    config::{Config, ManagedRepo},
    models::{AgentClient, GitStatus, TaskId},
    registry::InMemoryRegistry,
};

fn context_with_task(branch: &str) -> CommandContext<InMemoryRegistry> {
    let repos = vec![ManagedRepo::new("web", "/repo/web", "main")];
    let config = Config {
        repos,
        ..Config::default()
    };
    let mut context = CommandContext::new(config, InMemoryRegistry::default());
    let mut task = Task::new(
        TaskId::new("web/fix-login"),
        "web",
        "fix-login",
        "Fix login",
        branch,
        "main",
        "/repo/web__worktrees/ajax-fix-login",
        "ajax-web-fix-login",
        "task",
        AgentClient::Codex,
    );
    task.lifecycle_status = LifecycleStatus::Cleanable;
    task.git_status = Some(GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: Some(branch.to_string()),
        dirty: false,
        ahead: 0,
        behind: 0,
        merged: true,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: None,
    });
    context.registry.create_task(task).unwrap();
    context
}

#[test]
fn fast_worktree_remove_command_marks_worktree_cleanup_completed() {
    let mut context = context_with_task("ajax/fix-login");
    let command = CommandSpec::new(
        "sh",
        [
            "-c",
            "mv \"$2\" \"$3\" && git -C \"$1\" worktree prune && { rm -rf \"$3\" >/dev/null 2>&1 & }",
            "ajax-fast-worktree-remove",
            "/repo/web",
            "/repo/web__worktrees/ajax-fix-login",
            "/repo/web__worktrees/.ajax-trash/fix-login-123",
        ],
    );
    assert!(mark_task_cleanup_step_completed(&mut context, "web/fix-login", &command).unwrap());
    let task = find_task(&context, "web/fix-login").unwrap();
    assert!(!task.git_status.as_ref().unwrap().worktree_exists);
}

#[test]
fn drop_resource_catalog_preserves_order_states_and_step_keys() {
    use super::{DropOp::*, ResourceState::*};
    let observation = DropObservation {
        agent: Present,
        tmux_session: Absent,
        worktree: Unknown,
        branch: Present,
    };
    assert_eq!(
        DROP_TEARDOWN_ORDER.map(|op| (op, op.observed_state(&observation), op.step_key())),
        [
            (EnsureAgentStopped, Present, "agent_stopped"),
            (EnsureWorktreeAbsent, Unknown, "worktree_absent"),
            (EnsureBranchAbsent, Present, "branch_absent"),
            (EnsureTmuxSessionAbsent, Absent, "tmux_session_absent"),
        ]
    );
    let keys = DROP_TEARDOWN_ORDER.map(|op| op.step_key());
    assert_eq!(BTreeSet::from_iter(keys).len(), keys.len());
}

struct ScriptedObservationRunner {
    outputs: VecDeque<CommandOutput>,
}

fn output(stdout: &str) -> CommandOutput {
    CommandOutput {
        status_code: 0,
        stdout: stdout.to_string(),
        stderr: String::new(),
    }
}

impl CommandRunner for ScriptedObservationRunner {
    fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        Ok(self.outputs.pop_front().expect("scripted output"))
    }
}

fn observe_branch(branch: &str) -> ResourceState {
    let mut context = context_with_task(branch);
    let task = find_task(&context, "web/fix-login").unwrap().clone();
    let remote = format!("origin/main\norigin/{branch}\n");
    let mut runner = ScriptedObservationRunner {
        outputs: VecDeque::from([output(""), output(""), output("main\n"), output(&remote)]),
    };
    observe_drop_resources(&mut context, &task, &mut runner)
        .unwrap()
        .branch
}

#[test]
fn drop_observation_counts_remote_refs_only_for_ajax_branches() {
    let non_ajax = "fix/sandbox/denylist-profile";
    assert_eq!(observe_branch(non_ajax), ResourceState::Absent);
    assert_eq!(observe_branch("ajax/fix-login"), ResourceState::Present);
}

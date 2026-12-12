use ajax_core::{
    adapters::{CommandOutput, CommandSpec},
    commands,
    output::{
        DoctorResponse, InboxResponse, InspectResponse, NextResponse, ReposResponse, TaskSummary,
        TasksResponse,
    },
};
use serde::Serialize;

use crate::CliError;

pub(crate) fn render_response<T: Serialize>(
    response: T,
    json: bool,
    human: fn(&T) -> String,
) -> Result<String, CliError> {
    if !json {
        return Ok(human(&response));
    }
    serde_json::to_string_pretty(&response)
        .map_err(|error| CliError::JsonSerialization(error.to_string()))
}

pub(crate) fn render_plan(plan: commands::CommandPlan, json: bool) -> Result<String, CliError> {
    render_response(plan, json, render_plan_human)
}

pub(crate) fn render_execution_outputs(
    outputs: &[CommandOutput],
    recorded_task: Option<&str>,
) -> String {
    let lines = outputs.iter().map(|output| {
        format!(
            "exit:{}\nstdout:{}\nstderr:{}",
            output.status_code, output.stdout, output.stderr
        )
    });
    let recorded = recorded_task.map(|task| format!("recorded task: {task}"));
    lines.chain(recorded).collect::<Vec<_>>().join("\n")
}

pub(crate) fn render_repos_human(response: &ReposResponse) -> String {
    join_rendered(&response.repos, |repo| {
        format!(
            "{}\t{}\tactive:{} reviewable:{} cleanable:{}",
            repo.name, repo.path, repo.active_tasks, repo.reviewable_tasks, repo.cleanable_tasks
        )
    })
}

pub(crate) fn render_tasks_human(response: &TasksResponse) -> String {
    join_rendered(&response.tasks, render_task_summary)
}

pub(crate) fn render_inspect_human(response: &InspectResponse) -> String {
    format!(
        "{}\nbranch: {}\nworktree: {}\ntmux: {}\nflags: {}",
        render_task_summary(&response.task),
        response.branch,
        response.worktree_path,
        response.tmux_session,
        response.flags.join(", ")
    )
}

pub(crate) fn render_inbox_human(response: &InboxResponse) -> String {
    join_rendered(&response.items, render_annotation_item_human)
}

pub(crate) fn render_next_human(response: &NextResponse) -> String {
    response.item.as_ref().map_or_else(
        || "no tasks need attention".to_string(),
        render_annotation_item_human,
    )
}

pub(crate) fn render_doctor_human(response: &DoctorResponse) -> String {
    join_rendered(&response.checks, |check| {
        format!("{}\t{}\t{}", check.name, check.ok, check.message)
    })
}

fn render_task_summary(task: &TaskSummary) -> String {
    let status = task.status.as_str();
    let status = task.status_explanation.as_deref().map_or_else(
        || status.to_string(),
        |explanation| format!("{status} - {explanation}"),
    );
    format!("{}\t{}\t{}", task.qualified_handle, status, task.title)
}

fn render_annotation_item_human(item: &ajax_core::output::AnnotationItem) -> String {
    format!(
        "{}: {} -> {}",
        item.task_handle,
        item.reason,
        item.action.as_str()
    )
}

fn render_plan_human(plan: &commands::CommandPlan) -> String {
    let mut lines = vec![plan.title.clone()];

    if plan.requires_confirmation {
        lines.push("requires confirmation".to_string());
    }

    lines.extend(
        plan.blocked_reasons
            .iter()
            .map(|reason| format!("blocked: {reason}")),
    );
    lines.extend(plan.commands.iter().map(render_command_human));

    lines.join("\n")
}

fn render_command_human(command: &CommandSpec) -> String {
    let command_line = shell_words(
        std::iter::once(command.program.as_str()).chain(command.args.iter().map(String::as_str)),
    );
    let Some(cwd) = command.cwd.as_deref() else {
        return format!("$ {command_line}");
    };
    let cwd = cwd.to_string_lossy();
    format!("$ (cd {} && {})", shell_quote(cwd.as_ref()), command_line)
}

fn shell_words<'a>(words: impl Iterator<Item = &'a str>) -> String {
    words.map(shell_quote).collect::<Vec<_>>().join(" ")
}

fn shell_quote(word: &str) -> String {
    if word.is_empty() {
        return "''".to_string();
    }

    if word
        .bytes()
        .all(|byte| matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-'))
    {
        return word.to_string();
    }

    format!("'{}'", word.replace('\'', "'\\''"))
}

fn join_rendered<T>(items: &[T], render: impl Fn(&T) -> String) -> String {
    items.iter().map(render).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use ajax_core::{
        adapters::CommandSpec,
        commands::CommandPlan,
        models::{OperatorAction, TaskId},
        output::{AnnotationItem, InboxResponse, InspectResponse, TaskSummary, TasksResponse},
    };

    use super::{
        render_inbox_human, render_inspect_human, render_plan, render_plan_human,
        render_tasks_human,
    };

    #[test]
    fn render_plan_quotes_shell_words_for_copy_paste_safe_human_output() {
        let mut plan = CommandPlan::new("copy safe");
        plan.commands.push(
            CommandSpec::new(
                "my tool",
                ["hello world", "semi;colon", "it's", "$(danger)"],
            )
            .with_cwd("/tmp/ajax worktrees/feat;rm"),
        );

        let rendered = render_plan_human(&plan);

        assert_eq!(
            rendered,
            "copy safe\n$ (cd '/tmp/ajax worktrees/feat;rm' && 'my tool' 'hello world' 'semi;colon' 'it'\\''s' '$(danger)')"
        );
    }

    #[test]
    fn render_plan_json_remains_structured() {
        let mut plan = CommandPlan::new("copy safe");
        plan.commands.push(
            CommandSpec::new("my tool", ["hello world", "semi;colon"])
                .with_cwd("/tmp/ajax worktrees/feat;rm"),
        );

        let rendered = render_plan(plan, true).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&rendered).unwrap();

        assert_eq!(parsed["commands"][0]["program"], "my tool");
        assert_eq!(parsed["commands"][0]["args"][0], "hello world");
        assert_eq!(parsed["commands"][0]["cwd"], "/tmp/ajax worktrees/feat;rm");
    }

    #[test]
    fn inspect_human_renders_task_resource_details() {
        let rendered = render_inspect_human(&InspectResponse {
            task: TaskSummary {
                id: "task-1".to_string(),
                qualified_handle: "web/fix-login".to_string(),
                title: "Fix login".to_string(),
                lifecycle_status: "Reviewable".to_string(),
                status: ajax_core::ui_state::TaskStatus::Waiting,
                status_explanation: Some("Ready for review".to_string()),
                runtime_observation_error: None,
                needs_attention: true,
                live_status: None,
                actions: vec!["resume".to_string()],
            },
            branch: "ajax/fix-login".to_string(),
            worktree_path: "/tmp/worktrees/web-fix-login".to_string(),
            tmux_session: "ajax-web-fix-login".to_string(),
            flags: vec!["needs-input".to_string(), "dirty".to_string()],
        });

        assert_eq!(
            rendered,
            "web/fix-login\tWaiting - Ready for review\tFix login\nbranch: ajax/fix-login\nworktree: /tmp/worktrees/web-fix-login\ntmux: ajax-web-fix-login\nflags: needs-input, dirty"
        );
    }

    #[test]
    fn checkout_mismatch_renders_identically_in_human_and_json() {
        const EXPLANATION: &str = "Worktree on fix/pane-stuck; expected ajax/fix-login";
        let response = TasksResponse {
            tasks: vec![TaskSummary {
                id: "task-1".to_string(),
                qualified_handle: "web/fix-login".to_string(),
                title: "Fix login".to_string(),
                lifecycle_status: "Active".to_string(),
                status: ajax_core::ui_state::TaskStatus::Error,
                status_explanation: Some(EXPLANATION.to_string()),
                runtime_observation_error: None,
                needs_attention: true,
                live_status: None,
                actions: vec!["repair".to_string(), "resume".to_string()],
            }],
        };

        let human = super::render_tasks_human(&response);
        assert_eq!(
            human,
            format!("web/fix-login\tError - {EXPLANATION}\tFix login")
        );

        let json = super::render_response(response, true, super::render_tasks_human).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let task = &parsed["tasks"][0];

        assert_eq!(task["status"], "error");
        assert_eq!(task["status_explanation"], EXPLANATION);
        assert_eq!(task["actions"], serde_json::json!(["repair", "resume"]));
    }

    #[test]
    fn task_human_renders_probe_failure_status_instead_of_lifecycle() {
        let rendered = render_tasks_human(&TasksResponse {
            tasks: vec![TaskSummary {
                id: "task-1".to_string(),
                qualified_handle: "web/fix-login".to_string(),
                title: "Fix login".to_string(),
                lifecycle_status: "Active".to_string(),
                status: ajax_core::ui_state::TaskStatus::Error,
                status_explanation: Some("Status unavailable".to_string()),
                runtime_observation_error: Some("tmux server unavailable".to_string()),
                needs_attention: true,
                live_status: None,
                actions: vec!["repair".to_string()],
            }],
        });

        assert_eq!(
            rendered,
            "web/fix-login\tError - Status unavailable\tFix login"
        );
        assert!(!rendered.contains("Unknown"));
    }

    #[test]
    fn inbox_human_renders_annotation_item_action_lines() {
        let rendered = render_inbox_human(&InboxResponse {
            items: vec![AnnotationItem {
                task_id: TaskId::new("task-1"),
                task_handle: "web/fix-login".to_string(),
                reason: "needs_input".to_string(),
                severity: 1,
                action: OperatorAction::Resume,
            }],
        });

        assert_eq!(rendered, "web/fix-login: needs_input -> resume");
    }
}

use ajax_core::{
    adapters::ProcessCommandRunner,
    commands::{self, CommandContext},
    config::{
        RuntimePathField, RuntimePathOverride, RuntimePathSource, RuntimePaths, WorktreePlacement,
    },
    output::{state_export_json_snapshot, DoctorCheck},
    registry::InMemoryRegistry,
    task_operations::drop_task::plan_drop_confirmation,
    task_operations::operator_dispatch::{plan_task_command_operation, TaskCommandKind},
};
use clap::ArgMatches;

use crate::cockpit_backend::render_cockpit_command;
use crate::{
    command_error, current_open_mode, new_task_request,
    render::{
        render_doctor_human, render_inbox_human, render_inspect_human, render_next_human,
        render_plan, render_repos_human, render_response, render_tasks_human,
    },
    task_arg, CliContextPaths, CliError,
};

pub(crate) fn render_snapshot_matches(
    matches: &ArgMatches,
    context: &CommandContext<InMemoryRegistry>,
) -> Result<String, CliError> {
    render_matches_with_paths(matches, context, None)
}

pub(crate) fn render_matches_with_paths(
    matches: &ArgMatches,
    context: &CommandContext<InMemoryRegistry>,
    paths: Option<&CliContextPaths>,
) -> Result<String, CliError> {
    let Some((name, subcommand)) = matches.subcommand() else {
        return Err(CliError::CommandFailed(
            "command is required; pass --help".to_string(),
        ));
    };
    let json = matches!(subcommand.try_get_one::<bool>("json"), Ok(Some(&true)));
    match name {
        "repos" => render_response(commands::list_repos(context), json, render_repos_human),
        "tasks" => {
            let repo = subcommand.get_one::<String>("repo").map(String::as_str);
            let tasks = commands::list_tasks(context, repo);
            render_response(tasks, json, render_tasks_human)
        }
        "inspect" => {
            let task = subcommand
                .get_one::<String>("task")
                .map_or("", String::as_str);
            let response = commands::inspect_task(context, task).map_err(command_error)?;
            render_response(response, json, render_inspect_human)
        }
        "start" | "resume" | "repair" | "review" | "ship" | "drop" | "tidy" => {
            render_plan_command(name, context, subcommand)
        }
        "next" => render_response(commands::next(context), json, render_next_human),
        "inbox" => render_response(commands::inbox(context), json, render_inbox_human),
        "ready" => render_response(commands::review_queue(context), json, render_tasks_human),
        "doctor" => {
            let mut response = commands::doctor(context);
            let checks = paths.map(context_path_checks).unwrap_or_default();
            response.checks.extend(checks);
            render_response(response, json, render_doctor_human)
        }
        "status" => render_response(commands::status(context), json, render_tasks_human),
        "runtime" => render_runtime_paths(&context.runtime_paths, json),
        "state" => render_state_command(context, subcommand),
        "cockpit" => render_cockpit_command(context, subcommand),
        "supervise" => Err(CliError::CommandFailed(
            "supervise requires mutable context and runner support".to_string(),
        )),
        _ => Err(CliError::CommandFailed(format!(
            "unsupported command: {name}"
        ))),
    }
}

fn render_plan_command(
    name: &str,
    context: &CommandContext<InMemoryRegistry>,
    subcommand: &ArgMatches,
) -> Result<String, CliError> {
    let mut plan = if name == "tidy" {
        commands::sweep_cleanup_plan(context)
    } else if name == "start" {
        let request = new_task_request(subcommand)?;
        commands::new_task_plan(context, request).map_err(command_error)?
    } else {
        let task = task_arg(subcommand)?;
        match name {
            "resume" => commands::open_task_plan(context, task, current_open_mode()),
            "repair" => {
                let mode = current_open_mode();
                plan_task_command_operation(context, TaskCommandKind::Repair, task, mode)
            }
            "review" => commands::diff_task_plan(context, task),
            "ship" => commands::merge_task_plan(context, task),
            _ => plan_drop_confirmation(context, task),
        }
        .map_err(command_error)?
    };
    if name == "tidy" {
        if let Some(mode) = match subcommand.get_one::<String>("orphans").map(String::as_str) {
            Some("all") => Some(commands::OrphanGcMode::All),
            Some("ajax") => Some(commands::OrphanGcMode::AjaxShaped),
            _ => None,
        } {
            let mut runner = ProcessCommandRunner;
            commands::append_orphan_gc_to_plan(context, &mut plan, &mut runner, mode)
                .map_err(command_error)?;
        }
    }
    if subcommand.get_flag("execute") {
        return Err(CliError::CommandFailed(
            "execution requires mutable context and runner support".to_string(),
        ));
    }
    render_plan(plan, subcommand.get_flag("json"))
}

pub(crate) fn render_runtime_paths(paths: &RuntimePaths, json: bool) -> Result<String, CliError> {
    if json {
        return serde_json::to_string_pretty(&runtime_paths_json(paths))
            .map_err(|error| CliError::JsonSerialization(error.to_string()));
    }

    let mut lines = vec![
        format!("profile: {}", paths.profile),
        format!("config_file: {}", paths.config_file.display()),
        format!("state_db: {}", paths.state_db.display()),
        format!("logs_dir: {}", paths.logs_dir.display()),
        format!("cache_dir: {}", paths.cache_dir.display()),
    ];
    match &paths.worktree_placement {
        WorktreePlacement::LegacySibling => {
            lines.push("worktree_placement: legacy_sibling".to_string());
        }
        WorktreePlacement::Root(root) => {
            lines.push("worktree_placement: root".to_string());
            lines.push(format!("worktree_root: {}", root.display()));
        }
    }
    for override_info in &paths.overrides {
        lines.push(format!(
            "override: {} from {}",
            runtime_field_name(override_info.field),
            runtime_source_name(override_info.source)
        ));
    }

    Ok(lines.join("\n"))
}

fn runtime_paths_json(paths: &RuntimePaths) -> serde_json::Value {
    serde_json::json!({
        "profile": paths.profile,
        "config_file": paths.config_file.display().to_string(),
        "state_db": paths.state_db.display().to_string(),
        "logs_dir": paths.logs_dir.display().to_string(),
        "cache_dir": paths.cache_dir.display().to_string(),
        "worktree_placement": worktree_placement_json(&paths.worktree_placement),
        "overrides": paths.overrides.iter().map(runtime_override_json).collect::<Vec<_>>(),
    })
}

fn worktree_placement_json(placement: &WorktreePlacement) -> serde_json::Value {
    match placement {
        WorktreePlacement::LegacySibling => serde_json::json!({
            "kind": "legacy_sibling",
            "root": null,
        }),
        WorktreePlacement::Root(root) => serde_json::json!({
            "kind": "root",
            "root": root.display().to_string(),
        }),
    }
}

fn runtime_override_json(override_info: &RuntimePathOverride) -> serde_json::Value {
    serde_json::json!({
        "field": runtime_field_name(override_info.field),
        "source": runtime_source_name(override_info.source),
    })
}

fn runtime_field_name(field: RuntimePathField) -> &'static str {
    match field {
        RuntimePathField::ConfigFile => "config_file",
        RuntimePathField::StateDb => "state_db",
        RuntimePathField::WorktreeRoot => "worktree_root",
    }
}

fn runtime_source_name(source: RuntimePathSource) -> &'static str {
    match source {
        RuntimePathSource::Cli => "cli",
        RuntimePathSource::Env => "env",
    }
}

fn render_state_command(
    context: &CommandContext<InMemoryRegistry>,
    matches: &ArgMatches,
) -> Result<String, CliError> {
    match matches.subcommand() {
        Some(("export", subcommand)) => {
            let output = subcommand.get_one::<String>("output").ok_or_else(|| {
                CliError::CommandFailed("state export --output is required".to_string())
            })?;
            export_state_snapshot(context, std::path::Path::new(output))
        }
        Some((name, _)) => Err(CliError::CommandFailed(format!(
            "unknown state subcommand: {name}"
        ))),
        None => Err(CliError::CommandFailed(
            "state subcommand is required".to_string(),
        )),
    }
}

fn export_state_snapshot(
    context: &CommandContext<InMemoryRegistry>,
    path: &std::path::Path,
) -> Result<String, CliError> {
    if path.exists() {
        return Err(CliError::CommandFailed(format!(
            "state export target already exists: {}",
            path.display()
        )));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| CliError::CommandFailed(error.to_string()))?;
    }
    let json = state_export_json_snapshot(&context.config, &context.registry)
        .map_err(|error| CliError::CommandFailed(format!("state export failed: {error}")))?;
    std::fs::write(path, json)
        .map_err(|error| CliError::CommandFailed(format!("state export failed: {error}")))?;

    Ok(format!("exported state snapshot: {}", path.display()))
}

fn context_path_checks(paths: &CliContextPaths) -> Vec<DoctorCheck> {
    let config_exists = paths.config_file.is_file();
    let state_exists = paths.state_file.is_file();
    let state_parent_creatable = state_exists || parent_directory_available(&paths.state_file);
    let config_path = paths.config_file.display();
    let state_path = paths.state_file.display();
    let config_message = if config_exists {
        format!("file exists: {config_path}")
    } else {
        format!("file not found; defaults in use: {config_path}")
    };
    let state_message = if state_exists {
        format!("file exists: {state_path}")
    } else if state_parent_creatable {
        "parent directory can be created".to_string()
    } else {
        format!("parent directory unavailable: {state_path}")
    };
    vec![
        doctor_check("config:path", config_exists, config_message),
        doctor_check("state:path", state_parent_creatable, state_message),
    ]
}

fn doctor_check(name: &str, ok: bool, message: String) -> DoctorCheck {
    DoctorCheck {
        name: name.to_string(),
        ok,
        message,
    }
}

pub(crate) fn parent_directory_available(path: &std::path::Path) -> bool {
    path.parent().is_some_and(|parent| {
        let parent = if parent.is_absolute() {
            parent.to_path_buf()
        } else {
            let Ok(current_dir) = std::env::current_dir() else {
                return false;
            };
            current_dir.join(parent)
        };
        parent.is_dir() || parent.ancestors().skip(1).any(|ancestor| ancestor.is_dir())
    })
}

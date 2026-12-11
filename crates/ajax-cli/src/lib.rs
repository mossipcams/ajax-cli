mod agent_event;
mod agent_event_notify;
mod agent_hooks;
mod agent_runtime;
mod agent_status_cache;
mod ci_agent_delivery;
mod cli;
mod cockpit_actions;
mod cockpit_backend;
mod cockpit_snapshot;
mod context;
mod delegate_client;
mod dispatch;
mod execution_dispatch;
mod render;
mod self_update;
mod session_shim;
mod snapshot_dispatch;
mod supervise;
mod tmux_task_session;
mod web_backend;
mod web_service;

#[cfg(test)]
pub(crate) use ajax_core::task_operations::operator_dispatch::TaskCommandKind;
#[cfg(test)]
pub(crate) use cockpit_actions::{
    execute_pending_cockpit_action, execute_pending_cockpit_action_with_task_session,
    handle_pending_cockpit_result, tui_cockpit_action, tui_cockpit_confirmed_action,
};
#[cfg(test)]
pub(crate) use cockpit_backend::{refresh_cockpit_snapshot, render_cockpit_command};
#[cfg(test)]
pub(crate) use dispatch::{render_drop_command, render_task_command};
#[cfg(test)]
pub(crate) use snapshot_dispatch::parent_directory_available;

use ajax_core::{
    adapters::{CommandRunner, ProcessCommandRunner},
    commands::{self, CommandContext, CommandError},
    registry::InMemoryRegistry,
};
use clap::ArgMatches;
pub use cli::build_cli;
use cli::{parse_args, ParsedArgs};
use cockpit_backend::stream_live_cockpit_command;
pub use context::CliContextPaths;
use context::{
    context_paths_from_matches, load_context, load_context_with_events, load_tracked_context,
    save_tracked_context, TrackedContext,
};
use execution_dispatch::{render_matches_mut, render_matches_mut_with_paths};
use snapshot_dispatch::render_matches_with_paths;
use std::{ffi::OsStr, io::Write};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CliError {
    CommandFailed(String),
    CommandFailedAfterStateChange(String),
    JsonSerialization(String),
    ContextLoad(String),
    ContextSave(String),
}

fn current_open_mode() -> commands::OpenMode {
    open_mode_from_tmux_env(std::env::var_os("TMUX").as_deref())
}

fn open_mode_from_tmux_env(tmux: Option<&OsStr>) -> commands::OpenMode {
    if tmux.is_some_and(|value| !value.to_string_lossy().is_empty()) {
        commands::OpenMode::SwitchClient
    } else {
        commands::OpenMode::Attach
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CliError::CommandFailed(message) | CliError::CommandFailedAfterStateChange(message) => {
                write!(formatter, "{message}")
            }
            CliError::JsonSerialization(message) => {
                write!(formatter, "json serialization failed: {message}")
            }
            CliError::ContextLoad(message) => write!(formatter, "context load failed: {message}"),
            CliError::ContextSave(message) => write!(formatter, "context save failed: {message}"),
        }
    }
}

impl std::error::Error for CliError {}

impl CliError {
    fn state_changed(&self) -> bool {
        matches!(self, CliError::CommandFailedAfterStateChange(_))
    }

    fn after_state_change(self) -> Self {
        match self {
            CliError::CommandFailed(message) => CliError::CommandFailedAfterStateChange(message),
            error => error,
        }
    }
}

pub fn run_with_args(
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString> + Clone>,
) -> Result<String, CliError> {
    let matches = match parse_args(args)? {
        ParsedArgs::Matches(matches) => matches,
        ParsedArgs::Message(message) => return Ok(message),
    };

    if let Some(("__agent-runtime", subcommand)) = matches.subcommand() {
        return agent_runtime::run_agent_runtime_command(subcommand);
    }

    if let Some(("session-shim", subcommand)) = matches.subcommand() {
        std::process::exit(session_shim::run_session_shim_command(subcommand)?);
    }

    if let Some(("delegate", subcommand)) = matches.subcommand() {
        std::process::exit(delegate_client::run(subcommand)?);
    }

    if let Some(("__agent-event", subcommand)) = matches.subcommand() {
        return agent_event::run_agent_event_command(subcommand);
    }

    if let Some(("agent-hooks", subcommand)) = matches.subcommand() {
        return agent_hooks::run_agent_hooks_command(subcommand);
    }

    let paths = context_paths_from_matches(&matches)?;
    if let Some(("runtime", subcommand)) = matches.subcommand() {
        return snapshot_dispatch::render_runtime_paths(
            &paths.runtime_paths,
            subcommand.get_flag("json"),
        );
    }
    if let Some(("update", subcommand)) = matches.subcommand() {
        return self_update::run_update_command(subcommand, &paths);
    }
    if let Some(service) = web_service::service_subcommand(&matches) {
        return web_service::run_web_service_command(
            service,
            &paths.runtime_paths.profile,
            &web_service::explicit_path_args(&matches),
        );
    }

    let mut tracked = load_tracked_context_for_matches(&paths, &matches)?;
    let mut runner = ProcessCommandRunner;
    let rendered = match render_matches_mut_with_paths(
        &matches,
        &mut tracked.context,
        &mut runner,
        Some(&paths),
        Some(&mut tracked.save_state),
    ) {
        Ok(rendered) => rendered,
        Err(error) => {
            if error.state_changed() {
                authorize_empty_registry_save_for_command(&matches, &mut tracked);
                save_tracked_context(&paths, &mut tracked)?;
            }
            return Err(error);
        }
    };
    if rendered.state_changed {
        authorize_empty_registry_save_for_command(&matches, &mut tracked);
        save_tracked_context(&paths, &mut tracked)?;
    }

    Ok(rendered.output)
}

pub fn run_with_args_to_writer(
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString> + Clone>,
    writer: &mut impl Write,
) -> Result<(), CliError> {
    let matches = match parse_args(args)? {
        ParsedArgs::Matches(matches) => matches,
        ParsedArgs::Message(message) => return write_command_output(writer, &message),
    };

    if let Some(("__agent-runtime", subcommand)) = matches.subcommand() {
        let output = agent_runtime::run_agent_runtime_command(subcommand)?;
        return write_command_output(writer, &output);
    }

    if let Some(("session-shim", subcommand)) = matches.subcommand() {
        std::process::exit(session_shim::run_session_shim_command(subcommand)?);
    }

    if let Some(("delegate", subcommand)) = matches.subcommand() {
        std::process::exit(delegate_client::run(subcommand)?);
    }

    if let Some(("__agent-event", subcommand)) = matches.subcommand() {
        let output = agent_event::run_agent_event_command(subcommand)?;
        return write_command_output(writer, &output);
    }

    if let Some(("agent-hooks", subcommand)) = matches.subcommand() {
        let output = agent_hooks::run_agent_hooks_command(subcommand)?;
        return write_command_output(writer, &output);
    }

    let paths = context_paths_from_matches(&matches)?;
    ajax_core::logging::init_to_logs_dir(&paths.runtime_paths.logs_dir);
    let command = matches.subcommand().map(|(name, _)| name).unwrap_or("none");
    let profile = paths.runtime_paths.profile.clone();

    if let Some(("update", subcommand)) = matches.subcommand() {
        let output = self_update::run_update_command(subcommand, &paths)?;
        return write_command_output(writer, &output);
    }

    if let Some(service) = web_service::service_subcommand(&matches) {
        let output = web_service::run_web_service_command(
            service,
            &profile,
            &web_service::explicit_path_args(&matches),
        )?;
        return write_command_output(writer, &output);
    }

    let mut tracked = match load_tracked_context_for_matches(&paths, &matches) {
        Ok(tracked) => tracked,
        Err(error) => {
            tracing::warn!(
                target: "ajax_cli",
                command = %command,
                profile = %profile,
                error = %error,
                "command failed"
            );
            return Err(error);
        }
    };
    let mut runner = ProcessCommandRunner;

    let mut persist_state = tracked.save_state.clone();
    if let Some(result) = stream_command_to_writer(
        &matches,
        &mut tracked.context,
        &mut runner,
        writer,
        |context| context::save_context_with_state(&paths, context, &mut persist_state),
    ) {
        tracked.save_state = persist_state;
        match result {
            Ok(state_changed) => {
                tracing::info!(
                    target: "ajax_cli",
                    command = %command,
                    profile = %profile,
                    state_changed = state_changed,
                    "command done"
                );
                return Ok(());
            }
            Err(error) => {
                tracing::warn!(
                    target: "ajax_cli",
                    command = %command,
                    profile = %profile,
                    error = %error,
                    "command failed"
                );
                return Err(error);
            }
        }
    }

    let rendered = match render_matches_mut_with_paths(
        &matches,
        &mut tracked.context,
        &mut runner,
        Some(&paths),
        Some(&mut tracked.save_state),
    ) {
        Ok(rendered) => rendered,
        Err(error) => {
            if error.state_changed() {
                authorize_empty_registry_save_for_command(&matches, &mut tracked);
                if let Err(save_error) = save_tracked_context(&paths, &mut tracked) {
                    tracing::warn!(
                        target: "ajax_cli",
                        command = %command,
                        profile = %profile,
                        error = %save_error,
                        "command failed"
                    );
                    return Err(save_error);
                }
            }
            tracing::warn!(
                target: "ajax_cli",
                command = %command,
                profile = %profile,
                error = %error,
                "command failed"
            );
            return Err(error);
        }
    };
    if rendered.state_changed {
        authorize_empty_registry_save_for_command(&matches, &mut tracked);
        if let Err(error) = save_tracked_context(&paths, &mut tracked) {
            tracing::warn!(
                target: "ajax_cli",
                command = %command,
                profile = %profile,
                error = %error,
                "command failed"
            );
            return Err(error);
        }
    }
    tracing::info!(
        target: "ajax_cli",
        command = %command,
        profile = %profile,
        state_changed = rendered.state_changed,
        "command done"
    );
    write_command_output(writer, &rendered.output)
}

pub fn run_with_context(
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString> + Clone>,
    context: &CommandContext<InMemoryRegistry>,
) -> Result<String, CliError> {
    let matches = match parse_args(args)? {
        ParsedArgs::Matches(matches) => matches,
        ParsedArgs::Message(message) => return Ok(message),
    };

    snapshot_dispatch::render_snapshot_matches(&matches, context)
}

pub fn run_with_context_and_runner(
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString> + Clone>,
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut impl CommandRunner,
) -> Result<String, CliError> {
    let matches = match parse_args(args)? {
        ParsedArgs::Matches(matches) => matches,
        ParsedArgs::Message(message) => return Ok(message),
    };

    render_matches_mut(&matches, context, runner, current_open_mode())
        .map(|rendered| rendered.output)
}

pub fn run_with_context_and_runner_to_writer(
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString> + Clone>,
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut impl CommandRunner,
    writer: &mut impl Write,
) -> Result<bool, CliError> {
    let matches = match parse_args(args)? {
        ParsedArgs::Matches(matches) => matches,
        ParsedArgs::Message(message) => {
            write_command_output(writer, &message)?;
            return Ok(false);
        }
    };

    if let Some(result) =
        stream_command_to_writer(&matches, context, runner, writer, |_context| Ok(()))
    {
        return result;
    }

    let rendered = render_matches_mut(&matches, context, runner, current_open_mode())?;
    write_command_output(writer, &rendered.output)?;
    Ok(rendered.state_changed)
}

pub fn run_with_context_paths(
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString> + Clone>,
    paths: &CliContextPaths,
) -> Result<String, CliError> {
    let matches = match parse_args(args)? {
        ParsedArgs::Matches(matches) => matches,
        ParsedArgs::Message(message) => return Ok(message),
    };
    let context = load_context_for_matches(paths, &matches)?;

    render_matches_with_paths(&matches, &context, Some(paths))
}

pub fn run_with_context_paths_and_runner(
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString> + Clone>,
    paths: &CliContextPaths,
    runner: &mut impl CommandRunner,
) -> Result<String, CliError> {
    let matches = match parse_args(args)? {
        ParsedArgs::Matches(matches) => matches,
        ParsedArgs::Message(message) => return Ok(message),
    };
    let mut tracked = load_tracked_context_for_matches(paths, &matches)?;
    let rendered = match render_matches_mut_with_paths(
        &matches,
        &mut tracked.context,
        runner,
        Some(paths),
        Some(&mut tracked.save_state),
    ) {
        Ok(rendered) => rendered,
        Err(error) => {
            if error.state_changed() {
                authorize_empty_registry_save_for_command(&matches, &mut tracked);
                save_tracked_context(paths, &mut tracked)?;
            }
            return Err(error);
        }
    };
    if rendered.state_changed {
        authorize_empty_registry_save_for_command(&matches, &mut tracked);
        save_tracked_context(paths, &mut tracked)?;
    }

    Ok(rendered.output)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RenderedCommand {
    output: String,
    state_changed: bool,
}

fn authorize_empty_registry_save_for_command(matches: &ArgMatches, tracked: &mut TrackedContext) {
    if matches
        .subcommand()
        .is_some_and(|(name, subcommand)| name == "drop" && subcommand.get_flag("execute"))
    {
        tracked.save_state.allow_empty_registry_once();
    }
}

fn load_context_for_matches(
    paths: &CliContextPaths,
    matches: &ArgMatches,
) -> Result<CommandContext<InMemoryRegistry>, CliError> {
    if matches.subcommand().is_some_and(|(name, subcommand)| {
        name == "state" && matches!(subcommand.subcommand(), Some(("export", _)))
    }) {
        load_context_with_events(paths)
    } else {
        load_context(paths)
    }
}

fn load_tracked_context_for_matches(
    paths: &CliContextPaths,
    matches: &ArgMatches,
) -> Result<TrackedContext, CliError> {
    if matches.subcommand().is_some_and(|(name, subcommand)| {
        name == "state" && matches!(subcommand.subcommand(), Some(("export", _)))
    }) {
        let context = load_context_with_events(paths)?;
        Ok(TrackedContext {
            save_state: context::context_save_state_from_registry(&context.registry),
            context,
        })
    } else {
        load_tracked_context(paths)
    }
}

fn stream_command_to_writer<R, W, P>(
    matches: &ArgMatches,
    context: &mut CommandContext<InMemoryRegistry>,
    runner: &mut R,
    writer: &mut W,
    persist: P,
) -> Option<Result<bool, CliError>>
where
    R: CommandRunner,
    W: Write,
    P: FnMut(&CommandContext<InMemoryRegistry>) -> Result<(), CliError>,
{
    if matches
        .subcommand()
        .is_some_and(|(name, subcommand)| name == "cockpit" && subcommand.get_flag("watch"))
    {
        return Some(stream_live_cockpit_command(
            context,
            matches.subcommand().unwrap().1,
            runner,
            writer,
            persist,
        ));
    }

    None
}

fn write_command_output(writer: &mut impl Write, output: &str) -> Result<(), CliError> {
    match writeln!(writer, "{output}") {
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(CliError::CommandFailed(error.to_string())),
        Ok(()) => Ok(()),
    }
}

fn new_task_request(matches: &ArgMatches) -> Result<commands::NewTaskRequest, CliError> {
    let repo = matches
        .get_one::<String>("repo")
        .cloned()
        .unwrap_or_else(|| "web".to_string());
    let title = matches.get_one::<String>("title").cloned().ok_or_else(|| {
        CliError::CommandFailed("task title is required; pass --title".to_string())
    })?;
    if title.trim().is_empty() {
        return Err(CliError::CommandFailed(
            "task title is required; pass --title".to_string(),
        ));
    }
    let agent = matches
        .get_one::<String>("agent")
        .cloned()
        .unwrap_or_else(|| "codex".to_string());

    Ok(commands::NewTaskRequest {
        repo,
        title,
        agent,
        skip_interactive_agent: false,
        model: None,
    })
}

fn task_arg(matches: &ArgMatches) -> Result<&str, CliError> {
    matches
        .get_one::<String>("task")
        .map(String::as_str)
        .ok_or_else(|| CliError::CommandFailed("task argument is required".to_string()))
}

fn command_error(error: CommandError) -> CliError {
    match error {
        CommandError::TaskNotFound(task) => {
            CliError::CommandFailed(format!("task not found: {task}"))
        }
        CommandError::RepoNotFound(repo) => {
            CliError::CommandFailed(format!("repo not found: {repo}"))
        }
        CommandError::ConfirmationRequired => {
            CliError::CommandFailed("confirmation required; pass --yes".to_string())
        }
        CommandError::PlanBlocked(reasons) => {
            CliError::CommandFailed(format!("plan blocked: {}", reasons.join(", ")))
        }
        CommandError::CommandRun(error) => {
            CliError::CommandFailed(format!("command failed: {error}"))
        }
        CommandError::Registry(error) => {
            CliError::CommandFailed(format!("registry update failed: {error}"))
        }
    }
}

#[cfg(test)]
#[path = "lib/tests/mod.rs"]
mod tests;

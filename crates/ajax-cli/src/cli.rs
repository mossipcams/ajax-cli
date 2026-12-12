use clap::error::ErrorKind;
use clap::ArgAction::SetTrue;
use clap::{Arg, ArgMatches, Command};
use std::ffi::OsString;

use crate::web_service::{DEFAULT_WEB_HOST, DEFAULT_WEB_PORT};
use crate::CliError;

pub enum ParsedArgs {
    Matches(ArgMatches),
    Message(String),
}

pub fn build_cli() -> Command {
    Command::new("ajax-cli")
        .version(build_version())
        .about("Semi-agentic operator console for isolated AI coding tasks")
        .arg(Arg::new("profile").long("profile").value_name("NAME"))
        .arg(Arg::new("home").long("home").value_name("PATH"))
        .arg(Arg::new("config").long("config").value_name("PATH"))
        .arg(Arg::new("state").long("state").value_name("PATH"))
        .arg(
            Arg::new("worktree-root")
                .long("worktree-root")
                .value_name("PATH"),
        )
        .subcommand(json_command("repos").about("List configured repos"))
        .subcommand(tasks_command())
        .subcommand(task_command("inspect"))
        .subcommand(
            executable_command(json_command("start"))
                .about("Create a new task environment")
                .arg(Arg::new("repo").long("repo").value_name("REPO"))
                .arg(Arg::new("title").long("title").value_name("TITLE"))
                .arg(Arg::new("agent").long("agent").value_name("AGENT")),
        )
        .subcommand(executable_command(task_command("resume")))
        .subcommand(executable_command(task_command("repair")))
        .subcommand(executable_command(task_command("review")))
        .subcommand(executable_command(task_command("ship")))
        .subcommand(executable_command(task_command("drop")))
        .subcommand(executable_command(
            json_command("tidy")
                .about("Clean safe task environments across repos")
                .arg(
                    Arg::new("orphans")
                        .long("orphans")
                        .num_args(0..=1)
                        .default_missing_value("ajax")
                        .value_parser(["ajax", "all"])
                        .help(
                            "Also force-remove unregistered leftovers: ajax (ajax/* branches and ajax-* worktrees) or all (includes foreign sibling worktrees; still skips non-ajax/* branch deletes and main)",
                        ),
                ),
        ))
        .subcommand(json_command("next").about("Show the next task needing attention"))
        .subcommand(json_command("inbox").about("Show global attention inbox"))
        .subcommand(json_command("ready").about("Show tasks ready for review"))
        .subcommand(json_command("status").about("Show Ajax status"))
        .subcommand(json_command("runtime").about("Show Ajax runtime paths"))
        .subcommand(state_command())
        .subcommand(json_command("doctor").about("Check local Ajax dependencies and health"))
        .subcommand(supervise_command())
        .subcommand(agent_runtime_command())
        .subcommand(session_shim_command())
        .subcommand(delegate_command())
        .subcommand(agent_event_command())
        .subcommand(agent_hooks_command())
        .subcommand(web_command())
        .subcommand(update_command())
        .subcommand(cockpit_alias_command("stable"))
        .subcommand(cockpit_alias_command("dev"))
        .subcommand(cockpit_command())
}

pub fn parse_args<I, T>(args: I) -> Result<ParsedArgs, CliError>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    build_cli()
        .try_get_matches_from(args)
        .map(ParsedArgs::Matches)
        .or_else(|error| match error.kind() {
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                Ok(ParsedArgs::Message(error.to_string()))
            }
            _ => Err(CliError::CommandFailed(error.to_string())),
        })
}

fn flag_arg(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name).long(name).help(help).action(SetTrue)
}

fn required_arg(name: &'static str) -> Arg {
    Arg::new(name).long(name).required(true)
}

fn hidden_path_arg(name: &'static str) -> Arg {
    Arg::new(name).long(name).value_name("PATH").hide(true)
}

fn tasks_command() -> Command {
    json_command("tasks")
        .about("List task environments")
        .arg(Arg::new("repo").long("repo").value_name("REPO"))
}

fn task_command(name: &'static str) -> Command {
    json_command(name)
        .about("Operate on a task")
        .arg(Arg::new("task").value_name("REPO/HANDLE").required(true))
}

fn executable_command(command: Command) -> Command {
    command.args([
        flag_arg("execute", "Execute the planned external commands"),
        flag_arg("yes", "Confirm commands that require confirmation"),
    ])
}

fn supervise_command() -> Command {
    json_command("supervise")
        .about("Run an agent under the Ajax live supervisor")
        .arg(Arg::new("task").long("task").value_name("REPO/HANDLE"))
        .arg(required_arg("prompt").value_name("PROMPT"))
        .arg(
            Arg::new("agent")
                .long("agent")
                .value_name("AGENT")
                .help("Agent CLI to supervise: codex or cursor")
                .default_value("codex"),
        )
        .arg(hidden_path_arg("codex-bin"))
        .arg(hidden_path_arg("cursor-bin"))
}

fn build_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| ajax_web::slices::self_update::build_label(env!("CARGO_PKG_VERSION")))
}

fn update_command() -> Command {
    Command::new("update")
        .about("Install a verified prebuilt build into the launchd web service and restart it")
        .arg(
            Arg::new("channel")
                .long("channel")
                .value_parser(["release", "dev"])
                .default_value("release")
                .help("release: newest stable GitHub release; dev: latest main build"),
        )
}

fn agent_hooks_command() -> Command {
    Command::new("agent-hooks")
        .about("Manage agent status hooks for supported clients")
        .subcommand(
            Command::new("install").about("Install agent status hooks for supported clients"),
        )
}

fn agent_event_command() -> Command {
    Command::new("__agent-event")
        .hide(true)
        .arg(required_arg("client").value_name("CLIENT"))
        .arg(required_arg("event").value_name("EVENT"))
}

fn agent_runtime_command() -> Command {
    Command::new("__agent-runtime")
        .hide(true)
        .arg(required_arg("task-id").value_name("TASK_ID"))
        .arg(required_arg("state-root").value_name("PATH"))
        .arg(
            Arg::new("program")
                .value_name("PROGRAM")
                .required(true)
                .allow_hyphen_values(true),
        )
        .arg(
            Arg::new("agent-args")
                .value_name("ARGS")
                .num_args(0..)
                .trailing_var_arg(true)
                .allow_hyphen_values(true),
        )
}

fn session_shim_command() -> Command {
    Command::new("session-shim")
        .hide(true)
        .arg(required_arg("handle").value_name("HANDLE"))
        .arg(
            Arg::new("state-dir")
                .long("state-dir")
                .value_name("PATH")
                .value_parser(clap::value_parser!(std::path::PathBuf))
                .required(true),
        )
        .arg(
            Arg::new("program")
                .value_name("PROGRAM")
                .value_parser(clap::value_parser!(OsString))
                .num_args(1..)
                .last(true)
                .required(true)
                .allow_hyphen_values(true),
        )
}

fn delegate_command() -> Command {
    Command::new("delegate")
        .about("Manage Ajax child delegate runs (agent-facing)")
        .hide(true)
        .disable_help_flag(true)
        .arg(
            Arg::new("args")
                .num_args(0..)
                .trailing_var_arg(true)
                .allow_hyphen_values(true),
        )
}

fn state_command() -> Command {
    Command::new("state")
        .about("Manage Ajax durable state")
        .subcommand(
            Command::new("export")
                .about("Export the current registry state as JSON")
                .arg(required_arg("output").value_name("PATH")),
        )
}

fn web_command() -> Command {
    Command::new("web")
        .about("Serve the Ajax mobile web cockpit")
        .args_conflicts_with_subcommands(true)
        .args([host_arg(), port_arg().default_value(DEFAULT_WEB_PORT)])
        .subcommand(web_service_command())
}

fn host_arg() -> Arg {
    Arg::new("host")
        .long("host")
        .value_name("HOST")
        .default_value(DEFAULT_WEB_HOST)
}

/// No default here: `web service install` picks a port per profile when none is given.
fn port_arg() -> Arg {
    Arg::new("port").long("port").value_name("PORT")
}

fn web_service_command() -> Command {
    Command::new("service")
        .about("Run the web cockpit as a macOS launchd service for this profile")
        .subcommand_required(true)
        .subcommand(
            Command::new("install")
                .about("Install and load the launchd job (starts at login, restarts on failure)")
                .args([host_arg(), port_arg()]),
        )
        .subcommand(Command::new("uninstall").about("Unload and remove the launchd job"))
        .subcommand(Command::new("start").about("Load the launchd job and start the server"))
        .subcommand(Command::new("stop").about("Unload the launchd job and stop the server"))
        .subcommand(
            Command::new("status").about("Show whether the launchd job is installed and running"),
        )
}

fn cockpit_command() -> Command {
    Command::new("cockpit")
        .about("Render the Ajax operator cockpit")
        .args(cockpit_args())
}

fn cockpit_alias_command(name: &'static str) -> Command {
    Command::new(name)
        .about("Start an Ajax Cockpit instance")
        .args(cockpit_args())
}

fn cockpit_args() -> Vec<Arg> {
    vec![
        flag_arg("no-web", "Do not auto-start the mobile web companion"),
        flag_arg("watch", "Keep rendering cockpit frames"),
        flag_arg("json", "Emit machine-readable JSON"),
        Arg::new("interval-ms")
            .long("interval-ms")
            .value_name("MILLISECONDS")
            .default_value("1000"),
        Arg::new("iterations")
            .long("iterations")
            .value_name("COUNT")
            .hide(true),
    ]
}

fn json_command(name: &'static str) -> Command {
    Command::new(name).arg(flag_arg("json", "Emit machine-readable JSON"))
}

#[cfg(test)]
mod tests {
    use super::{parse_args, ParsedArgs};

    #[test]
    fn global_profile_is_accepted_before_runtime_subcommand() {
        let ParsedArgs::Matches(matches) =
            parse_args(["ajax-cli", "--profile", "dev", "runtime"]).unwrap()
        else {
            panic!("expected parsed matches");
        };

        assert_eq!(matches.get_one::<String>("profile").unwrap(), "dev");
        assert_eq!(matches.subcommand_name(), Some("runtime"));
    }

    #[test]
    fn global_home_is_accepted_before_subcommands() {
        let ParsedArgs::Matches(matches) =
            parse_args(["ajax-cli", "--home", "/tmp/ajax-dev", "status"]).unwrap()
        else {
            panic!("expected parsed matches");
        };

        assert_eq!(matches.get_one::<String>("home").unwrap(), "/tmp/ajax-dev");
        assert_eq!(matches.subcommand_name(), Some("status"));
    }

    #[test]
    fn global_direct_path_overrides_are_accepted() {
        let ParsedArgs::Matches(matches) = parse_args([
            "ajax-cli",
            "--config",
            "/tmp/config.toml",
            "--state",
            "/tmp/ajax.db",
            "--worktree-root",
            "/tmp/worktrees",
            "runtime",
        ])
        .unwrap() else {
            panic!("expected parsed matches");
        };

        assert_eq!(
            matches.get_one::<String>("config").unwrap(),
            "/tmp/config.toml"
        );
        assert_eq!(matches.get_one::<String>("state").unwrap(), "/tmp/ajax.db");
        assert_eq!(
            matches.get_one::<String>("worktree-root").unwrap(),
            "/tmp/worktrees"
        );
    }

    #[test]
    fn runtime_command_accepts_json_flag() {
        let ParsedArgs::Matches(matches) = parse_args(["ajax-cli", "runtime", "--json"]).unwrap()
        else {
            panic!("expected parsed matches");
        };
        let Some((_, subcommand)) = matches.subcommand() else {
            panic!("expected runtime subcommand");
        };

        assert!(subcommand.get_flag("json"));
    }

    #[test]
    fn web_command_accepts_mobile_bind_options() {
        let ParsedArgs::Matches(matches) =
            parse_args(["ajax", "web", "--host", "0.0.0.0", "--port", "8787"]).unwrap()
        else {
            panic!("expected parsed matches");
        };
        let Some(("web", web_matches)) = matches.subcommand() else {
            panic!("expected web subcommand");
        };

        assert_eq!(
            web_matches.get_one::<String>("host").map(String::as_str),
            Some("0.0.0.0")
        );
        assert_eq!(
            web_matches.get_one::<String>("port").map(String::as_str),
            Some("8787")
        );
    }

    #[test]
    fn cockpit_command_accepts_mobile_web_opt_out() {
        let ParsedArgs::Matches(matches) = parse_args(["ajax", "cockpit", "--no-web"]).unwrap()
        else {
            panic!("expected parsed matches");
        };
        let Some(("cockpit", cockpit_matches)) = matches.subcommand() else {
            panic!("expected cockpit subcommand");
        };

        assert!(cockpit_matches.get_flag("no-web"));
    }
}

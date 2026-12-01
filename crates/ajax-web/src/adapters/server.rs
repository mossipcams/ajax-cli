#[cfg(not(test))]
use std::{process::Command, thread, time::Duration};

#[cfg(not(test))]
const RESTART_DELAY: Duration = Duration::from_millis(400);

const RESTART_SCRIPT_ENV: &str = "AJAX_WEB_RESTART_SCRIPT";
const RESTART_PROFILE_ENV: &str = "AJAX_WEB_RESTART_PROFILE";
const RESTART_PORT_ENV: &str = "AJAX_WEB_RESTART_PORT";
const SUPERVISOR_ENV: &str = "AJAX_WEB_SUPERVISOR";
const LAUNCHD_SUPERVISOR: &str = "launchd";
pub const AJAX_PROFILE_ENV: &str = "AJAX_PROFILE";
pub const DEV_PROFILE: &str = "dev";
pub const STABLE_PROFILE: &str = "stable";
pub const DEFAULT_STABLE_PORT: &str = "8787";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartLaunch {
    Respawn,
    Exit,
    Script { path: String, args: Vec<String> },
}

pub fn restart_launch_from_env(
    script_env: Option<&str>,
    profile_env: Option<&str>,
    port_env: Option<&str>,
) -> RestartLaunch {
    if let Some(script) = script_env.filter(|value| !value.is_empty()) {
        let mut args = Vec::new();
        if let Some(profile) = profile_env.filter(|value| !value.is_empty()) {
            args.push("--profile".to_string());
            args.push(profile.to_string());
        }
        if let Some(port) = port_env.filter(|value| !value.is_empty()) {
            args.push("--port".to_string());
            args.push(port.to_string());
        }
        return RestartLaunch::Script {
            path: script.to_string(),
            args,
        };
    }
    RestartLaunch::Respawn
}

pub fn restart_launch_for_supervisor(
    supervisor_env: Option<&str>,
    script_env: Option<&str>,
    profile_env: Option<&str>,
    port_env: Option<&str>,
) -> RestartLaunch {
    let plan = restart_launch_from_env(script_env, profile_env, port_env);
    if supervisor_env == Some(LAUNCHD_SUPERVISOR) && plan == RestartLaunch::Respawn {
        return RestartLaunch::Exit;
    }
    plan
}

#[cfg(not(test))]
fn restart_launch() -> RestartLaunch {
    restart_launch_for_supervisor(
        std::env::var(SUPERVISOR_ENV).ok().as_deref(),
        std::env::var(RESTART_SCRIPT_ENV).ok().as_deref(),
        std::env::var(RESTART_PROFILE_ENV).ok().as_deref(),
        std::env::var(RESTART_PORT_ENV).ok().as_deref(),
    )
}

fn should_exit_after_launch(result: Result<(), String>) -> bool {
    result.is_ok()
}

pub fn schedule_process_restart() {
    #[cfg(not(test))]
    {
        thread::spawn(|| {
            thread::sleep(RESTART_DELAY);
            let result = launch_restart(restart_launch());
            if let Err(ref error) = result {
                eprintln!("Ajax web restart failed: {error}");
            }
            if should_exit_after_launch(result) {
                std::process::exit(0);
            }
        });
    }
}

#[cfg(not(test))]
fn launch_restart(plan: RestartLaunch) -> Result<(), String> {
    match plan {
        RestartLaunch::Respawn => respawn_current_process(),
        RestartLaunch::Exit => Ok(()),
        RestartLaunch::Script { path, args } => spawn_restart_script(&path, &args),
    }
}

#[cfg(not(test))]
fn spawn_restart_script(script: &str, args: &[String]) -> Result<(), String> {
    let mut command = Command::new(script);
    command.args(args).envs(std::env::vars());
    command
        .spawn()
        .map_err(|error| format!("could not spawn restart script {script}: {error}"))?;
    Ok(())
}

#[cfg(not(test))]
fn respawn_current_process() -> Result<(), String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("could not resolve executable: {error}"))?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    Command::new(&executable)
        .args(args)
        .envs(std::env::vars())
        .spawn()
        .map_err(|error| format!("could not spawn replacement process: {error}"))?;
    Ok(())
}

pub fn flag_value_from_args<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2).find_map(|window| {
        (window[0] == flag && !window[1].is_empty()).then_some(window[1].as_str())
    })
}

pub fn web_profile_from_sources<'a>(
    restart_profile: Option<&'a str>,
    cli_profile: Option<&'a str>,
    ajax_profile: Option<&'a str>,
) -> Option<&'a str> {
    restart_profile
        .filter(|value| !value.is_empty())
        .or(cli_profile.filter(|value| !value.is_empty()))
        .or_else(|| ajax_profile.filter(|value| !value.is_empty()))
}

pub fn web_profile_from_env<'a>(
    restart_profile: Option<&'a str>,
    ajax_profile: Option<&'a str>,
) -> Option<&'a str> {
    web_profile_from_sources(restart_profile, None, ajax_profile)
}

pub fn resolved_web_profile_from_env() -> Option<String> {
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    web_profile_from_sources(
        std::env::var(RESTART_PROFILE_ENV).ok().as_deref(),
        flag_value_from_args(&cli_args, "--profile"),
        std::env::var(AJAX_PROFILE_ENV).ok().as_deref(),
    )
    .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::{
        restart_launch_for_supervisor, restart_launch_from_env, schedule_process_restart,
        RestartLaunch,
    };

    #[test]
    fn restart_launch_exits_under_launchd_without_script() {
        assert_eq!(
            restart_launch_for_supervisor(Some("launchd"), None, Some("dev"), Some("8788")),
            RestartLaunch::Exit
        );
        assert_eq!(
            restart_launch_for_supervisor(Some("launchd"), Some(""), None, None),
            RestartLaunch::Exit
        );
    }

    #[test]
    fn restart_launch_keeps_script_and_respawn_outside_launchd() {
        assert_eq!(
            restart_launch_for_supervisor(
                Some("launchd"),
                Some("/repo/scripts/dev-web-restart.sh"),
                None,
                None,
            ),
            RestartLaunch::Script {
                path: "/repo/scripts/dev-web-restart.sh".to_string(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            restart_launch_for_supervisor(None, None, None, None),
            RestartLaunch::Respawn
        );
    }

    #[test]
    fn schedule_process_restart_is_no_op_in_tests() {
        schedule_process_restart();
    }

    #[test]
    fn should_exit_after_launch_only_on_success() {
        assert!(super::should_exit_after_launch(Ok(())));
        assert!(!super::should_exit_after_launch(Err(
            "spawn failed".to_string()
        )));
    }

    #[test]
    fn restart_launch_defaults_to_respawn_without_script_env() {
        assert_eq!(
            restart_launch_from_env(None, None, None),
            RestartLaunch::Respawn
        );
        assert_eq!(
            restart_launch_from_env(Some(""), None, None),
            RestartLaunch::Respawn
        );
    }

    #[test]
    fn restart_launch_uses_script_env_with_profile_and_port() {
        assert_eq!(
            restart_launch_from_env(
                Some("/repo/scripts/dev-web-restart.sh"),
                Some("dev"),
                Some("8788"),
            ),
            RestartLaunch::Script {
                path: "/repo/scripts/dev-web-restart.sh".to_string(),
                args: vec![
                    "--profile".to_string(),
                    "dev".to_string(),
                    "--port".to_string(),
                    "8788".to_string(),
                ],
            }
        );
    }

    #[test]
    fn restart_env_constant_names_match_launcher_contract() {
        assert_eq!(super::RESTART_SCRIPT_ENV, "AJAX_WEB_RESTART_SCRIPT");
        assert_eq!(super::RESTART_PROFILE_ENV, "AJAX_WEB_RESTART_PROFILE");
        assert_eq!(super::RESTART_PORT_ENV, "AJAX_WEB_RESTART_PORT");
        assert_eq!(super::SUPERVISOR_ENV, "AJAX_WEB_SUPERVISOR");
    }

    #[test]
    fn web_profile_from_env_prefers_restart_profile_over_ajax_profile() {
        assert_eq!(
            super::web_profile_from_env(Some("stable"), Some("dev")),
            Some("stable")
        );
        assert_eq!(super::web_profile_from_env(None, Some("dev")), Some("dev"));
        assert_eq!(
            super::web_profile_from_env(Some(""), Some("dev")),
            Some("dev")
        );
        assert_eq!(super::web_profile_from_env(None, None), None);
    }

    #[test]
    fn web_profile_from_sources_prefers_cli_profile_over_ajax_profile() {
        assert_eq!(
            super::web_profile_from_sources(None, Some("stable"), Some("dev")),
            Some("stable")
        );
        assert_eq!(
            super::web_profile_from_sources(Some("dev"), Some("stable"), Some("dev")),
            Some("dev")
        );
    }
}

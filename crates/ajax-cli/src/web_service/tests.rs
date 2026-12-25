use ajax_core::adapters::{CommandOutput, CommandRunError, CommandRunner, CommandSpec};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{
    current_launchd_domain, default_port_for, explicit_path_args, forwarded_env, install,
    install_with_unload_timeout, run_web_service_action, start, stop, uninstall, ServiceConfig,
};

const DOMAIN: &str = "gui/501";
const TARGET: &str = "gui/501/com.ajax.web.dev";
const SCRIPT_KEY: &str = "AJAX_WEB_RESTART_SCRIPT";
const PROFILE_KEY: &str = "AJAX_WEB_RESTART_PROFILE";
const PORT_KEY: &str = "AJAX_WEB_RESTART_PORT";
const ROUTER: &str = "/Users/matt/Projects/ajax-model-router";
const DEV_ARGUMENTS: &str = "/usr/local/bin/ajax --profile dev web --host 0.0.0.0 --port 8787";
const RELOCATED_ARGUMENTS: &str =
    "/usr/local/bin/ajax --home /tmp/ajax-dev --profile dev web --host 0.0.0.0 --port 8787";

#[test]
fn rendered_plist_and_program_arguments_describe_the_installed_job() {
    let plist = service_config().render_plist();
    assert!(plist.contains("<key>Label</key>\n<string>com.ajax.web.dev</string>"));
    assert!(plist.contains("<string>--profile</string>\n<string>dev</string>"));
    assert!(plist.contains("<key>RunAtLoad</key>\n<true/>"));
    assert!(plist.contains("<key>KeepAlive</key>\n<true/>"));
    assert!(plist.contains("<key>AbandonProcessGroup</key>\n<true/>"));
    assert!(plist.contains("<key>AJAX_WEB_SUPERVISOR</key>\n<string>launchd</string>"));
    assert!(plist.contains("<key>ThrottleInterval</key>\n<integer>10</integer>"));
    assert!(plist.contains("<string>/Users/matt/Library/Logs/ajax-web-dev.log</string>"));
    assert_eq!(
        service_config().program_arguments().join(" "),
        DEV_ARGUMENTS
    );
    let mut escaped = service_config();
    escaped.ajax_executable = PathBuf::from("/opt/a&b/<ajax>");
    escaped.working_dir = PathBuf::from("/Users/matt/Desktop/Projects/ajax-cli");
    escaped.env = vec![("PATH".to_string(), "/usr/bin:\"x\"".to_string())];
    let escaped = escaped.render_plist();
    assert!(escaped.contains("<string>/opt/a&amp;b/&lt;ajax&gt;</string>"));
    assert!(escaped.contains(concat!(
        "<key>EnvironmentVariables</key>\n<dict>\n<key>PATH</key>",
        "\n<string>/usr/bin:&quot;x&quot;</string>",
        "\n<key>AJAX_WEB_SUPERVISOR</key>\n<string>launchd</string>\n</dict>",
    )));
    let at = "\n<string>/Users/matt/Desktop/Projects/ajax-cli</string>";
    assert!(escaped.contains(&format!("<key>WorkingDirectory</key>{at}")));
    let mut relocated = service_config();
    relocated.global_args = vec!["--home".to_string(), "/tmp/ajax-dev".to_string()];
    assert_eq!(relocated.program_arguments().join(" "), RELOCATED_ARGUMENTS);
    let mut restarted = service_config();
    restarted.port = "8788".to_string();
    restarted.env = forwarded_env(
        "dev",
        "8788",
        env_from(&[(PROFILE_KEY, "stable"), (PORT_KEY, "9999")]),
    );
    let restarted = restarted.render_plist();
    assert!(restarted.contains("<key>AJAX_WEB_RESTART_PROFILE</key>\n<string>dev</string>"));
    assert!(restarted.contains(&format!("<key>{PORT_KEY}</key>\n<string>8788</string>")));
    assert_eq!(restarted.matches(PROFILE_KEY).count(), 1);
    assert!(!restarted.contains("<string>stable</string>"));
    assert!(!restarted.contains("9999"));
}

#[test]
fn issue_1782_plist_runs_interactive_so_launchd_does_not_throttle_agent_spawns() {
    let plist = service_config().render_plist();

    assert!(plist.contains("<key>ProcessType</key>\n<string>Interactive</string>"));
}

#[test]
fn forwarded_env_keeps_allowlisted_values_and_gates_the_restart_script() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let allowlist = [
        ("PATH", "/usr/bin"),
        ("LANG", "en_US.UTF-8"),
        ("SHELL", "/bin/zsh"),
        ("AJAX_MODEL_ROUTER", ROUTER),
        (SCRIPT_KEY, "/nonexistent/restart.sh"),
    ];
    let env = forwarded_env("dev", "8788", env_from(&allowlist));
    assert!(env.contains(&("PATH".to_string(), "/usr/bin".to_string())));
    assert!(env.contains(&("LANG".to_string(), "en_US.UTF-8".to_string())));
    assert!(env.contains(&("SHELL".to_string(), "/bin/zsh".to_string())));
    assert!(env.contains(&("AJAX_MODEL_ROUTER".to_string(), ROUTER.to_string())));
    assert!(!env.iter().any(|(key, _)| key == "LC_ALL"));
    assert!(!env.iter().any(|(key, _)| key == SCRIPT_KEY));
    let gated = [(SCRIPT_KEY, script)];
    let dev = forwarded_env("dev", "8788", env_from(&gated));
    let stable = forwarded_env("stable", "8787", env_from(&gated));
    assert!(dev.contains(&(SCRIPT_KEY.to_string(), script.to_string())));
    assert!(!stable.iter().any(|(key, _)| key == SCRIPT_KEY));
}

#[test]
fn forwarded_env_includes_model_router_override() {
    let env = forwarded_env(
        "stable",
        "8787",
        env_from(&[(
            "AJAX_MODEL_ROUTER",
            "/Users/matt/Projects/ajax-model-router",
        )]),
    );

    assert!(env.contains(&(
        "AJAX_MODEL_ROUTER".to_string(),
        "/Users/matt/Projects/ajax-model-router".to_string()
    )));
}

#[test]
fn default_port_is_profile_aware() {
    assert_eq!(default_port_for("dev"), "8788");
    assert_eq!(default_port_for("stable"), "8787");
    assert_eq!(default_port_for("other"), "8787");
}

#[test]
fn explicit_path_args_returns_only_flags_typed_on_the_command_line() {
    let home = "/tmp/ajax-dev";
    let argv = ["ajax", "--home", home, "web", "service", "status"];
    let matches = crate::build_cli().try_get_matches_from(argv).unwrap();
    let expected = ["--home".to_string(), home.to_string()];
    assert_eq!(explicit_path_args(&matches), expected);
    let argv = ["ajax", "web", "service", "status"];
    let matches = crate::build_cli().try_get_matches_from(argv).unwrap();
    assert!(explicit_path_args(&matches).is_empty());
}

#[test]
fn web_service_flags_parse_and_install_port_has_no_clap_default() {
    let argv = ["ajax", "web", "--port", "8788"];
    let matches = crate::build_cli().try_get_matches_from(argv).unwrap();
    let web = matches.subcommand_matches("web").unwrap();
    assert_eq!(web.get_one::<String>("port").unwrap(), "8788");
    assert!(super::service_subcommand(&matches).is_none());
    let argv = ["ajax", "web", "service", "install", "--port", "9999"];
    let matches = crate::build_cli().try_get_matches_from(argv).unwrap();
    let service = super::service_subcommand(&matches).unwrap();
    let install = service.subcommand_matches("install").unwrap();
    assert_eq!(install.get_one::<String>("port").unwrap(), "9999");
    let argv = ["ajax", "web", "service", "install"];
    let matches = crate::build_cli().try_get_matches_from(argv).unwrap();
    let service = super::service_subcommand(&matches).unwrap();
    let install = service.subcommand_matches("install").unwrap();
    assert!(install.get_one::<String>("port").is_none());
}

#[test]
fn install_bootstraps_after_polling_until_unloaded_or_reports_failure() {
    let config = temp_config("install");
    let plist = config.plist_path().display().to_string();
    for loaded_prints in [0, 3] {
        let mut runner = fake(None, loaded_prints);
        let output = install(&config, DOMAIN, &mut runner).unwrap();
        let mut expected = vec![command(["bootout", TARGET])];
        expected.extend(vec![command(["print", TARGET]); loaded_prints + 1]);
        expected.push(command(["bootstrap", DOMAIN, &plist]));
        assert_eq!(runner.commands, expected);
        assert!(output.contains("installed com.ajax.web.dev"));
        let written = std::fs::read_to_string(&plist).unwrap();
        assert!(written.contains("com.ajax.web.dev"));
    }
    let mut failing = fake(Some("bootstrap"), 0);
    assert!(install(&config, DOMAIN, &mut failing).is_err());
}

#[test]
fn install_errors_when_launchd_keeps_the_old_job_loaded() {
    let config = temp_config("install-stays-loaded");
    let mut runner = fake(None, usize::MAX);
    let error =
        install_with_unload_timeout(&config, DOMAIN, &mut runner, Duration::ZERO).unwrap_err();
    let message = "still has gui/501/com.ajax.web.dev loaded";
    assert!(error.to_string().contains(message));
    let polls = command(["print", TARGET]);
    assert_eq!(runner.commands, vec![command(["bootout", TARGET]), polls]);
}

#[test]
fn install_rejects_invalid_bind_before_writing_or_running_launchctl() {
    let cases = [
        ("0.0.0.0", "abc", "invalid --port value: abc"),
        ("0.0.0.0", "0", "invalid --port value: 0"),
        ("0.0.0.0", "70000", "invalid --port value: 70000"),
        (" ", "8787", "invalid --host value: must not be empty"),
    ];
    for (host, port, expected) in cases {
        let mut config = temp_config(&format!("invalid-bind-{port}"));
        config.host = host.to_string();
        config.port = port.to_string();
        let mut runner = FakeLaunchctl::default();
        let error = install(&config, DOMAIN, &mut runner).unwrap_err();
        assert!(error.to_string().contains(expected));
        assert!(!config.plist_path().exists());
        assert!(runner.commands.is_empty());
    }
}

#[test]
fn uninstall_removes_plist_and_tolerates_not_loaded() {
    let config = temp_config("uninstall-removes");
    install(&config, DOMAIN, &mut FakeLaunchctl::default()).unwrap();
    let mut runner = fake(Some("bootout"), 0);
    uninstall(&config, DOMAIN, &mut runner).unwrap();
    assert!(!config.plist_path().exists());
    assert_eq!(runner.commands, vec![command(["bootout", TARGET])]);
}

#[test]
fn start_errors_when_not_installed() {
    let mut runner = FakeLaunchctl::default();
    let error = start(&temp_config("start-not-installed"), DOMAIN, &mut runner).unwrap_err();
    assert!(error.to_string().contains("ajax web service install"));
    assert!(runner.commands.is_empty());
}

#[test]
fn start_kickstarts_loaded_job_bootstraps_unloaded_and_surfaces_stderr() {
    let config = temp_config("start");
    install(&config, DOMAIN, &mut FakeLaunchctl::default()).unwrap();
    let plist = config.plist_path().display().to_string();
    let print = command(["print", TARGET]);
    let cases = [
        (1, vec![print.clone(), command(["kickstart", TARGET])]),
        (0, vec![print, command(["bootstrap", DOMAIN, &plist])]),
    ];
    for (loaded_prints, expected) in cases {
        let mut runner = fake(None, loaded_prints);
        start(&config, DOMAIN, &mut runner).unwrap();
        assert_eq!(runner.commands, expected);
    }
    let mut failing = fake(Some("bootstrap"), 0);
    let error = start(&config, DOMAIN, &mut failing).unwrap_err();
    assert!(error.to_string().contains("boom"));
}

#[test]
fn stop_boots_out_job_so_keepalive_does_not_respawn() {
    let mut runner = FakeLaunchctl::default();
    let output = run("stop", &service_config(), &mut runner);
    assert_eq!(runner.commands, vec![command(["bootout", TARGET])]);
    assert!(output.contains("stopped com.ajax.web.dev"));
}

#[test]
fn issue_1873_stop_and_uninstall_fail_when_launchd_keeps_the_job() {
    let config = temp_config("bootout-refused");
    install(&config, DOMAIN, &mut FakeLaunchctl::default()).unwrap();
    let refused = |loaded_prints| FakeLaunchctl {
        failing_status: Some(5),
        ..fake(Some("bootout"), loaded_prints)
    };
    let message = "launchctl bootout gui/501/com.ajax.web.dev failed: boom";

    let stopped = stop(&config, DOMAIN, &mut refused(1)).unwrap_err();
    assert!(stopped.to_string().contains(message));
    let removed = uninstall(&config, DOMAIN, &mut refused(1)).unwrap_err();
    assert!(removed.to_string().contains(message));
    assert!(config.plist_path().exists());

    uninstall(&config, DOMAIN, &mut refused(0)).unwrap();
    assert!(!config.plist_path().exists());
}

#[test]
fn status_reports_installed_loaded_state_and_pid() {
    let config = temp_config("status");
    let installed = "label: com.ajax.web.dev\ninstalled: no\nloaded: ";
    let stopped = run("status", &config, &mut fake(Some("print"), 0));
    assert_eq!(stopped, format!("{installed}no\n"));
    let mut running = fake(None, usize::MAX);
    running.stdout = "\tstate = running\n\tpid = 4242\n".to_string();
    let runtime = "state = running\npid = 4242\n";
    assert_eq!(
        run("status", &config, &mut running),
        format!("{installed}yes\n{runtime}")
    );
}

#[test]
fn launchd_domain_comes_from_id_through_the_runner() {
    let mut runner = FakeLaunchctl::default();
    assert_eq!(current_launchd_domain(&mut runner).unwrap(), "gui/501");
    assert_eq!(runner.commands, vec![CommandSpec::new("id", ["-u"])]);
}

#[derive(Default)]
struct FakeLaunchctl {
    commands: Vec<CommandSpec>,
    failing_verb: Option<&'static str>,
    failing_status: Option<i32>,
    stdout: String,
    loaded_prints: usize,
}

impl CommandRunner for FakeLaunchctl {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        self.commands.push(command.clone());
        if command.program == "id" {
            return Ok(output(0, "501\n", ""));
        }
        let verb = command.args.first().map(String::as_str);
        if verb == Some("print") && self.loaded_prints > 0 {
            self.loaded_prints -= 1;
            return Ok(output(0, &self.stdout, ""));
        }
        if verb == self.failing_verb || verb == Some("print") {
            return Ok(output(self.failing_status.unwrap_or(113), "", "boom"));
        }
        Ok(output(0, "", ""))
    }
}

fn fake(failing_verb: Option<&'static str>, loaded_prints: usize) -> FakeLaunchctl {
    FakeLaunchctl {
        failing_verb,
        loaded_prints,
        ..FakeLaunchctl::default()
    }
}

fn output(status_code: i32, stdout: &str, stderr: &str) -> CommandOutput {
    CommandOutput {
        status_code,
        stdout: stdout.to_string(),
        stderr: stderr.to_string(),
    }
}

fn env_from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |key| {
        pairs
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.to_string())
    }
}

fn service_config() -> ServiceConfig {
    ServiceConfig {
        profile: "dev".to_string(),
        host: "0.0.0.0".to_string(),
        port: "8787".to_string(),
        ajax_executable: PathBuf::from("/usr/local/bin/ajax"),
        global_args: Vec::new(),
        home_dir: PathBuf::from("/Users/matt"),
        working_dir: PathBuf::from("/Users/matt"),
        env: Vec::new(),
    }
}

fn run(name: &str, config: &ServiceConfig, runner: &mut FakeLaunchctl) -> String {
    let argv = ["ajax", "web", "service", name];
    let matches = crate::build_cli().try_get_matches_from(argv).unwrap();
    let service = super::service_subcommand(&matches).unwrap();
    run_web_service_action(service, config, DOMAIN, runner).unwrap()
}

fn command<const N: usize>(args: [&str; N]) -> CommandSpec {
    CommandSpec::new("launchctl", args)
}

fn temp_config(name: &str) -> ServiceConfig {
    let home = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/ajax-web-service-tests/{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&home);
    ServiceConfig {
        home_dir: home,
        ..service_config()
    }
}

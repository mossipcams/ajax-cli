use crate::adapters::{
    program::{harness_command, probe_command, resolve_program, sandbox_on},
    web_session_acp::{CursorCredentialStatus, CursorLogin},
};
use ajax_core::adapters::agent::PI_DEFAULT_MODEL;
use axum::{http::StatusCode, response::IntoResponse, Json};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

mod claude_login;

const WORKER_FAILED: &str = "agent auth worker failed";
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const HOST_CLAUDE_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(20);
const PROBE_READ_GRACE: Duration = Duration::from_millis(500);
const UNDETERMINED: &str = "Could not determine sign-in status";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Harness {
    Claude,
    Codex,
    Cursor,
    Pi,
}

const HARNESSES: [Harness; 4] = [
    Harness::Claude,
    Harness::Codex,
    Harness::Cursor,
    Harness::Pi,
];

impl Harness {
    fn spec(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Claude => ("claude", "claude", "Run `claude auth login` on the host"),
            Self::Codex => ("codex", "codex", "Run `codex login` on the host"),
            Self::Cursor => ("cursor", "agent", "Sign in to Cursor in Settings"),
            Self::Pi => ("pi", "pi", "Run `pi` on the host and sign in with /login"),
        }
    }

    fn name(self) -> &'static str {
        self.spec().0
    }

    fn version_program(self) -> &'static str {
        self.spec().1
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessAuthStatus {
    pub harness: &'static str,
    pub installed: bool,
    pub signed_in: Option<bool>,
    pub detail: Option<String>,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentAuthReport {
    pub harnesses: Vec<HarnessAuthStatus>,
}

struct ProbeOutput {
    success: bool,
    stdout: String,
}

pub async fn axum_agent_auth_status() -> axum::response::Response {
    match tokio::task::spawn_blocking(probe_all).await {
        Ok(report) => Json(report).into_response(),
        Err(_) => {
            let body = Json(json!({ "error": WORKER_FAILED }));
            (StatusCode::INTERNAL_SERVER_ERROR, body).into_response()
        }
    }
}

fn probe_all() -> AgentAuthReport {
    let receivers = HARNESSES.map(|harness| {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let _ = sender.send(probe_harness(harness));
        });
        (harness, receiver)
    });
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let harnesses = receivers
        .into_iter()
        .map(|(harness, receiver)| {
            receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| undetermined(harness))
        })
        .collect();
    AgentAuthReport { harnesses }
}

fn probe_harness(harness: Harness) -> HarnessAuthStatus {
    let (version_sender, version_receiver) = mpsc::channel();
    thread::spawn(move || {
        let version = probe_command(harness.version_program(), &["--version"])
            .ok()
            .and_then(|command| run_probe(command, VERSION_PROBE_TIMEOUT))
            .filter(|output| output.success)
            .and_then(|output| version_from_output(&output.stdout));
        let _ = version_sender.send(version);
    });
    let version_deadline = Instant::now() + VERSION_PROBE_TIMEOUT;

    let mut status = match harness {
        Harness::Claude => claude_status(),
        Harness::Codex => {
            let command = probe_command("codex", &["login", "status"]);
            cli_status(harness, command, codex_signed_in)
        }
        Harness::Cursor => {
            let installed = sandbox_on() || resolve_program("node").is_some();
            let status = installed
                .then(|| CursorLogin::global().status().ok())
                .flatten();
            cursor_status(installed, status.as_ref())
        }
        Harness::Pi => {
            let provider = pi_default_provider();
            let args = [
                "auth",
                "check",
                "--provider",
                provider,
                "--json",
                "--no-refresh",
            ];
            let command = probe_command("pi", &args);
            cli_status(harness, command, |output| pi_signed_in(&output.stdout))
        }
    };
    let wait = version_deadline.saturating_duration_since(Instant::now());
    status.version = version_receiver.recv_timeout(wait).unwrap_or(None);
    status
}

fn claude_status() -> HarnessAuthStatus {
    let sandbox = sandbox_on();
    let (installed, container_login, host_login, error) = if !sandbox {
        let (installed, login, error) =
            claude_probe_result(probe_command("claude", &["auth", "status", "--json"]));
        (installed, None, login, error)
    } else {
        let container_command = probe_command("claude", &["auth", "status", "--json"]);
        let mut host_command = harness_command("claude");
        if let Some(command) = host_command.as_mut() {
            command.args(["auth", "status", "--json"]);
        }
        let host_handle = thread::spawn(move || {
            host_command
                .and_then(|command| run_probe(command, HOST_CLAUDE_PROBE_TIMEOUT))
                .and_then(|output| claude_login::parse_claude_login(&output.stdout))
        });
        let (installed, container_login, error) = claude_probe_result(container_command);
        (
            installed,
            container_login,
            host_handle.join().ok().flatten(),
            error,
        )
    };
    if !installed {
        return harness_status(
            Harness::Claude,
            false,
            None,
            detail(Harness::Claude, false, None),
        );
    }
    let now = claude_login::current_unix_seconds();
    if let Some(error) = &error {
        let detail = if sandbox {
            claude_login::claude_host_problem(host_login.as_ref(), now)
                .map_or_else(|| error.clone(), |host| format!("{error} {host}"))
        } else {
            error.clone()
        };
        return harness_status(Harness::Claude, installed, None, Some(detail));
    }
    let (signed_in, detail) =
        claude_login::combine_claude_logins(container_login, host_login, now, sandbox);
    let detail = detail.or_else(|| signed_in.is_none().then(|| UNDETERMINED.to_string()));
    harness_status(Harness::Claude, installed, signed_in, detail)
}

fn claude_probe_result(
    command: io::Result<Command>,
) -> (bool, Option<claude_login::ClaudeLogin>, Option<String>) {
    match command {
        Ok(command) => (
            true,
            run_probe(command, PROBE_TIMEOUT)
                .and_then(|output| claude_login::parse_claude_login(&output.stdout)),
            None,
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (false, None, None),
        Err(error) => (true, None, Some(error.to_string())),
    }
}

fn version_from_output(output: &str) -> Option<String> {
    let first = output.lines().next().unwrap_or("").trim();
    (!first.is_empty()).then(|| first.to_string())
}

fn harness_status(
    harness: Harness,
    installed: bool,
    signed_in: Option<bool>,
    detail: Option<String>,
) -> HarnessAuthStatus {
    HarnessAuthStatus {
        harness: harness.name(),
        installed,
        signed_in,
        detail,
        version: None,
    }
}

fn undetermined(harness: Harness) -> HarnessAuthStatus {
    harness_status(harness, true, None, detail(harness, true, None))
}

fn cli_status(
    harness: Harness,
    command: io::Result<Command>,
    signed_in: fn(&ProbeOutput) -> Option<bool>,
) -> HarnessAuthStatus {
    let (installed, output) = match command {
        Ok(command) => (true, run_probe(command, PROBE_TIMEOUT)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (false, None),
        Err(error) => return harness_status(harness, true, None, Some(error.to_string())),
    };
    let signed_in = output.as_ref().and_then(signed_in);
    let detail = detail(harness, installed, signed_in);
    harness_status(harness, installed, signed_in, detail)
}

fn cursor_status(installed: bool, status: Option<&CursorCredentialStatus>) -> HarnessAuthStatus {
    let signed_in = status.map(cursor_signed_in);
    let rejected = status.is_some_and(|status| status.valid == Some(false));
    let detail = rejected
        .then(|| "Cursor rejected the saved key".to_string())
        .or_else(|| detail(Harness::Cursor, installed, signed_in));
    harness_status(Harness::Cursor, installed, signed_in, detail)
}

fn detail(harness: Harness, installed: bool, signed_in: Option<bool>) -> Option<String> {
    if !installed {
        return Some(format!("{} is not installed on the host", harness.name()));
    }
    match signed_in {
        Some(true) if harness == Harness::Pi => Some(format!(
            "Checked default provider {}",
            pi_default_provider()
        )),
        Some(true) => None,
        Some(false) => Some(harness.spec().2.to_string()),
        None => Some(UNDETERMINED.to_string()),
    }
}

fn run_probe(mut command: Command, timeout: Duration) -> Option<ProbeOutput> {
    let deadline = Instant::now() + timeout;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        let _ = sender.send(stdout.read_to_string(&mut text).map(|_| text));
    });
    let status = wait_with_timeout(&mut child, timeout)?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    let read_timeout = remaining.max(PROBE_READ_GRACE);
    let stdout = receiver.recv_timeout(read_timeout).ok()?.ok()?;
    Some(ProbeOutput {
        success: status.success(),
        stdout,
    })
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().ok()? {
            return Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep(PROBE_POLL_INTERVAL);
    }
}

fn pi_default_provider() -> &'static str {
    PI_DEFAULT_MODEL
        .split_once('/')
        .map_or(PI_DEFAULT_MODEL, |(provider, _)| provider)
}

fn claude_signed_in(stdout: &str) -> Option<bool> {
    let value: Value = serde_json::from_str(stdout).ok()?;
    value.get("loggedIn")?.as_bool()
}

fn pi_signed_in(stdout: &str) -> Option<bool> {
    let status: Value = serde_json::from_str(stdout).ok()?;
    Some(status.get("status")?.as_str()? == "ready")
}

fn codex_signed_in(output: &ProbeOutput) -> Option<bool> {
    Some(output.success)
}

fn cursor_signed_in(status: &CursorCredentialStatus) -> bool {
    status.present && status.valid == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::program::{assert_probe_docker_launch, with_test_sandbox};

    fn output(success: bool, stdout: &str) -> ProbeOutput {
        ProbeOutput {
            success,
            stdout: stdout.to_string(),
        }
    }

    fn cursor(present: bool, valid: Option<bool>) -> CursorCredentialStatus {
        CursorCredentialStatus {
            present,
            valid,
            email: None,
            expires_at_ms: None,
            error: None,
        }
    }

    #[test]
    fn claude_logged_in_field_maps_to_signed_in() {
        assert_eq!(
            claude_signed_in(r#"{"loggedIn":true,"authMethod":"claude.ai","email":"a@b.c"}"#),
            Some(true)
        );
        assert_eq!(claude_signed_in(r#"{"loggedIn":false}"#), Some(false));
    }

    #[test]
    fn claude_output_without_logged_in_or_json_is_undetermined() {
        assert_eq!(claude_signed_in(r#"{"authMethod":"claude.ai"}"#), None);
        assert_eq!(claude_signed_in(r#"{"loggedIn":"yes"}"#), None);
        assert_eq!(claude_signed_in("not json at all"), None);
        assert_eq!(claude_signed_in(""), None);
    }

    #[test]
    fn pi_ready_status_maps_to_signed_in() {
        assert_eq!(
            pi_signed_in(r#"{"status":"ready","provider":"opencode-go","authType":"api_key"}"#),
            Some(true)
        );
        assert_eq!(pi_signed_in(r#"{"status":"missing"}"#), Some(false));
    }

    #[test]
    fn pi_output_without_status_or_json_is_undetermined() {
        assert_eq!(pi_signed_in(r#"{"provider":"local"}"#), None);
        assert_eq!(pi_signed_in(r#"{"status":3}"#), None);
        assert_eq!(pi_signed_in("garbage"), None);
    }

    #[test]
    fn pi_probe_uses_the_default_model_provider_prefix() {
        assert_eq!(pi_default_provider(), "local");
    }

    #[test]
    fn codex_exit_status_maps_to_signed_in() {
        assert_eq!(
            codex_signed_in(&output(true, "Logged in using ChatGPT")),
            Some(true)
        );
        assert_eq!(
            codex_signed_in(&output(false, "Not logged in")),
            Some(false)
        );
    }

    #[test]
    fn cursor_signed_in_requires_present_and_valid() {
        assert!(cursor_signed_in(&cursor(true, Some(true))));
        assert!(!cursor_signed_in(&cursor(true, None)));
        assert!(!cursor_signed_in(&cursor(false, Some(true))));
    }

    #[test]
    fn cursor_rejected_key_says_so_without_leaking_status_text() {
        let status = cursor_status(true, Some(&cursor(true, Some(false))));
        assert_eq!(status.signed_in, Some(false));
        assert_eq!(
            status.detail.as_deref(),
            Some("Cursor rejected the saved key")
        );
    }

    #[test]
    fn cursor_without_a_status_is_undetermined_and_missing_node_is_uninstalled() {
        let unknown = cursor_status(true, None);
        assert_eq!(unknown.signed_in, None);
        assert_eq!(unknown.detail.as_deref(), Some(UNDETERMINED));

        let missing = cursor_status(false, None);
        assert!(!missing.installed);
        assert_eq!(missing.signed_in, None);
    }

    #[test]
    fn signed_out_detail_points_at_the_host_command() {
        assert_eq!(
            detail(Harness::Claude, true, Some(false)).as_deref(),
            Some("Run `claude auth login` on the host")
        );
        assert_eq!(
            detail(Harness::Codex, true, Some(false)).as_deref(),
            Some("Run `codex login` on the host")
        );
        assert_eq!(
            detail(Harness::Pi, true, Some(false)).as_deref(),
            Some("Run `pi` on the host and sign in with /login")
        );
        assert_eq!(detail(Harness::Claude, true, Some(true)), None);
    }

    #[test]
    fn pi_signed_in_detail_names_the_checked_provider() {
        assert_eq!(
            detail(Harness::Pi, true, Some(true)),
            Some(format!(
                "Checked default provider {}",
                pi_default_provider()
            ))
        );
    }

    #[test]
    fn probe_does_not_wait_for_a_grandchild_holding_stdout_open() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 3 & echo hi"]);
        let started = Instant::now();
        let _ = run_probe(command, Duration::from_secs(1));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn missing_binary_is_reported_as_not_installed_without_the_sandbox() {
        let missing = with_test_sandbox(false, || probe_command("ajax-not-a-real-program", &[]));
        let status = cli_status(Harness::Pi, missing, |output| pi_signed_in(&output.stdout));
        assert!(!status.installed);
        assert_eq!(status.signed_in, None);
        assert_eq!(
            status.detail.as_deref(),
            Some("pi is not installed on the host")
        );
    }

    #[test]
    fn a_sandboxed_cli_probe_builds_a_docker_launch_in_the_probe_directory() {
        let command = with_test_sandbox(true, || {
            probe_command("claude", &["auth", "status", "--json"])
        });
        assert_probe_docker_launch(&command.expect("a docker launch needs no host binary"));
    }

    #[test]
    fn a_sandboxed_harness_is_never_reported_as_missing_from_the_host() {
        let statuses = with_test_sandbox(true, || HARNESSES.map(probe_harness));
        for status in statuses {
            assert!(
                status.installed,
                "{} reported missing: {status:?}",
                status.harness
            );
        }
    }

    #[test]
    fn a_sandboxed_probe_that_cannot_launch_reports_the_reason() {
        let status = cli_status(
            Harness::Pi,
            Err(io::Error::other("docker is not installed")),
            |output| pi_signed_in(&output.stdout),
        );
        assert!(status.installed);
        assert_eq!(status.signed_in, None);
        assert_eq!(status.detail.as_deref(), Some("docker is not installed"));
    }

    #[test]
    fn harnesses_are_reported_in_the_fixed_order() {
        let names = HARNESSES.map(Harness::name);
        assert_eq!(names, ["claude", "codex", "cursor", "pi"]);
    }

    #[test]
    fn report_serializes_as_camel_case_harness_list() {
        let report = AgentAuthReport {
            harnesses: vec![HarnessAuthStatus {
                harness: "codex",
                installed: true,
                signed_in: None,
                detail: Some(UNDETERMINED.to_string()),
                version: Some("1.2.3".to_string()),
            }],
        };
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({
                "harnesses": [{
                    "harness": "codex",
                    "installed": true,
                    "signedIn": null,
                    "detail": UNDETERMINED,
                    "version": "1.2.3"
                }]
            })
        );
    }

    #[test]
    fn version_from_output_uses_the_first_non_empty_line() {
        assert_eq!(version_from_output(""), None);
        assert_eq!(version_from_output("\n  \n"), None);
        assert_eq!(
            version_from_output("1.0.0\nmore"),
            Some("1.0.0".to_string())
        );
        assert_eq!(
            version_from_output("  2.1.3-beta  \n"),
            Some("2.1.3-beta".to_string())
        );
    }
}

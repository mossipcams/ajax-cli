use super::*;
use ajax_core::{
    adapters::{CommandOutput, CommandRunError, CommandSpec},
    models::{AgentClient, LiveObservation, TaskId},
};

const OLD_BINARY: &[u8] = b"old-binary";
const NEW_BINARY: &[u8] = b"new-binary";

struct FakeHost {
    binary: PathBuf,
    checksum: String,
    new_build_healthy: bool,
    latest_release: &'static str,
    pid: u32,
    calls: Vec<String>,
}

fn ok(stdout: impl Into<String>) -> CommandOutput {
    CommandOutput {
        status_code: 0,
        stdout: stdout.into(),
        stderr: String::new(),
    }
}

fn fail() -> CommandOutput {
    CommandOutput {
        status_code: 1,
        stdout: String::new(),
        stderr: "failed".to_string(),
    }
}

impl CommandRunner for FakeHost {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        let args = command.args.join(" ");
        self.calls.push(format!("{} {args}", command.program));
        let running_new = std::fs::read(&self.binary).ok().as_deref() == Some(NEW_BINARY);
        Ok(match command.program.as_str() {
            "plutil" => ok(serde_json::json!({
                "ProgramArguments": [self.binary, "--profile", "stable", "web", "--port", "8787"],
            })
            .to_string()),
            "id" => ok("501\n"),
            "launchctl" if command.args[0] == "kickstart" => {
                self.pid += 1;
                ok("")
            }
            "launchctl" => ok(format!("state = running\n\tpid = {}\n", self.pid)),
            "curl" if args.contains("/releases/latest") => ok(self.latest_release),
            "curl" if args.contains("-o") => {
                let path = &command.args[command.args.iter().position(|a| a == "-o").unwrap() + 1];
                std::fs::write(path, NEW_BINARY).unwrap();
                ok("")
            }
            "curl" if args.ends_with(".sha256") => ok(self.checksum.clone()),
            "curl" if args.contains("/api/health") => {
                if running_new && !self.new_build_healthy {
                    fail()
                } else {
                    ok("{\"ok\":true}")
                }
            }
            program if program.ends_with(".update") => {
                ok("ajax-cli 0.61.0 (dev 2222222222222222)\n")
            }
            program if Path::new(program) == self.binary => {
                ok("ajax-cli 0.61.0 (dev 1111111111111111)\n")
            }
            other => panic!("unexpected command {other} {args}"),
        })
    }
}

fn sha256_of(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct Fixture {
    home: PathBuf,
    host: FakeHost,
}

fn fixture(name: &str) -> Fixture {
    let home = std::env::temp_dir().join(format!("ajax-self-update-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let plist = shared::service_plist_path(&home, "stable");
    std::fs::create_dir_all(plist.parent().unwrap()).unwrap();
    std::fs::write(&plist, "plist").unwrap();
    let bin_dir = home.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let binary = bin_dir.join("ajax-cli");
    std::fs::write(&binary, OLD_BINARY).unwrap();
    Fixture {
        host: FakeHost {
            binary,
            checksum: format!("{}  {}\n", sha256_of(NEW_BINARY), shared::asset_name()),
            new_build_healthy: true,
            latest_release: "{}",
            pid: 100,
            calls: Vec::new(),
        },
        home,
    }
}

fn run(
    fixture: &mut Fixture,
    channel: UpdateChannel,
    active: Vec<String>,
) -> Result<String, String> {
    let active_runs = move || Ok(active.clone());
    let mut env = UpdateEnv {
        runner: &mut fixture.host,
        home: fixture.home.clone(),
        profile: "stable".to_string(),
        channel,
        active_runs: &active_runs,
        health_timeout: Duration::from_millis(50),
        poll_interval: Duration::from_millis(1),
    };
    run_update(&mut env)
}

fn status(fixture: &Fixture) -> UpdateStatus {
    shared::read_status(&shared::status_path(&fixture.home, "stable"))
}

#[test]
fn dev_update_verifies_swaps_restarts_and_keeps_a_backup() {
    let mut fixture = fixture("success");

    let message = run(&mut fixture, UpdateChannel::Dev, Vec::new()).expect("update");

    assert!(message.contains("2222222222"), "{message}");
    assert_eq!(std::fs::read(&fixture.host.binary).unwrap(), NEW_BINARY);
    assert_eq!(
        std::fs::read(sibling(&fixture.host.binary, ".prev")).unwrap(),
        OLD_BINARY
    );
    assert!(!sibling(&fixture.host.binary, ".update").exists());
    assert!(fixture
        .host
        .calls
        .iter()
        .any(|call| call.contains("releases/download/dev/")));
    assert!(fixture
        .host
        .calls
        .contains(&"launchctl kickstart -k gui/501/com.ajax.web.stable".to_string()));
    let status = status(&fixture);
    assert_eq!(status.phase, UpdatePhase::Succeeded);
    assert_eq!(
        status.message.as_deref(),
        Some("Updated to 0.61.0 (dev 222222222222)")
    );
    let _ = std::fs::remove_dir_all(&fixture.home);
}

#[test]
fn checksum_mismatch_leaves_the_installed_binary_untouched() {
    let mut fixture = fixture("checksum");
    fixture.host.checksum = format!("{}  asset\n", sha256_of(b"something else"));

    let error = run(&mut fixture, UpdateChannel::Dev, Vec::new()).expect_err("mismatch");

    assert!(error.contains("checksum mismatch"), "{error}");
    assert_eq!(std::fs::read(&fixture.host.binary).unwrap(), OLD_BINARY);
    assert!(!sibling(&fixture.host.binary, ".update").exists());
    assert!(!fixture
        .host
        .calls
        .iter()
        .any(|call| call.contains("kickstart")));
    assert_eq!(status(&fixture).phase, UpdatePhase::Failed);
    let _ = std::fs::remove_dir_all(&fixture.home);
}

#[test]
fn active_agent_runs_block_the_update_before_downloading() {
    let mut fixture = fixture("busy");

    let error = run(
        &mut fixture,
        UpdateChannel::Dev,
        vec!["web/fix-login".to_string()],
    )
    .expect_err("busy");

    assert!(error.contains("web/fix-login"), "{error}");
    assert!(!fixture
        .host
        .calls
        .iter()
        .any(|call| call.starts_with("curl")));
    assert_eq!(std::fs::read(&fixture.host.binary).unwrap(), OLD_BINARY);
    assert_eq!(status(&fixture).phase, UpdatePhase::Failed);
    let _ = std::fs::remove_dir_all(&fixture.home);
}

#[test]
fn unhealthy_new_build_is_rolled_back_and_restarted() {
    let mut fixture = fixture("rollback");
    fixture.host.new_build_healthy = false;

    let error = run(&mut fixture, UpdateChannel::Dev, Vec::new()).expect_err("rollback");

    assert!(
        error.contains("restored 0.61.0 (dev 111111111111)"),
        "{error}"
    );
    assert_eq!(std::fs::read(&fixture.host.binary).unwrap(), OLD_BINARY);
    let kickstarts = fixture
        .host
        .calls
        .iter()
        .filter(|call| call.contains("kickstart"))
        .count();
    assert_eq!(kickstarts, 2);
    assert_eq!(status(&fixture).phase, UpdatePhase::RolledBack);
    let _ = std::fs::remove_dir_all(&fixture.home);
}

#[test]
fn release_channel_skips_when_no_newer_stable_release_exists() {
    let mut fixture = fixture("release-current");
    fixture.host.latest_release = r#"{"tag_name":"ajax-cli-v0.61.0","prerelease":false,"draft":false,"assets":[{"name":"ASSET"},{"name":"ASSET.sha256"}]}"#;
    let asset = shared::asset_name();
    let release = fixture.host.latest_release.replace("ASSET", &asset);
    fixture.host.latest_release = Box::leak(release.into_boxed_str());

    let message = run(&mut fixture, UpdateChannel::Release, Vec::new()).expect("current");

    assert!(
        message.starts_with("Already on the latest release"),
        "{message}"
    );
    assert!(!fixture
        .host
        .calls
        .iter()
        .any(|call| call.contains("releases/download")));
    assert_eq!(status(&fixture).phase, UpdatePhase::Succeeded);
    let _ = std::fs::remove_dir_all(&fixture.home);
}

#[test]
fn only_running_or_approval_blocked_tasks_count_as_active_runs() {
    let task = |handle: &str| {
        Task::new(
            TaskId::new(handle),
            "web",
            handle,
            handle,
            format!("ajax/{handle}"),
            "main",
            format!("/tmp/{handle}"),
            format!("ajax-web-{handle}"),
            "task",
            AgentClient::Codex,
        )
    };
    let idle = task("idle");
    let mut running = task("running");
    running.agent_status = AgentRuntimeStatus::Running;
    let mut approval = task("approval");
    approval.live_status = Some(LiveObservation::new(
        LiveStatusKind::WaitingForApproval,
        "approve",
    ));
    let mut waiting = task("waiting");
    waiting.live_status = Some(LiveObservation::new(
        LiveStatusKind::WaitingForInput,
        "done",
    ));

    assert_eq!(
        active_agent_runs([&idle, &running, &approval, &waiting]),
        vec!["web/running".to_string(), "web/approval".to_string()]
    );
}

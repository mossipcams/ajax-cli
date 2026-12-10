use super::*;
use ajax_core::{
    adapters::{CommandOutput, CommandRunError, CommandSpec},
    models::{AgentClient, LiveObservation, TaskId},
};

const DEV: UpdateChannel = UpdateChannel::Dev;
const RELEASE: UpdateChannel = UpdateChannel::Release;
const OLD_BINARY: &[u8] = b"old-binary";
const NEW_BINARY: &[u8] = b"new-binary";
const MESSAGE: &str = "Updated to 0.61.0 (dev 222222222222)";
const KICKSTART: &str = "launchctl kickstart -k gui/501/com.ajax.web.stable";

struct FakeHost {
    binary: PathBuf,
    checksum: String,
    new_build_healthy: bool,
    latest_release: &'static str,
    kickstarts: usize,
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

impl FakeHost {
    fn called(&self, needle: &str) -> bool {
        self.calls.iter().any(|call| call.contains(needle))
    }
}

impl CommandRunner for FakeHost {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        let args = command.args.join(" ");
        self.calls.push(format!("{} {args}", command.program));
        let running_new = std::fs::read(&self.binary).ok().as_deref() == Some(NEW_BINARY);
        let unhealthy = running_new && !self.new_build_healthy;
        Ok(match command.program.as_str() {
            "plutil" => ok(serde_json::json!({
                "ProgramArguments": [self.binary, "--profile", "stable", "web", "--port", "8787"],
            })
            .to_string()),
            "id" => ok("501\n"),
            "launchctl" if command.args[0] == "kickstart" => {
                self.kickstarts += 1;
                ok("")
            }
            "launchctl" => ok(format!(
                "state = running\n\tpid = {}\n",
                100 + self.kickstarts
            )),
            "curl" if args.contains("/releases/latest") => ok(self.latest_release),
            "curl" if args.contains("-o") => {
                let path = &command.args[command.args.iter().position(|a| a == "-o").unwrap() + 1];
                std::fs::write(path, NEW_BINARY).unwrap();
                ok("")
            }
            "curl" if args.ends_with(".sha256") => ok(self.checksum.clone()),
            "curl" if args.contains("/api/health") && unhealthy => fail(),
            "curl" if args.contains("/api/health") => ok("{\"ok\":true}"),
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
    let binary = home.join("bin/ajax-cli");
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, OLD_BINARY).unwrap();
    let plist = shared::service_plist_path(&home, "stable");
    std::fs::create_dir_all(plist.parent().unwrap()).unwrap();
    std::fs::write(&plist, "plist").unwrap();
    Fixture {
        host: FakeHost {
            binary,
            checksum: format!("{}  {}\n", sha256_of(NEW_BINARY), shared::asset_name()),
            new_build_healthy: true,
            latest_release: "{}",
            kickstarts: 0,
            calls: Vec::new(),
        },
        home,
    }
}

impl Fixture {
    fn run(&mut self, channel: UpdateChannel, active: Vec<String>) -> Result<String, String> {
        let active_runs = move || Ok(active.clone());
        let mut env = UpdateEnv {
            runner: &mut self.host,
            home: self.home.clone(),
            profile: "stable".to_string(),
            channel,
            active_runs: &active_runs,
            health_timeout: Duration::from_millis(50),
            poll_interval: Duration::from_millis(1),
        };
        run_update(&mut env)
    }

    fn status(&self) -> UpdateStatus {
        shared::read_status(&shared::status_path(&self.home, "stable"))
    }
}

#[test]
fn dev_update_verifies_swaps_restarts_and_keeps_a_backup() {
    let mut fixture = fixture("success");
    let message = fixture.run(DEV, Vec::new()).expect("update");
    let prev = std::fs::read(sibling(&fixture.host.binary, ".prev")).unwrap();

    assert_eq!(message, MESSAGE);
    assert_eq!(std::fs::read(&fixture.host.binary).unwrap(), NEW_BINARY);
    assert_eq!(prev, OLD_BINARY);
    assert!(!sibling(&fixture.host.binary, ".update").exists());
    assert!(fixture.host.called("releases/download/dev/"));
    assert!(fixture.host.calls.iter().any(|call| call == KICKSTART));
    assert_eq!(fixture.status().phase, UpdatePhase::Succeeded);
    assert_eq!(fixture.status().message.as_deref(), Some(MESSAGE));
    let _ = std::fs::remove_dir_all(&fixture.home);
}

#[test]
fn checksum_mismatch_leaves_the_installed_binary_untouched() {
    let mut fixture = fixture("checksum");
    fixture.host.checksum = format!("{}  asset\n", sha256_of(b"something else"));
    let error = fixture.run(DEV, Vec::new()).expect_err("mismatch");

    assert!(error.contains("checksum mismatch"), "{error}");
    assert_eq!(std::fs::read(&fixture.host.binary).unwrap(), OLD_BINARY);
    assert!(!sibling(&fixture.host.binary, ".update").exists());
    assert_eq!(fixture.host.kickstarts, 0);
    assert_eq!(fixture.status().phase, UpdatePhase::Failed);
    let _ = std::fs::remove_dir_all(&fixture.home);
}

#[test]
fn active_agent_runs_block_the_update_before_downloading() {
    let mut fixture = fixture("busy");
    let active = vec!["web/fix-login".to_string()];
    let error = fixture.run(DEV, active).expect_err("busy");

    assert!(error.contains("web/fix-login"), "{error}");
    assert!(!fixture.host.called("curl"));
    assert_eq!(std::fs::read(&fixture.host.binary).unwrap(), OLD_BINARY);
    assert_eq!(fixture.status().phase, UpdatePhase::Failed);
    let _ = std::fs::remove_dir_all(&fixture.home);
}

#[test]
fn unhealthy_new_build_is_rolled_back_and_restarted() {
    let mut fixture = fixture("rollback");
    fixture.host.new_build_healthy = false;
    let error = fixture.run(DEV, Vec::new()).expect_err("rollback");
    let restored = error.contains("restored 0.61.0 (dev 111111111111)");

    assert!(restored, "{error}");
    assert_eq!(std::fs::read(&fixture.host.binary).unwrap(), OLD_BINARY);
    assert_eq!(fixture.host.kickstarts, 2);
    assert_eq!(fixture.status().phase, UpdatePhase::RolledBack);
    let _ = std::fs::remove_dir_all(&fixture.home);
}

#[test]
fn release_channel_skips_when_no_newer_stable_release_exists() {
    let mut fixture = fixture("release-current");
    fixture.host.latest_release = r#"{"tag_name":"ajax-cli-v0.61.0","prerelease":false,"draft":false,"assets":[{"name":"ASSET"},{"name":"ASSET.sha256"}]}"#;
    let asset = shared::asset_name();
    let release = fixture.host.latest_release.replace("ASSET", &asset);
    fixture.host.latest_release = Box::leak(release.into_boxed_str());
    let message = fixture.run(RELEASE, Vec::new()).expect("current");
    let skipped = message.starts_with("Already on the latest release");

    assert!(skipped, "{message}");
    assert!(!fixture.host.called("releases/download"));
    assert_eq!(fixture.status().phase, UpdatePhase::Succeeded);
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
    let ask = LiveObservation::new(LiveStatusKind::WaitingForApproval, "approve");
    approval.live_status = Some(ask);
    let mut waiting = task("waiting");
    let input = LiveObservation::new(LiveStatusKind::WaitingForInput, "done");
    waiting.live_status = Some(input);

    assert_eq!(
        active_agent_runs([&idle, &running, &approval, &waiting]),
        vec!["web/running".to_string(), "web/approval".to_string()]
    );
}

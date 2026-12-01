use ajax_core::{
    adapters::CommandRunner,
    models::{AgentRuntimeStatus, LiveStatusKind, SideFlag, Task},
    registry::Registry,
};
use ajax_web::slices::self_update::{
    self as shared, InstalledBuild, ServiceTarget, UpdateChannel, UpdatePhase, UpdateStatus,
};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::{
    context::{self, CliContextPaths},
    web_service::current_launchd_domain,
    CliError,
};

#[cfg(test)]
mod tests;

pub(crate) struct UpdateEnv<'a, R: CommandRunner> {
    pub runner: &'a mut R,
    pub home: PathBuf,
    pub profile: String,
    pub channel: UpdateChannel,
    pub active_runs: &'a dyn Fn() -> Result<Vec<String>, String>,
    pub health_timeout: Duration,
    pub poll_interval: Duration,
}

struct Failure {
    phase: UpdatePhase,
    message: String,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            phase: UpdatePhase::Failed,
            message,
        }
    }
}

pub(crate) fn run_update_command(
    matches: &clap::ArgMatches,
    paths: &CliContextPaths,
) -> Result<String, CliError> {
    if !cfg!(target_os = "macos") {
        return Err(CliError::CommandFailed(
            "ajax-cli update manages the launchd web service and requires macOS".to_string(),
        ));
    }
    let channel = matches
        .get_one::<String>("channel")
        .and_then(|channel| UpdateChannel::parse(channel))
        .unwrap_or(UpdateChannel::Release);
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| CliError::CommandFailed("HOME is required".to_string()))?;
    let active_runs = || {
        context::load_context(paths)
            .map(|context| active_agent_runs(context.registry.list_tasks()))
            .map_err(|error| format!("could not read agent runs: {error}"))
    };
    let mut runner = ajax_core::adapters::ProcessCommandRunner;
    let mut env = UpdateEnv {
        runner: &mut runner,
        home,
        profile: paths.runtime_paths.profile.clone(),
        channel,
        active_runs: &active_runs,
        health_timeout: Duration::from_secs(90),
        poll_interval: Duration::from_secs(1),
    };
    run_update(&mut env)
        .map(|message| format!("{message}\n"))
        .map_err(CliError::CommandFailed)
}

pub(crate) fn active_agent_runs<'a>(tasks: impl IntoIterator<Item = &'a Task>) -> Vec<String> {
    tasks
        .into_iter()
        .filter(|task| {
            task.agent_status == AgentRuntimeStatus::Running
                || task.has_side_flag(SideFlag::AgentRunning)
                || task.live_status.as_ref().is_some_and(|live| {
                    matches!(
                        live.kind,
                        LiveStatusKind::AgentRunning
                            | LiveStatusKind::CommandRunning
                            | LiveStatusKind::TestsRunning
                            | LiveStatusKind::WaitingForApproval
                    )
                })
        })
        .map(Task::qualified_handle)
        .collect()
}

pub(crate) fn run_update<R: CommandRunner>(env: &mut UpdateEnv<'_, R>) -> Result<String, String> {
    let status_path = shared::status_path(&env.home, &env.profile);
    let _lock = UpdateLock::acquire(status_path.with_extension("lock"))?;
    let mut status = UpdateStatus {
        phase: UpdatePhase::Checking,
        channel: Some(env.channel),
        pid: Some(std::process::id()),
        ..UpdateStatus::default()
    };
    write(&status_path, &status);
    let result = update_steps(env, &status_path, &mut status);
    let (phase, message, outcome) = match result {
        Ok(message) => (UpdatePhase::Succeeded, message.clone(), Ok(message)),
        Err(failure) => (failure.phase, failure.message.clone(), Err(failure.message)),
    };
    status.phase = phase;
    status.message = Some(message);
    write(&status_path, &status);
    outcome
}

fn write(path: &Path, status: &UpdateStatus) {
    if let Err(error) = shared::write_status(path, status) {
        eprintln!("could not record update status: {error}");
    }
}

fn step(path: &Path, status: &mut UpdateStatus, phase: UpdatePhase, message: &str) {
    eprintln!("{message}");
    status.phase = phase;
    status.message = Some(message.to_string());
    write(path, status);
}

fn label(build: &InstalledBuild) -> String {
    match &build.commit {
        Some(commit) => format!(
            "{} ({} {})",
            build.version,
            build.channel,
            commit.chars().take(12).collect::<String>()
        ),
        None => format!("{} ({})", build.version, build.channel),
    }
}

fn ensure_idle<R: CommandRunner>(env: &UpdateEnv<'_, R>) -> Result<(), Failure> {
    let active = (env.active_runs)()?;
    if active.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} agent run(s) are active ({}); update once they finish",
        active.len(),
        active.join(", ")
    )
    .into())
}

fn update_steps<R: CommandRunner>(
    env: &mut UpdateEnv<'_, R>,
    status_path: &Path,
    status: &mut UpdateStatus,
) -> Result<String, Failure> {
    ensure_idle(env)?;
    let target = shared::read_service_target(env.runner, &env.home, &env.profile)?;
    let installed = shared::installed_build(env.runner, &target.binary).ok();
    let from = installed.as_ref().map(label);

    let tag = match env.channel {
        UpdateChannel::Dev => shared::DEV_TAG.to_string(),
        UpdateChannel::Release => {
            let release = shared::fetch_latest_release(env.runner)?
                .ok_or_else(|| format!("no stable release has a {} build", shared::asset_name()))?;
            if let Some(installed) = &installed {
                if !shared::is_newer(&release.version, &installed.version) {
                    return Ok(format!(
                        "Already on the latest release ({})",
                        label(installed)
                    ));
                }
            }
            release.tag
        }
    };

    let staged = sibling(&target.binary, ".update");
    let result = download_and_verify(env, status_path, status, &tag, &staged);
    let new_build = match result {
        Ok(build) => build,
        Err(failure) => {
            let _ = std::fs::remove_file(&staged);
            return Err(failure);
        }
    };
    if installed
        .as_ref()
        .is_some_and(|installed| installed.commit.is_some() && installed.commit == new_build.commit)
    {
        let _ = std::fs::remove_file(&staged);
        return Ok(format!("Already running {}", label(&new_build)));
    }
    if let Err(failure) = ensure_idle(env) {
        let _ = std::fs::remove_file(&staged);
        return Err(failure);
    }

    step(
        status_path,
        status,
        UpdatePhase::Installing,
        "Installing the new build",
    );
    let backup = sibling(&target.binary, ".prev");
    std::fs::copy(&target.binary, &backup)
        .map_err(|error| format!("could not back up {}: {error}", target.binary.display()))?;
    if let Err(error) = std::fs::rename(&staged, &target.binary) {
        let _ = std::fs::remove_file(&staged);
        return Err(format!("could not install {}: {error}", target.binary.display()).into());
    }

    step(
        status_path,
        status,
        UpdatePhase::Restarting,
        "Restarting the stable service",
    );
    let restarted = restart_and_wait(env, &target);
    let Err(start_error) = restarted else {
        return Ok(format!("Updated to {}", label(&new_build)));
    };

    step(
        status_path,
        status,
        UpdatePhase::RollingBack,
        "New build failed to start; rolling back",
    );
    std::fs::rename(&backup, &target.binary)
        .map_err(|error| format!("{start_error}; could not restore the previous build: {error}"))?;
    match restart_and_wait(env, &target) {
        Ok(()) => Err(Failure {
            phase: UpdatePhase::RolledBack,
            message: format!(
                "{start_error}; restored {}",
                from.as_deref().unwrap_or("the previous build")
            ),
        }),
        Err(error) => Err(format!("{start_error}; rollback also failed: {error}").into()),
    }
}

fn sibling(binary: &Path, suffix: &str) -> PathBuf {
    let name = binary
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "ajax-cli".to_string());
    binary.with_file_name(format!("{name}{suffix}"))
}

fn download_and_verify<R: CommandRunner>(
    env: &mut UpdateEnv<'_, R>,
    status_path: &Path,
    status: &mut UpdateStatus,
    tag: &str,
    staged: &Path,
) -> Result<InstalledBuild, Failure> {
    let asset = shared::asset_name();
    let url = shared::download_url(tag, &asset);
    step(
        status_path,
        status,
        UpdatePhase::Downloading,
        &format!("Downloading {url}"),
    );
    let staged_arg = staged.display().to_string();
    shared::run_capture(
        env.runner,
        "curl",
        &[
            "-fsSL",
            "--retry",
            "2",
            "--max-time",
            "600",
            "-o",
            &staged_arg,
            &url,
        ],
    )?;
    let checksum = shared::run_capture(
        env.runner,
        "curl",
        &[
            "-fsSL",
            "--retry",
            "2",
            "--max-time",
            "60",
            &format!("{url}.sha256"),
        ],
    )?;

    step(
        status_path,
        status,
        UpdatePhase::Verifying,
        "Verifying the download",
    );
    let expected = checksum
        .split_whitespace()
        .next()
        .filter(|hash| hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| format!("{asset}.sha256 is not a SHA-256 checksum"))?
        .to_ascii_lowercase();
    let actual = sha256_hex(staged)?;
    if actual != expected {
        return Err(
            format!("checksum mismatch for {asset}: expected {expected}, got {actual}").into(),
        );
    }
    std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755))
        .map_err(|error| format!("could not mark the download executable: {error}"))?;
    Ok(shared::installed_build(env.runner, staged)?)
}

pub(crate) fn sha256_hex(path: &Path) -> Result<String, String> {
    let read = |error: std::io::Error| format!("could not read download: {error}");
    let mut file = std::fs::File::open(path).map_err(read)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).map_err(read)?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn restart_and_wait<R: CommandRunner>(
    env: &mut UpdateEnv<'_, R>,
    target: &ServiceTarget,
) -> Result<(), String> {
    let domain = current_launchd_domain(env.runner).map_err(|error| error.to_string())?;
    let service = format!("{domain}/{}", shared::service_label(&env.profile));
    let old_pid = service_pid(env.runner, &service);
    shared::run_capture(env.runner, "launchctl", &["kickstart", "-k", &service])?;
    let deadline = Instant::now() + env.health_timeout;
    let health = format!("https://{}:{}/api/health", target.health_host, target.port);
    loop {
        let pid = service_pid(env.runner, &service);
        if pid.is_some() && pid != old_pid && healthy(env.runner, &health) {
            std::thread::sleep(env.poll_interval * 3);
            if service_pid(env.runner, &service) == pid && healthy(env.runner, &health) {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{service} did not become healthy within {}s",
                env.health_timeout.as_secs()
            ));
        }
        std::thread::sleep(env.poll_interval);
    }
}

fn service_pid(runner: &mut impl CommandRunner, service: &str) -> Option<u32> {
    let output = shared::run_capture(runner, "launchctl", &["print", service]).ok()?;
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix("pid = "))
        .and_then(|pid| pid.trim().parse().ok())
}

fn healthy(runner: &mut impl CommandRunner, url: &str) -> bool {
    shared::run_capture(runner, "curl", &["-skf", "--max-time", "3", url]).is_ok()
}

struct UpdateLock(PathBuf);

impl UpdateLock {
    fn acquire(path: PathBuf) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        }
        for _ in 0..2 {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    use std::io::Write;
                    let _ = write!(file, "{}", std::process::id());
                    return Ok(Self(path));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let holder = std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|pid| pid.trim().parse::<i32>().ok());
                    let alive = holder.is_some_and(|pid| {
                        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
                    });
                    if alive {
                        return Err("another update is already running".to_string());
                    }
                    let _ = std::fs::remove_file(&path);
                }
                Err(error) => return Err(format!("could not lock the updater: {error}")),
            }
        }
        Err("could not lock the updater".to_string())
    }
}

impl Drop for UpdateLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

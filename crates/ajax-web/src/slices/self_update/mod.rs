use ajax_core::adapters::{CommandMode, CommandRunner, CommandSpec, ProcessCommandRunner};
use axum::{http::StatusCode, response::IntoResponse, Json};
use serde::{Deserialize, Serialize};
use std::{
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

pub const TARGET_PROFILE: &str = "stable";
pub const DEV_TAG: &str = "dev";
pub const BUILD_COMMIT: Option<&str> = option_env!("AJAX_BUILD_COMMIT");
pub const BUILD_CHANNEL: Option<&str> = option_env!("AJAX_BUILD_CHANNEL");
const RELEASE_TAG_PREFIX: &str = "ajax-cli-v";
const GITHUB_REPO: &str = "mossipcams/ajax-cli";
const RELEASE_CACHE_TTL: Duration = Duration::from_secs(600);
const ISOLATED_ENV_KEYS: [&str; 5] = [
    "AJAX_PROFILE",
    "AJAX_HOME",
    "AJAX_CONFIG",
    "AJAX_STATE",
    "AJAX_WORKTREE_ROOT",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    Release,
    Dev,
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Dev => "dev",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "release" => Some(Self::Release),
            "dev" => Some(Self::Dev),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InstalledBuild {
    pub version: String,
    pub channel: String,
    pub commit: Option<String>,
}

pub fn build_label(version: &str) -> String {
    match (BUILD_CHANNEL, BUILD_COMMIT) {
        (Some(channel), Some(commit)) => format!("{version} ({channel} {commit})"),
        _ => format!("{version} (local)"),
    }
}

pub fn parse_version_output(text: &str) -> Option<InstalledBuild> {
    let line = text.lines().next()?.trim();
    let mut words = line.splitn(3, ' ');
    words.next()?;
    let version = words.next()?.to_string();
    let detail = words.next()?.strip_prefix('(')?.strip_suffix(')')?;
    let mut detail = detail.split(' ');
    let channel = detail.next()?.to_string();
    let commit = detail.next().map(str::to_string);
    Some(InstalledBuild {
        version,
        channel,
        commit,
    })
}

pub fn is_newer(candidate: &str, installed: &str) -> bool {
    fn triple(version: &str) -> Option<(u64, u64, u64)> {
        let mut parts = version.split('.').map(|part| part.parse::<u64>().ok());
        let parsed = (parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(parsed)
    }
    matches!((triple(candidate), triple(installed)), (Some(a), Some(b)) if a > b)
}

pub fn asset_name() -> String {
    format!(
        "ajax-cli-{}-{}",
        std::env::consts::ARCH,
        std::env::consts::OS
    )
}

pub fn download_url(tag: &str, asset: &str) -> String {
    format!("https://github.com/{GITHUB_REPO}/releases/download/{tag}/{asset}")
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
}

pub fn parse_latest_release(release: &serde_json::Value, asset: &str) -> Option<ReleaseInfo> {
    if release["prerelease"].as_bool() != Some(false) || release["draft"].as_bool() != Some(false) {
        return None;
    }
    let tag = release["tag_name"].as_str()?;
    let version = tag.strip_prefix(RELEASE_TAG_PREFIX)?;
    let names: Vec<&str> = release["assets"]
        .as_array()?
        .iter()
        .filter_map(|asset| asset["name"].as_str())
        .collect();
    let checksum = format!("{asset}.sha256");
    (names.contains(&asset) && names.contains(&checksum.as_str())).then(|| ReleaseInfo {
        version: version.to_string(),
        tag: tag.to_string(),
    })
}

pub fn run_capture(
    runner: &mut impl CommandRunner,
    program: &str,
    args: &[&str],
) -> Result<String, String> {
    let spec = CommandSpec {
        program: program.to_string(),
        args: args.iter().map(|arg| (*arg).to_string()).collect(),
        cwd: None,
        mode: CommandMode::Capture,
        timeout: Some(Duration::from_secs(120)),
    };
    let output = runner
        .run(&spec)
        .map_err(|error| format!("{program} failed: {error}"))?;
    if output.status_code != 0 {
        return Err(format!("{program} failed: {}", output.stderr.trim()));
    }
    Ok(output.stdout)
}

pub fn fetch_latest_release(
    runner: &mut impl CommandRunner,
) -> Result<Option<ReleaseInfo>, String> {
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let body = run_capture(
        runner,
        "curl",
        &[
            "-fsSL",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            &url,
        ],
    )?;
    let release: serde_json::Value =
        serde_json::from_str(&body).map_err(|error| format!("invalid release JSON: {error}"))?;
    Ok(parse_latest_release(&release, &asset_name()))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServiceTarget {
    pub binary: PathBuf,
    pub global_args: Vec<String>,
    pub health_host: String,
    pub port: String,
    pub env: Vec<(String, String)>,
}

pub fn service_label(profile: &str) -> String {
    format!("com.ajax.web.{profile}")
}

pub fn service_plist_path(home: &Path, profile: &str) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{}.plist", service_label(profile)))
}

pub fn parse_service_plist(json: &str) -> Result<ServiceTarget, String> {
    let plist: serde_json::Value =
        serde_json::from_str(json).map_err(|error| format!("invalid service plist: {error}"))?;
    let args: Vec<String> = plist["ProgramArguments"]
        .as_array()
        .ok_or("service plist has no ProgramArguments")?
        .iter()
        .filter_map(|arg| arg.as_str().map(str::to_string))
        .collect();
    let binary = args.first().ok_or("service plist has no program")?;
    let profile_at = args
        .iter()
        .position(|arg| arg == "--profile")
        .unwrap_or(args.len());
    let port = args
        .windows(2)
        .find(|pair| pair[0] == "--port")
        .map(|pair| pair[1].clone())
        .ok_or("service plist has no --port")?;
    let health_host = match args
        .windows(2)
        .find(|pair| pair[0] == "--host")
        .map(|pair| pair[1].as_str())
    {
        None | Some("0.0.0.0") | Some("::") | Some("[::]") => "127.0.0.1".to_string(),
        Some(host) if host.contains(':') && !host.starts_with('[') => format!("[{host}]"),
        Some(host) => host.to_string(),
    };
    let env = plist["EnvironmentVariables"]
        .as_object()
        .map(|vars| {
            vars.iter()
                .filter(|(key, _)| ISOLATED_ENV_KEYS.contains(&key.as_str()))
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    Ok(ServiceTarget {
        binary: PathBuf::from(binary),
        global_args: args[1..profile_at].to_vec(),
        health_host,
        port,
        env,
    })
}

pub fn read_service_target(
    runner: &mut impl CommandRunner,
    home: &Path,
    profile: &str,
) -> Result<ServiceTarget, String> {
    let plist = service_plist_path(home, profile);
    if !plist.is_file() {
        return Err(format!(
            "the {profile} web service is not installed; run `ajax-cli --profile {profile} web service install`"
        ));
    }
    let plist = plist.display().to_string();
    let json = run_capture(runner, "plutil", &["-convert", "json", "-o", "-", &plist])?;
    parse_service_plist(&json)
}

pub fn installed_build(
    runner: &mut impl CommandRunner,
    binary: &Path,
) -> Result<InstalledBuild, String> {
    let program = binary.display().to_string();
    let output = run_capture(runner, &program, &["--version"])?;
    parse_version_output(&output)
        .ok_or_else(|| format!("{program} --version did not report a build: {output}"))
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePhase {
    #[default]
    Idle,
    Checking,
    Downloading,
    Verifying,
    Installing,
    Restarting,
    RollingBack,
    Succeeded,
    Failed,
    RolledBack,
}

impl UpdatePhase {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Checking
                | Self::Downloading
                | Self::Verifying
                | Self::Installing
                | Self::Restarting
                | Self::RollingBack
        )
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct UpdateStatus {
    pub phase: UpdatePhase,
    pub channel: Option<UpdateChannel>,
    pub message: Option<String>,
    pub pid: Option<u32>,
}

pub fn status_path(home: &Path, profile: &str) -> PathBuf {
    home.join("Library/Logs")
        .join(format!("ajax-update-{profile}.json"))
}

pub fn log_path(home: &Path, profile: &str) -> PathBuf {
    status_path(home, profile).with_extension("log")
}

pub fn read_status(path: &Path) -> UpdateStatus {
    let mut status: UpdateStatus = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    if status.phase.is_active() && !status.pid.is_some_and(process_alive) {
        status.phase = UpdatePhase::Failed;
        status.message = Some("the updater exited before finishing".to_string());
    }
    status
}

pub fn write_status(path: &Path, status: &UpdateStatus) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(status)?)?;
    std::fs::rename(tmp, path)
}

fn process_alive(pid: u32) -> bool {
    i32::try_from(pid)
        .is_ok_and(|pid| nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok())
}

fn home_dir() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_string())
}

pub fn spawn_updater(channel: UpdateChannel) -> Result<(), String> {
    let home = home_dir()?;
    if read_status(&status_path(&home, TARGET_PROFILE))
        .phase
        .is_active()
    {
        return Err("an update is already in progress".to_string());
    }
    let target = read_service_target(&mut ProcessCommandRunner, &home, TARGET_PROFILE)?;
    let log = log_path(&home, TARGET_PROFILE);
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    let log = std::fs::File::create(&log).map_err(|error| error.to_string())?;
    let log_err = log.try_clone().map_err(|error| error.to_string())?;
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let status_file = status_path(&home, TARGET_PROFILE);
    let mut status = UpdateStatus {
        phase: UpdatePhase::Checking,
        channel: Some(channel),
        pid: Some(std::process::id()),
        ..UpdateStatus::default()
    };
    write_status(&status_file, &status).map_err(|error| error.to_string())?;
    let mut command = std::process::Command::new(exe);
    for key in ISOLATED_ENV_KEYS {
        command.env_remove(key);
    }
    let spawned = command
        .envs(target.env)
        .args(target.global_args)
        .args(["--profile", TARGET_PROFILE, "update", "--channel"])
        .arg(channel.as_str())
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err)
        .process_group(0)
        .spawn();
    if let Err(error) = spawned {
        let message = format!("could not start the updater: {error}");
        status.phase = UpdatePhase::Failed;
        status.message = Some(message.clone());
        let _ = write_status(&status_file, &status);
        return Err(message);
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct UpdateOverview {
    pub installed: Option<InstalledBuild>,
    pub available: Option<ReleaseInfo>,
    pub update_available: bool,
    pub check_error: Option<String>,
    pub status: UpdateStatus,
}

type ReleaseCache = Mutex<Option<(Instant, Result<Option<ReleaseInfo>, String>)>>;

fn cached_latest_release() -> Result<Option<ReleaseInfo>, String> {
    static CACHE: ReleaseCache = Mutex::new(None);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, result)) = cache.as_ref() {
        if at.elapsed() < RELEASE_CACHE_TTL {
            return result.clone();
        }
    }
    let result = fetch_latest_release(&mut ProcessCommandRunner);
    *cache = Some((Instant::now(), result.clone()));
    result
}

pub fn overview() -> UpdateOverview {
    let home = home_dir().unwrap_or_default();
    let mut runner = ProcessCommandRunner;
    let installed = read_service_target(&mut runner, &home, TARGET_PROFILE)
        .and_then(|target| installed_build(&mut runner, &target.binary))
        .ok();
    let (available, check_error) = match installed.as_ref().map(|_| cached_latest_release()) {
        Some(Ok(available)) => (available, None),
        Some(Err(error)) => (None, Some(error)),
        None => (None, None),
    };
    let update_available = matches!(
        (&available, &installed),
        (Some(available), Some(installed)) if is_newer(&available.version, &installed.version)
    );
    UpdateOverview {
        installed,
        available,
        update_available,
        check_error,
        status: read_status(&status_path(&home, TARGET_PROFILE)),
    }
}

pub const AUTO_UPDATE_EVERY: Duration = Duration::from_secs(3600);

pub fn wants_auto_update(overview: &UpdateOverview) -> bool {
    overview.update_available
        && !overview.status.phase.is_active()
        && overview.status.phase != UpdatePhase::RolledBack
}

pub fn auto_update_tick() {
    if !wants_auto_update(&overview()) {
        return;
    }
    if let Err(error) = spawn_updater(UpdateChannel::Release) {
        tracing::warn!(target: "ajax_web", %error, "auto-update did not start");
    }
}

#[derive(Deserialize)]
pub struct StartUpdateRequest {
    pub channel: String,
}

pub async fn axum_update_overview() -> axum::response::Response {
    match tokio::task::spawn_blocking(overview).await {
        Ok(overview) => Json(overview).into_response(),
        Err(_) => error_response(StatusCode::INTERNAL_SERVER_ERROR, "update worker failed"),
    }
}

pub async fn axum_start_update(
    Json(request): Json<StartUpdateRequest>,
) -> axum::response::Response {
    let Some(channel) = UpdateChannel::parse(&request.channel) else {
        return error_response(StatusCode::BAD_REQUEST, "channel must be release or dev");
    };
    match tokio::task::spawn_blocking(move || spawn_updater(channel)).await {
        Ok(Ok(())) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(Err(error)) => error_response(StatusCode::CONFLICT, &error),
        Err(_) => error_response(StatusCode::INTERNAL_SERVER_ERROR, "update worker failed"),
    }
}

fn error_response(status: StatusCode, error: &str) -> axum::response::Response {
    (
        status,
        Json(serde_json::json!({ "ok": false, "error": error })),
    )
        .into_response()
}

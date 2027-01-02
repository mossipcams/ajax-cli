use crate::adapters::sbx_program;
use ajax_core::{commands::CommandContext, config::ManagedRepo, models::Task, registry::Registry};
use serde::{Deserialize, Serialize};

pub(crate) mod sandbox;
#[cfg(test)]
mod sandbox_tests;
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

pub const AJAX_SELF_REPO: &str = "ajax-cli";
pub const DEV_PROFILE: &str = "dev";
pub const DEV_PORT: u16 = 8788;

const RESTART_SCRIPT_ENV: &str = "AJAX_WEB_RESTART_SCRIPT";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevDeployPhase {
    #[default]
    ReadyToDeploy,
    Building,
    Restarting,
    DevReady,
    Failed,
}

impl DevDeployPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadyToDeploy => "Ready to deploy",
            Self::Building => "Building",
            Self::Restarting => "Restarting",
            Self::DevReady => "Dev ready",
            Self::Failed => "Failed",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Building | Self::Restarting)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DevSlotOccupant {
    pub task_handle: String,
    pub title: String,
    pub branch: String,
    pub commit_sha: String,
    pub dirty: bool,
    pub deployed_at_unix_secs: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DevDeploySource {
    pub task_handle: String,
    pub title: String,
    pub branch: String,
    pub worktree_path: PathBuf,
    pub commit_sha: String,
    pub dirty: bool,
    pub sandbox: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DevDeployStatus {
    pub phase: DevDeployPhase,
    pub phase_label: String,
    pub shared_slot: bool,
    pub active: bool,
    pub error: Option<String>,
    pub occupant: Option<DevSlotOccupant>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DevDeployError {
    TaskNotFound(String),
    NotAjaxRepo { repo: String },
    RepoNotConfigured,
    WorktreeMissing(PathBuf),
    WorktreeNotManaged { path: PathBuf, reason: String },
    Busy,
    RestartScriptMissing,
    SpawnFailed(String),
}

impl std::fmt::Display for DevDeployError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TaskNotFound(handle) => write!(f, "task not found: {handle}"),
            Self::NotAjaxRepo { repo } => {
                write!(
                    f,
                    "Test in Dev is only available for {AJAX_SELF_REPO} tasks (got {repo})"
                )
            }
            Self::RepoNotConfigured => {
                write!(f, "{AJAX_SELF_REPO} is not configured in this Ajax runtime")
            }
            Self::WorktreeMissing(path) => {
                write!(f, "worktree path does not exist: {}", path.display())
            }
            Self::WorktreeNotManaged { path, reason } => {
                write!(
                    f,
                    "worktree is not an Ajax-managed {AJAX_SELF_REPO} path ({}): {reason}",
                    path.display()
                )
            }
            Self::Busy => write!(f, "a Test in Dev deployment is already in progress"),
            Self::RestartScriptMissing => write!(
                f,
                "AJAX_WEB_RESTART_SCRIPT is not set; start Ajax via scripts/dev-web-restart.sh"
            ),
            Self::SpawnFailed(message) => write!(f, "failed to start deployment: {message}"),
        }
    }
}

#[derive(Debug, Default)]
pub struct DevDeploySlot {
    phase: DevDeployPhase,
    error: Option<String>,
    occupant: Option<DevSlotOccupant>,
}

impl DevDeploySlot {
    pub fn status(&self) -> DevDeployStatus {
        DevDeployStatus {
            phase: self.phase,
            phase_label: self.phase.label().to_string(),
            shared_slot: true,
            active: self.phase.is_active(),
            error: self.error.clone(),
            occupant: self.occupant.clone(),
        }
    }

    pub fn begin(&mut self, source: &DevDeploySource) -> Result<(), DevDeployError> {
        if self.phase.is_active() {
            return Err(DevDeployError::Busy);
        }
        self.phase = DevDeployPhase::Building;
        self.error = None;
        self.occupant = Some(Self::occupant(source, 0));
        Ok(())
    }

    pub fn set_restarting(&mut self) {
        self.phase = DevDeployPhase::Restarting;
        self.error = None;
    }

    pub fn set_ready(&mut self, source: &DevDeploySource) {
        self.phase = DevDeployPhase::DevReady;
        self.error = None;
        self.occupant = Some(Self::occupant(source, unix_secs_now()));
    }

    pub fn set_failed(&mut self, message: impl Into<String>) {
        self.phase = DevDeployPhase::Failed;
        self.error = Some(message.into());
    }

    fn occupant(source: &DevDeploySource, deployed_at_unix_secs: u64) -> DevSlotOccupant {
        DevSlotOccupant {
            task_handle: source.task_handle.clone(),
            title: source.title.clone(),
            branch: source.branch.clone(),
            commit_sha: source.commit_sha.clone(),
            dirty: source.dirty,
            deployed_at_unix_secs,
        }
    }
}

pub type SharedDevDeploySlot = Mutex<DevDeploySlot>;

pub fn lock_slot(slot: &SharedDevDeploySlot) -> MutexGuard<'_, DevDeploySlot> {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn resolve_ajax_dev_deploy_source<R: Registry>(
    context: &CommandContext<R>,
    task_handle: &str,
) -> Result<DevDeploySource, DevDeployError> {
    let task = context
        .registry
        .list_tasks()
        .into_iter()
        .find(|task| task.qualified_handle() == task_handle)
        .cloned()
        .ok_or_else(|| DevDeployError::TaskNotFound(task_handle.to_string()))?;

    if task.repo != AJAX_SELF_REPO {
        return Err(DevDeployError::NotAjaxRepo { repo: task.repo });
    }

    let managed = context
        .config
        .repos
        .iter()
        .find(|repo| repo.name == AJAX_SELF_REPO)
        .ok_or(DevDeployError::RepoNotConfigured)?;

    if let Some(record) = sbx_program::sbx_task_for(&task.worktree_path) {
        if !paths_match(&record.main_checkout, &managed.path) {
            let worktrees_root = legacy_worktrees_root(&managed.path);
            let root = worktrees_root.display().to_string();
            let configured = managed.path.display().to_string();
            return Err(DevDeployError::WorktreeNotManaged {
                path: task.worktree_path.clone(),
                reason: format!(
                    "sandbox main checkout does not match configured {configured} (outside {root})"
                ),
            });
        }
        let (commit_sha, dirty) = sandbox_source_revision(&task, &record);
        return Ok(DevDeploySource {
            task_handle: task.qualified_handle(),
            title: task.title.clone(),
            branch: task.branch.clone(),
            worktree_path: task.worktree_path,
            commit_sha,
            dirty,
            sandbox: Some(record.sandbox),
        });
    }

    validate_managed_ajax_worktree(managed, &task)?;

    let (commit_sha, dirty) = source_revision(&task);
    Ok(DevDeploySource {
        task_handle: task.qualified_handle(),
        title: task.title.clone(),
        branch: task.branch.clone(),
        worktree_path: task.worktree_path,
        commit_sha,
        dirty,
        sandbox: None,
    })
}

fn paths_match(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn sandbox_source_revision(
    task: &Task,
    record: &ajax_core::adapters::sbx::task::SbxTask,
) -> (String, bool) {
    let sha = git_output(
        &record.main_checkout,
        &["rev-parse", "--short=12", record.branch.as_str()],
    )
    .map(|raw| raw.trim().to_string())
    .filter(|sha| !sha.is_empty())
    .unwrap_or_else(|| "unknown".to_string());
    let dirty = task.git_status.as_ref().is_some_and(|git| git.dirty);
    (sha, dirty)
}

fn validate_managed_ajax_worktree(
    managed: &ManagedRepo,
    task: &Task,
) -> Result<(), DevDeployError> {
    let worktree = &task.worktree_path;
    if !worktree.is_dir() {
        return Err(DevDeployError::WorktreeMissing(worktree.clone()));
    }

    let managed_common = git_common_dir(&managed.path);
    let worktrees_root = legacy_worktrees_root(&managed.path);
    if managed_common.is_some() && managed_common == git_common_dir(worktree) {
        return Ok(());
    }

    let root = worktrees_root.display();
    let configured = managed.path.display();
    let reason = if worktree.starts_with(&worktrees_root) {
        "git common-dir does not match the configured ajax-cli repository".to_string()
    } else {
        format!("path is outside {root} and does not share git common-dir with {configured}")
    };
    Err(DevDeployError::WorktreeNotManaged {
        path: worktree.clone(),
        reason,
    })
}

fn legacy_worktrees_root(repo_path: &Path) -> PathBuf {
    let parent = repo_path.parent().unwrap_or(repo_path);
    let repo_dir = repo_path.file_name().and_then(|name| name.to_str());
    parent.join(format!("{}__worktrees", repo_dir.unwrap_or("repo")))
}

fn git_output(path: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .args(["-C", path.to_str()?])
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_common_dir(path: &Path) -> Option<PathBuf> {
    git_output(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(|raw| PathBuf::from(raw.trim()))
    .filter(|dir| !dir.as_os_str().is_empty())
}

fn source_revision(task: &Task) -> (String, bool) {
    let git_status = task.git_status.as_ref();
    let dirty = git_status.is_some_and(|git| git.dirty) || worktree_is_dirty(&task.worktree_path);
    let sha = git_status
        .and_then(|git| git.last_commit.as_deref())
        .and_then(short_sha_from_last_commit)
        .or_else(|| git_output(&task.worktree_path, &["rev-parse", "--short=12", "HEAD"]))
        .map(|raw| raw.trim().to_string())
        .filter(|sha| !sha.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    (sha, dirty)
}

fn short_sha_from_last_commit(last_commit: &str) -> Option<String> {
    let token = last_commit.split_whitespace().next()?;
    Some(token.chars().take(12).collect())
}

fn worktree_is_dirty(worktree: &Path) -> bool {
    git_output(worktree, &["status", "--porcelain"]).is_some_and(|raw| !raw.is_empty())
}

fn unix_secs_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

pub fn restart_script_from_env() -> Result<PathBuf, DevDeployError> {
    let path = std::env::var_os(RESTART_SCRIPT_ENV)
        .map(PathBuf::from)
        .ok_or(DevDeployError::RestartScriptMissing)?;
    path.is_file()
        .then_some(path)
        .ok_or(DevDeployError::RestartScriptMissing)
}

pub fn resolve_restart_script(worktree: &Path) -> Result<PathBuf, DevDeployError> {
    let candidate = worktree.join("scripts/dev-web-restart.sh");
    candidate
        .is_file()
        .then_some(candidate)
        .map_or_else(restart_script_from_env, Ok)
}

pub(crate) fn run_test_in_dev_job(
    slot: Arc<SharedDevDeploySlot>,
    script: PathBuf,
    source: DevDeploySource,
    worktree: PathBuf,
) {
    let host = crate::adapters::program::sandbox_docker_host(Some(&worktree));
    if let Some(home) = host.home.as_deref() {
        sandbox::release_dev_port(home, &sandbox::SandboxDevOps::production());
    }

    let mut child = match Command::new(script)
        .args(test_in_dev_command_args(&worktree))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            lock_slot(&slot).set_failed(format!("could not spawn restart script: {error}"));
            return;
        }
    };

    let stdout_thread = child
        .stdout
        .take()
        .map(|s| spawn_log_reader(s, Some(Arc::clone(&slot))));
    let stderr_thread = child.stderr.take().map(|s| spawn_log_reader(s, None));

    let status = child.wait();
    let combined = joined_log(stdout_thread) + &joined_log(stderr_thread);

    match status {
        Ok(status) if status.success() => lock_slot(&slot).set_ready(&source),
        Ok(status) => lock_slot(&slot).set_failed(failure_message(status, &combined)),
        Err(error) => lock_slot(&slot).set_failed(format!("dev deploy wait failed: {error}")),
    }
}

fn spawn_log_reader<R: Read + Send + 'static>(
    reader: R,
    slot: Option<Arc<SharedDevDeploySlot>>,
) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut log = String::new();
        let marker = "AJAX_DEV_DEPLOY_PHASE=restarting";
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            if let Some(slot) = slot.as_ref().filter(|_| line.contains(marker)) {
                lock_slot(slot).set_restarting();
            }
            log.push_str(&line);
            log.push('\n');
        }
        log
    })
}

fn joined_log(handle: Option<std::thread::JoinHandle<String>>) -> String {
    handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default()
}

fn failure_message(status: std::process::ExitStatus, combined: &str) -> String {
    let lines = combined.lines().collect::<Vec<_>>();
    let tail = lines[lines.len().saturating_sub(12)..].join("\n");
    if tail.is_empty() {
        format!("dev deploy failed with status {status}")
    } else {
        format!("dev deploy failed with status {status}\n{tail}")
    }
}

pub fn test_in_dev_command_args(worktree: &Path) -> Vec<String> {
    vec![
        "--worktree".to_string(),
        worktree.display().to_string(),
        "--profile".to_string(),
        DEV_PROFILE.to_string(),
        "--port".to_string(),
        DEV_PORT.to_string(),
    ]
}

#[cfg(test)]
mod tests;

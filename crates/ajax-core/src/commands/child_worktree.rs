use crate::adapters::{clear_ambient_git_env, trusted_git, CommandRunError};
use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackedOnlyBaseCommit(String);

impl TrackedOnlyBaseCommit {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyOutcome {
    Applied { files: Vec<String> },
    Conflict { files: Vec<String> },
}

#[derive(Debug)]
pub enum ChildWorktreeError {
    Command(CommandRunError),
    Io(io::Error),
}

impl fmt::Display for ChildWorktreeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Command(error) => error.fmt(formatter),
            Self::Io(error) => write!(formatter, "child worktree io failed: {error}"),
        }
    }
}

impl Error for ChildWorktreeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Command(error) => Some(error),
            Self::Io(error) => Some(error),
        }
    }
}

impl From<CommandRunError> for ChildWorktreeError {
    fn from(error: CommandRunError) -> Self {
        Self::Command(error)
    }
}

impl From<io::Error> for ChildWorktreeError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

struct ScratchFile {
    path: PathBuf,
}

impl ScratchFile {
    fn empty(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path =
            std::env::temp_dir().join(format!("ajax-{prefix}-{}-{nanos}", std::process::id()));
        Self { path }
    }

    fn written(prefix: &str, bytes: &[u8]) -> Result<Self, ChildWorktreeError> {
        let scratch = Self::empty(prefix);
        fs::write(&scratch.path, bytes)?;
        Ok(scratch)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn base_commit(parent_worktree: &Path) -> Result<TrackedOnlyBaseCommit, ChildWorktreeError> {
    let stashed = run_text(parent_worktree, ["stash".into(), "create".into()])?;
    let stashed = stashed.trim();
    if stashed.is_empty() {
        let head = run_text(parent_worktree, ["rev-parse".into(), "HEAD".into()])?;
        return Ok(TrackedOnlyBaseCommit(head.trim().to_string()));
    }
    Ok(TrackedOnlyBaseCommit(stashed.to_string()))
}

pub fn create(
    parent_worktree: &Path,
    child_path: &Path,
    branch: &str,
    base: &str,
) -> Result<(), ChildWorktreeError> {
    run_successful(
        git(
            parent_worktree,
            [
                "worktree".into(),
                "add".into(),
                "-b".into(),
                OsString::from(branch),
                path_argument(child_path),
                OsString::from(base),
            ],
        ),
        parent_worktree,
    )?;
    Ok(())
}

pub fn diff(child_path: &Path, base: &str) -> Result<Vec<u8>, ChildWorktreeError> {
    let index = ScratchFile::empty("child-worktree-index");
    run_staged(
        child_path,
        ["read-tree".into(), OsString::from(base)],
        index.path(),
    )?;
    run_staged(child_path, ["add".into(), "--all".into()], index.path())?;
    run_staged(
        child_path,
        [
            "diff".into(),
            "--cached".into(),
            "--binary".into(),
            "--full-index".into(),
            "--no-color".into(),
            "--no-ext-diff".into(),
            "--no-textconv".into(),
            OsString::from(base),
        ],
        index.path(),
    )
}

pub fn apply(parent_worktree: &Path, patch: &[u8]) -> Result<ApplyOutcome, ChildWorktreeError> {
    if patch.is_empty() {
        return Ok(ApplyOutcome::Applied { files: Vec::new() });
    }
    let index = ScratchFile::empty("child-worktree-apply-index");
    run_staged(
        parent_worktree,
        ["read-tree".into(), "HEAD".into()],
        index.path(),
    )?;
    run_staged(
        parent_worktree,
        ["add".into(), "--update".into()],
        index.path(),
    )?;
    let scratch = ScratchFile::written("child-worktree-apply", patch)?;
    let check = run(apply_command(
        parent_worktree,
        index.path(),
        scratch.path(),
        true,
    ))?;
    let report = output_text(&check);
    if check.status.success() && !report.contains("with conflicts") {
        let applied = run(apply_command(
            parent_worktree,
            index.path(),
            scratch.path(),
            false,
        ))?;
        ensure_success(&applied, parent_worktree)?;
        return Ok(ApplyOutcome::Applied {
            files: patched_files(patch),
        });
    }
    Ok(ApplyOutcome::Conflict {
        files: conflict_files(&report, patch),
    })
}

pub fn unstage(parent_worktree: &Path, files: &[String]) -> Result<(), ChildWorktreeError> {
    let tracked = tracked_entries(parent_worktree, files)?;
    if tracked.is_empty() {
        return Ok(());
    }
    let mut args: Vec<OsString> = vec!["restore".into(), "--staged".into(), "--".into()];
    args.extend(tracked.into_iter().map(OsString::from));
    run_successful(git(parent_worktree, args), parent_worktree)?;
    Ok(())
}

fn tracked_entries(worktree: &Path, files: &[String]) -> Result<Vec<String>, ChildWorktreeError> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let mut args: Vec<OsString> = vec![
        "ls-files".into(),
        "--cached".into(),
        "-z".into(),
        "--".into(),
    ];
    args.extend(files.iter().map(OsString::from));
    let stdout = run_successful(git(worktree, args), worktree)?;
    Ok(String::from_utf8_lossy(&stdout)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect())
}

pub fn remove(child_path: &Path) -> Result<(), ChildWorktreeError> {
    if !child_path.exists() {
        return Ok(());
    }
    let common = run_text(
        child_path,
        [
            "rev-parse".into(),
            "--path-format=absolute".into(),
            "--git-common-dir".into(),
        ],
    )?;
    let common = PathBuf::from(common.trim());
    run_successful(
        git(
            child_path,
            [
                "worktree".into(),
                "remove".into(),
                "--force".into(),
                path_argument(child_path),
            ],
        ),
        child_path,
    )?;
    if common.is_dir() {
        run_successful(git(&common, ["worktree".into(), "prune".into()]), &common)?;
    }
    Ok(())
}

fn git(worktree: &Path, args: impl IntoIterator<Item = OsString>) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(worktree).args(args);
    clear_ambient_git_env(&mut command);
    trusted_git::harden(&mut command, worktree);
    command
}

fn path_argument(path: &Path) -> OsString {
    path.as_os_str().to_os_string()
}

fn run_staged(
    worktree: &Path,
    args: impl IntoIterator<Item = OsString>,
    index: &Path,
) -> Result<Vec<u8>, ChildWorktreeError> {
    let mut command = git(worktree, args);
    command.env("GIT_INDEX_FILE", index);
    run_successful(command, worktree)
}

fn apply_command(worktree: &Path, index: &Path, patch: &Path, check: bool) -> Command {
    let mut args: Vec<OsString> = vec!["apply".into(), "--3way".into()];
    if check {
        args.push("--check".into());
    }
    args.push(path_argument(patch));
    let mut command = git(worktree, args);
    command.env("GIT_INDEX_FILE", index);
    command
}

fn run(mut command: Command) -> Result<std::process::Output, ChildWorktreeError> {
    command.output().map_err(|error| {
        ChildWorktreeError::Command(CommandRunError::SpawnFailed(error.to_string()))
    })
}

fn output_text(output: &std::process::Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn ensure_success(
    output: &std::process::Output,
    worktree: &Path,
) -> Result<(), ChildWorktreeError> {
    let Some(status_code) = output.status.code() else {
        return Err(ChildWorktreeError::Command(
            CommandRunError::MissingStatusCode,
        ));
    };
    if status_code != 0 {
        return Err(ChildWorktreeError::Command(CommandRunError::NonZeroExit {
            program: "git".to_string(),
            status_code,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            cwd: Some(worktree.to_path_buf()),
        }));
    }
    Ok(())
}

fn run_successful(command: Command, worktree: &Path) -> Result<Vec<u8>, ChildWorktreeError> {
    let output = run(command)?;
    ensure_success(&output, worktree)?;
    Ok(output.stdout)
}

fn run_text(
    worktree: &Path,
    args: impl IntoIterator<Item = OsString>,
) -> Result<String, ChildWorktreeError> {
    let stdout = run_successful(git(worktree, args), worktree)?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

fn conflict_files(report: &str, patch: &[u8]) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for line in report.lines() {
        for file in reported_files(line) {
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    if files.is_empty() {
        return patched_files(patch);
    }
    files
}

fn reported_files(line: &str) -> Vec<String> {
    if let Some(rest) = line.strip_prefix("error: patch failed: ") {
        return rest
            .rsplit_once(':')
            .map(|(path, _)| vec![path.to_string()])
            .unwrap_or_default();
    }
    if let Some(rest) = line.strip_prefix("error: ") {
        return rest
            .split_once(": ")
            .map(|(path, _)| vec![path.to_string()])
            .unwrap_or_default();
    }
    if let Some(rest) = line.strip_prefix("Applied patch to '") {
        return rest
            .split_once("' with conflicts")
            .map(|(path, _)| vec![path.to_string()])
            .unwrap_or_default();
    }
    Vec::new()
}

fn patched_files(patch: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(patch)
        .lines()
        .filter_map(|line| line.strip_prefix("diff --git "))
        .filter_map(|line| line.rsplit_once(" b/").map(|(_, path)| path.to_string()))
        .collect()
}

#[cfg(test)]
#[path = "child_worktree_tests.rs"]
mod tests;

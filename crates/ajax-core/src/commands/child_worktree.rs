use crate::adapters::{clear_ambient_git_env, trusted_git, CommandRunError};
use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

static SCRATCH_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static WORKTREE_ADMIN: Mutex<()> = Mutex::new(());

pub const BRANCH_PREFIX: &str = "ajax/delegate-";
pub const DIR_SUFFIX: &str = "__delegate-";
pub const RESULT_REF_PREFIX: &str = "refs/ajax/delegate/";

pub fn parent_worktree(child_path: &Path) -> Option<PathBuf> {
    let name = child_path.file_name()?.to_str()?;
    let (parent, run_id) = name.rsplit_once(DIR_SUFFIX)?;
    if parent.is_empty() || run_id.is_empty() {
        return None;
    }
    Some(match child_path.parent() {
        Some(parent_dir) => parent_dir.join(parent),
        None => PathBuf::from(parent),
    })
}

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

fn scratch_temp_path(prefix: &str, nanos: u128) -> PathBuf {
    let sequence = SCRATCH_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "ajax-{prefix}-{}-{nanos}-{sequence}",
        std::process::id()
    ))
}

impl ScratchFile {
    fn empty(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = scratch_temp_path(prefix, nanos);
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
    let index = ScratchFile::empty("child-worktree-base-index");
    populate_scratch_index_from_parent(parent_worktree, index.path())?;
    refresh_scratch_index(parent_worktree, index.path())?;
    Ok(TrackedOnlyBaseCommit(stash_create_or_head(
        parent_worktree,
        index.path(),
    )?))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeededBase {
    pub commit: String,
    pub skipped: Vec<String>,
}

pub fn seeded_base_commit(worktree: &Path) -> Result<SeededBase, ChildWorktreeError> {
    let index = ScratchFile::empty("child-worktree-seeded-base-index");
    populate_scratch_index_from_parent(worktree, index.path())?;
    refresh_scratch_index(worktree, index.path())?;
    let (addable, skipped) = seedable_untracked(worktree, index.path())?;
    add_paths_to_scratch_index(worktree, index.path(), &addable, false)?;
    let commit = stash_create_or_head(worktree, index.path())?;
    Ok(SeededBase { commit, skipped })
}

fn seedable_untracked(
    worktree: &Path,
    index: &Path,
) -> Result<(Vec<String>, Vec<String>), ChildWorktreeError> {
    let listed = run_staged(
        worktree,
        [
            "ls-files".into(),
            "--others".into(),
            "--exclude-standard".into(),
            "-z".into(),
        ],
        index,
    )?;
    let mut skipped = Vec::new();
    let mut addable = Vec::new();
    for path in String::from_utf8_lossy(&listed).split('\0') {
        if path.is_empty() {
            continue;
        }
        if is_likely_secret(path) {
            skipped.push(path.to_string());
            continue;
        }
        let metadata = fs::symlink_metadata(worktree.join(path));
        match metadata {
            Ok(metadata) if metadata.is_file() && metadata.len() <= 5 * 1024 * 1024 => {
                addable.push(path.to_string());
            }
            _ => skipped.push(path.to_string()),
        }
    }
    Ok((addable, skipped))
}

fn stash_create_or_head(worktree: &Path, index: &Path) -> Result<String, ChildWorktreeError> {
    let stashed = run_staged(worktree, ["stash".into(), "create".into()], index)?;
    let stashed = String::from_utf8_lossy(&stashed).trim().to_string();
    if stashed.is_empty() {
        let head = run_text(worktree, ["rev-parse".into(), "HEAD".into()])?;
        return Ok(head.trim().to_string());
    }
    Ok(stashed)
}

pub(crate) fn is_likely_secret(path: &str) -> bool {
    let Some(name) = Path::new(path)
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
    else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    if matches!(
        name.as_str(),
        ".env.example" | ".env.sample" | ".env.template"
    ) {
        return false;
    }
    if name == ".env" || name.ends_with(".env") {
        return true;
    }
    if name.ends_with(".tfvars") {
        return true;
    }
    if matches!(
        name.as_str(),
        "token.json" | "secrets.json" | "secrets.yaml" | "secrets.yml" | "secrets.toml"
    ) {
        return true;
    }
    if name.starts_with("service-account") && name.ends_with(".json") {
        return true;
    }
    if name.starts_with(".env.") {
        return true;
    }
    if matches!(
        name.as_str(),
        ".npmrc"
            | ".netrc"
            | ".pypirc"
            | "credentials"
            | "credentials.json"
            | "auth.json"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
    ) {
        return true;
    }
    [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

fn add_paths_to_scratch_index(
    worktree: &Path,
    index: &Path,
    paths: &[String],
    force: bool,
) -> Result<(), ChildWorktreeError> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut joined = paths.join("\0");
    joined.push('\0');
    let scratch = ScratchFile::written("child-worktree-pathspecs", joined.as_bytes())?;
    let mut args: Vec<OsString> = vec!["add".into()];
    if force {
        args.push("--force".into());
    }
    args.push(OsString::from(format!(
        "--pathspec-from-file={}",
        scratch.path().display()
    )));
    args.push("--pathspec-file-nul".into());
    let mut command = git(worktree, args);
    command.env("GIT_INDEX_FILE", index);
    command.env("GIT_LITERAL_PATHSPECS", "1");
    run_successful(command, worktree)?;
    Ok(())
}

pub fn changed_files(worktree: &Path, base: &str) -> Result<Vec<String>, ChildWorktreeError> {
    let index = ScratchFile::empty("child-worktree-changed-index");
    run_staged(
        worktree,
        ["read-tree".into(), OsString::from(base)],
        index.path(),
    )?;
    run_staged(worktree, ["add".into(), "--all".into()], index.path())?;
    staged_changed_files(worktree, base, index.path())
}

pub fn shared_changed_files(
    worktree: &Path,
    base: &str,
    skipped: &[String],
) -> Result<Vec<String>, ChildWorktreeError> {
    let index = ScratchFile::empty("child-worktree-changed-index");
    stage_shared(worktree, base, skipped, index.path())?;
    staged_changed_files(worktree, base, index.path())
}

fn staged_changed_files(
    worktree: &Path,
    base: &str,
    index: &Path,
) -> Result<Vec<String>, ChildWorktreeError> {
    let listed = run_staged(
        worktree,
        [
            "diff".into(),
            "--cached".into(),
            "--name-only".into(),
            "--no-renames".into(),
            "-z".into(),
            OsString::from(base),
        ],
        index,
    )?;
    Ok(String::from_utf8_lossy(&listed)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(ToString::to_string)
        .collect())
}

fn stage_shared(
    worktree: &Path,
    base: &str,
    skipped: &[String],
    index: &Path,
) -> Result<(), ChildWorktreeError> {
    run_staged(worktree, ["read-tree".into(), OsString::from(base)], index)?;
    run_staged(worktree, ["add".into(), "--update".into()], index)?;
    let (addable, _) = seedable_untracked(worktree, index)?;
    let addable: Vec<String> = addable
        .into_iter()
        .filter(|path| !skipped.iter().any(|candidate| candidate == path))
        .collect();
    add_paths_to_scratch_index(worktree, index, &addable, false)
}

pub fn revert(worktree: &Path, patch: &[u8]) -> Result<bool, ChildWorktreeError> {
    if patch.is_empty() {
        return Ok(true);
    }
    let scratch = ScratchFile::written("child-worktree-revert", patch)?;
    let check = run(git(
        worktree,
        [
            "apply".into(),
            "--reverse".into(),
            "--check".into(),
            path_argument(scratch.path()),
        ],
    ))?;
    if !check.status.success() {
        return Ok(false);
    }
    let applied = run(git(
        worktree,
        [
            "apply".into(),
            "--reverse".into(),
            path_argument(scratch.path()),
        ],
    ))?;
    ensure_success(&applied, worktree)?;
    Ok(true)
}

pub fn branch_base(worktree: &Path) -> String {
    for refs in ["origin/HEAD", "origin/main"] {
        if let Ok(output) = run(git(
            worktree,
            ["merge-base".into(), "HEAD".into(), OsString::from(refs)],
        )) {
            if output.status.success() {
                let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !value.is_empty() {
                    return value;
                }
            }
        }
    }
    "HEAD".to_string()
}

pub fn create(
    parent_worktree: &Path,
    child_path: &Path,
    branch: &str,
    base: &str,
) -> Result<(), ChildWorktreeError> {
    let _guard = WORKTREE_ADMIN
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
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
    cached_diff_against_base(child_path, base, index.path())
}

pub fn shared_diff(
    worktree: &Path,
    base: &str,
    skipped: &[String],
) -> Result<Vec<u8>, ChildWorktreeError> {
    let index = ScratchFile::empty("child-worktree-shared-diff-index");
    stage_shared(worktree, base, skipped, index.path())?;
    cached_diff_against_base(worktree, base, index.path())
}

fn cached_diff_against_base(
    worktree: &Path,
    base: &str,
    index: &Path,
) -> Result<Vec<u8>, ChildWorktreeError> {
    let mut args: Vec<OsString> = vec!["diff".into(), "--cached".into()];
    args.extend(diff_flags());
    args.push(OsString::from(base));
    run_staged(worktree, args, index)
}

fn diff_flags() -> Vec<OsString> {
    vec![
        "--binary".into(),
        "--full-index".into(),
        "--no-color".into(),
        "--no-ext-diff".into(),
        "--no-textconv".into(),
    ]
}

fn result_ref(run_id: &str) -> String {
    format!("{RESULT_REF_PREFIX}{run_id}")
}

pub fn save_result(child_path: &Path, base: &str, run_id: &str) -> Result<(), ChildWorktreeError> {
    let index = ScratchFile::empty(&format!("child-worktree-save-{run_id}"));
    run_staged(
        child_path,
        ["read-tree".into(), OsString::from(base)],
        index.path(),
    )?;
    run_staged(child_path, ["add".into(), "--all".into()], index.path())?;
    commit_staged_result(child_path, base, run_id, index.path())
}

pub fn save_shared_result(
    worktree: &Path,
    base: &str,
    skipped: &[String],
    run_id: &str,
) -> Result<(), ChildWorktreeError> {
    let index = ScratchFile::empty(&format!("child-worktree-save-{run_id}"));
    stage_shared(worktree, base, skipped, index.path())?;
    commit_staged_result(worktree, base, run_id, index.path())
}

fn commit_staged_result(
    worktree: &Path,
    base: &str,
    run_id: &str,
    index: &Path,
) -> Result<(), ChildWorktreeError> {
    let tree = run_staged(worktree, ["write-tree".into()], index)?;
    let tree = String::from_utf8_lossy(&tree).trim().to_string();
    let mut command = git(
        worktree,
        [
            "commit-tree".into(),
            OsString::from(tree),
            "-p".into(),
            OsString::from(base),
            "-m".into(),
            format!("ajax delegate {run_id}").into(),
        ],
    );
    command.env("GIT_AUTHOR_NAME", "ajax");
    command.env("GIT_AUTHOR_EMAIL", "ajax@localhost");
    command.env("GIT_COMMITTER_NAME", "ajax");
    command.env("GIT_COMMITTER_EMAIL", "ajax@localhost");
    let commit = run_successful(command, worktree)?;
    let commit = String::from_utf8_lossy(&commit).trim().to_string();
    run_successful(
        git(
            worktree,
            [
                "update-ref".into(),
                OsString::from(result_ref(run_id)),
                OsString::from(commit),
            ],
        ),
        worktree,
    )?;
    Ok(())
}

pub fn has_result(repo: &Path, run_id: &str) -> Result<bool, ChildWorktreeError> {
    let refs = run_text(
        repo,
        [
            "for-each-ref".into(),
            "--format=%(refname)".into(),
            OsString::from(result_ref(run_id)),
        ],
    )?;
    Ok(refs.lines().any(|line| line == result_ref(run_id)))
}

pub fn diff_result(repo: &Path, base: &str, run_id: &str) -> Result<Vec<u8>, ChildWorktreeError> {
    let mut args: Vec<OsString> = vec!["diff".into()];
    args.extend(diff_flags());
    args.push(OsString::from(base));
    args.push(OsString::from(result_ref(run_id)));
    run_successful(git(repo, args), repo)
}

pub fn result_files(
    repo: &Path,
    base: &str,
    run_id: &str,
) -> Result<Vec<String>, ChildWorktreeError> {
    let listed = run_successful(
        git(
            repo,
            [
                "diff".into(),
                "--name-only".into(),
                "--no-renames".into(),
                "-z".into(),
                OsString::from(base),
                OsString::from(result_ref(run_id)),
            ],
        ),
        repo,
    )?;
    Ok(String::from_utf8_lossy(&listed)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(ToString::to_string)
        .collect())
}

pub fn delete_result(repo: &Path, run_id: &str) -> Result<(), ChildWorktreeError> {
    run_successful(
        git(
            repo,
            [
                "update-ref".into(),
                "-d".into(),
                OsString::from(result_ref(run_id)),
            ],
        ),
        repo,
    )?;
    Ok(())
}

pub fn result_run_ids(repo: &Path) -> Result<Vec<String>, ChildWorktreeError> {
    let refs = run_text(
        repo,
        [
            "for-each-ref".into(),
            "--format=%(refname)".into(),
            OsString::from(RESULT_REF_PREFIX),
        ],
    )?;
    Ok(refs
        .lines()
        .filter_map(|line| line.strip_prefix(RESULT_REF_PREFIX))
        .map(ToString::to_string)
        .collect())
}

pub fn apply(parent_worktree: &Path, patch: &[u8]) -> Result<ApplyOutcome, ChildWorktreeError> {
    if patch.is_empty() {
        return Ok(ApplyOutcome::Applied { files: Vec::new() });
    }
    let index = ScratchFile::empty("child-worktree-apply-index");
    populate_scratch_index_from_parent(parent_worktree, index.path())?;
    run_staged(
        parent_worktree,
        ["add".into(), "--update".into()],
        index.path(),
    )?;
    let untracked_patched: Vec<String> = patched_files(patch)
        .into_iter()
        .filter(|path| {
            fs::symlink_metadata(parent_worktree.join(path))
                .map(|metadata| metadata.is_file())
                .unwrap_or(false)
        })
        .collect();
    add_paths_to_scratch_index(parent_worktree, index.path(), &untracked_patched, true)?;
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
    if already_applied(parent_worktree, scratch.path())? {
        return Ok(ApplyOutcome::Applied {
            files: patched_files(patch),
        });
    }
    Ok(ApplyOutcome::Conflict {
        files: conflict_files(&report, patch),
    })
}

pub fn remove(child_path: &Path) -> Result<(), ChildWorktreeError> {
    if !child_path.exists() {
        return Ok(());
    }
    let branch = run(git(
        child_path,
        [
            "symbolic-ref".into(),
            "--quiet".into(),
            "--short".into(),
            "HEAD".into(),
        ],
    ))
    .ok()
    .filter(|output| output.status.success())
    .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
    .filter(|branch| !branch.is_empty());
    let common = run_text(
        child_path,
        [
            "rev-parse".into(),
            "--path-format=absolute".into(),
            "--git-common-dir".into(),
        ],
    )?;
    let common = PathBuf::from(common.trim());
    {
        let _guard = WORKTREE_ADMIN
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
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
    }
    if let Some(branch) = branch {
        if branch.starts_with(BRANCH_PREFIX) {
            run_successful(
                git(
                    &common,
                    ["branch".into(), "-D".into(), OsString::from(branch)],
                ),
                &common,
            )?;
        }
    }
    Ok(())
}

fn populate_scratch_index_from_parent(
    parent_worktree: &Path,
    scratch_index: &Path,
) -> Result<(), ChildWorktreeError> {
    let real_index = run_text(
        parent_worktree,
        [
            "rev-parse".into(),
            "--path-format=absolute".into(),
            "--git-path".into(),
            "index".into(),
        ],
    )?;
    let real_index = PathBuf::from(real_index.trim());
    if real_index.exists() {
        let modified = fs::metadata(&real_index)?.modified()?;
        fs::copy(&real_index, scratch_index)?;
        let scratch = fs::OpenOptions::new().write(true).open(scratch_index)?;
        scratch.set_modified(modified)?;
    } else {
        run_staged(
            parent_worktree,
            ["read-tree".into(), "HEAD".into()],
            scratch_index,
        )?;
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

fn refresh_scratch_index(worktree: &Path, index: &Path) -> Result<(), ChildWorktreeError> {
    let mut command = git(
        worktree,
        ["update-index".into(), "-q".into(), "--refresh".into()],
    );
    command.env("GIT_INDEX_FILE", index);
    let _ = run(command)?;
    Ok(())
}

fn apply_command(worktree: &Path, index: &Path, patch: &Path, check: bool) -> Command {
    let mut args: Vec<OsString> = vec!["apply".into(), "--3way".into()];
    if check {
        args.push("--check".into());
    }
    args.push(path_argument(patch));
    let mut command = git(worktree, args);
    command.env("GIT_INDEX_FILE", index);
    command.env("LC_ALL", "C");
    command
}

fn already_applied(worktree: &Path, patch: &Path) -> Result<bool, ChildWorktreeError> {
    let reverse = run(git(
        worktree,
        [
            "apply".into(),
            "--check".into(),
            "--reverse".into(),
            path_argument(patch),
        ],
    ))?;
    Ok(reverse.status.success())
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

#[cfg(test)]
#[path = "child_worktree_seed_tests.rs"]
mod seed_tests;

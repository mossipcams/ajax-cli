use crate::adapters::CommandRunError;
use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

mod place;
mod seed;
mod separate;

use crate::adapters::sbx::task;
use place::Place;

pub(crate) use seed::is_likely_secret;
pub use seed::seeded_base_commit;
pub use separate::create_separate;

#[cfg(test)]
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
    worktree: PathBuf,
    place: Place,
}

#[cfg(test)]
fn scratch_temp_path(prefix: &str, nanos: u128) -> PathBuf {
    let sequence = SCRATCH_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "ajax-{prefix}-{}-{nanos}-{sequence}",
        std::process::id()
    ))
}

impl ScratchFile {
    fn empty(prefix: &str, worktree: &Path, place: &Place) -> Self {
        Self {
            path: place.scratch_path(prefix),
            worktree: worktree.to_path_buf(),
            place: place.clone(),
        }
    }

    fn written(
        prefix: &str,
        bytes: &[u8],
        worktree: &Path,
        place: &Place,
    ) -> Result<Self, ChildWorktreeError> {
        let scratch = Self::empty(prefix, worktree, place);
        place.write_bytes(&scratch.path, bytes, worktree)?;
        Ok(scratch)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchFile {
    fn drop(&mut self) {
        let _ = self.place.remove_file(&self.path, &self.worktree);
    }
}

pub fn base_commit(parent_worktree: &Path) -> Result<TrackedOnlyBaseCommit, ChildWorktreeError> {
    let place = Place::of(parent_worktree)?;
    let index = ScratchFile::empty("child-worktree-base-index", parent_worktree, &place);
    populate_scratch_index_from_parent(parent_worktree, index.path(), &place)?;
    refresh_scratch_index(parent_worktree, index.path(), &place)?;
    Ok(TrackedOnlyBaseCommit(seed::stash_create_or_head(
        parent_worktree,
        index.path(),
        &place,
    )?))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeededBase {
    pub commit: String,
    pub skipped: Vec<String>,
}

pub fn changed_files(worktree: &Path, base: &str) -> Result<Vec<String>, ChildWorktreeError> {
    let place = Place::of(worktree)?;
    let index = ScratchFile::empty("child-worktree-changed-index", worktree, &place);
    run_staged(
        worktree,
        ["read-tree".into(), OsString::from(base)],
        index.path(),
        &place,
    )?;
    run_staged(
        worktree,
        ["add".into(), "--all".into()],
        index.path(),
        &place,
    )?;
    staged_changed_files(worktree, base, index.path(), &place)
}

pub fn shared_changed_files(
    worktree: &Path,
    base: &str,
    skipped: &[String],
) -> Result<Vec<String>, ChildWorktreeError> {
    let place = Place::of(worktree)?;
    let index = ScratchFile::empty("child-worktree-changed-index", worktree, &place);
    stage_shared(worktree, base, skipped, index.path(), &place)?;
    staged_changed_files(worktree, base, index.path(), &place)
}

fn staged_changed_files(
    worktree: &Path,
    base: &str,
    index: &Path,
    place: &Place,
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
        place,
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
    place: &Place,
) -> Result<(), ChildWorktreeError> {
    run_staged(
        worktree,
        ["read-tree".into(), OsString::from(base)],
        index,
        place,
    )?;
    run_staged(worktree, ["add".into(), "--update".into()], index, place)?;
    let (addable, _) = seed::seedable_untracked(worktree, index, place)?;
    let addable: Vec<String> = addable
        .into_iter()
        .filter(|path| !skipped.iter().any(|candidate| candidate == path))
        .collect();
    seed::add_paths_to_scratch_index(worktree, index, &addable, false, place)
}

pub fn revert(worktree: &Path, patch: &[u8]) -> Result<bool, ChildWorktreeError> {
    if patch.is_empty() {
        return Ok(true);
    }
    let place = Place::of(worktree)?;
    let scratch = ScratchFile::written("child-worktree-revert", patch, worktree, &place)?;
    let check = run(place.git(
        worktree,
        [
            "apply".into(),
            "--reverse".into(),
            "--check".into(),
            path_argument(scratch.path()),
        ],
        &[],
    ))?;
    if !check.status.success() {
        return Ok(false);
    }
    let applied = run(place.git(
        worktree,
        [
            "apply".into(),
            "--reverse".into(),
            path_argument(scratch.path()),
        ],
        &[],
    ))?;
    ensure_success(&applied, worktree)?;
    Ok(true)
}

pub fn branch_base(worktree: &Path) -> String {
    let Ok(place) = Place::of(worktree) else {
        return "HEAD".to_string();
    };
    for refs in ["origin/HEAD", "origin/main"] {
        if let Ok(output) = run(place.git(
            worktree,
            ["merge-base".into(), "HEAD".into(), OsString::from(refs)],
            &[],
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
    let place = Place::of(parent_worktree)?;
    let sandbox = place.is_sandbox();
    {
        let _guard = WORKTREE_ADMIN
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        run_successful(
            place.git(
                parent_worktree,
                [
                    "worktree".into(),
                    "add".into(),
                    "-b".into(),
                    OsString::from(branch),
                    path_argument(child_path),
                    OsString::from(base),
                ],
                &[],
            ),
            parent_worktree,
        )?;
    }
    if sandbox && !child_path.exists() {
        match fs::create_dir(child_path) {
            Ok(()) => {}
            Err(error) => {
                let _guard = WORKTREE_ADMIN
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let _ = place.sandbox_worktree_cleanup(parent_worktree, child_path, branch);
                return Err(ChildWorktreeError::Io(error));
            }
        }
    }
    Ok(())
}

pub fn diff(child_path: &Path, base: &str) -> Result<Vec<u8>, ChildWorktreeError> {
    let place = Place::of(child_path)?;
    let index = ScratchFile::empty("child-worktree-index", child_path, &place);
    run_staged(
        child_path,
        ["read-tree".into(), OsString::from(base)],
        index.path(),
        &place,
    )?;
    run_staged(
        child_path,
        ["add".into(), "--all".into()],
        index.path(),
        &place,
    )?;
    cached_diff_against_base(child_path, base, index.path(), &place)
}

pub fn shared_diff(
    worktree: &Path,
    base: &str,
    skipped: &[String],
) -> Result<Vec<u8>, ChildWorktreeError> {
    let place = Place::of(worktree)?;
    let index = ScratchFile::empty("child-worktree-shared-diff-index", worktree, &place);
    stage_shared(worktree, base, skipped, index.path(), &place)?;
    cached_diff_against_base(worktree, base, index.path(), &place)
}

fn cached_diff_against_base(
    worktree: &Path,
    base: &str,
    index: &Path,
    place: &Place,
) -> Result<Vec<u8>, ChildWorktreeError> {
    let mut args: Vec<OsString> = vec!["diff".into(), "--cached".into()];
    args.extend(diff_flags());
    args.push(OsString::from(base));
    run_staged(worktree, args, index, place)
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
    let place = Place::of(child_path)?;
    let index = ScratchFile::empty(&format!("child-worktree-save-{run_id}"), child_path, &place);
    run_staged(
        child_path,
        ["read-tree".into(), OsString::from(base)],
        index.path(),
        &place,
    )?;
    run_staged(
        child_path,
        ["add".into(), "--all".into()],
        index.path(),
        &place,
    )?;
    commit_staged_result(child_path, base, run_id, index.path(), &place)?;
    separate::copy_result_to_parent_if_separate(child_path, base, run_id, &place)
}

pub fn save_shared_result(
    worktree: &Path,
    base: &str,
    skipped: &[String],
    run_id: &str,
) -> Result<(), ChildWorktreeError> {
    let place = Place::of(worktree)?;
    let index = ScratchFile::empty(&format!("child-worktree-save-{run_id}"), worktree, &place);
    stage_shared(worktree, base, skipped, index.path(), &place)?;
    commit_staged_result(worktree, base, run_id, index.path(), &place)
}

fn commit_staged_result(
    worktree: &Path,
    base: &str,
    run_id: &str,
    index: &Path,
    place: &Place,
) -> Result<(), ChildWorktreeError> {
    let tree = run_staged(worktree, ["write-tree".into()], index, place)?;
    let tree = String::from_utf8_lossy(&tree).trim().to_string();
    let author = [
        ("GIT_AUTHOR_NAME", "ajax"),
        ("GIT_AUTHOR_EMAIL", "ajax@localhost"),
        ("GIT_COMMITTER_NAME", "ajax"),
        ("GIT_COMMITTER_EMAIL", "ajax@localhost"),
    ];
    let commit = run_successful(
        place.git(
            worktree,
            [
                "commit-tree".into(),
                OsString::from(tree),
                "-p".into(),
                OsString::from(base),
                "-m".into(),
                format!("ajax delegate {run_id}").into(),
            ],
            &author,
        ),
        worktree,
    )?;
    let commit = String::from_utf8_lossy(&commit).trim().to_string();
    run_successful(
        place.git(
            worktree,
            [
                "update-ref".into(),
                OsString::from(result_ref(run_id)),
                OsString::from(commit),
            ],
            &[],
        ),
        worktree,
    )?;
    Ok(())
}

pub fn has_result(repo: &Path, run_id: &str) -> Result<bool, ChildWorktreeError> {
    let place = Place::of(repo)?;
    let refs = run_text(
        repo,
        [
            "for-each-ref".into(),
            "--format=%(refname)".into(),
            OsString::from(result_ref(run_id)),
        ],
        &place,
    )?;
    Ok(refs.lines().any(|line| line == result_ref(run_id)))
}

pub fn diff_result(repo: &Path, base: &str, run_id: &str) -> Result<Vec<u8>, ChildWorktreeError> {
    let place = Place::of(repo)?;
    let mut args: Vec<OsString> = vec!["diff".into()];
    args.extend(diff_flags());
    args.push(OsString::from(base));
    args.push(OsString::from(result_ref(run_id)));
    run_successful(place.git(repo, args, &[]), repo)
}

pub fn result_files(
    repo: &Path,
    base: &str,
    run_id: &str,
) -> Result<Vec<String>, ChildWorktreeError> {
    let place = Place::of(repo)?;
    let listed = run_successful(
        place.git(
            repo,
            [
                "diff".into(),
                "--name-only".into(),
                "--no-renames".into(),
                "-z".into(),
                OsString::from(base),
                OsString::from(result_ref(run_id)),
            ],
            &[],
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
    let place = Place::of(repo)?;
    run_successful(
        place.git(
            repo,
            [
                "update-ref".into(),
                "-d".into(),
                OsString::from(result_ref(run_id)),
            ],
            &[],
        ),
        repo,
    )?;
    Ok(())
}

pub fn result_run_ids(repo: &Path) -> Result<Vec<String>, ChildWorktreeError> {
    let place = Place::of(repo)?;
    let refs = run_text(
        repo,
        [
            "for-each-ref".into(),
            "--format=%(refname)".into(),
            OsString::from(RESULT_REF_PREFIX),
        ],
        &place,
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
    let place = Place::of(parent_worktree)?;
    let index = ScratchFile::empty("child-worktree-apply-index", parent_worktree, &place);
    populate_scratch_index_from_parent(parent_worktree, index.path(), &place)?;
    run_staged(
        parent_worktree,
        ["add".into(), "--update".into()],
        index.path(),
        &place,
    )?;
    let patched = patched_files(patch);
    let sizes = place.regular_file_sizes(parent_worktree, &patched)?;
    let untracked_patched: Vec<String> = patched
        .into_iter()
        .filter(|path| sizes.contains_key(path))
        .collect();
    seed::add_paths_to_scratch_index(
        parent_worktree,
        index.path(),
        &untracked_patched,
        true,
        &place,
    )?;
    let scratch = ScratchFile::written("child-worktree-apply", patch, parent_worktree, &place)?;
    let check = run(apply_command(
        parent_worktree,
        index.path(),
        scratch.path(),
        true,
        &place,
    ))?;
    let report = output_text(&check);
    if check.status.success() && !report.contains("with conflicts") {
        let applied = run(apply_command(
            parent_worktree,
            index.path(),
            scratch.path(),
            false,
            &place,
        ))?;
        ensure_success(&applied, parent_worktree)?;
        return Ok(ApplyOutcome::Applied {
            files: patched_files(patch),
        });
    }
    if already_applied(parent_worktree, scratch.path(), &place)? {
        return Ok(ApplyOutcome::Applied {
            files: patched_files(patch),
        });
    }
    Ok(ApplyOutcome::Conflict {
        files: conflict_files(&report, patch),
    })
}

pub fn remove(child_path: &Path) -> Result<(), ChildWorktreeError> {
    if let Ok(home) = place::home_dir() {
        match task::load(&home, child_path) {
            Ok(Some(child_task)) => {
                return separate::remove_separate(child_path, &child_task, &home);
            }
            Ok(None) => {}
            Err(message) => {
                return Err(ChildWorktreeError::Io(io::Error::new(
                    io::ErrorKind::InvalidData,
                    message,
                )));
            }
        }
    }
    if !child_path.exists() {
        return Ok(());
    }
    let place = Place::of(child_path)?;
    if place.is_sandbox() {
        return remove_sandbox(child_path, &place);
    }
    let branch = run(place.git(
        child_path,
        [
            "symbolic-ref".into(),
            "--quiet".into(),
            "--short".into(),
            "HEAD".into(),
        ],
        &[],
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
        &place,
    )?;
    let common = PathBuf::from(common.trim());
    {
        let _guard = WORKTREE_ADMIN
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        run_successful(
            place.git(
                child_path,
                [
                    "worktree".into(),
                    "remove".into(),
                    "--force".into(),
                    path_argument(child_path),
                ],
                &[],
            ),
            child_path,
        )?;
        if common.is_dir() {
            run_successful(
                place.git(&common, ["worktree".into(), "prune".into()], &[]),
                &common,
            )?;
        }
    }
    if let Some(branch) = branch {
        if branch.starts_with(BRANCH_PREFIX) {
            run_successful(
                place.git(
                    &common,
                    ["branch".into(), "-D".into(), OsString::from(branch)],
                    &[],
                ),
                &common,
            )?;
        }
    }
    Ok(())
}

fn delegate_branch_from_child(child_path: &Path) -> Option<String> {
    let name = child_path.file_name()?.to_str()?;
    let (_, run_id) = name.rsplit_once(DIR_SUFFIX)?;
    if run_id.is_empty() {
        return None;
    }
    Some(format!("{BRANCH_PREFIX}{run_id}"))
}

fn remove_sandbox(child_path: &Path, place: &Place) -> Result<(), ChildWorktreeError> {
    if let (Some(name), Some(sbx)) = (place.sandbox_name(), place.sbx_path()) {
        use crate::adapters::sbx::leftovers::kill_stale_argv;
        let argv = kill_stale_argv(name, child_path, "-");
        let _ = Command::new(sbx).args(argv).output();
    }
    let parent = parent_worktree(child_path).ok_or_else(|| {
        ChildWorktreeError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "sandbox child path has no parent worktree",
        ))
    })?;
    let branch = delegate_branch_from_child(child_path).ok_or_else(|| {
        ChildWorktreeError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "sandbox child path has no delegate run id",
        ))
    })?;
    {
        let _guard = WORKTREE_ADMIN
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        place.sandbox_worktree_cleanup(&parent, child_path, &branch)?;
    }
    match fs::remove_dir(child_path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ChildWorktreeError::Io(error)),
    }
}

fn populate_scratch_index_from_parent(
    parent_worktree: &Path,
    scratch_index: &Path,
    place: &Place,
) -> Result<(), ChildWorktreeError> {
    let real_index = run_text(
        parent_worktree,
        [
            "rev-parse".into(),
            "--path-format=absolute".into(),
            "--git-path".into(),
            "index".into(),
        ],
        place,
    )?;
    let real_index = PathBuf::from(real_index.trim());
    if place.path_exists(&real_index, parent_worktree)? {
        place.copy_preserving_mtime(&real_index, scratch_index, parent_worktree)?;
    } else {
        run_staged(
            parent_worktree,
            ["read-tree".into(), "HEAD".into()],
            scratch_index,
            place,
        )?;
    }
    Ok(())
}

fn path_argument(path: &Path) -> OsString {
    path.as_os_str().to_os_string()
}

fn run_staged(
    worktree: &Path,
    args: impl IntoIterator<Item = OsString>,
    index: &Path,
    place: &Place,
) -> Result<Vec<u8>, ChildWorktreeError> {
    let index_env: &str = index.to_str().ok_or_else(|| {
        ChildWorktreeError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "scratch index path is not valid UTF-8",
        ))
    })?;
    run_successful(
        place.git(worktree, args, &[("GIT_INDEX_FILE", index_env)]),
        worktree,
    )
}

fn refresh_scratch_index(
    worktree: &Path,
    index: &Path,
    place: &Place,
) -> Result<(), ChildWorktreeError> {
    let index_env: &str = index.to_str().ok_or_else(|| {
        ChildWorktreeError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "scratch index path is not valid UTF-8",
        ))
    })?;
    let _ = run(place.git(
        worktree,
        ["update-index".into(), "-q".into(), "--refresh".into()],
        &[("GIT_INDEX_FILE", index_env)],
    ))?;
    Ok(())
}

fn apply_command(
    worktree: &Path,
    index: &Path,
    patch: &Path,
    check: bool,
    place: &Place,
) -> Command {
    let mut args: Vec<OsString> = vec!["apply".into(), "--3way".into()];
    if check {
        args.push("--check".into());
    }
    args.push(path_argument(patch));
    let index_env = index
        .to_str()
        .expect("scratch index path is not valid UTF-8");
    place.git(
        worktree,
        args,
        &[("GIT_INDEX_FILE", index_env), ("LC_ALL", "C")],
    )
}

fn already_applied(
    worktree: &Path,
    patch: &Path,
    place: &Place,
) -> Result<bool, ChildWorktreeError> {
    let reverse = run(place.git(
        worktree,
        [
            "apply".into(),
            "--check".into(),
            "--reverse".into(),
            path_argument(patch),
        ],
        &[],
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
    place: &Place,
) -> Result<String, ChildWorktreeError> {
    let stdout = run_successful(place.git(worktree, args, &[]), worktree)?;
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

#[cfg(test)]
#[path = "child_worktree/sandbox_tests.rs"]
mod sandbox_tests;

#[cfg(test)]
#[path = "child_worktree/separate_tests.rs"]
mod separate_tests;

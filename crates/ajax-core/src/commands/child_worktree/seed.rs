use super::{
    populate_scratch_index_from_parent, refresh_scratch_index, run_staged, run_text,
    ChildWorktreeError, Place, ScratchFile, SeededBase,
};
use std::ffi::OsString;
use std::path::Path;

pub(super) fn stash_create_or_head(
    worktree: &Path,
    index: &Path,
    place: &Place,
) -> Result<String, ChildWorktreeError> {
    let stashed = run_staged(worktree, ["stash".into(), "create".into()], index, place)?;
    let stashed = String::from_utf8_lossy(&stashed).trim().to_string();
    if stashed.is_empty() {
        let head = run_text(worktree, ["rev-parse".into(), "HEAD".into()], place)?;
        return Ok(head.trim().to_string());
    }
    Ok(stashed)
}

pub fn seeded_base_commit(worktree: &Path) -> Result<SeededBase, ChildWorktreeError> {
    let place = Place::of(worktree)?;
    let index = ScratchFile::empty("child-worktree-seeded-base-index", worktree, &place);
    populate_scratch_index_from_parent(worktree, index.path(), &place)?;
    refresh_scratch_index(worktree, index.path(), &place)?;
    let (addable, skipped) = seedable_untracked(worktree, index.path(), &place)?;
    add_paths_to_scratch_index(worktree, index.path(), &addable, false, &place)?;
    let commit = stash_create_or_head(worktree, index.path(), &place)?;
    Ok(SeededBase { commit, skipped })
}

pub(super) fn seedable_untracked(
    worktree: &Path,
    index: &Path,
    place: &Place,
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
        place,
    )?;
    let listed: Vec<String> = String::from_utf8_lossy(&listed)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(ToString::to_string)
        .collect();
    let candidates: Vec<String> = listed
        .iter()
        .filter(|path| !is_likely_secret(path))
        .cloned()
        .collect();
    let sizes = place.regular_file_sizes(worktree, &candidates)?;
    let mut skipped = Vec::new();
    let mut addable = Vec::new();
    for path in listed {
        if is_likely_secret(&path) {
            skipped.push(path);
        } else if sizes
            .get(&path)
            .is_some_and(|size| *size <= 5 * 1024 * 1024)
        {
            addable.push(path);
        } else {
            skipped.push(path);
        }
    }
    Ok((addable, skipped))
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

pub(super) fn add_paths_to_scratch_index(
    worktree: &Path,
    index: &Path,
    paths: &[String],
    force: bool,
    place: &Place,
) -> Result<(), ChildWorktreeError> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut joined = paths.join("\0");
    joined.push('\0');
    let scratch = ScratchFile::written(
        "child-worktree-pathspecs",
        joined.as_bytes(),
        worktree,
        place,
    )?;
    let mut args: Vec<OsString> = vec!["add".into()];
    if force {
        args.push("--force".into());
    }
    args.push(OsString::from(format!(
        "--pathspec-from-file={}",
        scratch.path().display()
    )));
    args.push("--pathspec-file-nul".into());
    let index_env: &str = index.to_str().ok_or_else(|| {
        ChildWorktreeError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "scratch index path is not valid UTF-8",
        ))
    })?;
    super::run_successful(
        place.git(
            worktree,
            args,
            &[
                ("GIT_INDEX_FILE", index_env),
                ("GIT_LITERAL_PATHSPECS", "1"),
            ],
        ),
        worktree,
    )?;
    Ok(())
}

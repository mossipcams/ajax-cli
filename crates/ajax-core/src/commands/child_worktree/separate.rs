use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use crate::adapters::docker_sandbox::task_key;
use crate::adapters::sbx::task::{self, SbxTask};
use crate::adapters::sbx::{rm_argv, sandbox_name};
use crate::adapters::{clear_ambient_git_env, trusted_git, CommandRunError};

use super::place::{self, Place};
use super::{run_successful, ChildWorktreeError, BRANCH_PREFIX, RESULT_REF_PREFIX};

const BUNDLE_IMPORT_SCRIPT: &str = r#"file=$(mktemp)
trap 'rm -f "$file"' EXIT
cat >"$file"
git -c core.hooksPath=/dev/null fetch -q --no-tags --no-recurse-submodules "$file" "+$1:$1"
rc=$?
exit $rc
"#;

pub fn create_separate(
    parent_worktree: &Path,
    child_path: &Path,
    branch: &str,
    base: &str,
) -> Result<(), ChildWorktreeError> {
    if !branch.starts_with(BRANCH_PREFIX) {
        return Err(invalid_input(
            "delegate branch must use the ajax delegate prefix",
        ));
    }
    let Some(expected_parent) = super::parent_worktree(child_path) else {
        return Err(invalid_input("child path is not a delegate worktree"));
    };
    if expected_parent != parent_worktree {
        return Err(invalid_input(
            "child path is not under the given parent worktree",
        ));
    }

    let home = place::home_dir()?;
    let Some((_, parent_task)) = task::find(&home, parent_worktree).map_err(task_err)? else {
        return Err(invalid_input(
            "a separate sandbox needs a task that runs in a Docker Sandbox",
        ));
    };
    let parent_place = Place::of(parent_worktree)?;

    run_successful(
        parent_place.git(
            parent_worktree,
            [
                "branch".into(),
                "-f".into(),
                "--no-track".into(),
                OsString::from(branch),
                OsString::from(base),
            ],
            &[],
        ),
        parent_worktree,
    )?;

    let mut host_branch = false;
    let mut record_saved = false;
    let mut folder_created = false;

    let result = (|| {
        host_fetch_branch(&parent_task, branch, &parent_task.sandbox)?;
        host_branch = true;

        run_successful(
            parent_place.git(
                parent_worktree,
                ["branch".into(), "-D".into(), OsString::from(branch)],
                &[],
            ),
            parent_worktree,
        )?;

        let child_task = SbxTask {
            sandbox: sandbox_name(&task_key(child_path)),
            main_checkout: parent_task.main_checkout.clone(),
            branch: branch.to_string(),
            resources: parent_task.resources.clone(),
            setup: None,
        };
        task::save(&home, child_path, &child_task).map_err(io_err)?;
        record_saved = true;

        match fs::create_dir(child_path) {
            Ok(()) => {
                folder_created = true;
                Ok(())
            }
            Err(error) => Err(ChildWorktreeError::Io(error)),
        }
    })();

    match result {
        Ok(()) => Ok(()),
        Err(first_error) => {
            if folder_created {
                let _ = fs::remove_dir(child_path);
            }
            if record_saved {
                let _ = task::remove(&home, child_path);
            }
            if host_branch {
                let _ = host_delete_branch(&parent_task.main_checkout, branch);
            }
            let _ = run_successful(
                parent_place.git(
                    parent_worktree,
                    ["branch".into(), "-D".into(), OsString::from(branch)],
                    &[],
                ),
                parent_worktree,
            );
            Err(first_error)
        }
    }
}

pub(super) fn copy_result_to_parent_if_separate(
    child_path: &Path,
    base: &str,
    run_id: &str,
    child_place: &Place,
) -> Result<(), ChildWorktreeError> {
    let home = place::home_dir()?;
    let Some(_child_task) = task::load(&home, child_path).map_err(task_err)? else {
        return Ok(());
    };
    let parent = super::parent_worktree(child_path).ok_or_else(|| {
        invalid_input("separate child path has no parent worktree for result copy")
    })?;
    let parent_place = Place::of(&parent)?;
    let reference = format!("{RESULT_REF_PREFIX}{run_id}");
    let bundle = run_successful(
        child_place.git(
            child_path,
            [
                "bundle".into(),
                "create".into(),
                "-".into(),
                OsString::from(reference.clone()),
                format!("^{base}").into(),
            ],
            &[],
        ),
        child_path,
    )?;
    import_bundle_to_parent(&parent_place, &parent, &reference, &bundle)
}

pub(super) fn remove_separate(
    child_path: &Path,
    child_task: &SbxTask,
    home: &Path,
) -> Result<(), ChildWorktreeError> {
    let sbx = place::resolve_sbx_executable()?;
    let rm = Command::new(&sbx)
        .args(rm_argv(&child_task.sandbox))
        .output()
        .map_err(|error| {
            ChildWorktreeError::Command(CommandRunError::SpawnFailed(error.to_string()))
        })?;
    if !rm.status.success() && sandbox_still_exists(&sbx, &child_task.sandbox)? {
        return Err(ChildWorktreeError::Command(CommandRunError::NonZeroExit {
            program: "sbx".to_string(),
            status_code: rm.status.code().unwrap_or(1),
            stderr: String::from_utf8_lossy(&rm.stderr).into_owned(),
            cwd: None,
        }));
    }

    if child_task.branch.starts_with(BRANCH_PREFIX) {
        let _ = host_delete_branch(&child_task.main_checkout, &child_task.branch);
    }

    task::remove(home, child_path).map_err(ChildWorktreeError::Io)?;
    match fs::remove_dir(child_path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ChildWorktreeError::Io(error)),
    }
}

fn import_bundle_to_parent(
    parent_place: &Place,
    parent_worktree: &Path,
    reference: &str,
    bundle: &[u8],
) -> Result<(), ChildWorktreeError> {
    if !parent_place.is_sandbox() {
        return Err(invalid_input(
            "parent worktree has no sandbox for bundle import",
        ));
    }
    parent_place.run_shell(
        parent_worktree,
        BUNDLE_IMPORT_SCRIPT,
        &[Path::new(reference)],
        Some(bundle),
    )
}

fn host_fetch_branch(
    parent_task: &SbxTask,
    branch: &str,
    sandbox: &str,
) -> Result<(), ChildWorktreeError> {
    let remote = format!("sandbox-{sandbox}");
    let refspec = format!("+refs/heads/{branch}:refs/heads/{branch}");
    let output = host_git(
        &parent_task.main_checkout,
        [
            "-c".into(),
            "core.hooksPath=/dev/null".into(),
            "fetch".into(),
            "--no-tags".into(),
            "--no-recurse-submodules".into(),
            OsString::from(remote),
            OsString::from(refspec),
        ],
    )
    .output()
    .map_err(|error| {
        ChildWorktreeError::Command(CommandRunError::SpawnFailed(error.to_string()))
    })?;
    if !output.status.success() {
        return Err(ChildWorktreeError::Command(CommandRunError::NonZeroExit {
            program: "git".to_string(),
            status_code: output.status.code().unwrap_or(1),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            cwd: Some(parent_task.main_checkout.clone()),
        }));
    }
    Ok(())
}

fn host_delete_branch(main_checkout: &Path, branch: &str) -> Result<(), ChildWorktreeError> {
    if !host_branch_exists(main_checkout, branch)? {
        return Ok(());
    }
    let output = host_git(
        main_checkout,
        ["branch".into(), "-D".into(), OsString::from(branch)],
    )
    .output()
    .map_err(|error| {
        ChildWorktreeError::Command(CommandRunError::SpawnFailed(error.to_string()))
    })?;
    if !output.status.success() {
        return Err(ChildWorktreeError::Command(CommandRunError::NonZeroExit {
            program: "git".to_string(),
            status_code: output.status.code().unwrap_or(1),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            cwd: Some(main_checkout.to_path_buf()),
        }));
    }
    Ok(())
}

fn host_branch_exists(main_checkout: &Path, branch: &str) -> Result<bool, ChildWorktreeError> {
    let output = host_git(
        main_checkout,
        [
            "show-ref".into(),
            "--verify".into(),
            format!("refs/heads/{branch}").into(),
        ],
    )
    .output()
    .map_err(|error| {
        ChildWorktreeError::Command(CommandRunError::SpawnFailed(error.to_string()))
    })?;
    Ok(output.status.success())
}

fn host_git(main_checkout: &Path, args: impl IntoIterator<Item = OsString>) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(main_checkout).args(args);
    clear_ambient_git_env(&mut command);
    trusted_git::harden(&mut command, main_checkout);
    command
}

fn sandbox_still_exists(sbx: &Path, name: &str) -> Result<bool, ChildWorktreeError> {
    let output = Command::new(sbx)
        .args(["--no-input", "ls", "--json"])
        .output()
        .map_err(|error| {
            ChildWorktreeError::Command(CommandRunError::SpawnFailed(error.to_string()))
        })?;
    if !output.status.success() {
        return Err(ChildWorktreeError::Command(CommandRunError::NonZeroExit {
            program: "sbx".to_string(),
            status_code: output.status.code().unwrap_or(1),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            cwd: None,
        }));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let entries: serde_json::Value = serde_json::from_str(text.trim()).map_err(|error| {
        ChildWorktreeError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("sbx ls --json parse failed: {error}"),
        ))
    })?;
    let Some(array) = entries.as_array() else {
        return Err(ChildWorktreeError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "sbx ls --json was not an array",
        )));
    };
    Ok(array.iter().any(|entry| {
        entry
            .get("name")
            .and_then(|value| value.as_str())
            .is_some_and(|listed| listed == name)
    }))
}

fn invalid_input(message: &str) -> ChildWorktreeError {
    ChildWorktreeError::Io(io::Error::new(io::ErrorKind::InvalidInput, message))
}

fn task_err(message: String) -> ChildWorktreeError {
    ChildWorktreeError::Io(io::Error::new(io::ErrorKind::InvalidData, message))
}

fn io_err(error: io::Error) -> ChildWorktreeError {
    ChildWorktreeError::Io(error)
}

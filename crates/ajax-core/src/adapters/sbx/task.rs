use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::adapters::docker_sandbox::task_key;
use crate::commands::child_worktree;
use crate::config::SandboxConfig;

const SBX_DIR: &str = ".config/ajax/sbx";

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SbxTask {
    pub sandbox: String,
    pub main_checkout: PathBuf,
    pub branch: String,
    pub resources: SandboxConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SbxTaskRecord {
    worktree: PathBuf,
    task: SbxTask,
}

fn record_path(home: &Path, worktree: &Path) -> PathBuf {
    home.join(SBX_DIR).join(task_key(worktree))
}

fn sbx_dir(home: &Path) -> PathBuf {
    home.join(SBX_DIR)
}

pub fn find(home: &Path, path: &Path) -> Result<Option<(PathBuf, SbxTask)>, String> {
    let mut dir = path;
    loop {
        if let Some(record) = load(home, dir)? {
            return Ok(Some((dir.to_path_buf(), record)));
        }
        if let Some(parent_wt) = child_worktree::parent_worktree(dir) {
            if let Some(record) = load(home, &parent_wt)? {
                return Ok(Some((parent_wt, record)));
            }
        }
        match dir.parent() {
            Some(parent) => dir = parent,
            None => return Ok(None),
        }
    }
}

pub fn load(home: &Path, worktree: &Path) -> Result<Option<SbxTask>, String> {
    let path = record_path(home, worktree);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(format!(
                "failed to read sbx task record {}: {err}",
                path.display()
            ))
        }
    };
    let text = String::from_utf8(bytes)
        .map_err(|err| format!("failed to parse sbx task record {}: {err}", path.display()))?;
    let record: SbxTaskRecord = serde_json::from_str(&text)
        .map_err(|err| format!("failed to parse sbx task record {}: {err}", path.display()))?;
    if record.worktree != worktree {
        return Err(format!(
            "sbx task record {} stored worktree {} does not match requested {}",
            path.display(),
            record.worktree.display(),
            worktree.display()
        ));
    }
    Ok(Some(record.task))
}

pub fn save(home: &Path, worktree: &Path, task: &SbxTask) -> io::Result<()> {
    let path = record_path(home, worktree);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let record = SbxTaskRecord {
        worktree: worktree.to_path_buf(),
        task: task.clone(),
    };
    let json = serde_json::to_string(&record)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "task".to_string());
    let temp = path.with_file_name(format!("{file_name}.tmp"));
    if let Err(err) = fs::write(&temp, json.as_bytes()) {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

pub fn remove(home: &Path, worktree: &Path) -> io::Result<()> {
    match fs::remove_file(record_path(home, worktree)) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

const HOST_LAUNCH_REFUSAL: &str = "This task's files are only in its Docker Sandbox, but the sandbox is turned off. Turn it back on (unset AJAX_SANDBOX) to work on this task.";

pub fn refuse_host_launch(home: Option<&Path>, cwd: &Path) -> Result<(), String> {
    let Some(home) = home else {
        return Ok(());
    };
    if find(home, cwd)?.is_some() {
        return Err(HOST_LAUNCH_REFUSAL.to_string());
    }
    Ok(())
}

pub fn list(home: &Path) -> Result<Vec<(PathBuf, SbxTask)>, String> {
    let dir = sbx_dir(home);
    let entries = match fs::read_dir(&dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(format!(
                "failed to read sbx task records in {}: {err}",
                dir.display()
            ))
        }
        Ok(entries) => entries,
    };
    let mut records = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| {
            format!(
                "failed to read sbx task records in {}: {err}",
                dir.display()
            )
        })?;
        let path = entry.path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".tmp"))
        {
            continue;
        }
        let bytes = fs::read(&path)
            .map_err(|err| format!("failed to read sbx task record {}: {err}", path.display()))?;
        let text = String::from_utf8(bytes)
            .map_err(|err| format!("failed to parse sbx task record {}: {err}", path.display()))?;
        let record: SbxTaskRecord = serde_json::from_str(&text)
            .map_err(|err| format!("failed to parse sbx task record {}: {err}", path.display()))?;
        records.push((record.worktree, record.task));
    }
    records.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-task-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_task(sandbox: &str) -> SbxTask {
        SbxTask {
            sandbox: sandbox.to_string(),
            main_checkout: PathBuf::from("/Users/matt/Projects/web"),
            branch: "ajax/fix".to_string(),
            resources: SandboxConfig {
                cpus: 4,
                memory: "8g".to_string(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        }
    }

    #[test]
    fn round_trip() {
        let home = scratch("round-trip");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        let task = sample_task("ajax-fix");
        save(&home, worktree, &task).unwrap();
        assert_eq!(load(&home, worktree).unwrap(), Some(task));
    }

    #[test]
    fn missing_is_none() {
        let home = scratch("missing");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        assert_eq!(load(&home, worktree).unwrap(), None);
    }

    #[test]
    fn corrupt_json_is_err_naming_path() {
        let home = scratch("corrupt");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        let path = record_path(&home, worktree);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not json").unwrap();
        let err = load(&home, worktree).unwrap_err();
        assert!(err.contains(&path.display().to_string()), "{err}");
    }

    #[test]
    fn unknown_field_is_err_naming_path() {
        let home = scratch("unknown-field");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        let path = record_path(&home, worktree);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"worktree":"/Users/matt/Projects/ajax-cli__worktrees/ajax-fix","task":{"sandbox":"ajax-fix","main_checkout":"/x","branch":"ajax/fix","resources":{"cpus":4,"memory":"8g"},"extra":1}}"#,
        )
        .unwrap();
        let err = load(&home, worktree).unwrap_err();
        assert!(err.contains(&path.display().to_string()), "{err}");
    }

    #[test]
    fn different_worktrees_do_not_share_record() {
        let home = scratch("independent");
        let first = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-one");
        let second = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-two");
        save(&home, first, &sample_task("ajax-one")).unwrap();
        assert_eq!(load(&home, second).unwrap(), None);
        assert_eq!(load(&home, first).unwrap().unwrap().sandbox, "ajax-one");
        save(&home, second, &sample_task("ajax-two")).unwrap();
        assert_eq!(load(&home, first).unwrap().unwrap().sandbox, "ajax-one");
        assert_eq!(load(&home, second).unwrap().unwrap().sandbox, "ajax-two");
    }

    #[test]
    fn remove_twice_is_ok() {
        let home = scratch("remove");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        remove(&home, worktree).unwrap();
        save(&home, worktree, &sample_task("ajax-fix")).unwrap();
        remove(&home, worktree).unwrap();
        assert_eq!(load(&home, worktree).unwrap(), None);
        remove(&home, worktree).unwrap();
    }

    #[test]
    fn no_temporary_file_remains_after_save() {
        let home = scratch("no-temp");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save(&home, worktree, &sample_task("ajax-fix")).unwrap();
        let dir = record_path(&home, worktree).parent().unwrap().to_path_buf();
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0], record_path(&home, worktree));
    }

    #[test]
    fn refuse_host_launch_allows_unrecorded_worktree() {
        let home = scratch("refuse-none");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        assert!(refuse_host_launch(Some(&home), worktree).is_ok());
    }

    #[test]
    fn refuse_host_launch_blocks_recorded_worktree() {
        let home = scratch("refuse-recorded");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save(&home, worktree, &sample_task("ajax-fix")).unwrap();
        let err = refuse_host_launch(Some(&home), worktree).unwrap_err();
        assert_eq!(err, HOST_LAUNCH_REFUSAL);
    }

    #[test]
    fn refuse_host_launch_blocks_subdirectory_of_recorded_worktree() {
        let home = scratch("refuse-subdir");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save(&home, worktree, &sample_task("ajax-fix")).unwrap();
        let sub = worktree.join("crates/foo");
        let err = refuse_host_launch(Some(&home), &sub).unwrap_err();
        assert_eq!(err, HOST_LAUNCH_REFUSAL);
    }

    #[test]
    fn refuse_host_launch_without_home_is_ok() {
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        assert!(refuse_host_launch(None, worktree).is_ok());
    }

    #[test]
    fn refuse_host_launch_propagates_unreadable_record() {
        let home = scratch("refuse-corrupt");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        let path = record_path(&home, worktree);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not json").unwrap();
        assert!(refuse_host_launch(Some(&home), worktree).is_err());
    }

    #[test]
    fn find_recorded_worktree_folder() {
        let home = scratch("find-folder");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save(&home, worktree, &sample_task("ajax-fix")).unwrap();
        let (folder, task) = find(&home, worktree).unwrap().unwrap();
        assert_eq!(folder, worktree);
        assert_eq!(task.sandbox, "ajax-fix");
    }

    #[test]
    fn find_subdirectory_of_recorded_worktree() {
        let home = scratch("find-subdir");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save(&home, worktree, &sample_task("ajax-fix")).unwrap();
        let sub = worktree.join("crates/foo");
        let (folder, _) = find(&home, &sub).unwrap().unwrap();
        assert_eq!(folder, worktree);
    }

    #[test]
    fn find_delegate_child_worktree() {
        let home = scratch("find-child");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-parent");
        save(&home, worktree, &sample_task("ajax-parent")).unwrap();
        let child = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-parent__delegate-9");
        let (folder, task) = find(&home, child).unwrap().unwrap();
        assert_eq!(folder, worktree);
        assert_eq!(task.sandbox, "ajax-parent");
    }

    #[test]
    fn find_subdirectory_of_delegate_child() {
        let home = scratch("find-child-sub");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-parent");
        save(&home, worktree, &sample_task("ajax-parent")).unwrap();
        let child = worktree.with_file_name("ajax-parent__delegate-9");
        let sub = child.join("src/main.rs");
        let (folder, _) = find(&home, &sub).unwrap().unwrap();
        assert_eq!(folder, worktree);
    }

    #[test]
    fn find_none_for_unrelated_path() {
        let home = scratch("find-none");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save(&home, worktree, &sample_task("ajax-fix")).unwrap();
        assert!(find(
            &home,
            Path::new("/Users/matt/Projects/ajax-cli__worktrees/other")
        )
        .unwrap()
        .is_none());
    }

    #[test]
    fn stored_worktree_mismatch_is_err() {
        let home = scratch("mismatch");
        let worktree = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save(&home, worktree, &sample_task("ajax-fix")).unwrap();
        let path = record_path(&home, worktree);
        fs::write(
            &path,
            r#"{"worktree":"/Users/matt/Projects/ajax-cli__worktrees/ajax-wrong","task":{"sandbox":"ajax-fix","main_checkout":"/Users/matt/Projects/web","branch":"ajax/fix","resources":{"cpus":4,"memory":"8g"}}}"#,
        )
        .unwrap();
        let err = load(&home, worktree).unwrap_err();
        assert!(err.contains("does not match"), "{err}");
    }
}

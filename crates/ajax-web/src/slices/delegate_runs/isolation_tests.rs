use super::super::fixtures::delegate_run;
use super::{parse, prepare, SANDBOX, SHARED, WORKTREE};
use crate::slices::web_session::test_support::BlockingSessionDirectory;
use ajax_core::{commands::child_worktree, registry::DelegateRunState};
use std::{fs, path::PathBuf, process::Command};

fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ajax-delegate-isolation-{name}-{}-{nanos}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn git(dir: &PathBuf, args: &[&str]) {
    let mut command = Command::new("git");
    ajax_core::adapters::clear_ambient_git_env(&mut command);
    let status = command.arg("-C").arg(dir).args(args).status().expect("git");
    assert!(status.success(), "git {args:?} in {}", dir.display());
}

#[test]
fn parse_accepts_shared_worktree_and_sandbox() {
    assert_eq!(parse("shared"), Some(SHARED));
    assert_eq!(parse("worktree"), Some(WORKTREE));
    assert_eq!(parse("sandbox"), Some(SANDBOX));
    assert_eq!(parse("isolated"), None);
}

#[test]
fn sandbox_prepare_on_unrecorded_parent_fails_without_creating_child() {
    let root = scratch("sandbox-prepare-fail");
    let state = root.join("state");
    fs::create_dir_all(&state).unwrap();
    let parent = root.join("parent-task");
    fs::create_dir_all(&parent).unwrap();
    git(&parent, &["init", "-q", "-b", "main"]);
    git(&parent, &["config", "user.email", "i@example.invalid"]);
    git(&parent, &["config", "user.name", "isolation test"]);
    git(&parent, &["config", "commit.gpgsign", "false"]);
    fs::write(parent.join("tracked.txt"), "x\n").unwrap();
    git(&parent, &["add", "tracked.txt"]);
    git(&parent, &["commit", "-q", "-m", "init"]);

    let mut child_name = parent.file_name().unwrap().to_os_string();
    child_name.push(format!("{}ab12cd34", child_worktree::DIR_SUFFIX));
    let child = parent.parent().unwrap().join(child_name);

    let directory = BlockingSessionDirectory::new(state);
    let mut run = delegate_run("web/task", "ab12cd34", DelegateRunState::Queued);
    run.isolation = SANDBOX.to_string();
    super::super::insert_for_test(directory.inner(), &run);
    let err = directory
        .runtime_handle()
        .block_on(prepare(directory.inner(), &parent, &run))
        .expect_err("expected prepare to fail");
    assert!(err.contains("a separate sandbox needs a task that runs in a Docker Sandbox"));
    assert!(!child.exists());
    let _ = fs::remove_dir_all(&root);
}

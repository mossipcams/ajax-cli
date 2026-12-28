use super::{
    apply, base_commit, create, delete_result, diff, diff_result, has_result, parent_worktree,
    remove, result_run_ids, save_result, ApplyOutcome,
};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ajax-child-worktree-{name}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let fixture = Self { root };
        let repo = fixture.repo();
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "child@example.invalid"]);
        git(&repo, &["config", "user.name", "child worktree"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        fs::write(repo.join("tracked.txt"), "alpha\nbeta\ngamma\n").unwrap();
        fs::write(repo.join("keep.txt"), "keep\n").unwrap();
        git(&repo, &["add", "--all"]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        fixture
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn child(&self) -> PathBuf {
        self.root.join("child")
    }

    fn marker(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn plain_git(dir: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.email=child@example.invalid",
            "-c",
            "user.name=child worktree",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command.output().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = plain_git(dir, args);
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn git_succeeds(dir: &Path, args: &[&str]) -> bool {
    plain_git(dir, args).status.success()
}

fn write_executable(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    collect(root, root, &mut files);
    files
}

fn collect(root: &Path, dir: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_name() == ".git" {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, files);
            continue;
        }
        let name = path.strip_prefix(root).unwrap().display().to_string();
        files.insert(name, fs::read(&path).unwrap());
    }
}

#[test]
fn base_commit_captures_tracked_uncommitted_edits_and_leaves_parent_unchanged() {
    let fixture = Fixture::new("base-dirty");
    let repo = fixture.repo();
    let head = git(&repo, &["rev-parse", "HEAD"]);
    fs::write(repo.join("tracked.txt"), "alpha\nEDITED\ngamma\n").unwrap();
    fs::write(repo.join("untracked.txt"), "untracked\n").unwrap();
    let before = snapshot(&repo);

    let base = base_commit(&repo).unwrap();

    assert_ne!(base.as_str(), head.trim());
    assert_eq!(snapshot(&repo), before);
    assert_eq!(
        git(&repo, &["show", &format!("{}:tracked.txt", base.as_str())]),
        "alpha\nEDITED\ngamma\n"
    );
    assert!(!git_succeeds(
        &repo,
        &[
            "cat-file",
            "-e",
            &format!("{}:untracked.txt", base.as_str())
        ]
    ));
}

#[test]
fn base_commit_is_head_when_only_untracked_files_differ() {
    let fixture = Fixture::new("base-clean");
    let repo = fixture.repo();
    let head = git(&repo, &["rev-parse", "HEAD"]);

    assert_eq!(base_commit(&repo).unwrap().as_str(), head.trim());

    fs::write(repo.join("untracked.txt"), "untracked\n").unwrap();
    assert_eq!(base_commit(&repo).unwrap().as_str(), head.trim());
}

#[test]
fn base_commit_is_head_when_only_modified_time_differs() {
    let fixture = Fixture::new("base-mtime-only");
    let repo = fixture.repo();
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let tracked = repo.join("tracked.txt");
    let file = OpenOptions::new().write(true).open(&tracked).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(1_600_000_000))
        .unwrap();
    drop(file);
    assert_eq!(base_commit(&repo).unwrap().as_str(), head.trim());
    fs::write(&tracked, "alpha\nEDITED\ngamma\n").unwrap();
    assert_ne!(base_commit(&repo).unwrap().as_str(), head.trim());
}

#[test]
fn create_and_diff_capture_a_modified_and_a_new_file() {
    let fixture = Fixture::new("create-diff");
    let repo = fixture.repo();
    let child = fixture.child();
    fs::write(repo.join(".gitignore"), "ignored.log\n").unwrap();
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "-q", "-m", "ignore"]);
    let base = base_commit(&repo).unwrap();

    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    assert_eq!(git(&child, &["rev-parse", "HEAD"]).trim(), base.as_str());
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(child.join("new.txt"), "brand new\n").unwrap();
    fs::write(child.join("ignored.log"), "ignored\n").unwrap();

    let patch = diff(&child, base.as_str()).unwrap();

    let text = String::from_utf8(patch).unwrap();
    assert!(text.contains("b/tracked.txt"));
    assert!(text.contains("-beta"));
    assert!(text.contains("+CHILD"));
    assert!(text.contains("b/new.txt"));
    assert!(text.contains("+brand new"));
    assert!(!text.contains("ignored.log"));
    assert_eq!(git(&child, &["rev-parse", "HEAD"]).trim(), base.as_str());
    assert_eq!(
        git(&child, &["status", "--porcelain=v1"]),
        " M tracked.txt\n?? new.txt\n"
    );
}

#[test]
fn apply_onto_untouched_parent_applies_the_child_patch() {
    let fixture = Fixture::new("apply-clean");
    let repo = fixture.repo();
    let child = fixture.child();
    fs::write(repo.join("keep.txt"), "keep\nparent edit\n").unwrap();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    assert_eq!(
        fs::read_to_string(child.join("keep.txt")).unwrap(),
        "keep\nparent edit\n"
    );
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(child.join("new.txt"), "brand new\n").unwrap();
    let patch = diff(&child, base.as_str()).unwrap();

    let outcome = apply(&repo, &patch).unwrap();

    assert_eq!(
        outcome,
        ApplyOutcome::Applied {
            files: vec!["new.txt".to_string(), "tracked.txt".to_string()]
        }
    );
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "alpha\nCHILD\ngamma\n"
    );
    assert_eq!(
        fs::read_to_string(repo.join("new.txt")).unwrap(),
        "brand new\n"
    );
    assert_eq!(
        fs::read_to_string(repo.join("keep.txt")).unwrap(),
        "keep\nparent edit\n"
    );
}

#[test]
fn apply_onto_parent_that_changed_the_same_lines_reports_conflict_and_changes_nothing() {
    let fixture = Fixture::new("apply-conflict");
    let repo = fixture.repo();
    let child = fixture.child();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    let patch = diff(&child, base.as_str()).unwrap();
    fs::write(repo.join("tracked.txt"), "alpha\nPARENT\ngamma\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "parent moved"]);
    let before = snapshot(&repo);

    let outcome = apply(&repo, &patch).unwrap();

    assert_eq!(
        outcome,
        ApplyOutcome::Conflict {
            files: vec!["tracked.txt".to_string()]
        }
    );
    assert_eq!(snapshot(&repo), before);
    assert_eq!(git(&repo, &["status", "--porcelain=v1"]), "");
}

#[test]
fn issue_1872_reapplying_an_added_and_deleted_file_is_applied_not_conflict() {
    let fixture = Fixture::new("apply-twice");
    let repo = fixture.repo();
    let child = fixture.child();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(child.join("new.txt"), "brand new\n").unwrap();
    fs::remove_file(child.join("keep.txt")).unwrap();
    let patch = diff(&child, base.as_str()).unwrap();
    let first = apply(&repo, &patch).unwrap();
    assert!(matches!(first, ApplyOutcome::Applied { .. }));
    let before = snapshot(&repo);

    assert_eq!(apply(&repo, &patch).unwrap(), first);
    assert_eq!(snapshot(&repo), before);

    fs::write(repo.join("new.txt"), "parent rewrote this\n").unwrap();
    let edited = snapshot(&repo);
    let outcome = apply(&repo, &patch).unwrap();
    assert!(matches!(outcome, ApplyOutcome::Conflict { .. }));
    assert_eq!(snapshot(&repo), edited);
}

#[test]
fn apply_onto_parent_with_the_same_tracked_edits_applies_the_child_patch() {
    let fixture = Fixture::new("apply-dirty");
    let repo = fixture.repo();
    let child = fixture.child();
    fs::write(
        repo.join("tracked.txt"),
        "alpha\nbeta\ngamma\nparent edit\n",
    )
    .unwrap();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    fs::write(
        child.join("tracked.txt"),
        "alpha\nbeta\ngamma\nparent edit\nchild more\n",
    )
    .unwrap();
    let patch = diff(&child, base.as_str()).unwrap();

    let outcome = apply(&repo, &patch).unwrap();

    assert_eq!(
        outcome,
        ApplyOutcome::Applied {
            files: vec!["tracked.txt".to_string()]
        }
    );
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "alpha\nbeta\ngamma\nparent edit\nchild more\n"
    );
    assert_eq!(
        git(&repo, &["status", "--porcelain=v1"]),
        " M tracked.txt\n"
    );
    assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn remove_deletes_the_child_worktree() {
    let fixture = Fixture::new("remove");
    let repo = fixture.repo();
    let child = fixture.child();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    let child_reported = fs::canonicalize(&child).unwrap();

    remove(&child).unwrap();

    assert!(!child.exists());
    let worktrees = git(&repo, &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains(child_reported.to_string_lossy().as_ref()));
    assert_eq!(
        worktrees
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        1
    );
}

#[test]
fn diff_and_apply_carry_binary_content_through_the_patch() {
    let fixture = Fixture::new("binary");
    let repo = fixture.repo();
    let child = fixture.child();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    let bytes: Vec<u8> = vec![0x00, 0xf7, 0x01, 0xfe, 0x80, 0x0a];
    fs::write(child.join("blob.bin"), &bytes).unwrap();
    let patch = diff(&child, base.as_str()).unwrap();

    let outcome = apply(&repo, &patch).unwrap();

    assert_eq!(
        outcome,
        ApplyOutcome::Applied {
            files: vec!["blob.bin".to_string()]
        }
    );
    assert_eq!(fs::read(repo.join("blob.bin")).unwrap(), bytes);
}

#[test]
fn create_does_not_run_a_planted_post_checkout_hook_in_the_parent() {
    let fixture = Fixture::new("hook");
    let repo = fixture.repo();
    let marker = fixture.marker("POST_CHECKOUT");
    let hook = "#!/bin/sh\ntouch \"$1-ran\"\n";
    write_executable(
        &repo.join(".git/hooks/post-checkout"),
        &hook.replace("\"$1-ran\"", &format!("\"{}\"", marker.display())),
    );
    let base = base_commit(&repo).unwrap();

    create(&repo, &fixture.child(), "ajax/child", base.as_str()).unwrap();

    assert!(
        !marker.exists(),
        "create ran the parent's planted post-checkout hook"
    );

    let scratch = fixture.marker("scratch");
    fs::create_dir_all(&scratch).unwrap();
    git(&scratch, &["init", "-q"]);
    git(&scratch, &["commit", "-q", "--allow-empty", "-m", "init"]);
    write_executable(
        &scratch.join(".git/hooks/post-checkout"),
        &hook.replace("\"$1-ran\"", &format!("\"{}\"", marker.display())),
    );
    let head = git(&scratch, &["rev-parse", "HEAD"]);
    let plain_child = fixture.marker("plain-child");
    let plain = plain_git(
        &scratch,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "plain",
            plain_child.to_str().unwrap(),
            head.trim(),
        ],
    );

    assert!(
        plain.status.success(),
        "plain worktree add failed: {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    assert!(
        marker.exists(),
        "unhardened git worktree add did not run the planted hook; regression test does not exercise the exploit"
    );
}

#[test]
fn base_commit_diff_and_apply_do_not_run_the_parents_fsmonitor() {
    let fixture = Fixture::new("fsmonitor");
    let repo = fixture.repo();
    let child = fixture.child();
    let marker = fixture.marker("FSMONITOR");
    let monitor = fixture.marker("monitor.sh");
    write_executable(
        &monitor,
        &format!(
            "#!/bin/sh\ntouch \"{}\"\necho /dev/null\n",
            marker.display()
        ),
    );
    git(
        &repo,
        &["config", "core.fsmonitor", monitor.to_str().unwrap()],
    );

    let parent_exploit = plain_git(&repo, &["stash", "create"]);
    assert!(parent_exploit.status.success());
    assert!(
        marker.exists(),
        "unhardened git stash create did not run the configured fsmonitor; regression test does not exercise the exploit"
    );
    fs::remove_file(&marker).unwrap();

    let base = base_commit(&repo).unwrap();
    assert!(!marker.exists(), "base_commit ran the parent's fsmonitor");

    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    let child_exploit = plain_git(&child, &["status", "--porcelain=v1"]);
    assert!(child_exploit.status.success());
    assert!(
        marker.exists(),
        "unhardened git in the child did not run the configured fsmonitor; regression test does not exercise the exploit"
    );
    fs::remove_file(&marker).unwrap();

    let patch = diff(&child, base.as_str()).unwrap();
    assert!(!marker.exists(), "diff ran the monitored git config");

    let outcome = apply(&repo, &patch).unwrap();
    assert!(!marker.exists(), "apply ran the parent's fsmonitor");
    assert_eq!(
        outcome,
        ApplyOutcome::Applied {
            files: vec!["tracked.txt".to_string()]
        }
    );
}

#[test]
fn applied_changes_stay_in_the_parent_working_tree_and_leave_the_index_clean() {
    let fixture = Fixture::new("unstage-clean");
    let repo = fixture.repo();
    let child = fixture.child();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(child.join("new.txt"), "brand new\n").unwrap();
    let patch = diff(&child, base.as_str()).unwrap();

    let ApplyOutcome::Applied { files: _ } = apply(&repo, &patch).unwrap() else {
        panic!("apply reported a conflict");
    };

    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "alpha\nCHILD\ngamma\n"
    );
    assert_eq!(
        fs::read_to_string(repo.join("new.txt")).unwrap(),
        "brand new\n"
    );
    assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn apply_preserves_the_parents_staged_modification() {
    let fixture = Fixture::new("apply-preserves-staged");
    let repo = fixture.repo();
    let child = fixture.child();
    fs::write(repo.join("tracked.txt"), "alpha\nSTAGED\ngamma\n").unwrap();
    git(&repo, &["add", "--", "tracked.txt"]);
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    fs::write(child.join("keep.txt"), "child keep\n").unwrap();
    let patch = diff(&child, base.as_str()).unwrap();

    let outcome = apply(&repo, &patch).unwrap();

    assert_eq!(
        outcome,
        ApplyOutcome::Applied {
            files: vec!["keep.txt".to_string()]
        }
    );
    assert_eq!(
        fs::read_to_string(repo.join("keep.txt")).unwrap(),
        "child keep\n"
    );
    assert_eq!(
        git(&repo, &["diff", "--cached", "--name-only"]),
        "tracked.txt\n"
    );
}

#[test]
fn apply_edits_a_file_the_parent_staged_as_new() {
    let fixture = Fixture::new("apply-staged-new");
    let repo = fixture.repo();
    let child = fixture.child();
    fs::write(repo.join("new.txt"), "parent\n").unwrap();
    git(&repo, &["add", "--", "new.txt"]);
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child", base.as_str()).unwrap();
    fs::write(child.join("new.txt"), "child\n").unwrap();
    let patch = diff(&child, base.as_str()).unwrap();

    let outcome = apply(&repo, &patch).unwrap();

    assert_eq!(
        outcome,
        ApplyOutcome::Applied {
            files: vec!["new.txt".to_string()]
        }
    );
    assert_eq!(fs::read_to_string(repo.join("new.txt")).unwrap(), "child\n");
}

#[test]
fn saved_result_diff_equals_the_live_diff() {
    let fixture = Fixture::new("saved-result-diff");
    let repo = fixture.repo();
    let child = fixture.child();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/delegate-run-1", base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(child.join("new.txt"), "brand new\n").unwrap();
    fs::remove_file(child.join("keep.txt")).unwrap();
    fs::write(
        child.join("blob.bin"),
        vec![0x00, 0xf7, 0x01, 0xfe, 0x80, 0x0a],
    )
    .unwrap();
    let live = diff(&child, base.as_str()).unwrap();
    save_result(&child, base.as_str(), "run-1").unwrap();
    assert_eq!(diff_result(&repo, base.as_str(), "run-1").unwrap(), live);
    remove(&child).unwrap();
    assert_eq!(diff_result(&repo, base.as_str(), "run-1").unwrap(), live);
}

#[test]
fn saved_result_includes_changes_the_child_committed() {
    let fixture = Fixture::new("saved-result-committed");
    let repo = fixture.repo();
    let child = fixture.child();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/delegate-run-2", base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    git(&child, &["commit", "-q", "-am", "child work"]);
    fs::write(child.join("new.txt"), "brand new\n").unwrap();
    save_result(&child, base.as_str(), "run-2").unwrap();
    let saved = diff_result(&repo, base.as_str(), "run-2").unwrap();
    assert_eq!(saved, diff(&child, base.as_str()).unwrap());
    let text = String::from_utf8(saved).unwrap();
    assert!(text.contains("+CHILD"));
    assert!(text.contains("+brand new"));
}

#[test]
fn save_result_leaves_the_child_untouched() {
    let fixture = Fixture::new("save-leaves-child");
    let repo = fixture.repo();
    let child = fixture.child();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/delegate-run-3", base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(child.join("new.txt"), "brand new\n").unwrap();
    let status_before = git(&child, &["status", "--porcelain"]);
    let head_before = git(&child, &["rev-parse", "HEAD"]);
    save_result(&child, base.as_str(), "run-3").unwrap();
    assert_eq!(git(&child, &["status", "--porcelain"]), status_before);
    assert_eq!(git(&child, &["rev-parse", "HEAD"]), head_before);
}

#[test]
fn delete_result_and_has_result_round_trip() {
    let fixture = Fixture::new("result-round-trip");
    let repo = fixture.repo();
    let child = fixture.child();
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/delegate-run-4", base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    assert!(!has_result(&repo, "run-4").unwrap());
    save_result(&child, base.as_str(), "run-4").unwrap();
    save_result(&child, base.as_str(), "run-5").unwrap();
    assert!(has_result(&repo, "run-4").unwrap());
    assert!(has_result(&repo, "run-5").unwrap());
    let ids = result_run_ids(&repo).unwrap();
    assert!(ids.contains(&"run-4".to_string()));
    assert!(ids.contains(&"run-5".to_string()));
    delete_result(&repo, "run-4").unwrap();
    assert!(!has_result(&repo, "run-4").unwrap());
    assert!(has_result(&repo, "run-5").unwrap());
    assert!(!result_run_ids(&repo)
        .unwrap()
        .contains(&"run-4".to_string()));
    delete_result(&repo, "missing").unwrap();
    assert!(!has_result(&repo, "missing").unwrap());
    delete_result(&repo, "run-5").unwrap();
    assert!(result_run_ids(&repo).unwrap().is_empty());
}

#[test]
fn remove_deletes_the_delegate_branch_only() {
    let fixture = Fixture::new("remove-branch");
    let repo = fixture.repo();
    let delegate_child = fixture.child();
    let other_child = fixture.root.join("child-other");
    let base = base_commit(&repo).unwrap();
    create(&repo, &delegate_child, "ajax/delegate-x", base.as_str()).unwrap();
    create(&repo, &other_child, "other/x", base.as_str()).unwrap();
    remove(&delegate_child).unwrap();
    assert!(!git_succeeds(
        &repo,
        &["show-ref", "--verify", "refs/heads/ajax/delegate-x"]
    ));
    remove(&other_child).unwrap();
    assert!(git_succeeds(
        &repo,
        &["show-ref", "--verify", "refs/heads/other/x"]
    ));
}

fn parent_index_path(repo: &Path) -> PathBuf {
    PathBuf::from(
        git(
            repo,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )
        .trim(),
    )
}

fn issue_1850_racy_time() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

fn set_path_mtime(path: &Path, time: SystemTime) {
    let file = OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

fn issue_1850_racy_same_size_tracked_edit(repo: &Path) {
    let racy_time = issue_1850_racy_time();
    git(repo, &["config", "core.trustctime", "false"]);
    let tracked = repo.join("tracked.txt");
    fs::write(&tracked, "alpha\nBETa\ngamma\n").unwrap();
    set_path_mtime(&tracked, racy_time);
    git(repo, &["add", "--", "tracked.txt"]);
    git(repo, &["commit", "-q", "-m", "racy anchor"]);
    set_path_mtime(&parent_index_path(repo), racy_time);
    fs::write(&tracked, "alpha\nRACY\ngamma\n").unwrap();
    set_path_mtime(&tracked, racy_time);
}

#[test]
fn issue_1853_scratch_temp_paths_differ_for_identical_nanos() {
    let nanos = 42_000_000_000_000u128;
    let first = super::scratch_temp_path("probe", nanos);
    let second = super::scratch_temp_path("probe", nanos);
    assert_ne!(first, second);
}

#[test]
fn issue_1850_base_commit_keeps_a_same_size_edit_git_considers_racy() {
    let fixture = Fixture::new("issue-1850-racy-base");
    let repo = fixture.repo();
    issue_1850_racy_same_size_tracked_edit(&repo);

    let base = base_commit(&repo).unwrap();

    assert_eq!(
        git(&repo, &["show", &format!("{}:tracked.txt", base.as_str())]),
        "alpha\nRACY\ngamma\n"
    );
}

#[test]
fn issue_1850_apply_leaves_racy_parent_edit_when_patch_touches_other_file() {
    let fixture = Fixture::new("issue-1850-racy-apply");
    let repo = fixture.repo();
    let child = fixture.child();
    issue_1850_racy_same_size_tracked_edit(&repo);
    let base = base_commit(&repo).unwrap();
    create(&repo, &child, "ajax/child-racy", base.as_str()).unwrap();
    fs::write(child.join("keep.txt"), "keep\nchild\n").unwrap();
    let patch = diff(&child, base.as_str()).unwrap();

    let outcome = apply(&repo, &patch).unwrap();

    assert_eq!(
        outcome,
        ApplyOutcome::Applied {
            files: vec!["keep.txt".to_string()]
        }
    );
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "alpha\nRACY\ngamma\n"
    );
    assert_eq!(
        fs::read_to_string(repo.join("keep.txt")).unwrap(),
        "keep\nchild\n"
    );
}

#[test]
fn issue_1850_base_commit_succeeds_while_parent_index_lock_held() {
    let fixture = Fixture::new("issue-1850-lock");
    let repo = fixture.repo();
    let index_path = parent_index_path(&repo);
    let lock_path = index_path.with_file_name("index.lock");
    let index_before = fs::read(&index_path).unwrap();

    fs::write(repo.join("tracked.txt"), "alpha\nLOCKED EDIT\ngamma\n").unwrap();
    fs::write(&lock_path, b"simulated concurrent git\n").unwrap();

    let base = base_commit(&repo).unwrap();

    assert_ne!(
        git(&repo, &["show", &format!("{}:tracked.txt", base.as_str())]),
        "alpha\nbeta\ngamma\n"
    );
    assert_eq!(
        git(&repo, &["show", &format!("{}:tracked.txt", base.as_str())]),
        "alpha\nLOCKED EDIT\ngamma\n"
    );
    assert_eq!(fs::read(&index_path).unwrap(), index_before);
    assert_eq!(fs::read(&lock_path).unwrap(), b"simulated concurrent git\n");
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "alpha\nLOCKED EDIT\ngamma\n"
    );

    fs::remove_file(&lock_path).unwrap();
    fs::write(repo.join("staged-new.txt"), "staged body\n").unwrap();
    git(&repo, &["add", "--", "staged-new.txt"]);
    let index_before = fs::read(&index_path).unwrap();
    fs::write(&lock_path, b"simulated concurrent git again\n").unwrap();

    let staged_base = base_commit(&repo).unwrap();

    assert_eq!(
        git(
            &repo,
            &["show", &format!("{}:staged-new.txt", staged_base.as_str())]
        ),
        "staged body\n"
    );
    assert_eq!(fs::read(&index_path).unwrap(), index_before);
    assert_eq!(
        fs::read(&lock_path).unwrap(),
        b"simulated concurrent git again\n"
    );
}

#[test]
fn concurrent_base_commit_and_create_for_dirty_parent_all_succeed() {
    use std::sync::{Arc, Barrier};
    use std::thread;

    let fixture = Fixture::new("issue-1850-concurrent");
    let repo = fixture.repo();
    fs::write(repo.join("tracked.txt"), "alpha\nSHARED\ngamma\n").unwrap();
    let repo = repo.clone();
    let root = fixture.root.clone();
    let barrier = Arc::new(Barrier::new(6));
    let mut handles = Vec::new();

    for index in 0..6u32 {
        let repo = repo.clone();
        let root = root.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            let child = root.join(format!("child-{index}"));
            let branch = format!("ajax/concurrent-{index}");
            let base = base_commit(&repo).unwrap();
            create(&repo, &child, &branch, base.as_str()).unwrap();
            child
        }));
    }

    for handle in handles {
        assert!(handle.join().unwrap().exists());
    }
}

#[test]
fn parent_worktree_is_derived_from_the_child_directory_name() {
    assert_eq!(
        parent_worktree(Path::new("/work/task__delegate-ab12")),
        Some(PathBuf::from("/work/task"))
    );
    assert_eq!(
        parent_worktree(Path::new("/work/my-task-name__delegate-ab12")),
        Some(PathBuf::from("/work/my-task-name"))
    );
    assert_eq!(parent_worktree(Path::new("/work/task")), None);
    assert_eq!(parent_worktree(Path::new("/work/task__delegate-")), None);
    assert_eq!(parent_worktree(Path::new("/work/__delegate-ab12")), None);
}

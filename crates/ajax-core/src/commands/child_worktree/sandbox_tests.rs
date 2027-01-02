use super::place::{set_test_home_override, set_test_sbx_override};
use super::{
    apply, base_commit, create, diff, diff_result, remove, revert, save_result, save_shared_result,
    seeded_base_commit, shared_changed_files, ApplyOutcome, BRANCH_PREFIX, DIR_SUFFIX,
};
use crate::adapters::clear_ambient_git_env;
use crate::adapters::sbx::task::{self, SbxTask};
use crate::config::SandboxConfig;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static CASE: AtomicU64 = AtomicU64::new(0);

fn scratch_root(name: &str) -> PathBuf {
    let id = CASE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ajax-child-worktree-sandbox-{name}-{id}-{}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn git_ceiling_dir(scratch: &Path) -> PathBuf {
    scratch
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| scratch.to_path_buf())
}

struct Layout {
    root: PathBuf,
    home: PathBuf,
    parent: PathBuf,
    log: PathBuf,
    fake_sbx: PathBuf,
}

impl Layout {
    fn new(name: &str) -> Self {
        let root = scratch_root(name);
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let home = root.join("home");
        let parent = root.join("parent-wt");
        let log = root.join("sbx.log");
        let fake_sbx = root.join("bin").join("sbx");
        fs::create_dir_all(fake_sbx.parent().unwrap()).unwrap();
        write_fake_sbx(&fake_sbx, &log, &root);
        fs::create_dir_all(&home).unwrap();
        Self {
            root,
            home,
            parent,
            log,
            fake_sbx,
        }
    }

    fn child(&self, run_id: &str) -> PathBuf {
        let base = self.parent.file_name().unwrap().to_string_lossy();
        self.parent
            .with_file_name(format!("{base}{DIR_SUFFIX}{run_id}"))
    }

    fn enable_sandbox(&self) {
        task::save(&self.home, &self.parent, &sample_task()).unwrap();
        set_test_home_override(Some(self.home.clone()));
        set_test_sbx_override(Some(self.fake_sbx.clone()));
    }

    fn clear_overrides(&self) {
        set_test_home_override(None);
        set_test_sbx_override(None);
    }

    fn init_repo(&self) -> PathBuf {
        fs::create_dir_all(&self.parent).unwrap();
        plain_git(&self.parent, &self.root, &["init", "-q"]);
        plain_git(
            &self.parent,
            &self.root,
            &["config", "user.email", "child@example.invalid"],
        );
        plain_git(&self.parent, &self.root, &["config", "user.name", "child"]);
        plain_git(
            &self.parent,
            &self.root,
            &["config", "commit.gpgsign", "false"],
        );
        fs::write(self.parent.join("tracked.txt"), "one\ntwo\nthree\n").unwrap();
        plain_git(&self.parent, &self.root, &["add", "--all"]);
        plain_git(&self.parent, &self.root, &["commit", "-q", "-m", "init"]);
        self.parent.clone()
    }

    fn ref_exists(&self, repo: &Path, reference: &str) -> bool {
        git_ref_exists(repo, reference, &self.root)
    }

    fn log_lines(&self) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(ToString::to_string)
            .collect()
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        self.clear_overrides();
        let _ = fs::set_permissions(&self.root, fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn sample_task() -> SbxTask {
    SbxTask {
        sandbox: "ajax-parent-sbx".to_string(),
        main_checkout: PathBuf::from("/main"),
        branch: "ajax/parent".to_string(),
        resources: SandboxConfig {
            cpus: 2,
            memory: "4g".to_string(),
            browse_hosts: Vec::new(),
        },
        setup: None,
    }
}

fn write_fake_sbx(path: &Path, log: &Path, scratch: &Path) {
    write_fake_sbx_with_hook(path, log, scratch, "", "");
}

fn write_fake_sbx_with_hook(
    path: &Path,
    log: &Path,
    scratch: &Path,
    before_exec: &str,
    after_git: &str,
) {
    let log = log.display();
    let scratch_dir = scratch.display();
    let ceiling = git_ceiling_dir(scratch);
    let ceiling_dir = ceiling.display();
    let after_git_block = if after_git.is_empty() {
        String::new()
    } else {
        format!("  if [ $rc -eq 0 ]; then\n{after_git}\n  fi\n")
    };
    let body = format!(
        r#"#!/bin/sh
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_PREFIX
log="{log}"
scratch="{scratch_dir}"
ceiling="{ceiling_dir}"
printf '%s\n' "$*" >> "$log"
export GIT_CEILING_DIRECTORIES="$ceiling"
[ "$1" = --no-input ] && shift
[ "$1" = exec ] && shift
[ "$1" = -i ] && shift
wd=""
while [ $# -gt 0 ]; do
  case "$1" in
    -t) shift ;;
    -w) wd="$2"; shift 2 ;;
    -e) export "$2"; shift 2 ;;
    --env-file) shift 2 ;;
    *) break ;;
  esac
done
[ $# -gt 0 ] && shift
if [ -z "$wd" ]; then
  if [ "$1" = sh ] && [ "$2" = -c ]; then
    case "$3" in
      *AJAX_SBX_RUN=*)
        exit 0
        ;;
    esac
  fi
  if [ "$1" = git ] || [ "$1" = sh ]; then
    echo "fake sbx refused: missing -w" >&2
    exit 97
  fi
fi
if [ -n "$wd" ]; then
  case "$wd" in
    "$scratch"|"$scratch"/*) ;;
    *)
      echo "fake sbx refused: -w outside scratch" >&2
      exit 97
      ;;
  esac
  cd "$wd" || exit 1
fi
{before_exec}
if [ "$1" = git ]; then
  "$@"
  rc=$?
{after_git_block}
  exit $rc
fi
exec "$@"
"#
    );
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn write_fake_sbx_fail_worktree_remove(path: &Path, log: &Path, scratch: &Path) {
    write_fake_sbx_with_hook(
        path,
        log,
        scratch,
        r#"if [ "$1" = sh ]; then
  for arg in "$@"; do
    case "$arg" in
      *worktree\ remove*)
        echo simulated worktree remove failure >&2
        exit 1
        ;;
    esac
  done
fi
"#,
        "",
    );
}

fn write_fake_sbx_chmod_scratch_after_worktree_add(path: &Path, log: &Path, scratch: &Path) {
    write_fake_sbx_with_hook(
        path,
        log,
        scratch,
        "",
        r#"    case " $* " in
      *" worktree add "*)
        for arg in "$@"; do
          case "$arg" in
            *__delegate-*)
              rm -rf "$arg" 2>/dev/null || true
              ;;
          esac
        done
        chmod 555 "$scratch" 2>/dev/null || true
        ;;
    esac
"#,
    );
}

fn git_ref_exists(repo: &Path, reference: &str, scratch: &Path) -> bool {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo);
    clear_ambient_git_env(&mut command);
    command
        .env("GIT_CEILING_DIRECTORIES", git_ceiling_dir(scratch))
        .args([
            "-c",
            "user.email=child@example.invalid",
            "-c",
            "user.name=child",
        ])
        .args(["show-ref", "--verify", reference]);
    command
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn plain_git(dir: &Path, scratch: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir);
    clear_ambient_git_env(&mut command);
    command.env("GIT_CEILING_DIRECTORIES", git_ceiling_dir(scratch));
    let output = command
        .args([
            "-c",
            "user.email=child@example.invalid",
            "-c",
            "user.name=child",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn run_fake_sbx(command: &mut Command) -> std::process::Output {
    clear_ambient_git_env(command);
    command.output().unwrap()
}

struct FlowOutcome {
    patch: Vec<u8>,
    apply: ApplyOutcome,
    result_patch: Vec<u8>,
}

fn run_flow(parent: &Path, child: &Path, run_id: &str, dirty_parent: bool) -> FlowOutcome {
    if dirty_parent {
        fs::write(parent.join("tracked.txt"), "one\nDIRTY\nthree\n").unwrap();
    }
    let base = base_commit(parent).unwrap();
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    create(parent, child, &branch, base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "one\nDIRTY\nchild\n").unwrap();
    let patch = diff(child, base.as_str()).unwrap();
    save_result(child, base.as_str(), run_id).unwrap();
    let result_patch = diff_result(parent, base.as_str(), run_id).unwrap();
    let apply = apply(parent, &patch).unwrap();
    FlowOutcome {
        patch,
        apply,
        result_patch,
    }
}

fn assert_scratch_gone() {
    let marker = format!("-{}-", std::process::id());
    for entry in fs::read_dir("/tmp").into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("ajax-child-worktree") && name.contains(&marker) {
            panic!("scratch file left behind: {name}");
        }
    }
}

#[test]
fn sandbox_flow_matches_host_with_dirty_parent() {
    let host_layout = Layout::new("host");
    let host_parent = host_layout.init_repo();
    let host_child = host_layout.child("run-a");
    let host_out = run_flow(&host_parent, &host_child, "run-a", true);
    remove(&host_child).unwrap();

    let sbx_layout = Layout::new("sandbox");
    sbx_layout.enable_sandbox();
    let sbx_parent = sbx_layout.init_repo();
    let sbx_child = sbx_layout.child("run-a");
    let sbx_out = run_flow(&sbx_parent, &sbx_child, "run-a", true);

    assert_eq!(host_out.patch, sbx_out.patch);
    assert_eq!(host_out.result_patch, sbx_out.result_patch);
    assert_eq!(host_out.apply, sbx_out.apply);

    let lines = sbx_layout.log_lines();
    assert!(
        lines.iter().any(|line| line.contains("worktree add")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("commit-tree")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains(" apply ")),
        "{lines:?}"
    );
    for marker in ["read-tree", "write-tree", "update-ref", "diff"] {
        assert!(
            lines.iter().any(|line| line.contains(marker)),
            "missing {marker} in {lines:?}"
        );
    }
    assert!(sbx_child.exists());
    remove(&sbx_child).unwrap();
    assert!(!sbx_child.exists());
    assert_scratch_gone();
}

#[test]
fn create_makes_host_folder_remove_clears_it() {
    let layout = Layout::new("host-folder");
    layout.enable_sandbox();
    let parent = layout.init_repo();
    let child = layout.child("hf1");
    let base = base_commit(&parent).unwrap();
    create(
        &parent,
        &child,
        &format!("{BRANCH_PREFIX}hf1"),
        base.as_str(),
    )
    .unwrap();
    assert!(child.is_dir());
    remove(&child).unwrap();
    assert!(!child.exists());
}

#[test]
fn damaged_record_errors_without_creating_child() {
    let layout = Layout::new("damaged");
    fs::create_dir_all(layout.home.join(".config/ajax/sbx")).unwrap();
    let record = layout
        .home
        .join(".config/ajax/sbx")
        .join(crate::adapters::docker_sandbox::task_key(&layout.parent));
    fs::write(&record, "{not json").unwrap();
    set_test_home_override(Some(layout.home.clone()));
    set_test_sbx_override(Some(layout.fake_sbx.clone()));
    let parent = layout.init_repo();
    let child = layout.child("bad");
    let base = base_commit(&parent);
    assert!(base.is_err());
    let err = create(&parent, &child, &format!("{BRANCH_PREFIX}bad"), "HEAD");
    assert!(err.is_err());
    assert!(!child.exists());
    layout.clear_overrides();
}

#[test]
fn remove_surfaces_worktree_remove_failure_and_keeps_host_folder() {
    let layout = Layout::new("fail-remove");
    write_fake_sbx_fail_worktree_remove(&layout.fake_sbx, &layout.log, &layout.root);
    layout.enable_sandbox();
    let parent = layout.init_repo();
    let child = layout.child("frem");
    let branch = format!("{BRANCH_PREFIX}frem");
    let base = base_commit(&parent).unwrap();
    create(&parent, &child, &branch, base.as_str()).unwrap();
    assert!(child.is_dir());

    let error = remove(&child).unwrap_err();
    let report = error.to_string();
    assert!(
        report.contains("simulated worktree remove failure"),
        "{report}"
    );
    assert!(child.is_dir());
}

#[test]
fn remove_deletes_delegate_branch_in_repository() {
    let layout = Layout::new("branch-gone");
    layout.enable_sandbox();
    let parent = layout.init_repo();
    let run_id = "brgone";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&parent).unwrap();
    create(&parent, &child, &branch, base.as_str()).unwrap();
    assert!(layout.ref_exists(&parent, &format!("refs/heads/{branch}")));
    remove(&child).unwrap();
    assert!(!child.exists());
    assert!(!layout.ref_exists(&parent, &format!("refs/heads/{branch}")));
}

#[test]
fn remove_after_pruned_missing_worktree_deletes_branch() {
    let layout = Layout::new("prune-gone");
    layout.enable_sandbox();
    let parent = layout.init_repo();
    let run_id = "prgone";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&parent).unwrap();
    create(&parent, &child, &branch, base.as_str()).unwrap();
    fs::remove_dir_all(&child).unwrap();
    plain_git(&parent, &layout.root, &["worktree", "prune"]);
    fs::create_dir(&child).unwrap();
    assert!(layout.ref_exists(&parent, &format!("refs/heads/{branch}")));
    remove(&child).unwrap();
    assert!(!child.exists());
    assert!(!layout.ref_exists(&parent, &format!("refs/heads/{branch}")));
}

#[test]
fn remove_host_folder_when_sandbox_worktree_already_gone() {
    let layout = Layout::new("orphan-host");
    layout.enable_sandbox();
    let parent = layout.init_repo();
    let child = layout.child("orph");
    let base = base_commit(&parent).unwrap();
    create(
        &parent,
        &child,
        &format!("{BRANCH_PREFIX}orph"),
        base.as_str(),
    )
    .unwrap();
    remove(&child).unwrap();
    fs::create_dir(&child).unwrap();
    remove(&child).unwrap();
    assert!(!child.exists());
}

fn worktree_lists_child(layout: &Layout, parent: &Path, child: &Path) -> bool {
    let listing = plain_git(parent, &layout.root, &["worktree", "list", "--porcelain"]);
    let child = child.display().to_string();
    listing
        .lines()
        .any(|line| line == format!("worktree {child}"))
}

#[test]
fn fake_sbx_refuses_git_without_workdir() {
    let layout = Layout::new("refuse-no-wd");
    let mut command = Command::new(&layout.fake_sbx);
    command.args([
        "--no-input",
        "exec",
        "-i",
        "ajax-parent-sbx",
        "git",
        "version",
    ]);
    let output = run_fake_sbx(&mut command);
    assert_eq!(output.status.code(), Some(97));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("missing -w"), "{stderr}");
}

#[test]
fn fake_sbx_refuses_workdir_outside_scratch() {
    let layout = Layout::new("refuse-outside");
    let outside = std::env::temp_dir().join(format!(
        "ajax-child-worktree-outside-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&outside);
    fs::create_dir_all(&outside).unwrap();
    let outside = outside.canonicalize().unwrap();
    let mut command = Command::new(&layout.fake_sbx);
    command.args([
        "--no-input",
        "exec",
        "-i",
        "-w",
        outside.to_str().unwrap(),
        "ajax-parent-sbx",
        "git",
        "version",
    ]);
    let output = run_fake_sbx(&mut command);
    let _ = fs::remove_dir_all(&outside);
    assert_eq!(output.status.code(), Some(97));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("outside scratch"), "{stderr}");
}

#[test]
fn create_rolls_back_repo_when_host_child_folder_cannot_be_created() {
    let layout = Layout::new("rollback-create");
    write_fake_sbx_chmod_scratch_after_worktree_add(&layout.fake_sbx, &layout.log, &layout.root);
    layout.enable_sandbox();
    let parent = layout.init_repo();
    let run_id = "rbcreate";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&parent).unwrap();
    let error = create(&parent, &child, &branch, base.as_str());
    assert!(error.is_err(), "expected create_dir failure");
    assert!(!layout.ref_exists(&parent, &format!("refs/heads/{branch}")));
    assert!(!worktree_lists_child(&layout, &parent, &child));
}

#[test]
fn fake_sbx_git_ignores_ambient_git_dir() {
    let layout = Layout::new("ambient-git-dir");
    layout.enable_sandbox();
    let parent = layout.init_repo();
    let decoy = layout.root.join("decoy-repo");
    fs::create_dir_all(&decoy).unwrap();
    plain_git(&decoy, &layout.root, &["init", "-q"]);
    plain_git(
        &decoy,
        &layout.root,
        &["config", "user.email", "decoy@example.invalid"],
    );
    plain_git(&decoy, &layout.root, &["config", "user.name", "decoy"]);
    fs::write(decoy.join("marker.txt"), "decoy\n").unwrap();
    plain_git(&decoy, &layout.root, &["add", "marker.txt"]);
    plain_git(&decoy, &layout.root, &["commit", "-q", "-m", "decoy"]);

    let mut command = Command::new(&layout.fake_sbx);
    command.env("GIT_DIR", decoy.join(".git")).args([
        "--no-input",
        "exec",
        "-i",
        "-w",
        parent.to_str().unwrap(),
        "ajax-parent-sbx",
        "git",
        "update-ref",
        "refs/heads/probe",
        "HEAD",
    ]);
    let output = run_fake_sbx(&mut command);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(layout.ref_exists(&parent, "refs/heads/probe"));
    assert!(!layout.ref_exists(&decoy, "refs/heads/probe"));
}

#[test]
fn sandbox_seeded_base_commit_includes_untracked_and_skips_secret_and_symlink() {
    let layout = Layout::new("seeded");
    layout.enable_sandbox();
    let parent = layout.init_repo();
    fs::write(parent.join("untracked.txt"), "untracked\n").unwrap();
    fs::write(parent.join(".env"), "SECRET=1\n").unwrap();
    std::os::unix::fs::symlink("untracked.txt", parent.join("link.txt")).unwrap();
    let seeded = seeded_base_commit(&parent).unwrap();
    assert!(seeded.skipped.contains(&".env".to_string()));
    assert!(seeded.skipped.contains(&"link.txt".to_string()));
    assert_eq!(
        plain_git(
            &parent,
            &layout.root,
            &["show", &format!("{}:untracked.txt", seeded.commit)]
        ),
        "untracked\n"
    );
}

#[test]
fn sandbox_shared_changed_files_and_save_shared_result() {
    let layout = Layout::new("shared");
    layout.enable_sandbox();
    let parent = layout.init_repo();
    let run_id = "run-shared";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&parent).unwrap();
    create(&parent, &child, &branch, base.as_str()).unwrap();
    fs::write(child.join("tracked.txt"), "one\nshared\nthree\n").unwrap();
    fs::write(child.join("new.txt"), "new\n").unwrap();
    let changed = shared_changed_files(&child, base.as_str(), &[]).unwrap();
    assert!(changed.contains(&"tracked.txt".to_string()));
    assert!(changed.contains(&"new.txt".to_string()));
    save_shared_result(&child, base.as_str(), &[], run_id).unwrap();
    assert!(layout.ref_exists(&parent, &format!("refs/ajax/delegate/{run_id}")));
    let patch = diff_result(&parent, base.as_str(), run_id).unwrap();
    assert!(String::from_utf8_lossy(&patch).contains("shared"));
    remove(&child).unwrap();
}

#[test]
fn sandbox_apply_patch_touching_untracked_file() {
    let layout = Layout::new("apply-untracked");
    layout.enable_sandbox();
    let parent = layout.init_repo();
    fs::write(parent.join("notes.txt"), "one\n").unwrap();
    let seeded = seeded_base_commit(&parent).unwrap();
    let run_id = "run-notes";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    create(&parent, &child, &branch, seeded.commit.as_str()).unwrap();
    fs::write(child.join("notes.txt"), "two\n").unwrap();
    let patch = diff(&child, seeded.commit.as_str()).unwrap();
    let outcome = apply(&parent, &patch).unwrap();
    assert!(matches!(outcome, ApplyOutcome::Applied { .. }));
    assert_eq!(
        fs::read_to_string(parent.join("notes.txt")).unwrap(),
        "two\n"
    );
    remove(&child).unwrap();
}

#[test]
fn sandbox_revert_undoes_change() {
    let layout = Layout::new("revert");
    layout.enable_sandbox();
    let parent = layout.init_repo();
    let base = base_commit(&parent).unwrap();
    fs::write(parent.join("tracked.txt"), "one\nchanged\nthree\n").unwrap();
    let patch = diff(&parent, base.as_str()).unwrap();
    assert!(revert(&parent, &patch).unwrap());
    assert_eq!(
        fs::read_to_string(parent.join("tracked.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );
    assert!(!revert(&parent, &patch).unwrap());
}

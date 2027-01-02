use super::place::{set_test_home_override, set_test_sbx_override};
use super::{
    base_commit, create_separate, diff_result, has_result, remove, save_result, BRANCH_PREFIX,
    DIR_SUFFIX,
};
use crate::adapters::clear_ambient_git_env;
use crate::adapters::docker_sandbox::task_key;
use crate::adapters::sbx::task::{self, SbxTask};
use crate::adapters::sbx::{rm_argv, sandbox_name};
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
        "ajax-child-worktree-separate-{name}-{id}-{}",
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
    main_checkout: PathBuf,
    parent: PathBuf,
    log: PathBuf,
    fake_sbx: PathBuf,
    sandbox_state: PathBuf,
}

impl Layout {
    fn new(name: &str) -> Self {
        let root = scratch_root(name);
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let home = root.join("home");
        let main_checkout = root.join("main-checkout");
        let parent = root.join("parent-wt");
        let log = root.join("sbx.log");
        let sandbox_state = root.join("sandboxes.txt");
        let fake_sbx = root.join("bin").join("sbx");
        fs::create_dir_all(fake_sbx.parent().unwrap()).unwrap();
        write_fake_sbx(&fake_sbx, &log, &root, &sandbox_state, "", "");
        fs::create_dir_all(&home).unwrap();
        Self {
            root,
            home,
            main_checkout,
            parent,
            log,
            fake_sbx,
            sandbox_state,
        }
    }

    fn child(&self, run_id: &str) -> PathBuf {
        let base = self.parent.file_name().unwrap().to_string_lossy();
        self.parent
            .with_file_name(format!("{base}{DIR_SUFFIX}{run_id}"))
    }

    fn parent_sandbox_name(&self) -> &'static str {
        "ajax-parent-sbx"
    }

    fn enable_overrides(&self) {
        set_test_home_override(Some(self.home.clone()));
        set_test_sbx_override(Some(self.fake_sbx.clone()));
    }

    fn clear_overrides(&self) {
        set_test_home_override(None);
        set_test_sbx_override(None);
    }

    fn parent_task(&self) -> SbxTask {
        SbxTask {
            sandbox: self.parent_sandbox_name().to_string(),
            main_checkout: self.main_checkout.clone(),
            branch: "ajax/parent".to_string(),
            resources: SandboxConfig::default(),
            setup: None,
        }
    }

    fn init_repos(&self, with_sandbox_remote: bool) {
        fs::create_dir_all(&self.parent).unwrap();
        plain_git(&self.parent, &self.root, &["init", "-q"]);
        git_config(&self.parent, &self.root);
        fs::write(self.parent.join("tracked.txt"), "one\ntwo\nthree\n").unwrap();
        plain_git(&self.parent, &self.root, &["add", "--all"]);
        plain_git(&self.parent, &self.root, &["commit", "-q", "-m", "init"]);

        fs::create_dir_all(&self.main_checkout).unwrap();
        plain_git(&self.main_checkout, &self.root, &["init", "-q"]);
        git_config(&self.main_checkout, &self.root);
        fs::write(self.main_checkout.join("tracked.txt"), "one\ntwo\nthree\n").unwrap();
        plain_git(&self.main_checkout, &self.root, &["add", "--all"]);
        plain_git(
            &self.main_checkout,
            &self.root,
            &["commit", "-q", "-m", "init"],
        );

        if with_sandbox_remote {
            let remote = format!("sandbox-{}", self.parent_sandbox_name());
            plain_git(
                &self.main_checkout,
                &self.root,
                &["remote", "add", &remote, &self.parent.display().to_string()],
            );
        }

        fs::write(
            &self.sandbox_state,
            format!("{}\n", self.parent_sandbox_name()),
        )
        .unwrap();
        task::save(&self.home, &self.parent, &self.parent_task()).unwrap();
        self.enable_overrides();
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

    fn sbx_git(&self, workdir: &Path, sandbox: &str, args: &[&str]) {
        let mut argv = vec![
            "--no-input",
            "exec",
            "-i",
            "-w",
            workdir.to_str().unwrap(),
            sandbox,
            "git",
        ];
        argv.extend(args);
        let mut command = Command::new(&self.fake_sbx);
        command.args(argv);
        clear_ambient_git_env(&mut command);
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "sbx git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        self.clear_overrides();
        let _ = fs::set_permissions(&self.root, fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git_config(repo: &Path, scratch: &Path) {
    plain_git(
        repo,
        scratch,
        &["config", "user.email", "child@example.invalid"],
    );
    plain_git(repo, scratch, &["config", "user.name", "child"]);
    plain_git(repo, scratch, &["config", "commit.gpgsign", "false"]);
}

fn write_fake_sbx(
    path: &Path,
    log: &Path,
    scratch: &Path,
    sandbox_state: &Path,
    before_exec: &str,
    after_git: &str,
) {
    let log = log.display();
    let scratch_dir = scratch.display();
    let ceiling = git_ceiling_dir(scratch);
    let ceiling_dir = ceiling.display();
    let state = sandbox_state.display();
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
state="{state}"
printf '%s\n' "$*" >> "$log"
export GIT_CEILING_DIRECTORIES="$ceiling"
if [ "$1" = --no-input ] && [ "$2" = rm ]; then
  shift 2
  name=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --force) shift; name="$1"; shift ;;
      *) shift ;;
    esac
  done
  if [ -f "$state.fail_rm" ]; then
    exit 1
  fi
  tmp=$(mktemp)
  grep -vx "$name" "$state" >"$tmp" 2>/dev/null || true
  mv "$tmp" "$state"
  exit 0
fi
if [ "$1" = --no-input ] && [ "$2" = ls ]; then
  if [ -f "$state.ls_fail" ]; then
    exit 1
  fi
  printf '['
  first=1
  if [ -f "$state" ]; then
    while IFS= read -r line; do
      [ -z "$line" ] && continue
      [ "$first" -eq 0 ] && printf ','
      first=0
      printf '{{"name":"%s"}}' "$line"
    done <"$state"
  fi
  printf ']\n'
  exit 0
fi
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
      *mktemp*|*fetch\ -q*)
        if [ -f "$state.bundle_fail" ]; then
          exit 1
        fi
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
if [ "$1" = sh ]; then
  if [ "$2" = -c ] && [ -f "$state.bundle_fail" ]; then
  case "$3" in
    *mktemp*|*fetch\ -q*) exit 1 ;;
  esac
  fi
  "$@"
  exit $?
fi
exec "$@"
"#
    );
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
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

fn rev_parse(repo: &Path, scratch: &Path, reference: &str) -> String {
    plain_git(repo, scratch, &["rev-parse", reference])
        .trim()
        .to_string()
}

#[test]
fn create_separate_with_dirty_parent() {
    let layout = Layout::new("create-dirty");
    layout.init_repos(true);
    fs::write(layout.parent.join("tracked.txt"), "one\nDIRTY\nthree\n").unwrap();
    let run_id = "sep1";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&layout.parent).unwrap();
    create_separate(&layout.parent, &child, &branch, base.as_str()).unwrap();

    let base_sha = base.as_str();
    let host_branch_sha = rev_parse(
        &layout.main_checkout,
        &layout.root,
        &format!("refs/heads/{branch}"),
    );
    assert_eq!(host_branch_sha, base_sha);
    let stored = task::load(&layout.home, &child).unwrap().unwrap();
    assert_eq!(stored.sandbox, sandbox_name(&task_key(&child)));
    assert_eq!(stored.main_checkout, layout.main_checkout);
    assert_eq!(stored.branch, branch);
    assert_eq!(stored.resources, SandboxConfig::default());
    assert_eq!(stored.setup, None);
    assert!(child.is_dir());
    assert_eq!(fs::read_dir(&child).unwrap().count(), 0);
    assert!(!layout.ref_exists(&layout.parent, &format!("refs/heads/{branch}")));
}

#[test]
fn create_separate_unrecorded_parent_errors() {
    let layout = Layout::new("no-parent-record");
    layout.enable_overrides();
    layout.init_repos(true);
    task::remove(&layout.home, &layout.parent).unwrap();
    let child = layout.child("nope");
    let err = create_separate(
        &layout.parent,
        &child,
        &format!("{BRANCH_PREFIX}nope"),
        "HEAD",
    )
    .unwrap_err();
    assert!(err
        .to_string()
        .contains("a separate sandbox needs a task that runs in a Docker Sandbox"));
    assert!(!child.exists());
    assert!(task::load(&layout.home, &child).unwrap().is_none());
}

#[test]
fn create_separate_wrong_branch_prefix_errors() {
    let layout = Layout::new("bad-prefix");
    layout.init_repos(true);
    let child = layout.child("bad");
    let err = create_separate(&layout.parent, &child, "feature/bad", "HEAD").unwrap_err();
    assert!(err.to_string().contains("delegate branch"));
    assert!(!child.exists());
}

#[test]
fn create_separate_failed_fetch_undoes() {
    let layout = Layout::new("fetch-fail");
    layout.init_repos(false);
    let run_id = "ff";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&layout.parent).unwrap();
    assert!(create_separate(&layout.parent, &child, &branch, base.as_str()).is_err());
    assert!(!child.exists());
    assert!(task::load(&layout.home, &child).unwrap().is_none());
    assert!(!layout.ref_exists(&layout.main_checkout, &format!("refs/heads/{branch}")));
    assert!(!layout.ref_exists(&layout.parent, &format!("refs/heads/{branch}")));
}

#[test]
fn separate_round_trip_save_result() {
    let layout = Layout::new("round-trip");
    layout.init_repos(true);
    let run_id = "rtrip";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&layout.parent).unwrap();
    create_separate(&layout.parent, &child, &branch, base.as_str()).unwrap();

    let child_sandbox = sandbox_name(&task_key(&child));
    fs::write(child.join(".gitkeep"), "").unwrap();
    layout.sbx_git(&child, &child_sandbox, &["init", "-q"]);
    layout.sbx_git(
        &child,
        &child_sandbox,
        &[
            "remote",
            "add",
            "origin",
            layout.main_checkout.to_str().unwrap(),
        ],
    );
    layout.sbx_git(
        &child,
        &child_sandbox,
        &["fetch", "origin", branch.as_str()],
    );
    layout.sbx_git(&child, &child_sandbox, &["checkout", branch.as_str()]);
    layout.sbx_git(
        &child,
        &child_sandbox,
        &["config", "user.email", "child@example.invalid"],
    );
    layout.sbx_git(&child, &child_sandbox, &["config", "user.name", "child"]);
    fs::write(child.join("tracked.txt"), "one\nDIRTY\nchild\n").unwrap();
    layout.sbx_git(&child, &child_sandbox, &["add", "tracked.txt"]);
    layout.sbx_git(&child, &child_sandbox, &["commit", "-q", "-m", "child"]);
    fs::write(child.join("untracked.txt"), "extra\n").unwrap();

    save_result(&child, base.as_str(), run_id).unwrap();
    assert!(has_result(&layout.parent, run_id).unwrap());
    let patch = diff_result(&layout.parent, base.as_str(), run_id).unwrap();
    let text = String::from_utf8_lossy(&patch);
    assert!(text.contains("DIRTY"));
    assert!(text.contains("child"));
    assert!(text.contains("untracked.txt"));
}

#[test]
fn separate_save_result_bundle_import_failure() {
    let layout = Layout::new("bundle-fail");
    fs::write(layout.root.join("sandboxes.txt.bundle_fail"), b"").unwrap();
    write_fake_sbx(
        &layout.fake_sbx,
        &layout.log,
        &layout.root,
        &layout.sandbox_state,
        "",
        "",
    );
    layout.init_repos(true);
    let run_id = "bfail";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&layout.parent).unwrap();
    create_separate(&layout.parent, &child, &branch, base.as_str()).unwrap();

    let child_sandbox = sandbox_name(&task_key(&child));
    layout.sbx_git(&child, &child_sandbox, &["init", "-q"]);
    layout.sbx_git(
        &child,
        &child_sandbox,
        &[
            "remote",
            "add",
            "origin",
            layout.main_checkout.to_str().unwrap(),
        ],
    );
    layout.sbx_git(
        &child,
        &child_sandbox,
        &["fetch", "origin", branch.as_str()],
    );
    layout.sbx_git(&child, &child_sandbox, &["checkout", branch.as_str()]);
    git_config(&child, &layout.root);
    fs::write(child.join("tracked.txt"), "x\n").unwrap();
    layout.sbx_git(&child, &child_sandbox, &["add", "tracked.txt"]);
    layout.sbx_git(&child, &child_sandbox, &["commit", "-q", "-m", "c"]);

    assert!(save_result(&child, base.as_str(), run_id).is_err());
    assert!(!has_result(&layout.parent, run_id).unwrap());
    assert!(task::load(&layout.home, &child).unwrap().is_some());
}

#[test]
fn separate_remove_clears_host_branch_record_and_sandbox() {
    let layout = Layout::new("remove-ok");
    layout.init_repos(true);
    let run_id = "rmok";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&layout.parent).unwrap();
    create_separate(&layout.parent, &child, &branch, base.as_str()).unwrap();

    fs::write(layout.parent.join("parent-marker.txt"), "stay\n").unwrap();
    let parent_marker_before = fs::read_to_string(layout.parent.join("parent-marker.txt")).unwrap();

    remove(&child).unwrap();
    assert!(!child.exists());
    assert!(task::load(&layout.home, &child).unwrap().is_none());
    assert!(!layout.ref_exists(&layout.main_checkout, &format!("refs/heads/{branch}")));

    let expected_rm = rm_argv(sandbox_name(&task_key(&child)).as_str()).join(" ");
    assert!(
        layout
            .log_lines()
            .iter()
            .any(|line| line.contains(&expected_rm)),
        "{:?}",
        layout.log_lines()
    );
    assert!(!layout
        .log_lines()
        .iter()
        .any(|line| line.contains("worktree remove")));
    assert_eq!(
        fs::read_to_string(layout.parent.join("parent-marker.txt")).unwrap(),
        parent_marker_before
    );
}

#[test]
fn separate_remove_rm_failure_keeps_record() {
    let layout = Layout::new("rm-fail");
    layout.init_repos(true);
    fs::write(layout.root.join("sandboxes.txt.fail_rm"), b"").unwrap();
    let run_id = "rmfail";
    let child = layout.child(run_id);
    let branch = format!("{BRANCH_PREFIX}{run_id}");
    let base = base_commit(&layout.parent).unwrap();
    create_separate(&layout.parent, &child, &branch, base.as_str()).unwrap();
    let child_sandbox = sandbox_name(&task_key(&child));
    fs::write(
        &layout.sandbox_state,
        format!("{}\n{child_sandbox}\n", layout.parent_sandbox_name()),
    )
    .unwrap();

    assert!(remove(&child).is_err());
    assert!(task::load(&layout.home, &child).unwrap().is_some());
}

#[test]
fn fake_sbx_git_ignores_ambient_git_dir() {
    let layout = Layout::new("ambient-git-dir");
    layout.init_repos(true);
    let decoy = layout.root.join("decoy-repo");
    fs::create_dir_all(&decoy).unwrap();
    plain_git(&decoy, &layout.root, &["init", "-q"]);
    git_config(&decoy, &layout.root);
    fs::write(decoy.join("marker.txt"), "decoy\n").unwrap();
    plain_git(&decoy, &layout.root, &["add", "marker.txt"]);
    plain_git(&decoy, &layout.root, &["commit", "-q", "-m", "decoy"]);

    let mut command = Command::new(&layout.fake_sbx);
    command.env("GIT_DIR", decoy.join(".git")).args([
        "--no-input",
        "exec",
        "-i",
        "-w",
        layout.parent.to_str().unwrap(),
        layout.parent_sandbox_name(),
        "git",
        "update-ref",
        "refs/heads/probe",
        "HEAD",
    ]);
    clear_ambient_git_env(&mut command);
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(layout.ref_exists(&layout.parent, "refs/heads/probe"));
    assert!(!layout.ref_exists(&decoy, "refs/heads/probe"));
}

use std::path::Path;

use crate::adapters::docker_sandbox::task_key;

use super::{exec_argv, SandboxExec};

pub const RUN_ENV: &str = "AJAX_SBX_RUN";

const PREPARE_SCRIPT: &str = r#"set -eu
clone=$(pwd)
exec 9>/tmp/ajax-prepare.lock
flock 9
source="${AJAX_SOURCE:-/run/sandbox/source}"
clone_origin=$(git -C "$clone" config --get remote.origin.url 2>/dev/null || true)
clone_pushurl=$(git -C "$clone" config --get remote.origin.pushurl 2>/dev/null || true)
source_origin=$(git config --file "$source/.git/config" --get remote.origin.url 2>/dev/null || true)
to_https() {
  https_url=""
  case "$1" in
    git@github.com:*)
      rest=${1#git@github.com:}
      case "$rest" in
        */*) https_url="https://github.com/$rest" ;;
      esac
      ;;
    ssh://git@github.com/*)
      rest=${1#ssh://git@github.com/}
      case "$rest" in
        */*) https_url="https://github.com/$rest" ;;
      esac
      ;;
    https://*)
      rest=${1#https://}
      authority=${rest%%/*}
      case "$authority" in
        *@*) rest=${authority##*@}/${rest#*/} ;;
      esac
      https_url="https://$rest"
      ;;
  esac
}
origin_candidate=$clone_origin
if [ "$origin_candidate" = "$source" ]; then
  origin_candidate=$source_origin
fi
to_https "$origin_candidate"
case "$https_url" in
  https://*/*)
    if [ "$https_url" != "$clone_origin" ]; then
      git -C "$clone" remote set-url origin "$https_url"
    fi
    ;;
esac
if [ -n "$clone_pushurl" ]; then
  push_candidate=$clone_pushurl
  if [ "$push_candidate" = "$source" ]; then
    push_candidate=$(git config --file "$source/.git/config" --get remote.origin.pushurl 2>/dev/null || true)
    if [ -z "$push_candidate" ]; then
      push_candidate=$source_origin
    fi
  fi
  to_https "$push_candidate"
  case "$https_url" in
    https://*/*)
      if [ "$https_url" != "$clone_pushurl" ]; then
        git -C "$clone" remote set-url --push origin "$https_url"
      fi
      ;;
  esac
fi
if [ -e "$1/.git" ]; then
  :
else
git -C "$clone" symbolic-ref -d refs/remotes/origin/HEAD 2>/dev/null || true
git -C "$clone" fetch -q --no-tags --no-prune --upload-pack='git -c safe.directory=* upload-pack' "${AJAX_SOURCE:-/run/sandbox/source}" '+refs/remotes/origin/*:refs/remotes/origin/*' || true
source_head=$(git -c safe.directory='*' -C "$source" symbolic-ref -q refs/remotes/origin/HEAD || true)
if [ -n "$source_head" ]; then
  git -C "$clone" symbolic-ref refs/remotes/origin/HEAD "$source_head"
fi
if [ -e "$source/.git/info/exclude" ]; then
  common_dir=$(git -C "$clone" rev-parse --git-common-dir)
  case "$common_dir" in
    /*) ;;
    *) common_dir="$clone/$common_dir" ;;
  esac
  mkdir -p "$common_dir/info"
  cp "$source/.git/info/exclude" "$common_dir/info/exclude"
fi
if ! git -C "$clone" show-ref --verify --quiet "refs/heads/$2"; then
  git fetch -q --upload-pack='git -c safe.directory=* upload-pack' "${AJAX_SOURCE:-/run/sandbox/source}" "refs/heads/$2:refs/heads/$2"
fi
parent=$(dirname "$1")
if ! mkdir -p "$parent" || ! test -w "$parent"; then
  sudo mkdir -p "$parent"
  sudo chown "$(id -u):$(id -g)" "$parent"
fi
git -C "$clone" worktree prune
git -C "$clone" worktree add -q "$1" "$2"
fi
marker="$(git -C "$1" rev-parse --absolute-git-dir)/ajax-setup-done"
if [ -n "$3" ] && [ ! -e "$marker" ]; then
  cd "$1"
  if ! bash 9>&- -lc "$3" </dev/null >/tmp/ajax-setup.log 2>&1; then
    tail -n 12 /tmp/ajax-setup.log >&2
    exit 1
  fi
  : > "$marker"
fi
"#;

pub(crate) const KILL_SCRIPT: &str = r#"i=0
while [ "$i" -lt 20 ]; do
  i=$((i + 1))
  found=0
  for path in $(grep -lzxF -- "AJAX_SBX_RUN=$1" /proc/[0-9]*/environ 2>/dev/null || true); do
    pid=${path#/proc/}
    pid=${pid%%/*}
    case "$pid" in
      ''|*[!0-9]*) continue ;;
    esac
    found=1
    kill -KILL "$pid" 2>/dev/null || true
  done
  if [ "$found" -eq 0 ]; then
    exit 0
  fi
  sleep 0.1
done
exit 1
"#;

pub fn run_id(cwd: &Path, boot_id: &str, instance: &str) -> String {
    format!("{}/{}/{}", task_key(cwd), boot_id, instance)
}

pub fn prepare_argv(
    sandbox: &str,
    worktree: &Path,
    branch: &str,
    setup: Option<&str>,
) -> Vec<String> {
    let args = vec![
        "-c".to_string(),
        PREPARE_SCRIPT.to_string(),
        "sh".to_string(),
        worktree.display().to_string(),
        branch.to_string(),
        setup.unwrap_or("").to_string(),
    ];
    exec_argv(&SandboxExec {
        name: sandbox,
        tty: false,
        workdir: None,
        env: &[],
        env_file: None,
        program: "sh",
        args: &args,
    })
}

pub fn kill_argv(sandbox: &str, run: &str) -> Vec<String> {
    let args = vec![
        "-c".to_string(),
        KILL_SCRIPT.to_string(),
        "sh".to_string(),
        run.to_string(),
    ];
    exec_argv(&SandboxExec {
        name: sandbox,
        tty: false,
        workdir: None,
        env: &[],
        env_file: None,
        program: "sh",
        args: &args,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Output, Stdio};
    #[cfg(target_os = "linux")]
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-run-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("../.git"), "gitdir: /nonexistent/test-scratch\n").unwrap();
        dir
    }

    fn clear_git_env(cmd: &mut Command) {
        for (key, _) in env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(key);
            }
        }
    }

    fn git(dir: &Path, args: &[&str]) -> Output {
        let mut cmd = Command::new("git");
        cmd.arg("-c").arg("user.name=Test");
        cmd.arg("-c").arg("user.email=test@example.com");
        cmd.arg("-C").arg(dir);
        cmd.args(args);
        clear_git_env(&mut cmd);
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?} in {} failed: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn run_prepare(
        clone: &Path,
        worktree: &Path,
        branch: &str,
        source: &Path,
        setup: &str,
    ) -> Output {
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(PREPARE_SCRIPT)
            .arg("sh")
            .arg(worktree)
            .arg(branch)
            .arg(setup)
            .current_dir(clone)
            .env("AJAX_SOURCE", source);
        clear_git_env(&mut cmd);
        cmd.output().unwrap()
    }

    fn setup_marker(worktree: &Path) -> PathBuf {
        let git_dir = String::from_utf8(git(worktree, &["rev-parse", "--absolute-git-dir"]).stdout)
            .unwrap()
            .trim()
            .to_string();
        PathBuf::from(git_dir).join("ajax-setup-done")
    }

    #[test]
    fn prepare_argv_is_exact() {
        assert_eq!(
            prepare_argv("ajax-fix", Path::new("/work/ajax-fix"), "ajax/fix", None),
            vec![
                "--no-input",
                "exec",
                "-i",
                "ajax-fix",
                "sh",
                "-c",
                PREPARE_SCRIPT,
                "sh",
                "/work/ajax-fix",
                "ajax/fix",
                "",
            ]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn kill_argv_is_exact() {
        assert_eq!(
            kill_argv("ajax-fix", "run-1"),
            vec![
                "--no-input",
                "exec",
                "-i",
                "ajax-fix",
                "sh",
                "-c",
                KILL_SCRIPT,
                "sh",
                "run-1",
            ]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn prepare_script_creates_worktree_and_preserves_local_work() {
        let flock = Command::new("flock")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(flock, Ok(status) if status.success()) {
            return;
        }
        let root = scratch("prepare");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        fs::write(source.join("file.txt"), "hello\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "initial"]);
        git(&source, &["checkout", "-q", "-b", "ajax/x"]);
        fs::write(source.join("branch.txt"), "branch\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "branch work"]);
        git(&source, &["checkout", "-q", "-"]);
        let clone = root.join("clone");
        let mut clone_cmd = Command::new("git");
        clone_cmd.arg("clone").arg(&source).arg(&clone);
        clear_git_env(&mut clone_cmd);
        assert!(clone_cmd.status().unwrap().success());

        let worktree = root.join("task-worktree");
        let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
        assert!(
            output.status.success(),
            "prepare failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(worktree.join(".git").exists());
        assert_eq!(
            String::from_utf8_lossy(&git(&worktree, &["rev-parse", "--abbrev-ref", "HEAD"]).stdout)
                .trim(),
            "ajax/x"
        );

        fs::write(worktree.join("uncommitted.txt"), "keep me\n").unwrap();
        let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
        assert!(
            output.status.success(),
            "second prepare failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_to_string(worktree.join("uncommitted.txt")).unwrap(),
            "keep me\n"
        );

        fs::write(worktree.join("committed.txt"), "committed\n").unwrap();
        git(&worktree, &["add", "."]);
        git(&worktree, &["commit", "-q", "-m", "sandbox work"]);
        fs::remove_dir_all(&worktree).unwrap();

        let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
        assert!(
            output.status.success(),
            "prepare after delete failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(worktree.join("committed.txt").exists());

        let unknown = root.join("unknown-worktree");
        let output = run_prepare(&clone, &unknown, "ajax/nope", &source, "");
        assert!(!output.status.success());
        assert!(!unknown.exists());
    }

    #[test]
    fn prepare_setup_runs_once_and_retries_after_failure() {
        let flock = Command::new("flock")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(flock, Ok(status) if status.success()) {
            return;
        }
        let root = scratch("prepare-setup");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        fs::write(source.join("file.txt"), "hello\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "initial"]);
        git(&source, &["checkout", "-q", "-b", "ajax/setup"]);
        git(&source, &["checkout", "-q", "-"]);
        let clone = root.join("clone");
        let mut clone_cmd = Command::new("git");
        clone_cmd.arg("clone").arg(&source).arg(&clone);
        clear_git_env(&mut clone_cmd);
        assert!(clone_cmd.status().unwrap().success());

        let worktree = root.join("wt-setup");
        let setup = "echo setup-once >> setup.log";
        let output = run_prepare(&clone, &worktree, "ajax/setup", &source, setup);
        assert!(
            output.status.success(),
            "first prepare: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_to_string(worktree.join("setup.log")).unwrap(),
            "setup-once\n"
        );
        assert!(setup_marker(&worktree).is_file());

        let output = run_prepare(&clone, &worktree, "ajax/setup", &source, setup);
        assert!(output.status.success());
        assert_eq!(
            fs::read_to_string(worktree.join("setup.log")).unwrap(),
            "setup-once\n"
        );

        fs::remove_file(setup_marker(&worktree)).unwrap();
        let fail_setup = r#"if [ ! -e fail-once ]; then
  i=0
  while [ "$i" -lt 20 ]; do i=$((i + 1)); echo "log-line-$i"; done
  touch fail-once
  exit 1
fi
echo retried >> setup.log"#;
        let output = run_prepare(&clone, &worktree, "ajax/setup", &source, fail_setup);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("log-line-"), "{stderr}");
        assert!(!setup_marker(&worktree).exists());

        let output = run_prepare(&clone, &worktree, "ajax/setup", &source, fail_setup);
        assert!(output.status.success());
        assert!(setup_marker(&worktree).is_file());
        assert!(fs::read_to_string(worktree.join("setup.log"))
            .unwrap()
            .contains("retried"));
    }

    #[test]
    fn prepare_without_setup_leaves_no_marker() {
        let flock = Command::new("flock")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(flock, Ok(status) if status.success()) {
            return;
        }
        let root = scratch("prepare-no-setup");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        fs::write(source.join("a.txt"), "a\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "init"]);
        git(&source, &["checkout", "-q", "-b", "ajax/x"]);
        git(&source, &["checkout", "-q", "-"]);
        let clone = root.join("clone");
        let mut clone_cmd = Command::new("git");
        clone_cmd.arg("clone").arg(&source).arg(&clone);
        clear_git_env(&mut clone_cmd);
        assert!(clone_cmd.status().unwrap().success());
        let worktree = root.join("wt");
        let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
        assert!(output.status.success());
        assert!(!setup_marker(&worktree).exists());
    }

    #[test]
    fn prepare_existing_worktree_still_succeeds_with_setup() {
        let flock = Command::new("flock")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(flock, Ok(status) if status.success()) {
            return;
        }
        let root = scratch("prepare-existing");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        fs::write(source.join("a.txt"), "a\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "init"]);
        git(&source, &["checkout", "-q", "-b", "ajax/x"]);
        git(&source, &["checkout", "-q", "-"]);
        let clone = root.join("clone");
        let mut clone_cmd = Command::new("git");
        clone_cmd.arg("clone").arg(&source).arg(&clone);
        clear_git_env(&mut clone_cmd);
        assert!(clone_cmd.status().unwrap().success());
        let worktree = root.join("wt");
        assert!(run_prepare(&clone, &worktree, "ajax/x", &source, "")
            .status
            .success());
        fs::write(worktree.join("local.txt"), "keep\n").unwrap();
        let setup = "echo after-existing >> setup.log";
        let output = run_prepare(&clone, &worktree, "ajax/x", &source, setup);
        assert!(output.status.success());
        assert_eq!(
            fs::read_to_string(worktree.join("setup.log")).unwrap(),
            "after-existing\n"
        );
        assert_eq!(
            fs::read_to_string(worktree.join("local.txt")).unwrap(),
            "keep\n"
        );
    }

    #[test]
    fn prepare_rewrites_source_origin_to_https() {
        let flock = Command::new("flock")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(flock, Ok(status) if status.success()) {
            return;
        }
        let cases: [(Option<&str>, Option<&str>); 6] = [
            (
                Some("git@github.com:owner/repo"),
                Some("https://github.com/owner/repo"),
            ),
            (
                Some("ssh://git@github.com/owner/repo"),
                Some("https://github.com/owner/repo"),
            ),
            (
                Some("https://github.com/owner/repo"),
                Some("https://github.com/owner/repo"),
            ),
            (
                Some("https://user:to@ken@github.com/owner/repo"),
                Some("https://github.com/owner/repo"),
            ),
            (Some("/some/file/path"), None),
            (None, None),
        ];
        for (index, (origin, expected)) in cases.into_iter().enumerate() {
            let root = scratch(&format!("prepare-origin-{index}"))
                .canonicalize()
                .unwrap();
            let source = root.join("source");
            fs::create_dir_all(&source).unwrap();
            git(&source, &["init", "-q"]);
            fs::write(source.join("file.txt"), "hello\n").unwrap();
            git(&source, &["add", "."]);
            git(&source, &["commit", "-q", "-m", "initial"]);
            git(&source, &["checkout", "-q", "-b", "ajax/x"]);
            git(&source, &["checkout", "-q", "-"]);
            if let Some(url) = origin {
                git(&source, &["remote", "add", "origin", url]);
            }
            let clone = root.join("clone");
            let mut clone_cmd = Command::new("git");
            clone_cmd.arg("clone").arg(&source).arg(&clone);
            clear_git_env(&mut clone_cmd);
            assert!(clone_cmd.status().unwrap().success());
            let worktree = root.join("task-worktree");
            for clone_origin_is_upstream in [false, true] {
                if clone_origin_is_upstream && origin.is_none() {
                    continue;
                }
                if clone_origin_is_upstream {
                    git(&clone, &["remote", "set-url", "origin", origin.unwrap()]);
                } else {
                    git(
                        &clone,
                        &["remote", "set-url", "origin", &source.display().to_string()],
                    );
                }
                for _ in 0..2 {
                    let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
                    assert!(
                        output.status.success(),
                        "prepare failed: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                let actual = String::from_utf8(
                    git(&clone, &["config", "--get", "remote.origin.url"]).stdout,
                )
                .unwrap()
                .trim()
                .to_string();
                let unchanged = match origin {
                    Some(url) if clone_origin_is_upstream => url.to_string(),
                    _ => source.display().to_string(),
                };
                let want = expected.map_or(unchanged, str::to_string);
                assert_eq!(
                    actual, want,
                    "case {index} origin {origin:?} upstream {clone_origin_is_upstream}"
                );
            }
        }
        let root = scratch("prepare-origin-pushurl").canonicalize().unwrap();
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        fs::write(source.join("file.txt"), "hello\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "initial"]);
        git(&source, &["checkout", "-q", "-b", "ajax/x"]);
        git(&source, &["checkout", "-q", "-"]);
        git(
            &source,
            &["remote", "add", "origin", "ssh://git@github.com/owner/repo"],
        );
        let clone = root.join("clone");
        let mut clone_cmd = Command::new("git");
        clone_cmd.arg("clone").arg(&source).arg(&clone);
        clear_git_env(&mut clone_cmd);
        assert!(clone_cmd.status().unwrap().success());
        let worktree = root.join("task-worktree");
        let read_config = |key: &str| {
            String::from_utf8(git(&clone, &["config", "--get", key]).stdout)
                .unwrap()
                .trim()
                .to_string()
        };
        let pushurls = [
            "git@github.com:owner/repo".to_string(),
            source.display().to_string(),
        ];
        for pushurl in &pushurls {
            git(&clone, &["remote", "set-url", "--push", "origin", pushurl]);
            git(
                &clone,
                &["remote", "set-url", "origin", &source.display().to_string()],
            );
            for _ in 0..2 {
                let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
                assert!(
                    output.status.success(),
                    "prepare failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            assert_eq!(
                read_config("remote.origin.url"),
                "https://github.com/owner/repo"
            );
            assert_eq!(
                read_config("remote.origin.pushurl"),
                "https://github.com/owner/repo"
            );
        }
    }

    #[test]
    fn prepare_refreshes_origin_remote_refs_only_for_new_worktree() {
        let flock = Command::new("flock")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(flock, Ok(status) if status.success()) {
            return;
        }
        let rev = |dir: &Path, spec: &str| -> String {
            String::from_utf8(git(dir, &["rev-parse", spec]).stdout)
                .unwrap()
                .trim()
                .to_string()
        };
        let root = scratch("prepare-origin-refs");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        git(&source, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        fs::write(source.join("file.txt"), "hello\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "initial"]);
        git(&source, &["checkout", "-q", "-b", "ajax/x"]);
        fs::write(source.join("branch.txt"), "branch\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "branch work"]);
        git(&source, &["checkout", "-q", "main"]);
        fs::write(source.join("local.txt"), "local\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "local main"]);
        let local_main = rev(&source, "main");
        let clone = root.join("clone");
        let mut clone_cmd = Command::new("git");
        clone_cmd.arg("clone").arg(&source).arg(&clone);
        clear_git_env(&mut clone_cmd);
        assert!(clone_cmd.status().unwrap().success());
        assert_eq!(rev(&clone, "refs/remotes/origin/main"), local_main);
        git(&source, &["checkout", "-q", "-b", "temp"]);
        fs::write(source.join("newer.txt"), "newer\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "newer origin main"]);
        let newer = rev(&source, "HEAD");
        git(&source, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(
            &source,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&source, &["checkout", "-q", "main"]);
        assert_eq!(rev(&source, "main"), local_main);
        git(&source, &["checkout", "-q", "ajax/x"]);
        let worktree = root.join("task-worktree");
        let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
        assert!(
            output.status.success(),
            "prepare failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(rev(&clone, "refs/remotes/origin/main"), newer);
        assert_eq!(
            String::from_utf8(git(&clone, &["symbolic-ref", "refs/remotes/origin/HEAD"]).stdout)
                .unwrap()
                .trim(),
            "refs/remotes/origin/main"
        );
        git(&source, &["checkout", "-q", "temp"]);
        fs::write(source.join("newer2.txt"), "newer2\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "even newer origin main"]);
        git(&source, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&source, &["checkout", "-q", "main"]);
        let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
        assert!(
            output.status.success(),
            "second prepare failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(rev(&clone, "refs/remotes/origin/main"), newer);
    }

    #[test]
    fn prepare_copies_private_exclude_and_honours_it() {
        let flock = Command::new("flock")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(flock, Ok(status) if status.success()) {
            return;
        }
        let root = scratch("prepare-exclude");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        fs::write(source.join("file.txt"), "hello\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "initial"]);
        git(&source, &["checkout", "-q", "-b", "ajax/x"]);
        git(&source, &["checkout", "-q", "-"]);
        fs::write(source.join(".git/info/exclude"), "private.log\n").unwrap();
        let clone = root.join("clone");
        let mut clone_cmd = Command::new("git");
        clone_cmd.arg("clone").arg(&source).arg(&clone);
        clear_git_env(&mut clone_cmd);
        assert!(clone_cmd.status().unwrap().success());
        let worktree = root.join("task-worktree");
        let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
        assert!(
            output.status.success(),
            "prepare failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_to_string(clone.join(".git/info/exclude")).unwrap(),
            "private.log\n"
        );
        fs::write(worktree.join("private.log"), "secret\n").unwrap();
        fs::write(worktree.join("shown.txt"), "shown\n").unwrap();
        let status_output = git(&worktree, &["status", "--porcelain"]);
        let status = String::from_utf8_lossy(&status_output.stdout);
        assert!(!status.contains("private.log"), "{status}");
        assert!(status.contains("shown.txt"), "{status}");
    }

    #[test]
    fn prepare_without_remote_refs_succeeds() {
        let flock = Command::new("flock")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(flock, Ok(status) if status.success()) {
            return;
        }
        let root = scratch("prepare-no-remote-refs");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q"]);
        fs::write(source.join("file.txt"), "hello\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "initial"]);
        git(&source, &["checkout", "-q", "-b", "ajax/x"]);
        git(&source, &["checkout", "-q", "-"]);
        let clone = root.join("clone");
        let mut clone_cmd = Command::new("git");
        clone_cmd.arg("clone").arg(&source).arg(&clone);
        clear_git_env(&mut clone_cmd);
        assert!(clone_cmd.status().unwrap().success());
        let worktree = root.join("task-worktree");
        let output = run_prepare(&clone, &worktree, "ajax/x", &source, "");
        assert!(
            output.status.success(),
            "prepare failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(worktree.join(".git").exists());
    }

    #[cfg(target_os = "linux")]
    fn run_kill(run: &str) -> Output {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(KILL_SCRIPT).arg("sh").arg(run);
        clear_git_env(&mut cmd);
        cmd.output().unwrap()
    }

    #[cfg(target_os = "linux")]
    fn pid_alive(pid: u32) -> bool {
        Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    #[cfg(target_os = "linux")]
    fn count_processes_with_run(run: &str) -> usize {
        Command::new("sh")
            .arg("-c")
            .arg("grep -lzxF -- \"$1\" /proc/[0-9]*/environ 2>/dev/null")
            .arg("sh")
            .arg(format!("AJAX_SBX_RUN={run}"))
            .stderr(Stdio::null())
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).lines().count())
            .unwrap_or(0)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn kill_script_kills_exact_run_only() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let run = format!("ajax-kill-test-{}-{stamp}", std::process::id());
        let other = format!("{run}-extra");
        let start = |id: &str| {
            let mut cmd = Command::new("sh");
            cmd.arg("-c")
                .arg("setsid sleep 300 & sleep 300")
                .env(RUN_ENV, id)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            clear_git_env(&mut cmd);
            cmd.spawn().unwrap()
        };
        let mut first = start(&run);
        let mut second = start(&other);
        let second_pid = second.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if count_processes_with_run(&run) == 3 && count_processes_with_run(&other) == 3 {
                break;
            }
            if std::time::Instant::now() >= deadline {
                panic!(
                    "runs did not reach 3 matching processes: run={} other={}",
                    count_processes_with_run(&run),
                    count_processes_with_run(&other)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let kill_status = run_kill(&run).status;
        let mut first_gone = false;
        for _ in 0..50 {
            match first.try_wait() {
                Ok(Some(_)) => {
                    first_gone = true;
                    break;
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        let other_alive = pid_alive(second_pid);
        let other_count = count_processes_with_run(&other);
        let first_count = count_processes_with_run(&run);
        let _ = run_kill(&other);
        let _ = first.wait();
        let _ = second.wait();
        assert!(kill_status.success(), "kill script failed");
        assert!(first_gone, "target sh still alive");
        assert!(other_alive, "prefixed sh was killed");
        assert_eq!(first_count, 0, "target run processes remain");
        assert_eq!(other_count, 3, "prefixed run processes were killed");
    }
}

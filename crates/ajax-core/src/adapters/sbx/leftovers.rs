use std::path::Path;

use crate::adapters::docker_sandbox::task_key;

use super::{exec_argv, SandboxExec};

const STALE_SCRIPT: &str = r#"key=$1
boot=$2
self=$$
needle="AJAX_SBX_RUN=$key/"
i=0
while [ "$i" -lt 20 ]; do
  i=$((i + 1))
  found=0
  for path in $(grep -lzF -- "$needle" /proc/[0-9]*/environ 2>/dev/null || true); do
    pid=${path#/proc/}
    pid=${pid%%/*}
    case "$pid" in
      ''|*[!0-9]*) continue ;;
    esac
    [ "$pid" -eq "$self" ] && continue
    run=$(tr '\0' '\n' <"$path" 2>/dev/null | sed -n 's/^AJAX_SBX_RUN=//p' | sed -n '1p')
    [ -n "$run" ] || continue
    prefix="$key/$boot/"
    spare="${run#"$prefix"}"
    [ "$spare" != "$run" ] && continue
    rest="${run#"$key"/}"
    [ "$rest" = "$run" ] && continue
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

const PROCESSES_SCRIPT: &str = r#"key=$1
needle="AJAX_SBX_RUN=$key/"
for path in $(grep -lzF -- "$needle" /proc/[0-9]*/environ 2>/dev/null || true); do
  pid=${path#/proc/}
  pid=${pid%%/*}
  case "$pid" in
    ''|*[!0-9]*) continue ;;
  esac
  run=$(tr '\0' '\n' <"$path" 2>/dev/null | sed -n 's/^AJAX_SBX_RUN=//p' | sed -n '1p')
  [ -n "$run" ] || continue
  rest="${run#"$key"/}"
  [ "$rest" = "$run" ] && continue
  status=/proc/"$pid"/status
  [ -r "$status" ] || continue
  comm=$(grep '^Name:' "$status" 2>/dev/null | sed 's/^Name:[[:space:]]*//')
  ppid=$(grep '^PPid:' "$status" 2>/dev/null | sed 's/^PPid:[[:space:]]*//')
  [ -n "$comm" ] || continue
  [ -n "$ppid" ] || continue
  printf '%s %s %s\n' "$pid" "$ppid" "$comm"
done
exit 0
"#;

pub fn kill_stale_argv(sandbox: &str, cwd: &Path, boot_id: &str) -> Vec<String> {
    let key = task_key(cwd);
    let args = vec![
        "-c".to_string(),
        STALE_SCRIPT.to_string(),
        "sh".to_string(),
        key,
        boot_id.to_string(),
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

pub fn processes_argv(sandbox: &str, cwd: &Path) -> Vec<String> {
    let key = task_key(cwd);
    let args = vec![
        "-c".to_string(),
        PROCESSES_SCRIPT.to_string(),
        "sh".to_string(),
        key,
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
    use crate::adapters::docker_sandbox::task_key;
    use std::path::Path;

    #[test]
    fn kill_stale_argv_is_exact() {
        let cwd = Path::new("/work/ajax-fix");
        let key = task_key(cwd);
        assert_eq!(
            kill_stale_argv("ajax-fix", cwd, "boot-1"),
            vec![
                "--no-input",
                "exec",
                "-i",
                "ajax-fix",
                "sh",
                "-c",
                STALE_SCRIPT,
                "sh",
                key.as_str(),
                "boot-1",
            ]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn processes_argv_is_exact() {
        let cwd = Path::new("/work/ajax-fix");
        let key = task_key(cwd);
        assert_eq!(
            processes_argv("ajax-fix", cwd),
            vec![
                "--no-input",
                "exec",
                "-i",
                "ajax-fix",
                "sh",
                "-c",
                PROCESSES_SCRIPT,
                "sh",
                key.as_str(),
            ]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
        );
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::super::{PROCESSES_SCRIPT, STALE_SCRIPT};
        use crate::adapters::docker_sandbox::task_key;
        use crate::adapters::sbx::run::{KILL_SCRIPT, RUN_ENV};
        use std::env;
        use std::fs;
        use std::path::{Path, PathBuf};
        use std::process::{Child, Command, Output, Stdio};
        use std::time::{SystemTime, UNIX_EPOCH};

        fn scratch(name: &str) -> PathBuf {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/sbx-run-tests")
                .join(name);
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn clear_git_env(cmd: &mut Command) {
            for (key, _) in env::vars_os() {
                if key.to_string_lossy().starts_with("GIT_") {
                    cmd.env_remove(key);
                }
            }
        }

        fn run_kill_run(run: &str) {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(KILL_SCRIPT).arg("sh").arg(run);
            clear_git_env(&mut cmd);
            let _ = cmd.output();
        }

        fn run_kill_stale(key: &str, boot: &str) -> Output {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(STALE_SCRIPT).arg("sh").arg(key).arg(boot);
            clear_git_env(&mut cmd);
            cmd.output().unwrap()
        }

        fn run_processes(key: &str) -> Output {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(PROCESSES_SCRIPT).arg("sh").arg(key);
            clear_git_env(&mut cmd);
            cmd.output().unwrap()
        }

        fn count_environ_needle(needle: &str) -> usize {
            Command::new("sh")
                .arg("-c")
                .arg("grep -lzxF -- \"$1\" /proc/[0-9]*/environ 2>/dev/null | wc -l")
                .arg("sh")
                .arg(needle)
                .stderr(Stdio::null())
                .output()
                .map(|output| {
                    String::from_utf8_lossy(&output.stdout)
                        .trim()
                        .parse::<usize>()
                        .unwrap_or(0)
                })
                .unwrap_or(0)
        }

        fn count_processes_with_run(run: &str) -> usize {
            count_environ_needle(&format!("{RUN_ENV}={run}"))
        }

        fn wait_environ_needle(needle: &str, want: usize, deadline_secs: u64) {
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_secs(deadline_secs);
            while count_environ_needle(needle) != want {
                if std::time::Instant::now() >= deadline {
                    let have = count_environ_needle(needle);
                    panic!("needle {needle:?} did not reach {want} processes (have {have})");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }

        fn wait_run_count(run: &str, want: usize, deadline_secs: u64) {
            wait_environ_needle(&format!("{RUN_ENV}={run}"), want, deadline_secs);
        }

        fn spawn_sleep_children(env: &[(&str, &str)]) -> Child {
            let mut cmd = Command::new("sh");
            cmd.arg("-c")
                .arg("setsid sleep 300 & sleep 300")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            for (key, value) in env {
                cmd.env(key, *value);
            }
            clear_git_env(&mut cmd);
            cmd.spawn().unwrap()
        }

        struct DecoyGuard {
            needle: String,
            sh: Child,
        }

        impl Drop for DecoyGuard {
            fn drop(&mut self) {
                let _ = Command::new("sh")
                    .arg("-c")
                    .arg("grep -lzxF -- \"$1\" /proc/[0-9]*/environ 2>/dev/null | while IFS= read -r path; do pid=${path#/proc/}; pid=${pid%%/*}; kill -KILL \"$pid\" 2>/dev/null || true; done")
                    .arg("sh")
                    .arg(&self.needle)
                    .status();
                wait_environ_needle(&self.needle, 0, 10);
                let _ = self.sh.wait();
            }
        }

        struct RunGroup {
            run: String,
            sh: Child,
        }

        impl RunGroup {
            fn start(run: &str) -> Self {
                Self {
                    run: run.to_string(),
                    sh: spawn_sleep_children(&[(RUN_ENV, run)]),
                }
            }
        }

        impl Drop for RunGroup {
            fn drop(&mut self) {
                run_kill_run(&self.run);
                wait_run_count(&self.run, 0, 10);
                let _ = self.sh.wait();
            }
        }

        #[test]
        fn kill_stale_script_kills_old_boot_only() {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let wt_a = scratch(&format!("kill-stale-a-{stamp}"));
            let wt_b = scratch(&format!("kill-stale-b-{stamp}"));
            let key_a = task_key(&wt_a);
            let key_b = task_key(&wt_b);
            let current_boot = "b1";
            let old_boot = format!("b0-{stamp}");
            let long_boot = "b10";
            let run_old = format!("{key_a}/{old_boot}/inst");
            let run_cur = format!("{key_a}/{current_boot}/inst");
            let run_prefix = format!("{key_a}/{long_boot}/inst");
            let run_other_tree = format!("{key_b}/{old_boot}/inst");

            let _old_group = RunGroup::start(&run_old);
            let _cur_group = RunGroup::start(&run_cur);
            let _prefix_group = RunGroup::start(&run_prefix);
            let _other_group = RunGroup::start(&run_other_tree);

            wait_run_count(&run_old, 3, 10);
            wait_run_count(&run_cur, 3, 10);
            wait_run_count(&run_prefix, 3, 10);
            wait_run_count(&run_other_tree, 3, 10);

            let output = run_kill_stale(&key_a, current_boot);
            wait_run_count(&run_old, 0, 10);
            wait_run_count(&run_cur, 3, 10);
            wait_run_count(&run_prefix, 0, 10);
            wait_run_count(&run_other_tree, 3, 10);

            assert!(output.status.success(), "kill_stale failed");
            assert!(output.stderr.is_empty(), "stderr: {:?}", output.stderr);
            assert_eq!(count_processes_with_run(&run_old), 0);
            assert_eq!(count_processes_with_run(&run_cur), 3);
            assert_eq!(count_processes_with_run(&run_prefix), 0);
            assert_eq!(count_processes_with_run(&run_other_tree), 3);
        }

        #[test]
        fn kill_stale_script_succeeds_when_nothing_matches() {
            let wt = scratch(&format!(
                "kill-stale-empty-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let key = task_key(&wt);
            let output = run_kill_stale(&key, "no-such-boot");
            assert!(output.status.success());
            assert!(output.stdout.is_empty());
            assert!(output.stderr.is_empty());
        }

        #[test]
        fn kill_stale_and_processes_treat_key_literals() {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let wt = scratch(&format!("literal-*-?-[a-z].-{stamp}"));
            let key = task_key(&wt);
            let run_match = format!("{key}/boot/inst");
            let run_almost = format!("{key}x/boot/inst");
            let _group = RunGroup::start(&run_match);
            let _decoy = RunGroup::start(&run_almost);
            wait_run_count(&run_match, 3, 10);
            wait_run_count(&run_almost, 3, 10);

            let output = run_kill_stale(&key, "other-boot");
            assert!(output.status.success());
            wait_run_count(&run_match, 0, 10);
            wait_run_count(&run_almost, 3, 10);

            let list = run_processes(&key);
            let list_stdout = String::from_utf8_lossy(&list.stdout);
            let lines: Vec<&str> = list_stdout
                .lines()
                .filter(|line| !line.is_empty())
                .collect();
            assert!(list.status.success());
            assert!(list.stderr.is_empty());
            assert_eq!(lines.len(), 0);
            assert_eq!(count_processes_with_run(&run_almost), 3);
        }

        #[test]
        fn scripts_ignore_decoy_env_text_without_run_variable() {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let wt = scratch(&format!("decoy-{stamp}"));
            let key = task_key(&wt);
            let fake = format!("AJAX_SBX_RUN={key}/fake/boot/inst");
            let guard_marker = format!("decoy-guard-{stamp}");
            let needle = format!("AJAX_SBX_DECOY_GUARD={guard_marker}");
            let decoy = DecoyGuard {
                needle,
                sh: spawn_sleep_children(&[
                    ("DECOY", &fake),
                    ("AJAX_SBX_DECOY_GUARD", &guard_marker),
                ]),
            };
            let decoy_pid = decoy.sh.id();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if Command::new("pgrep")
                    .arg("-P")
                    .arg(decoy_pid.to_string())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
                {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    panic!("decoy sh did not start children");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }

            let stale = run_kill_stale(&key, "boot");
            let list = run_processes(&key);
            let list_stdout = String::from_utf8_lossy(&list.stdout);
            let listed: Vec<&str> = list_stdout
                .lines()
                .filter(|line| !line.is_empty())
                .collect();

            assert!(stale.status.success());
            assert!(stale.stderr.is_empty());
            assert!(listed.is_empty());
            assert!(Command::new("kill")
                .arg("-0")
                .arg(decoy_pid.to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false));
        }

        #[test]
        fn processes_script_lists_worktree_runs() {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let wt_a = scratch(&format!("processes-a-{stamp}"));
            let wt_b = scratch(&format!("processes-b-{stamp}"));
            let key_a = task_key(&wt_a);
            let key_b = task_key(&wt_b);
            let run_a = format!("{key_a}/boot/inst");
            let run_b = format!("{key_b}/boot/inst");

            let group_a = RunGroup::start(&run_a);
            let _group_b = RunGroup::start(&run_b);
            wait_run_count(&run_a, 3, 10);
            wait_run_count(&run_b, 3, 10);

            let output = run_processes(&key_a);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let lines: Vec<&str> = stdout.lines().filter(|line| !line.is_empty()).collect();

            assert!(output.status.success());
            assert!(output.stderr.is_empty());
            assert_eq!(
                lines.len(),
                3,
                "expected 3 lines, got {}: {:?}",
                lines.len(),
                lines
            );

            let sh_pid = group_a.sh.id();
            let mut seen_sh = false;
            let mut sleep_direct_child = false;
            let mut sleep_count = 0;
            for line in &lines {
                let mut parts = line.split_whitespace();
                let pid: u32 = parts.next().unwrap().parse().unwrap();
                let ppid: u32 = parts.next().unwrap().parse().unwrap();
                let comm = parts.next().unwrap();
                assert!(parts.next().is_none());
                if pid == sh_pid {
                    seen_sh = true;
                    assert_eq!(comm, "sh");
                } else if comm == "sleep" {
                    sleep_count += 1;
                    if ppid == sh_pid {
                        sleep_direct_child = true;
                    }
                } else {
                    panic!("unexpected comm {comm} in {line}");
                }
            }
            assert!(seen_sh);
            assert_eq!(sleep_count, 2);
            assert!(sleep_direct_child);

            let empty = run_processes(&format!("{key_a}-missing-no-match"));
            let empty_lines: usize = String::from_utf8_lossy(&empty.stdout)
                .lines()
                .filter(|line| !line.is_empty())
                .count();
            assert!(empty.status.success());
            assert!(empty.stderr.is_empty());
            assert_eq!(empty_lines, 0);
        }
    }
}

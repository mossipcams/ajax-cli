use std::{
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use ajax_core::registry::DelegateAccess;
use nix::{
    sys::signal::{killpg, Signal},
    unistd::Pid,
};

pub(super) const TIMEOUT: Duration = Duration::from_secs(600);
const TAIL_BYTES: usize = 4000;
const POLL: Duration = Duration::from_millis(20);
const CAPTURE_GRACE: Duration = Duration::from_secs(2);
const TERM_GRACE: Duration = Duration::from_secs(5);

pub(super) async fn run(
    command: &str,
    cwd: &Path,
    limit: Duration,
    access: DelegateAccess,
) -> serde_json::Value {
    let command = command.to_string();
    let cwd = cwd.to_path_buf();
    let env = sandbox_env(access);
    match tokio::task::spawn_blocking(move || blocking_run(&command, &cwd, limit, &env)).await {
        Ok((value, _)) => value,
        Err(error) => outcome(None, false, error.to_string()),
    }
}

fn sandbox_env(access: DelegateAccess) -> Vec<(String, String)> {
    match access {
        DelegateAccess::ReadOnly => vec![(
            crate::adapters::delegate_channel::ACCESS_ENV.to_string(),
            access.as_str().to_string(),
        )],
        DelegateAccess::Write => Vec::new(),
    }
}

fn outcome(exit: Option<i32>, timed_out: bool, tail: String) -> serde_json::Value {
    serde_json::json!({ "exit": exit, "timed_out": timed_out, "tail": tail })
}

fn blocking_run(
    command: &str,
    cwd: &Path,
    limit: Duration,
    env: &[(String, String)],
) -> (serde_json::Value, Option<i32>) {
    let args = vec!["-c".to_string(), command.to_string()];
    let (program, args) =
        match crate::adapters::program::sandboxed_program(Path::new("/bin/sh"), &args, cwd, env) {
            Ok(launch) => launch,
            Err(error) => return (outcome(None, false, error.to_string()), None),
        };
    let (reader, writer) = match std::io::pipe() {
        Ok(pair) => pair,
        Err(error) => return (outcome(None, false, error.to_string()), None),
    };
    let stderr = match writer.try_clone() {
        Ok(handle) => handle,
        Err(error) => return (outcome(None, false, error.to_string()), None),
    };
    let spawned = Command::new(&program)
        .args(&args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(writer))
        .stderr(Stdio::from(stderr))
        .process_group(0)
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return (outcome(None, false, error.to_string()), None),
    };
    let pgid = Some(child.id() as i32);
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut source = reader;
        let mut tail = Tail::default();
        let _ = std::io::copy(&mut source, &mut tail);
        let _ = sender.send(tail.text());
    });
    let deadline = Instant::now() + limit;
    let (exit, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status.code(), false),
            Ok(None) => {}
            Err(error) => {
                terminate(&mut child);
                return (outcome(None, false, error.to_string()), pgid);
            }
        }
        if Instant::now() >= deadline {
            terminate(&mut child);
            break (None, true);
        }
        std::thread::sleep(POLL);
    };
    let tail = receiver.recv_timeout(CAPTURE_GRACE).unwrap_or_default();
    (outcome(exit, timed_out, tail), pgid)
}

fn terminate(child: &mut Child) {
    let group = Pid::from_raw(child.id() as i32);
    let _ = killpg(group, Signal::SIGTERM);
    let exited = wait_up_to(child, TERM_GRACE);
    let _ = killpg(group, Signal::SIGKILL);
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn wait_up_to(child: &mut Child, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            Err(_) => return false,
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

#[derive(Default)]
struct Tail {
    bytes: Vec<u8>,
}

impl Tail {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).to_string()
    }
}

impl std::io::Write for Tail {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        if self.bytes.len() > TAIL_BYTES {
            let excess = self.bytes.len() - TAIL_BYTES;
            self.bytes.drain(..excess);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nix::errno::Errno;

    fn group_gone(group: Pid, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if killpg(group, None) == Err(Errno::ESRCH) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(POLL);
        }
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ajax-delegate-verify-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn records_exit_code_and_combined_output() {
        let dir = scratch("exit");
        let result = run(
            "echo verified; exit 3",
            &dir,
            TIMEOUT,
            DelegateAccess::Write,
        )
        .await;
        assert_eq!(result["exit"], 3);
        assert_eq!(result["timed_out"], false);
        assert!(result["tail"].as_str().unwrap().contains("verified"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn keeps_only_the_last_four_thousand_bytes() {
        let dir = scratch("tail");
        let result = run(
            "head -c 4100 /dev/zero | tr '\\0' a; printf ENDOUT",
            &dir,
            TIMEOUT,
            DelegateAccess::Write,
        )
        .await;
        let tail = result["tail"].as_str().unwrap().to_string();
        assert_eq!(tail.len(), 4000);
        assert_eq!(tail, format!("{}ENDOUT", "a".repeat(4000 - "ENDOUT".len())));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stops_a_command_that_exceeds_the_limit() {
        let dir = scratch("timeout");
        let started = Instant::now();
        let (result, pgid) = blocking_run("sleep 5", &dir, Duration::from_millis(200), &[]);
        assert_eq!(result["timed_out"], true);
        assert_eq!(result["exit"], serde_json::Value::Null);
        assert!(started.elapsed() < Duration::from_secs(4));
        assert!(group_gone(Pid::from_raw(pgid.unwrap()), TERM_GRACE));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn timeout_kills_the_whole_group() {
        let dir = scratch("group");
        let (result, pgid) = blocking_run(
            "sleep 30 & sleep 30; wait",
            &dir,
            Duration::from_millis(300),
            &[],
        );
        assert_eq!(result["timed_out"], true);
        let group = Pid::from_raw(pgid.unwrap());
        assert!(
            group_gone(group, TERM_GRACE),
            "process group {group} outlived the timeout"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn read_only_verify_launch_env_requests_the_read_only_worktree_mount() {
        let read_only = sandbox_env(DelegateAccess::ReadOnly);
        assert_eq!(
            read_only,
            vec![(
                crate::adapters::delegate_channel::ACCESS_ENV.to_string(),
                "read-only".to_string()
            )]
        );
        assert!(crate::adapters::delegate_channel::launch_env_read_only(
            &read_only
        ));
        assert!(sandbox_env(DelegateAccess::Write).is_empty());
        assert!(!crate::adapters::delegate_channel::launch_env_read_only(
            &sandbox_env(DelegateAccess::Write)
        ));
    }
}

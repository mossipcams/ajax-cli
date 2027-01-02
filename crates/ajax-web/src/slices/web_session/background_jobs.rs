use super::process_tree::{self, container_table, has_container_background_shell};
use crate::adapters::program;
use ajax_core::adapters::docker_sandbox::task_key;
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) const END_DEBOUNCE: Duration = Duration::from_secs(5);

pub(super) const SCAN_TTL: Duration = Duration::from_secs(30);

pub(super) const POLL_EVERY: Duration = Duration::from_secs(2);

pub(super) const IDLE_POLL_EVERY: Duration = Duration::from_secs(5);

pub(super) const PROBE_MAX_AGE: Duration = Duration::from_millis(250);

pub(super) const POLL_MAX_AGE: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Skip,
    Clear,
    Poll(u32),
}

#[derive(Debug, Default)]
pub(super) struct BackgroundLevel {
    last_seen: Option<Instant>,
    last_good_scan: Option<Instant>,
    last_poll: Option<Instant>,
}

impl BackgroundLevel {
    pub(super) fn step(
        &mut self,
        root: Option<u32>,
        turn_finished: bool,
        held: bool,
        now: Instant,
    ) -> Step {
        let Some(pid) = root.filter(|_| turn_finished) else {
            return if held { Step::Clear } else { Step::Skip };
        };
        let spacing = if held { POLL_EVERY } else { IDLE_POLL_EVERY };
        if self
            .last_poll
            .is_some_and(|last| now.saturating_duration_since(last) < spacing)
        {
            return Step::Skip;
        }
        self.last_poll = Some(now);
        Step::Poll(pid)
    }

    pub(super) fn record_turn_end(&mut self, read: Option<bool>, now: Instant) {
        self.observe(read, now);
    }

    pub(super) fn record_poll(&mut self, read: Option<bool>, held: bool, now: Instant) -> bool {
        self.observe(read, now);
        let (mark, window) = match read {
            Some(true) => return true,
            Some(false) => (self.last_seen, END_DEBOUNCE),
            None => (self.last_good_scan, SCAN_TTL),
        };
        held && mark.is_some_and(|at| now.saturating_duration_since(at) < window)
    }

    fn observe(&mut self, read: Option<bool>, now: Instant) {
        if let Some(found) = read {
            self.last_seen = found.then_some(now).or(self.last_seen);
            self.last_good_scan = Some(now);
        }
    }
}

pub(super) fn hold_with_active_runs(processes: Option<bool>, runs_active: bool) -> Option<bool> {
    runs_active.then_some(true).or(processes)
}

pub(super) fn probe(root: Option<u32>, max_age: Duration) -> Option<bool> {
    let Some(root) = root else {
        return Some(false);
    };
    let table = process_tree::snapshot_cached(max_age)?;
    Some(process_tree::has_background_shell(&table, root))
}

fn probe_containers(server: &str, key: &str) -> Option<bool> {
    let table = container_table(&program::sandbox_docker_probe, server, key)?;
    Some(has_container_background_shell(&table))
}

pub(super) fn read_background(
    pid: Option<u32>,
    worktree: Option<&Path>,
    max_age: Duration,
) -> Option<bool> {
    let Some(pid) = pid else {
        return Some(false);
    };
    if let Some(worktree) = worktree {
        if let Some(task) = crate::adapters::sbx_program::sbx_task_for(worktree) {
            let argv = ajax_core::adapters::sbx::leftovers::processes_argv(&task.sandbox, worktree);
            let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
            return match crate::adapters::sbx_program::sbx_run(
                &refs,
                program::SANDBOX_PROBE_TIMEOUT,
            ) {
                Ok(output) if output.status.success() => {
                    let listing = String::from_utf8_lossy(&output.stdout);
                    let table = process_tree::parse_top(&listing);
                    Some(has_container_background_shell(&table))
                }
                _ => None,
            };
        }
    }
    let server = worktree.map_or_else(
        program::sandbox_docker_server,
        program::sandbox_docker_server_for,
    );
    let Some(server) = server else {
        return probe(Some(pid), max_age);
    };
    probe_containers(&server, &worktree.map(task_key)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::sbx_program;
    use ajax_core::adapters::sbx::task;
    use ajax_core::config::SandboxConfig;
    use std::cell::RefCell;
    use std::fs;
    use std::os::unix::process::ExitStatusExt;
    use std::path::{Path, PathBuf};
    use std::process::{ExitStatus, Output};
    use std::time::Duration;

    thread_local! {
        static FAKE_STDOUT: RefCell<&'static str> = const { RefCell::new("") };
        static FAKE_SUCCESS: RefCell<bool> = const { RefCell::new(true) };
        static FAIL_RUN: RefCell<bool> = const { RefCell::new(false) };
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/background-sbx-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_task(sandbox: &str) -> task::SbxTask {
        task::SbxTask {
            sandbox: sandbox.to_string(),
            main_checkout: PathBuf::from("/main"),
            branch: "ajax/fix".to_string(),
            resources: SandboxConfig {
                cpus: 4,
                memory: "8g".to_string(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        }
    }

    fn output(stdout: &str, code: i32) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }

    fn fake_run(_: &Path, _: &[&str]) -> std::io::Result<Output> {
        if FAIL_RUN.with(|flag| *flag.borrow()) {
            return Err(std::io::Error::other("sbx down"));
        }
        let stdout = FAKE_STDOUT.with(|text| *text.borrow());
        let code = if FAKE_SUCCESS.with(|success| *success.borrow()) {
            0
        } else {
            1
        };
        Ok(output(stdout, code))
    }

    fn with_fake_processes<R>(stdout: &'static str, success: bool, run: impl FnOnce() -> R) -> R {
        FAKE_STDOUT.with(|text| *text.borrow_mut() = stdout);
        FAKE_SUCCESS.with(|flag| *flag.borrow_mut() = success);
        FAIL_RUN.with(|flag| *flag.borrow_mut() = false);
        sbx_program::with_test_sandbox_run(fake_run, run)
    }

    #[test]
    fn read_background_from_sbx_process_list_is_true_when_a_shell_is_running() {
        let home = scratch("sbx-true");
        let worktree = Path::new("/work/ajax-bg");
        task::save(&home, worktree, &sample_task("ajax-bg")).unwrap();
        sbx_program::with_test_sandbox_home(&home, false, || {
            with_fake_processes("101 5 tini\n102 101 bash\n", true, || {
                assert_eq!(
                    read_background(Some(1), Some(worktree), Duration::ZERO),
                    Some(true)
                );
            });
        });
    }

    #[test]
    fn read_background_from_sbx_process_list_is_false_when_no_shell_is_running() {
        let home = scratch("sbx-false");
        let worktree = Path::new("/work/ajax-bg-none");
        task::save(&home, worktree, &sample_task("ajax-bg-none")).unwrap();
        sbx_program::with_test_sandbox_home(&home, false, || {
            with_fake_processes("101 5 tini\n102 101 sleep\n", true, || {
                assert_eq!(
                    read_background(Some(1), Some(worktree), Duration::ZERO),
                    Some(false)
                );
            });
        });
    }

    #[test]
    fn read_background_from_sbx_process_list_is_none_when_the_probe_fails() {
        let home = scratch("sbx-none");
        let worktree = Path::new("/work/ajax-bg-fail");
        task::save(&home, worktree, &sample_task("ajax-bg-fail")).unwrap();
        sbx_program::with_test_sandbox_home(&home, false, || {
            FAIL_RUN.with(|flag| *flag.borrow_mut() = true);
            sbx_program::with_test_sandbox_run(fake_run, || {
                assert_eq!(
                    read_background(Some(1), Some(worktree), Duration::ZERO),
                    None
                );
            });
        });
    }
}

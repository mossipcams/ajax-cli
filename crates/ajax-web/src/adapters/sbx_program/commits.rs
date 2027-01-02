use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use ajax_core::adapters::{clear_ambient_git_env, trusted_git};
use ajax_core::commands::child_worktree;

use super::{program, sbx_task_for};

const FETCH_TIMEOUT: Duration = Duration::from_secs(60);

struct Gate {
    running: bool,
    pending: bool,
}

fn gates() -> &'static Mutex<HashMap<PathBuf, Gate>> {
    static GATES: OnceLock<Mutex<HashMap<PathBuf, Gate>>> = OnceLock::new();
    GATES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn schedule_fetch_commits(worktree: PathBuf) {
    let spawn = match gates().lock() {
        Ok(mut gates) => {
            let gate = gates.entry(worktree.clone()).or_insert(Gate {
                running: false,
                pending: false,
            });
            if gate.running {
                gate.pending = true;
                false
            } else {
                gate.running = true;
                true
            }
        }
        Err(_) => return,
    };
    if spawn {
        std::thread::spawn(move || fetch_loop(worktree));
    }
}

fn fetch_loop(worktree: PathBuf) {
    loop {
        fetch_commits(&worktree);
        let again = match gates().lock() {
            Ok(mut gates) => {
                let Some(gate) = gates.get_mut(&worktree) else {
                    return;
                };
                if gate.pending {
                    gate.pending = false;
                    true
                } else {
                    gate.running = false;
                    gates.remove(&worktree);
                    false
                }
            }
            Err(_) => return,
        };
        if !again {
            break;
        }
    }
}

pub(crate) fn fetch_commits(worktree: &Path) {
    #[cfg(test)]
    if let Ok(guard) = TEST_FETCH_BODY.lock() {
        if let Some(body) = guard.as_ref() {
            body(worktree);
            return;
        }
    }
    if child_worktree::parent_worktree(worktree).is_some() {
        return;
    }
    let record = match sbx_task_for(worktree) {
        Some(record) => record,
        None => return,
    };
    let Some(main) = record.main_checkout.to_str() else {
        tracing::warn!(
            target: "ajax_web",
            branch = %record.branch,
            worktree = %worktree.display(),
            "sbx commit fetch skipped: main checkout path is not UTF-8"
        );
        return;
    };
    let remote = format!("sandbox-{}", record.sandbox);
    let branch = &record.branch;
    let refspec_remote = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
    let refspec_head = format!("+refs/heads/{branch}:refs/heads/{branch}");
    let main_path = Path::new(main);
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(main)
        .arg("-c")
        .arg("core.hooksPath=/dev/null")
        .args([
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            &remote,
            &refspec_remote,
            &refspec_head,
        ]);
    clear_ambient_git_env(&mut command);
    trusted_git::harden(&mut command, main_path);
    match run_git(command) {
        Ok(output) if output.status.success() => {}
        Ok(output) => {
            tracing::warn!(
                target: "ajax_web",
                branch = %record.branch,
                exit = ?output.status.code(),
                "sbx commit fetch failed"
            );
        }
        Err(error) => {
            tracing::warn!(
                target: "ajax_web",
                branch = %record.branch,
                %error,
                "sbx commit fetch failed"
            );
        }
    }
}

fn run_git(command: Command) -> io::Result<std::process::Output> {
    #[cfg(test)]
    {
        let mut command = command;
        if let Ok(guard) = TEST_GIT_HOOK.lock() {
            if let Some(hook) = guard.as_ref() {
                return hook(&mut command);
            }
        }
        program::output_with_timeout(command, FETCH_TIMEOUT)
    }
    #[cfg(not(test))]
    {
        program::output_with_timeout(command, FETCH_TIMEOUT)
    }
}

#[cfg(test)]
type TestGitHook = Box<dyn Fn(&mut Command) -> io::Result<std::process::Output> + Send + Sync>;

#[cfg(test)]
type TestFetchBody = Box<dyn Fn(&Path) + Send + Sync>;

#[cfg(test)]
static TEST_GIT_HOOK: Mutex<Option<TestGitHook>> = Mutex::new(None);

#[cfg(test)]
static TEST_FETCH_BODY: Mutex<Option<TestFetchBody>> = Mutex::new(None);

#[cfg(test)]
pub(crate) fn with_test_fetch_body<R>(
    body: impl Fn(&Path) + Send + Sync + 'static,
    run: impl FnOnce() -> R,
) -> R {
    let previous = TEST_FETCH_BODY.lock().ok().and_then(|mut slot| slot.take());
    if let Ok(mut slot) = TEST_FETCH_BODY.lock() {
        *slot = Some(Box::new(body));
    }
    let result = run();
    if let Ok(mut slot) = TEST_FETCH_BODY.lock() {
        *slot = previous;
    }
    result
}

#[cfg(test)]
pub(crate) fn with_test_git_hook<R>(
    hook: impl Fn(&mut Command) -> io::Result<std::process::Output> + Send + Sync + 'static,
    run: impl FnOnce() -> R,
) -> R {
    let previous = TEST_GIT_HOOK.lock().ok().and_then(|mut slot| slot.take());
    if let Ok(mut slot) = TEST_GIT_HOOK.lock() {
        *slot = Some(Box::new(hook));
    }
    let result = run();
    if let Ok(mut slot) = TEST_GIT_HOOK.lock() {
        *slot = previous;
    }
    result
}

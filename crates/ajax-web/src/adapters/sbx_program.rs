use std::io;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use ajax_core::adapters::sbx::{resolve_sbx, task};

use super::program;

pub(crate) mod commits;

pub(crate) fn sbx_task_for(worktree: &Path) -> Option<task::SbxTask> {
    let host = program::sandbox_docker_host(Some(worktree));
    let home = host.home.as_deref()?;
    match task::load(home, worktree) {
        Ok(Some(record)) => Some(record),
        Ok(None) => None,
        Err(error) => {
            tracing::warn!(target: "ajax_web", %error, worktree = %worktree.display(), "cannot read sbx task record");
            None
        }
    }
}

pub(crate) fn sbx_run(args: &[&str], timeout: Duration) -> io::Result<Output> {
    #[cfg(test)]
    if let Some(result) = program::test_sandbox_mut(|slot| {
        slot.as_ref()
            .map(|(_, host)| (host.run)(Path::new("/ajax-test-sbx"), args))
    }) {
        return result;
    }
    let executable = resolve_sbx().map_err(io::Error::other)?;
    let mut command = std::process::Command::new(&executable);
    command.args(args);
    program::output_with_timeout(command, timeout)
}

pub(crate) fn sandbox_dev_web_argv(sandbox: &str, workdir: &Path, run: &str) -> Vec<String> {
    use ajax_core::adapters::sbx::run::RUN_ENV;
    use ajax_core::adapters::sbx::{exec_argv, SandboxExec};
    let args = vec![
        "--profile".to_string(),
        "dev".to_string(),
        "web".to_string(),
        "--host".to_string(),
        "0.0.0.0".to_string(),
        "--port".to_string(),
        "8788".to_string(),
    ];
    let env = vec![(RUN_ENV.to_string(), run.to_string())];
    exec_argv(&SandboxExec {
        name: sandbox,
        tty: false,
        workdir: Some(workdir),
        env: &env,
        env_file: None,
        program: "target/debug/ajax-cli",
        args: &args,
    })
}

pub(crate) fn sandbox_long_running_command(argv: &[String]) -> io::Result<Command> {
    #[cfg(test)]
    if let Some(result) = program::test_sandbox_mut(|slot| {
        slot.as_ref().map(|(_, host)| {
            let docker = (host.resolve)().map_err(io::Error::other)?;
            let mut command = Command::new(docker);
            command
                .args(argv)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            Ok(command)
        })
    }) {
        return result;
    }
    let executable = resolve_sbx().map_err(io::Error::other)?;
    let mut command = Command::new(executable);
    command
        .args(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

#[cfg(test)]
pub(crate) fn with_test_sandbox_home<R>(home: &Path, enabled: bool, run: impl FnOnce() -> R) -> R {
    use ajax_core::adapters::sandbox::DockerHost;
    use std::os::unix::process::ExitStatusExt;
    let host = DockerHost {
        resolve: || Ok(std::path::PathBuf::from(program::TEST_DOCKER)),
        run: |_, _| {
            Ok(Output {
                status: ExitStatusExt::from_raw(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        },
        home: Some(home.to_path_buf()),
        store: None,
        uid: 501,
        gid: 20,
        pass_gh_token: false,
        boot_id: "boot-test".to_string(),
        server: "server-test".to_string(),
    };
    program::test_sandbox_mut(|slot| *slot = Some((enabled, host)));
    let result = run();
    program::test_sandbox_mut(|slot| *slot = None);
    result
}

#[cfg(test)]
pub(crate) fn with_test_sandbox_run<R>(
    run: fn(&Path, &[&str]) -> io::Result<Output>,
    execute: impl FnOnce() -> R,
) -> R {
    let saved = program::test_sandbox_mut(|slot| {
        let (enabled, mut host) = slot.take().expect("test sandbox");
        let previous = host.run;
        host.run = run;
        *slot = Some((enabled, host));
        previous
    });
    let result = execute();
    program::test_sandbox_mut(|slot| {
        if let Some((enabled, mut host)) = slot.take() {
            host.run = saved;
            *slot = Some((enabled, host));
        }
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use ajax_core::adapters::sbx::task;
    use ajax_core::config::SandboxConfig;
    use std::cell::RefCell;
    use std::fs;
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::ExitStatus;

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-program-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("../.git"), "gitdir: /nonexistent/test-scratch\n").unwrap();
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

    #[test]
    fn sbx_task_for_reads_home_from_the_sandbox_host() {
        let worktree = Path::new("/ajax-test-worktrees/recorded");
        let home = scratch("task-for");
        task::save(&home, worktree, &sample_task("ajax-one")).unwrap();
        with_test_sandbox_home(&home, false, || {
            assert_eq!(
                sbx_task_for(worktree).map(|task| task.sandbox),
                Some("ajax-one".to_string())
            );
        });
    }

    #[test]
    fn sbx_run_uses_the_test_host_runner() {
        thread_local! {
            static CALLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        }
        fn recording_run(_: &Path, args: &[&str]) -> io::Result<Output> {
            CALLS.with(|calls| calls.borrow_mut().push(args.join(" ")));
            Ok(Output {
                status: ExitStatus::from_raw(0),
                stdout: b"1 0 sh\n".to_vec(),
                stderr: Vec::new(),
            })
        }
        program::with_test_sandbox(false, || {
            with_test_sandbox_run(recording_run, || {
                let out = sbx_run(
                    &["exec", "ajax-fix", "sh", "-c", "true"],
                    Duration::from_secs(2),
                )
                .expect("test sbx run");
                assert!(out.status.success());
            });
        });
        CALLS.with(|calls| {
            assert_eq!(
                &*calls.borrow(),
                &vec!["exec ajax-fix sh -c true".to_string()]
            );
        });
    }

    #[test]
    fn a_recorded_sbx_task_refuses_host_launch_when_the_sandbox_is_off() {
        let home = scratch("recorded-refuse");
        let worktree = Path::new("/work/ajax-sbx-recorded");
        task::save(&home, worktree, &sample_task("ajax-sbx-recorded")).unwrap();
        with_test_sandbox_home(&home, false, || {
            let refusal = program::sandboxed_program(Path::new("node"), &[], worktree, &[])
                .expect_err("recorded task must refuse host launch");
            assert!(refusal.to_string().contains("Docker Sandbox"), "{refusal}");
        });
    }

    #[test]
    fn harness_launch_refuses_a_recorded_task_before_missing_host_binary() {
        let home = scratch("harness-refuse");
        let worktree = Path::new("/work/ajax-sbx-harness");
        task::save(&home, worktree, &sample_task("ajax-sbx-harness")).unwrap();
        with_test_sandbox_home(&home, false, || {
            let error = program::sandboxed_harness_command(
                "ajax-definitely-not-installed-harness-agent",
                &[],
                worktree,
                &[],
            )
            .expect_err("refusal must beat missing host binary");
            assert_ne!(error.kind(), io::ErrorKind::NotFound, "{error}");
        });
    }

    mod commits_tests {
        use super::commits::{
            fetch_commits, schedule_fetch_commits, with_test_fetch_body, with_test_git_hook,
        };
        use super::*;
        use std::fs;
        use std::os::unix::process::ExitStatusExt;
        use std::process::{Command, Output, Stdio};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex as StdMutex};
        use std::time::Instant;

        fn scratch(name: &str) -> PathBuf {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/sbx-commits-tests")
                .join(name);
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("../.git"), "gitdir: /nonexistent/test-scratch\n").unwrap();
            dir
        }

        fn sample_task(sandbox: &str, main_checkout: PathBuf) -> task::SbxTask {
            task::SbxTask {
                sandbox: sandbox.to_string(),
                main_checkout,
                branch: "ajax/fix".to_string(),
                resources: SandboxConfig {
                    cpus: 4,
                    memory: "8g".to_string(),
                    browse_hosts: Vec::new(),
                },
                setup: None,
            }
        }

        fn git(dir: &Path, args: &[&str]) {
            let mut command = Command::new("git");
            ajax_core::adapters::clear_ambient_git_env(&mut command);
            let status = command
                .arg("-C")
                .arg(dir)
                .args(args)
                .stdin(Stdio::null())
                .status()
                .expect("git");
            assert!(status.success(), "git {:?} in {}", args, dir.display());
        }

        fn rev_parse(dir: &Path, reference: &str) -> String {
            let output = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["rev-parse", reference])
                .output()
                .expect("rev-parse");
            assert!(output.status.success());
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        }

        fn command_argv(command: &Command) -> Vec<String> {
            let mut argv = vec![command.get_program().to_string_lossy().into_owned()];
            argv.extend(
                command
                    .get_args()
                    .map(|arg| arg.to_string_lossy().into_owned()),
            );
            argv
        }

        #[test]
        fn separate_child_with_sbx_record_starts_no_git_command() {
            let root = scratch("separate-child-fetch");
            let main = root.join("main");
            fs::create_dir_all(&main).unwrap();
            git(&main, &["init", "-b", "main"]);
            git(&main, &["config", "user.email", "a@b.c"]);
            git(&main, &["config", "user.name", "a"]);
            let parent = root.join("parent-task");
            fs::create_dir_all(&parent).unwrap();
            git(&parent, &["init", "-b", "ajax/fix"]);
            git(&parent, &["config", "user.email", "a@b.c"]);
            git(&parent, &["config", "user.name", "a"]);
            let mut child_name = parent.file_name().unwrap().to_os_string();
            child_name.push(format!(
                "{}abcd1234",
                ajax_core::commands::child_worktree::DIR_SUFFIX
            ));
            let child = parent.parent().unwrap().join(child_name);
            fs::create_dir_all(&child).unwrap();
            let home = root.join("home");
            fs::create_dir_all(&home).unwrap();
            task::save(&home, &parent, &sample_task("ajax-one", main.clone())).unwrap();
            task::save(&home, &child, &sample_task("ajax-two", main.clone())).unwrap();
            let calls = Arc::new(AtomicUsize::new(0));
            let calls_in_hook = Arc::clone(&calls);
            with_test_git_hook(
                move |_| {
                    calls_in_hook.fetch_add(1, Ordering::SeqCst);
                    Ok(Output {
                        status: ExitStatusExt::from_raw(0),
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    })
                },
                || {
                    with_test_sandbox_home(&home, false, || {
                        fetch_commits(&child);
                    });
                },
            );
            assert_eq!(calls.load(Ordering::SeqCst), 0);
        }

        #[test]
        fn missing_record_starts_nothing() {
            let home = scratch("missing-record");
            let worktree = Path::new("/ajax-test-worktrees/no-record");
            let calls = Arc::new(AtomicUsize::new(0));
            let calls_in_hook = Arc::clone(&calls);
            with_test_git_hook(
                move |_| {
                    calls_in_hook.fetch_add(1, Ordering::SeqCst);
                    Ok(Output {
                        status: ExitStatusExt::from_raw(0),
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    })
                },
                || {
                    with_test_sandbox_home(&home, false, || {
                        fetch_commits(worktree);
                    });
                },
            );
            assert_eq!(calls.load(Ordering::SeqCst), 0);
        }

        #[test]
        fn host_fetch_moves_branch_refs_from_a_path_remote() {
            let root = scratch("real-fetch");
            let main = root.join("main");
            let sandbox = root.join("sandbox");
            fs::create_dir_all(&main).unwrap();
            fs::create_dir_all(&sandbox).unwrap();
            git(&main, &["init", "-b", "main"]);
            git(&sandbox, &["init", "-b", "main"]);
            git(&main, &["config", "user.email", "a@b.c"]);
            git(&main, &["config", "user.name", "a"]);
            git(&sandbox, &["config", "user.email", "a@b.c"]);
            git(&sandbox, &["config", "user.name", "a"]);
            fs::write(main.join("host.txt"), "host").unwrap();
            git(&main, &["add", "host.txt"]);
            git(&main, &["commit", "-m", "host"]);
            fs::write(sandbox.join("sandbox.txt"), "1").unwrap();
            git(&sandbox, &["checkout", "-b", "ajax/fix"]);
            git(&sandbox, &["add", "sandbox.txt"]);
            git(&sandbox, &["commit", "-m", "sandbox"]);
            let first_sha = rev_parse(&sandbox, "HEAD");
            git(
                &main,
                &[
                    "remote",
                    "add",
                    "sandbox-ajax-one",
                    &sandbox.display().to_string(),
                ],
            );
            let worktree = root.join("worktree");
            let home = root.join("home");
            fs::create_dir_all(&home).unwrap();
            task::save(&home, &worktree, &sample_task("ajax-one", main.clone())).unwrap();
            with_test_sandbox_home(&home, false, || {
                fetch_commits(&worktree);
            });
            assert_eq!(rev_parse(&main, "ajax/fix"), first_sha);
            assert_eq!(
                rev_parse(&main, "refs/remotes/sandbox-ajax-one/ajax/fix"),
                first_sha
            );

            git(&sandbox, &["commit", "--amend", "-m", "sandbox amended"]);
            let amended_sha = rev_parse(&sandbox, "HEAD");
            assert_ne!(amended_sha, first_sha);
            with_test_sandbox_home(&home, false, || {
                fetch_commits(&worktree);
            });
            assert_eq!(rev_parse(&main, "ajax/fix"), amended_sha);
            assert_eq!(
                rev_parse(&main, "refs/remotes/sandbox-ajax-one/ajax/fix"),
                amended_sha
            );
        }

        #[test]
        fn a_second_request_during_fetch_runs_exactly_one_more_fetch() {
            let worktree_path = scratch("dedup-fetch").join("worktree");
            let fetch_count = Arc::new(AtomicUsize::new(0));
            let fetch_count_body = Arc::clone(&fetch_count);
            let (first_started, first_started_rx) = std::sync::mpsc::channel();
            with_test_fetch_body(
                move |_| {
                    let started = fetch_count_body.fetch_add(1, Ordering::SeqCst);
                    if started == 0 {
                        let _ = first_started.send(());
                        std::thread::sleep(Duration::from_millis(200));
                    }
                },
                || {
                    schedule_fetch_commits(worktree_path.clone());
                    first_started_rx
                        .recv_timeout(Duration::from_secs(5))
                        .expect("first fetch started");
                    schedule_fetch_commits(worktree_path.clone());
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while fetch_count.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                },
            );
            assert_eq!(fetch_count.load(Ordering::SeqCst), 2);
        }

        #[test]
        fn exact_git_argv_matches_task_contract() {
            let home = scratch("argv-contract");
            let worktree = Path::new("/ajax-test-worktrees/sbx-argv");
            let main = Path::new("/main");
            task::save(
                &home,
                worktree,
                &sample_task("ajax-one", main.to_path_buf()),
            )
            .unwrap();
            let captured = Arc::new(StdMutex::new(Vec::new()));
            let captured_hook = Arc::clone(&captured);
            with_test_git_hook(
                move |command| {
                    captured_hook
                        .lock()
                        .expect("lock")
                        .push(command_argv(command));
                    Ok(Output {
                        status: ExitStatusExt::from_raw(0),
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    })
                },
                || {
                    with_test_sandbox_home(&home, false, || {
                        fetch_commits(worktree);
                    });
                },
            );
            let argv = captured.lock().expect("lock").pop().expect("argv");
            assert_eq!(
                argv,
                vec![
                    "git".to_string(),
                    "-C".to_string(),
                    "/main".to_string(),
                    "-c".to_string(),
                    "core.hooksPath=/dev/null".to_string(),
                    "fetch".to_string(),
                    "--no-tags".to_string(),
                    "--no-recurse-submodules".to_string(),
                    "sandbox-ajax-one".to_string(),
                    "+refs/heads/ajax/fix:refs/remotes/sandbox-ajax-one/ajax/fix".to_string(),
                    "+refs/heads/ajax/fix:refs/heads/ajax/fix".to_string(),
                ]
            );
        }
    }
}

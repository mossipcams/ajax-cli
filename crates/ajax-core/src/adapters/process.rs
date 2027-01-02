use std::{
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use super::command::{CommandMode, CommandOutput, CommandRunError, CommandRunner, CommandSpec};
use super::sbx::resolve_sbx;
use super::sbx_route;
use super::trusted_git;

pub const AMBIENT_GIT_ENV_VARS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

pub fn clear_ambient_git_env(process: &mut Command) {
    for variable in AMBIENT_GIT_ENV_VARS {
        process.env_remove(variable);
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProcessCommandRunner;

impl CommandRunner for ProcessCommandRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        let started = Instant::now();
        let (effective, sandbox) = match route_command(command) {
            Ok(routed) => routed,
            Err(message) => return Err(CommandRunError::SpawnFailed(message)),
        };
        let mut process = Command::new(&effective.program);
        process.args(&effective.args);
        if let Some(cwd) = &effective.cwd {
            process.current_dir(cwd);
        }
        apply_git_env(command, sandbox, &mut process);
        let mut outcome = match effective.mode {
            CommandMode::Capture => run_capture(process, command),
            CommandMode::InheritStdio => run_inherit_stdio(process),
        };
        if let Ok(output) = &mut outcome {
            if let Some(target) = command_target_path(command) {
                let home = std::env::var_os("HOME").map(PathBuf::from);
                if let Err(message) =
                    sbx_route::add_sandbox_worktrees(home.as_deref(), command, &target, output)
                {
                    return Err(CommandRunError::SpawnFailed(message));
                }
            }
        }
        let elapsed = started.elapsed();
        log_command_run(command, elapsed, &outcome);
        outcome
    }
}

fn route_command(command: &CommandSpec) -> Result<(CommandSpec, bool), String> {
    if sbx_route::is_tmux_command(command) {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        return Ok(
            sbx_route::route_terminal_window(home.as_deref(), command, resolve_sbx)?
                .unwrap_or_else(|| (command.clone(), false)),
        );
    }
    let Some(target) = command_target_path(command) else {
        return Ok((command.clone(), false));
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let routed = sbx_route::route(home.as_deref(), command, &target, resolve_sbx)?;
    Ok(routed.unwrap_or_else(|| (command.clone(), false)))
}

fn command_target_path(command: &CommandSpec) -> Option<PathBuf> {
    if command.program == "git" {
        Some(git_target_dir(command))
    } else {
        command.cwd.clone()
    }
}

fn apply_git_env(original: &CommandSpec, sandbox: bool, process: &mut Command) {
    if command_invokes_git(original) {
        clear_ambient_git_env(process);
        if sandbox {
            return;
        }
        trusted_git::disable_hooks(process);
    }
    if !sandbox && original.program == "git" {
        trusted_git::harden(process, &git_target_dir(original));
    }
}

fn log_command_run(
    command: &CommandSpec,
    elapsed: Duration,
    outcome: &Result<CommandOutput, CommandRunError>,
) {
    tracing::debug!(
        target: "ajax_core",
        program = %command.program,
        elapsed_ms = elapsed.as_millis(),
        status = ?outcome.as_ref().map(|output| output.status_code),
        "cmd"
    );
    if timing_logging_enabled() {
        eprintln!("{}", timing_log_line(command, elapsed));
    }
}

fn spawn_pipe_reader<R>(
    pipe: Option<R>,
    name: &str,
) -> Result<thread::JoinHandle<Vec<u8>>, CommandRunError>
where
    R: Read + Send + 'static,
{
    let mut reader =
        pipe.ok_or_else(|| CommandRunError::SpawnFailed(format!("missing {name} pipe")))?;
    Ok(thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = reader.read_to_end(&mut buffer);
        buffer
    }))
}

fn run_capture(
    mut process: Command,
    command: &CommandSpec,
) -> Result<CommandOutput, CommandRunError> {
    let Some(timeout) = command.timeout else {
        let output = process
            .output()
            .map_err(|error| CommandRunError::SpawnFailed(error.to_string()))?;
        return command_output(output.status, &output.stdout, &output.stderr);
    };

    let mut child = process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| CommandRunError::SpawnFailed(error.to_string()))?;

    let stdout_reader = spawn_pipe_reader(child.stdout.take(), "stdout")?;
    let stderr_reader = spawn_pipe_reader(child.stderr.take(), "stderr")?;

    let started = Instant::now();
    let mut status: Option<std::process::ExitStatus> = None;
    let status = loop {
        if status.is_none() {
            if let Some(exit_status) = child
                .try_wait()
                .map_err(|error| CommandRunError::SpawnFailed(error.to_string()))?
            {
                status = Some(exit_status);
            }
        }

        if let Some(status) = status {
            if stdout_reader.is_finished() && stderr_reader.is_finished() {
                break status;
            }
        }

        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CommandRunError::TimedOut {
                program: command.program.clone(),
                timeout,
            });
        }

        let remaining = timeout.saturating_sub(started.elapsed());
        thread::sleep(remaining.min(Duration::from_millis(5)));
    };

    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    command_output(status, &stdout, &stderr)
}

fn command_output(
    status: std::process::ExitStatus,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<CommandOutput, CommandRunError> {
    Ok(CommandOutput {
        status_code: status.code().ok_or(CommandRunError::MissingStatusCode)?,
        stdout: String::from_utf8_lossy(stdout).into_owned(),
        stderr: String::from_utf8_lossy(stderr).into_owned(),
    })
}

fn run_inherit_stdio(mut process: Command) -> Result<CommandOutput, CommandRunError> {
    let status = process
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|error| CommandRunError::SpawnFailed(error.to_string()))?;
    command_output(status, &[], &[])
}

fn git_target_dir(command: &CommandSpec) -> PathBuf {
    let cwd = command.cwd.clone();
    let base = cwd.or_else(|| std::env::current_dir().ok());
    let index = command.args.iter().position(|arg| arg == "-C");
    match index.and_then(|index| command.args.get(index + 1)) {
        Some(dir) => base.unwrap_or_default().join(dir),
        None => base.unwrap_or_default(),
    }
}

fn command_invokes_git(command: &CommandSpec) -> bool {
    command.program == "git"
        || (command.program == "sh"
            && command
                .args
                .iter()
                .any(|arg| arg.contains("git -C") || arg.contains("git -c ")))
}

fn timing_logging_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("AJAX_TIMING").is_some())
}

fn timing_log_line(command: &CommandSpec, elapsed: Duration) -> String {
    let mut args = command.args.join(" ");
    if args.len() > 80 {
        args = format!("{}…", args.chars().take(80).collect::<String>());
    }

    let ms = elapsed.as_millis();
    if !args.is_empty() {
        args.push(' ');
    }
    format!("ajax-timing: {} {args}{ms}ms", command.program)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{CommandRunError, CommandRunner, CommandSpec, ProcessCommandRunner};

    #[test]
    fn capture_command_times_out_when_configured() {
        let mut runner = ProcessCommandRunner;
        let command = CommandSpec::new("sleep", ["2"]).with_timeout(Duration::from_millis(50));

        let error = runner.run(&command).unwrap_err();

        assert!(matches!(
            error,
            CommandRunError::TimedOut {
                program,
                timeout,
            } if program == "sleep" && timeout == Duration::from_millis(50)
        ));
    }

    #[test]
    fn capture_command_completes_before_timeout() {
        let mut runner = ProcessCommandRunner;
        let command = CommandSpec::new("true", []).with_timeout(Duration::from_secs(5));

        let output = runner.run(&command).unwrap();

        assert_eq!(output.status_code, 0);
    }

    #[test]
    fn capture_command_with_timeout_drains_large_stdout() {
        let mut runner = ProcessCommandRunner;
        let bytes = 256 * 1024;
        let script = format!("import sys; sys.stdout.write('x' * {bytes})");
        let command = CommandSpec::new("python3", ["-c", script.as_str()])
            .with_timeout(Duration::from_secs(5));

        let output = runner.run(&command).unwrap();

        assert_eq!(output.status_code, 0);
        assert_eq!(output.stdout.len(), bytes);
        assert!(output.stdout.chars().all(|ch| ch == 'x'));
    }

    #[test]
    fn timed_out_command_does_not_block_follow_up_commands() {
        let mut runner = ProcessCommandRunner;
        let slow = CommandSpec::new("sleep", ["1"]).with_timeout(Duration::from_millis(25));
        let _ = runner.run(&slow).unwrap_err();

        let output = runner.run(&CommandSpec::new("true", [])).unwrap();

        assert_eq!(output.status_code, 0);
    }

    #[test]
    fn timed_out_command_is_terminated() {
        let root = std::env::temp_dir().join(format!(
            "ajax-timeout-kill-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let marker = root.join("marker");
        let script = format!("sleep 0.2; touch '{}'", marker.display());
        let mut runner = ProcessCommandRunner;
        let command =
            CommandSpec::new("sh", ["-c", script.as_str()]).with_timeout(Duration::from_millis(25));

        let error = runner.run(&command).unwrap_err();
        std::thread::sleep(Duration::from_millis(350));

        assert!(matches!(error, CommandRunError::TimedOut { .. }));
        assert!(
            !marker.exists(),
            "timed-out child continued running and created {}",
            marker.display()
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn timed_out_command_returns_while_background_child_holds_pipe_1866() {
        let mut runner = ProcessCommandRunner;
        let command = CommandSpec::new("sh", ["-c", "sleep 3 & wait"])
            .with_timeout(Duration::from_millis(100));
        let started = std::time::Instant::now();

        let error = runner.run(&command).unwrap_err();
        let elapsed = started.elapsed();

        assert!(matches!(error, CommandRunError::TimedOut { .. }));
        assert!(elapsed < Duration::from_secs(2), "elapsed: {elapsed:?}");
    }

    #[test]
    fn exited_command_with_pipe_held_by_background_child_times_out_1866() {
        let mut runner = ProcessCommandRunner;
        let command = CommandSpec::new("sh", ["-c", "sleep 3 & exit 0"])
            .with_timeout(Duration::from_millis(100));
        let started = std::time::Instant::now();

        let error = runner.run(&command).unwrap_err();
        let elapsed = started.elapsed();

        assert!(matches!(error, CommandRunError::TimedOut { .. }));
        assert!(elapsed < Duration::from_secs(2), "elapsed: {elapsed:?}");
    }

    #[test]
    fn timing_log_line_renders_program_args_and_elapsed_ms() {
        let command = CommandSpec::new("git", ["-C", "/repo/web", "fetch", "origin", "main"]);
        let elapsed = Duration::from_millis(1234);

        let line = super::timing_log_line(&command, elapsed);

        assert_eq!(
            line,
            "ajax-timing: git -C /repo/web fetch origin main 1234ms"
        );
    }

    #[test]
    fn run_emits_debug_log_with_program_and_elapsed_ms() {
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        struct CapturingWriter(Arc<Mutex<Vec<u8>>>);

        impl Write for CapturingWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let buffer = Arc::new(Mutex::new(Vec::new()));
        let writer = {
            let buffer = Arc::clone(&buffer);
            move || CapturingWriter(Arc::clone(&buffer))
        };
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(writer)
            .with_ansi(false)
            .with_target(false)
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            let mut runner = ProcessCommandRunner;
            let command = CommandSpec::new("true", []);
            runner.run(&command).unwrap();
        });

        let output = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
        assert!(
            output.contains("true") && output.contains("cmd"),
            "expected debug cmd log with program, got: {output}"
        );
        assert!(
            output.contains("elapsed_ms"),
            "expected elapsed_ms field in debug log, got: {output}"
        );
    }

    #[test]
    fn timing_log_line_truncates_long_argument_lists() {
        let command = CommandSpec::new(
            "git",
            [
                "-C",
                "/repo/web",
                "fetch",
                "origin",
                "main",
                "with",
                "an",
                "argument",
                "list",
                "that",
                "goes",
                "past",
                "eighty",
                "characters",
            ],
        );
        let elapsed = Duration::from_millis(1234);

        let line = super::timing_log_line(&command, elapsed);

        assert_eq!(
            line,
            "ajax-timing: git -C /repo/web fetch origin main with an argument list that goes past eighty chara… 1234ms"
        );
        assert!(line.contains(" 1234ms"));
        assert!(line.contains('…'));
    }

    fn git_with_cleared_env(args: &[&str]) -> std::process::Output {
        let mut command = std::process::Command::new("git");
        super::clear_ambient_git_env(&mut command);
        command
            .args(args)
            .output()
            .expect("git command should spawn")
    }

    fn poison_repo_config_with_bare_and_worktree(repo_path: &std::path::Path, worktree: &str) {
        let config_path = repo_path.join(".git/config");
        let mut config = std::fs::read_to_string(&config_path).expect("repo config should exist");
        config.push_str(&format!("\n\tbare = true\n\tworktree = {worktree}\n"));
        std::fs::write(config_path, config).expect("repo config should update");
    }

    #[test]
    fn sh_wrapped_git_with_c_ignores_inherited_git_dir() {
        let root = std::env::temp_dir().join(format!(
            "ajax-sh-git-c-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let repo = root.as_path();
        let repo_str = repo.to_str().unwrap();

        assert!(
            git_with_cleared_env(&["-C", repo_str, "init"])
                .status
                .success(),
            "git init failed"
        );
        assert!(git_with_cleared_env(&[
            "-C",
            repo_str,
            "config",
            "user.email",
            "test@example.com"
        ])
        .status
        .success());
        assert!(
            git_with_cleared_env(&["-C", repo_str, "config", "user.name", "test"])
                .status
                .success()
        );
        std::fs::write(repo.join("README.md"), "init\n").unwrap();
        assert!(git_with_cleared_env(&["-C", repo_str, "add", "README.md"])
            .status
            .success());
        assert!(
            git_with_cleared_env(&["-C", repo_str, "commit", "-m", "init"])
                .status
                .success(),
            "git commit failed"
        );
        poison_repo_config_with_bare_and_worktree(repo, "/tmp/ajax-fake-worktree");

        let git_dir = repo.join(".git");
        unsafe {
            std::env::set_var("GIT_DIR", &git_dir);
            std::env::set_var("GIT_WORK_TREE", repo);
        }

        let mut runner = ProcessCommandRunner;
        let command = CommandSpec::new(
            "sh",
            [
                "-c",
                "git -C \"$1\" status --porcelain=v1 --branch",
                "ajax-test-git-c",
                repo_str,
            ],
        );
        let output = runner.run(&command).unwrap();

        unsafe {
            std::env::remove_var("GIT_DIR");
            std::env::remove_var("GIT_WORK_TREE");
        }
        let _ = std::fs::remove_dir_all(root);

        assert_eq!(output.status_code, 0, "stderr: {}", output.stderr);
        assert!(
            !output
                .stderr
                .contains("core.bare and core.worktree do not make sense"),
            "stderr: {}",
            output.stderr
        );
    }
}

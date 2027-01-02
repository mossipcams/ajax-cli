use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::command::{CommandOutput, CommandSpec};
use super::sbx::task::{self, SbxTask};
use super::sbx::{exec_argv, SandboxExec};

pub(super) fn route(
    home: Option<&Path>,
    command: &CommandSpec,
    target: &Path,
    resolve: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<Option<(CommandSpec, bool)>, String> {
    let home = match home {
        Some(home) => home,
        None => return Ok(None),
    };
    if !target.is_absolute() {
        return Ok(None);
    }
    let Some((_, record)) = task::find(home, target)? else {
        return Ok(None);
    };
    if program_basename(&command.program) == "gh" {
        return Ok(Some((host_gh_command(command, &record), false)));
    }
    let sbx = resolve()?;
    Ok(Some((sandbox_command(command, target, &record, sbx), true)))
}

pub(super) fn is_tmux_command(command: &CommandSpec) -> bool {
    program_basename(&command.program) == "tmux"
}

pub(super) fn route_terminal_window(
    home: Option<&Path>,
    command: &CommandSpec,
    resolve: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<Option<(CommandSpec, bool)>, String> {
    let Some(home) = home else {
        return Ok(None);
    };
    let Some(path) = terminal_window_path(command) else {
        return Ok(None);
    };
    let Some(words) = super::sbx::shell::terminal_shell_args_with_resolver(home, &path, resolve)?
    else {
        return Ok(None);
    };
    let mut routed = command.clone();
    routed.args.extend(words);
    Ok(Some((routed, false)))
}

fn terminal_window_path(command: &CommandSpec) -> Option<PathBuf> {
    let verb = command.args.first()?;
    if verb != "new-session" && verb != "new-window" {
        return None;
    }
    let args = &command.args;
    if args.len() < 2 {
        return None;
    }
    let (flag, path) = (args.get(args.len() - 2)?, args.last()?);
    (flag == "-c").then(|| PathBuf::from(path))
}

pub(super) fn add_sandbox_worktrees(
    home: Option<&Path>,
    command: &CommandSpec,
    target: &Path,
    output: &mut CommandOutput,
) -> Result<(), String> {
    if output.status_code != 0 || !is_git_worktree_list_porcelain(command) {
        return Ok(());
    }
    let Some(home) = home else {
        return Ok(());
    };
    let records = task::list(home)?;
    let mut already: HashSet<String> = output
        .stdout
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(str::to_string)
        .collect();
    for (folder, record) in records {
        if !same_path(&record.main_checkout, target) {
            continue;
        }
        let path = folder.display().to_string();
        if already.contains(&path) {
            continue;
        }
        if !output.stdout.is_empty() && !output.stdout.ends_with('\n') {
            output.stdout.push('\n');
        }
        if !output.stdout.is_empty() && !output.stdout.ends_with("\n\n") {
            output.stdout.push('\n');
        }
        output.stdout.push_str(&format!(
            "worktree {path}\nHEAD 0000000000000000000000000000000000000000\nbranch refs/heads/{}\n\n",
            record.branch
        ));
        already.insert(path);
    }
    Ok(())
}

fn is_git_worktree_list_porcelain(command: &CommandSpec) -> bool {
    if program_basename(&command.program) != "git" {
        return false;
    }
    if !command.args.iter().any(|arg| arg == "--porcelain") {
        return false;
    }
    command
        .args
        .windows(2)
        .any(|window| window[0] == "worktree" && window[1] == "list")
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn program_basename(program: &str) -> &str {
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program)
}

fn host_gh_command(command: &CommandSpec, record: &SbxTask) -> CommandSpec {
    CommandSpec {
        program: command.program.clone(),
        args: command.args.clone(),
        cwd: Some(record.main_checkout.clone()),
        mode: command.mode,
        timeout: command.timeout,
    }
}

fn sandbox_command(
    command: &CommandSpec,
    target: &Path,
    record: &SbxTask,
    sbx: PathBuf,
) -> CommandSpec {
    let inner_program = inner_program_name(&command.program);
    let workdir = command.cwd.as_deref().unwrap_or(target);
    let exec = SandboxExec {
        name: &record.sandbox,
        tty: false,
        workdir: Some(workdir),
        env: &[],
        env_file: None,
        program: inner_program,
        args: &command.args,
    };
    CommandSpec {
        program: sbx.display().to_string(),
        args: exec_argv(&exec),
        cwd: None,
        mode: command.mode,
        timeout: command.timeout,
    }
}

fn inner_program_name(program: &str) -> &str {
    let path = Path::new(program);
    if path.is_absolute() {
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(program)
    } else {
        program
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::adapters::command::{CommandMode, CommandOutput};
    use crate::adapters::sbx::task;
    use crate::config::SandboxConfig;

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-route-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_task(sandbox: &str, main_checkout: &Path) -> SbxTask {
        SbxTask {
            sandbox: sandbox.to_string(),
            main_checkout: main_checkout.to_path_buf(),
            branch: "ajax/fix".to_string(),
            resources: SandboxConfig {
                cpus: 4,
                memory: "8g".to_string(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        }
    }

    fn save_record(home: &Path, worktree: &Path, sandbox: &str, main: &Path) {
        task::save(home, worktree, &sample_task(sandbox, main)).unwrap();
    }

    const SBX: &str = "/usr/bin/sbx";

    #[test]
    fn unrecorded_folder_is_not_routed() {
        let home = scratch("unrecorded");
        let target = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-none");
        let command = CommandSpec::new("git", ["status"]);
        assert_eq!(
            route(Some(&home), &command, target, || Ok(PathBuf::from(SBX))).unwrap(),
            None
        );
    }

    #[test]
    fn git_with_relative_c_and_cwd_uses_cwd_for_workdir_flag() {
        let home = scratch("git-rel-c");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let command = CommandSpec::new("git", ["-C", "sub", "status"]).with_cwd(wt);
        let (routed, sandbox) = route(Some(&home), &command, &wt.join("sub"), || {
            Ok(PathBuf::from(SBX))
        })
        .unwrap()
        .unwrap();
        assert!(sandbox);
        let workdir = wt.display().to_string();
        assert_eq!(routed.program, SBX);
        assert_eq!(
            routed.args,
            [
                "--no-input",
                "exec",
                "-i",
                "-w",
                workdir.as_str(),
                "ajax-fix",
                "git",
                "-C",
                "sub",
                "status",
            ]
            .map(str::to_string)
            .to_vec()
        );
    }

    #[test]
    fn git_with_c_workdir_keeps_exact_argv() {
        let home = scratch("git-c");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let command = CommandSpec::new(
            "git",
            [
                "-C",
                "/Users/matt/Projects/ajax-cli__worktrees/ajax-fix",
                "status",
            ],
        );
        let (routed, sandbox) = route(Some(&home), &command, wt, || Ok(PathBuf::from(SBX)))
            .unwrap()
            .unwrap();
        assert!(sandbox);
        let workdir = wt.display().to_string();
        assert_eq!(routed.program, SBX);
        assert_eq!(
            routed.args,
            [
                "--no-input",
                "exec",
                "-i",
                "-w",
                workdir.as_str(),
                "ajax-fix",
                "git",
                "-C",
                "/Users/matt/Projects/ajax-cli__worktrees/ajax-fix",
                "status",
            ]
            .map(str::to_string)
            .to_vec()
        );
    }

    #[test]
    fn sh_c_with_cwd_in_task_subfolder() {
        let home = scratch("sh-sub");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        let sub = wt.join("crates/core");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let command = CommandSpec::new("sh", ["-c", "pwd"]).with_cwd(&sub);
        let (routed, sandbox) = route(Some(&home), &command, &sub, || Ok(PathBuf::from(SBX)))
            .unwrap()
            .unwrap();
        assert!(sandbox);
        let workdir = sub.display().to_string();
        assert_eq!(routed.program, SBX);
        assert_eq!(
            routed.args,
            [
                "--no-input",
                "exec",
                "-i",
                "-w",
                workdir.as_str(),
                "ajax-fix",
                "sh",
                "-c",
                "pwd",
            ]
            .map(str::to_string)
            .to_vec()
        );
    }

    #[test]
    fn gh_uses_main_checkout_and_never_calls_resolve() {
        let home = scratch("gh");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        let main = Path::new("/Users/matt/Projects/web");
        save_record(&home, wt, "ajax-fix", main);
        let command = CommandSpec::new("gh", ["pr", "list"]).with_cwd(wt);
        let calls = AtomicUsize::new(0);
        let (routed, sandbox) = route(Some(&home), &command, wt, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(PathBuf::from(SBX))
        })
        .unwrap()
        .unwrap();
        assert!(!sandbox);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(routed.program, "gh");
        assert_eq!(routed.args, vec!["pr", "list"]);
        assert_eq!(routed.cwd.as_deref(), Some(main));
    }

    #[test]
    fn similar_folder_name_is_not_routed() {
        let home = scratch("similar");
        let task = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-task");
        let other = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-task-2");
        save_record(
            &home,
            task,
            "ajax-task",
            Path::new("/Users/matt/Projects/web"),
        );
        let command = CommandSpec::new("git", ["status"]).with_cwd(other);
        assert_eq!(
            route(Some(&home), &command, other, || Ok(PathBuf::from(SBX))).unwrap(),
            None
        );
    }

    #[test]
    fn unreadable_record_is_err() {
        let home = scratch("unreadable");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let dir = home.join(".config/ajax/sbx");
        let path = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        fs::write(&path, "{not json").unwrap();
        let command = CommandSpec::new("git", ["status"]);
        assert!(route(Some(&home), &command, wt, || Ok(PathBuf::from(SBX))).is_err());
    }

    #[test]
    fn resolve_error_is_err() {
        let home = scratch("resolve-err");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let command = CommandSpec::new("git", ["status"]);
        let err = route(Some(&home), &command, wt, || Err("missing sbx".to_string())).unwrap_err();
        assert_eq!(err, "missing sbx");
    }

    #[test]
    fn mode_and_timeout_kept() {
        let home = scratch("mode-timeout");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let timeout = Duration::from_secs(42);
        let command = CommandSpec::new("cargo", ["test"])
            .with_mode(CommandMode::InheritStdio)
            .with_timeout(timeout);
        let (routed, _) = route(Some(&home), &command, wt, || Ok(PathBuf::from(SBX)))
            .unwrap()
            .unwrap();
        assert_eq!(routed.mode, CommandMode::InheritStdio);
        assert_eq!(routed.timeout, Some(timeout));
    }

    #[test]
    fn tmux_new_session_in_recorded_task_gets_sandbox_shell() {
        let home = scratch("tmux-new-session");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let command = CommandSpec::new(
            "tmux",
            [
                "new-session",
                "-d",
                "-s",
                "ajax-web-fix",
                "-n",
                "task",
                "-c",
                "/Users/matt/Projects/ajax-cli__worktrees/ajax-fix",
            ],
        );
        let (routed, sandbox) =
            route_terminal_window(Some(&home), &command, || Ok(PathBuf::from(SBX)))
                .unwrap()
                .unwrap();
        assert!(!sandbox);
        assert_eq!(routed.program, "tmux");
        assert_eq!(&routed.args[..command.args.len()], &command.args[..]);
        assert_eq!(
            routed.args[command.args.len()..],
            crate::adapters::sbx::shell::terminal_shell_words(
                Path::new(SBX),
                &sample_task("ajax-fix", Path::new("/Users/matt/Projects/web")),
                wt
            )[..]
        );
    }

    #[test]
    fn tmux_new_window_in_recorded_task_gets_sandbox_shell() {
        let home = scratch("tmux-new-window");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let command = CommandSpec::new(
            "tmux",
            [
                "new-window",
                "-t",
                "ajax-web-fix:",
                "-n",
                "task",
                "-c",
                "/Users/matt/Projects/ajax-cli__worktrees/ajax-fix",
            ],
        );
        let (routed, sandbox) =
            route_terminal_window(Some(&home), &command, || Ok(PathBuf::from(SBX)))
                .unwrap()
                .unwrap();
        assert!(!sandbox);
        assert_eq!(routed.args[..command.args.len()].to_vec(), command.args);
        assert!(
            routed.args[command.args.len()..].starts_with(&["sh".to_string(), "-c".to_string()])
        );
    }

    #[test]
    fn tmux_command_with_own_command_is_unchanged() {
        let home = scratch("tmux-own-command");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let command = CommandSpec::new(
            "tmux",
            [
                "new-session",
                "-d",
                "-s",
                "ajax-web-fix",
                "-n",
                "task",
                "-c",
                "/Users/matt/Projects/ajax-cli__worktrees/ajax-fix",
                "sh",
                "-c",
                "exec \"${SHELL:-/bin/sh}\" -l",
            ],
        );
        assert_eq!(
            route_terminal_window(Some(&home), &command, || panic!("must not resolve")),
            Ok(None)
        );
    }

    #[test]
    fn tmux_kill_window_is_unchanged() {
        let home = scratch("tmux-kill-window");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let command = CommandSpec::new("tmux", ["kill-window", "-t", "ajax-web-fix:task"]);
        assert_eq!(
            route_terminal_window(Some(&home), &command, || panic!("must not resolve")),
            Ok(None)
        );
    }

    #[test]
    fn tmux_damaged_record_is_an_error() {
        let home = scratch("tmux-damaged");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        save_record(&home, wt, "ajax-fix", Path::new("/Users/matt/Projects/web"));
        let dir = home.join(".config/ajax/sbx");
        let path = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        fs::write(&path, "{not json").unwrap();
        let command = CommandSpec::new(
            "tmux",
            [
                "new-session",
                "-d",
                "-s",
                "ajax-web-fix",
                "-n",
                "task",
                "-c",
                "/Users/matt/Projects/ajax-cli__worktrees/ajax-fix",
            ],
        );
        assert!(route_terminal_window(Some(&home), &command, || Ok(PathBuf::from(SBX))).is_err());
    }

    #[test]
    fn add_sandbox_worktrees_appends_matching_tasks() {
        use crate::adapters::git::GitAdapter;

        let home = scratch("wt-append");
        let main = Path::new("/Users/matt/Projects/web");
        let wt_one = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-one");
        let wt_two = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-two");
        let other_main = Path::new("/Users/matt/Projects/other");
        let wt_other = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-other");
        let mut task_one = sample_task("ajax-one", main);
        task_one.branch = "ajax/one".to_string();
        let mut task_two = sample_task("ajax-two", main);
        task_two.branch = "ajax/two".to_string();
        let mut task_other = sample_task("ajax-other", other_main);
        task_other.branch = "ajax/other".to_string();
        task::save(&home, wt_one, &task_one).unwrap();
        task::save(&home, wt_two, &task_two).unwrap();
        task::save(&home, wt_other, &task_other).unwrap();

        let mut output = CommandOutput {
            status_code: 0,
            stdout: "worktree /Users/matt/Projects/web\nHEAD abc\nbranch refs/heads/main\n\n"
                .to_string(),
            stderr: String::new(),
        };
        let list = CommandSpec::new("git", ["worktree", "list", "--porcelain"]);
        add_sandbox_worktrees(Some(&home), &list, main, &mut output).unwrap();

        let worktrees = GitAdapter::parse_worktrees(&output.stdout);
        assert_eq!(worktrees.len(), 3);
        assert!(worktrees.iter().any(|entry| {
            entry.path == wt_one.display().to_string()
                && entry.branch.as_deref() == Some("ajax/one")
        }));
        assert!(worktrees.iter().any(|entry| {
            entry.path == wt_two.display().to_string()
                && entry.branch.as_deref() == Some("ajax/two")
        }));
        assert!(!worktrees
            .iter()
            .any(|entry| entry.path == wt_other.display().to_string()));
    }

    #[test]
    fn add_sandbox_worktrees_noop_when_not_applicable() {
        let home = scratch("wt-noop");
        let main = Path::new("/Users/matt/Projects/web");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-one");
        save_record(&home, wt, "ajax-one", main);
        let list = CommandSpec::new("git", ["worktree", "list", "--porcelain"]);
        let before = "existing\n".to_string();
        let mut non_listing = CommandOutput {
            status_code: 0,
            stdout: before.clone(),
            stderr: String::new(),
        };
        add_sandbox_worktrees(
            Some(&home),
            &CommandSpec::new("git", ["status"]),
            main,
            &mut non_listing,
        )
        .unwrap();
        assert_eq!(non_listing.stdout, before);
        let partial = "partial\n".to_string();
        let mut failed = CommandOutput {
            status_code: 1,
            stdout: partial.clone(),
            stderr: String::new(),
        };
        add_sandbox_worktrees(Some(&home), &list, main, &mut failed).unwrap();
        assert_eq!(failed.stdout, partial);
        let listed = format!(
            "worktree {}\nHEAD abc\nbranch refs/heads/main\n\n",
            wt.display()
        );
        let mut duplicate = CommandOutput {
            status_code: 0,
            stdout: listed.clone(),
            stderr: String::new(),
        };
        add_sandbox_worktrees(Some(&home), &list, main, &mut duplicate).unwrap();
        assert_eq!(duplicate.stdout, listed);
    }
}

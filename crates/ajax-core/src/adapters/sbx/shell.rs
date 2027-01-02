use std::path::{Path, PathBuf};

use super::task::{self, SbxTask};
use super::{exec_argv, resolve_sbx, SandboxExec};

pub const WRAPPER: &str = "\"$@\"\nstatus=$?\nif [ \"$status\" -ne 0 ]; then\n  printf '%s\\n' 'Sandbox shell ended. Reopen the Terminal to try again.'\n  read -r _\nfi\nexit \"$status\"";

pub fn terminal_shell_args(home: &Path, path: &Path) -> Result<Option<Vec<String>>, String> {
    terminal_shell_args_with_resolver(home, path, resolve_sbx)
}

pub(crate) fn terminal_shell_args_with_resolver(
    home: &Path,
    path: &Path,
    resolve: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<Option<Vec<String>>, String> {
    let Some((_, record)) = task::find(home, path)? else {
        return Ok(None);
    };
    let sbx = resolve()?;
    Ok(Some(terminal_shell_words(&sbx, &record, path)))
}

pub(crate) fn terminal_shell_words(sbx: &Path, record: &SbxTask, path: &Path) -> Vec<String> {
    let exec = SandboxExec {
        name: &record.sandbox,
        tty: true,
        workdir: Some(path),
        env: &[],
        env_file: None,
        program: "bash",
        args: &["-l".to_string()],
    };
    let mut words = vec![
        "sh".to_string(),
        "-c".to_string(),
        WRAPPER.to_string(),
        "sh".to_string(),
        sbx.display().to_string(),
    ];
    words.extend(exec_argv(&exec));
    words
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    use super::*;
    use crate::config::SandboxConfig;

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-shell-tests")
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

    #[test]
    fn recorded_task_returns_exact_words() {
        let home = scratch("recorded");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-fix");
        task::save(
            &home,
            wt,
            &sample_task("ajax-fix", Path::new("/Users/matt/Projects/web")),
        )
        .unwrap();
        let words =
            terminal_shell_args_with_resolver(&home, wt, || Ok(PathBuf::from("/usr/bin/sbx")))
                .unwrap()
                .expect("recorded task");
        assert_eq!(
            words,
            vec![
                "sh",
                "-c",
                WRAPPER,
                "sh",
                "/usr/bin/sbx",
                "--no-input",
                "exec",
                "-i",
                "-t",
                "-w",
                "/Users/matt/Projects/ajax-cli__worktrees/ajax-fix",
                "ajax-fix",
                "bash",
                "-l",
            ]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn unrecorded_task_returns_none_without_resolving() {
        let home = scratch("unrecorded");
        let wt = Path::new("/Users/matt/Projects/ajax-cli__worktrees/ajax-none");
        assert_eq!(
            terminal_shell_args_with_resolver(&home, wt, || panic!("must not resolve")),
            Ok(None)
        );
    }

    #[test]
    fn wrapper_reports_failure_and_waits_for_enter() {
        let dir = scratch("wrapper");
        let fake = dir.join("fake");
        fs::write(&fake, "#!/bin/sh\nexit 3\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let output = Command::new("sh")
            .args(["-c", WRAPPER, "sh", &fake.display().to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut child = output;
        use std::io::Write as _;
        child.stdin.take().unwrap().write_all(b"\n").unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(3));
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            stdout.lines().collect::<Vec<_>>(),
            vec!["Sandbox shell ended. Reopen the Terminal to try again."]
        );
    }
}

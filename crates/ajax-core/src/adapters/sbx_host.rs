use std::path::{Path, PathBuf};

use super::sandbox::{apply_child_cargo_limits, DockerHost};
use super::sbx::{
    self,
    launch::{sbx_command, SbxLaunch},
};
use crate::commands::child_worktree;

#[allow(clippy::too_many_arguments, reason = "launch inputs")]
pub fn sbx_command_for_host(
    host: &DockerHost,
    program: &str,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    tty: bool,
    read_only: bool,
    instance: &str,
) -> Result<Option<(PathBuf, Vec<String>)>, String> {
    let Some(home) = host.home.as_deref() else {
        return Ok(None);
    };
    let Some((task_folder, task)) = sbx::task::find(home, cwd)? else {
        return Ok(None);
    };
    let sbx = sbx::resolve_sbx()?;
    let run = sbx::run::run_id(cwd, &host.boot_id, instance);
    let mut env: Vec<(String, String)> = env.to_vec();
    if child_worktree::parent_worktree(cwd).is_some() {
        apply_child_cargo_limits(&mut env);
    }
    let launch = SbxLaunch {
        task: &task,
        home,
        task_folder: &task_folder,
        program,
        args,
        cwd,
        env: &env,
        tty,
        read_only,
        run: &run,
    };
    sbx_command(&sbx, &launch, host.run).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::docker_sandbox::task_key;
    use crate::adapters::sandbox::docker_command;
    use crate::config::SandboxConfig;
    use std::fs;
    use std::io;
    use std::process::Output;

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-host-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn panicking_resolve() -> Result<PathBuf, String> {
        panic!("docker resolve must not be called");
    }

    fn panicking_run(_: &Path, _: &[&str]) -> io::Result<Output> {
        panic!("docker run must not be called");
    }

    fn failing_run(_: &Path, _: &[&str]) -> io::Result<Output> {
        Err(io::Error::new(io::ErrorKind::NotFound, "sbx runner failed"))
    }

    fn host(home: Option<PathBuf>, run: fn(&Path, &[&str]) -> io::Result<Output>) -> DockerHost {
        DockerHost {
            resolve: panicking_resolve,
            run,
            home,
            store: None,
            uid: 501,
            gid: 20,
            pass_gh_token: false,
            boot_id: "boot-test".to_string(),
            server: "server-test".to_string(),
        }
    }

    fn sample_task() -> crate::adapters::sbx::task::SbxTask {
        crate::adapters::sbx::task::SbxTask {
            sandbox: "ajax-test".to_string(),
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
    fn docker_command_with_record_never_reaches_docker_and_sbx_error_mentions_sbx() {
        let home = scratch("record");
        let cwd = Path::new("/work/task");
        sbx::task::save(&home, cwd, &sample_task()).unwrap();
        let host = host(Some(home), failing_run);
        let err = docker_command(&host, "claude", &[], cwd, &[], &[], false, false).unwrap_err();
        assert!(err.contains("sbx"), "{err}");
    }

    #[test]
    fn docker_command_with_damaged_record_is_err_naming_file_and_calls_nothing() {
        let home = scratch("damaged");
        let cwd = Path::new("/work/task");
        let path = home.join(".config/ajax/sbx").join(task_key(cwd));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not json").unwrap();
        let host = host(Some(home), panicking_run);
        let err = docker_command(&host, "claude", &[], cwd, &[], &[], false, false).unwrap_err();
        assert!(err.contains(&path.display().to_string()), "{err}");
    }

    #[test]
    fn no_record_gives_none() {
        let home = scratch("no-record");
        let host = host(Some(home), panicking_run);
        let result = sbx_command_for_host(
            &host,
            "claude",
            &[],
            Path::new("/work/task"),
            &[],
            false,
            false,
            "instance-1",
        );
        assert_eq!(result.unwrap(), None);
    }

    static CHILD_LAUNCH_CALLS: std::sync::Mutex<Vec<Vec<String>>> =
        std::sync::Mutex::new(Vec::new());

    fn child_launch_run(_: &Path, argv: &[&str]) -> io::Result<Output> {
        use std::os::unix::process::ExitStatusExt;
        use std::process::{ExitStatus, Output};
        CHILD_LAUNCH_CALLS
            .lock()
            .unwrap()
            .push(argv.iter().map(|part| (*part).to_string()).collect());
        let stdout = if argv.len() >= 3 && argv[0] == "--no-input" && argv[1] == "ls" {
            br#"[{"name":"ajax-test"}]"#.to_vec()
        } else {
            Vec::new()
        };
        Ok(Output {
            status: ExitStatus::from_raw(0),
            stdout,
            stderr: Vec::new(),
        })
    }

    #[test]
    fn child_launch_execs_in_parent_sandbox_with_child_workdir() {
        let home = scratch("child-launch");
        let parent = Path::new("/work/parent-task");
        let child = Path::new("/work/parent-task__delegate-run1");
        sbx::task::save(&home, parent, &sample_task()).unwrap();
        CHILD_LAUNCH_CALLS.lock().unwrap().clear();
        let host = DockerHost {
            resolve: panicking_resolve,
            run: child_launch_run,
            home: Some(home),
            store: None,
            uid: 501,
            gid: 20,
            pass_gh_token: false,
            boot_id: "boot-test".to_string(),
            server: "server-test".to_string(),
        };
        let path = std::env::var_os("PATH").unwrap_or_default();
        let fake = scratch("child-launch/bin");
        std::fs::create_dir_all(&fake).unwrap();
        let sbx_bin = fake.join("sbx");
        std::fs::write(&sbx_bin, "#!/bin/sh\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sbx_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", fake.display(), path.to_string_lossy());
        let old_path = std::env::var_os("PATH");
        std::env::set_var("PATH", &path);
        let result =
            sbx_command_for_host(&host, "claude", &[], child, &[], false, false, "instance-1");
        if let Some(old) = old_path {
            std::env::set_var("PATH", old);
        }
        let Some((_, argv)) = result.unwrap() else {
            panic!("expected sbx routing for delegate child");
        };
        let workdir = child.display().to_string();
        let mut saw_workdir = false;
        for (index, arg) in argv.iter().enumerate() {
            if arg == "-w" && argv.get(index + 1).map(String::as_str) == Some(workdir.as_str()) {
                saw_workdir = true;
            }
        }
        assert!(saw_workdir, "argv missing child workdir: {argv:?}");
        assert!(argv.iter().any(|arg| arg == "ajax-test"));
        let calls = CHILD_LAUNCH_CALLS.lock().unwrap();
        assert!(calls
            .iter()
            .any(|argv| { argv.iter().any(|part| part.contains("/work/parent-task")) }));
    }

    #[test]
    fn home_none_gives_none() {
        let host = host(None, panicking_run);
        let result = sbx_command_for_host(
            &host,
            "claude",
            &[],
            Path::new("/work/task"),
            &[],
            false,
            false,
            "instance-1",
        );
        assert_eq!(result.unwrap(), None);
    }
}

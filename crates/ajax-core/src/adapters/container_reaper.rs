use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::sbx::launch;

/// Force-removes the launched container when dropped so killing the `docker run` client never leaves the agent running.
pub struct ContainerReaper {
    program: PathBuf,
    args: Vec<String>,
}

impl ContainerReaper {
    pub fn for_launch(program: &std::path::Path, argv: &[String]) -> Option<Self> {
        if let Some(args) = launch::stop_argv(argv) {
            return Some(Self {
                program: program.to_path_buf(),
                args,
            });
        }
        let index = argv.iter().position(|arg| arg == "--name")?;
        Some(Self {
            program: program.to_path_buf(),
            args: vec![
                "rm".to_string(),
                "-f".to_string(),
                argv.get(index + 1)?.clone(),
            ],
        })
    }
}

impl Drop for ContainerReaper {
    fn drop(&mut self) {
        let _ = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::sbx::SandboxExec;
    use std::path::Path;

    #[test]
    fn container_reaper_for_launch_reads_the_name_flag() {
        let argv = ["run", "--rm", "--name", "ajax-k-1", "img"]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
        let reaper = ContainerReaper::for_launch(Path::new("/ajax-test-docker-missing"), &argv)
            .expect("reaper from launch argv");
        assert_eq!(reaper.program, PathBuf::from("/ajax-test-docker-missing"));
        assert_eq!(
            reaper.args,
            vec!["rm".to_string(), "-f".to_string(), "ajax-k-1".to_string()]
        );

        let no_name = ["run", "img"]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
        assert!(
            ContainerReaper::for_launch(Path::new("/ajax-test-docker-missing"), &no_name).is_none()
        );

        let trailing_name = ["run", "--name"]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
        assert!(ContainerReaper::for_launch(
            Path::new("/ajax-test-docker-missing"),
            &trailing_name
        )
        .is_none());
    }

    #[test]
    fn container_reaper_for_launch_uses_sbx_stop_args() {
        let env = vec![("AJAX_SBX_RUN".to_string(), "run-1".to_string())];
        let args: Vec<String> = Vec::new();
        let argv = crate::adapters::sbx::exec_argv(&SandboxExec {
            name: "ajax-test",
            tty: false,
            workdir: Some(Path::new("/work/task")),
            env: &env,
            env_file: None,
            program: "claude",
            args: &args,
        });
        let expected = launch::stop_argv(&argv).expect("sbx stop args");
        let reaper = ContainerReaper::for_launch(Path::new("/usr/local/bin/sbx"), &argv)
            .expect("reaper from sbx argv");
        assert_eq!(reaper.program, PathBuf::from("/usr/local/bin/sbx"));
        assert_eq!(reaper.args, expected);
    }
}

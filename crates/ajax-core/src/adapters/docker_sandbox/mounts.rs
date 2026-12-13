use std::path::{Path, PathBuf};

use super::DockerLaunch;

pub fn bind_mount(path: &Path, read_only: bool) -> String {
    let path = path.display().to_string();
    if read_only {
        format!("{path}:{path}:ro")
    } else {
        format!("{path}:{path}")
    }
}

pub fn extra_read_write<'a>(launch: &'a DockerLaunch<'_>) -> Vec<&'a PathBuf> {
    launch
        .extra_read_write
        .iter()
        .filter(|path| {
            !launch.worktree_read_only
                || (!path.starts_with(launch.cwd)
                    && launch
                        .git_common_dir
                        .is_none_or(|common| !path.starts_with(common)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::docker_sandbox::{docker_argv, task_key, DockerLaunch};

    const HOME: &str = "/Users/matt";
    const CWD: &str = "/Users/matt/Projects/ajax-cli__worktrees/ajax-docker-sandboxes";
    const COMMON: &str = "/Users/matt/Projects/ajax-cli/.git";
    const KEY: &str = "ajax-docker-sandboxes-1576734c";
    const IMAGE: &str = "ajax-agent:test";
    const INSTANCE: &str = "1f-2";
    const SERVER: &str = "5a1c0e2f9b3d4e61";
    const RELAY: &str = "127.0.0.1:4242";

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    fn sample<'a>(
        args: &'a [String],
        extra_read_write: &'a [PathBuf],
        worktree_read_only: bool,
    ) -> DockerLaunch<'a> {
        DockerLaunch {
            home: Path::new(HOME),
            uid: 501,
            gid: 20,
            cwd: Path::new(CWD),
            git_common_dir: Some(Path::new(COMMON)),
            extra_read_write,
            boot_id: "boot-1",
            server: SERVER,
            instance: INSTANCE,
            tty: false,
            pass_gh_token: false,
            ssh_agent_relay: Some(RELAY),
            image: IMAGE,
            program: "claude",
            args,
            env: &[],
            worktree_read_only,
        }
    }

    #[test]
    fn bind_mount_marks_read_only_without_touching_read_write() {
        let path = Path::new("/tmp/wt");
        assert_eq!(bind_mount(path, false), "/tmp/wt:/tmp/wt");
        assert_eq!(bind_mount(path, true), "/tmp/wt:/tmp/wt:ro");
    }

    #[test]
    fn extra_read_write_paths_inside_the_worktree_are_dropped_when_read_only() {
        let inside_cwd = PathBuf::from(format!("{CWD}/events"));
        let inside_common = PathBuf::from(format!("{COMMON}/ajax"));
        let outside = PathBuf::from("/var/folders/ajax/events");
        let extra = [inside_cwd, inside_common, outside.clone()];
        let args = words("-p hi");

        let read_only = sample(&args, &extra, true);
        assert_eq!(extra_read_write(&read_only), vec![&outside]);

        let read_write = sample(&args, &extra, false);
        assert_eq!(
            extra_read_write(&read_write),
            extra.iter().collect::<Vec<_>>()
        );
    }

    #[test]
    fn read_only_delegate_launch_mounts_worktree_and_git_common_dir_read_only() {
        let args = words("-p hi");
        let extra = [PathBuf::from(format!("{CWD}/events"))];
        let launch = sample(&args, &extra, true);
        let argv = docker_argv(&launch, |_| true);
        let expected = words(&format!(
            "run --rm -i --init --user 501:20 --network host --name ajax-{KEY}-{INSTANCE} \
             --label ajax.boot=boot-1 --label ajax.task_key={KEY} --label ajax.server={SERVER} --label ajax.worktree={CWD} -e HOME={HOME} \
             -e AJAX_SSH_AGENT_RELAY={RELAY} -w {CWD} -v ajax-agent-home:{HOME} \
             -v ajax-rustup:/opt/rustup -v ajax-cargo-registry:/opt/cargo/registry \
             -v ajax-cargo-git:/opt/cargo/git -v {CWD}:{CWD}:ro -v {COMMON}:{COMMON}:ro \
             -v ajax-target-{KEY}:{CWD}/target -v ajax-node-modules-{KEY}:{CWD}/node_modules \
             -v {HOME}/.claude:{HOME}/.claude -v {HOME}/.codex:{HOME}/.codex \
             -v {HOME}/.cursor:{HOME}/.cursor -v {HOME}/.config/gh:{HOME}/.config/gh:ro \
             -v {HOME}/Projects/ajax-model-router:{HOME}/Projects/ajax-model-router:ro \
             -v {HOME}/.agents/skills:{HOME}/.agents/skills:ro \
             -v {HOME}/Projects/AGENTS.md:{HOME}/Projects/AGENTS.md:ro \
             -v {HOME}/Projects/agents.md:{HOME}/Projects/agents.md:ro \
             -v {HOME}/Projects/CLAUDE.md:{HOME}/Projects/CLAUDE.md:ro \
             -v {HOME}/Projects/.claude:{HOME}/Projects/.claude:ro \
             -v {HOME}/Projects/.codex:{HOME}/Projects/.codex:ro \
             -v {HOME}/Projects/scripts:{HOME}/Projects/scripts:ro \
             -v {HOME}/.gitconfig:{HOME}/.gitconfig:ro \
             -v {HOME}/.ajax-router:{HOME}/.ajax-router -v {HOME}/.pi/agent:{HOME}/.pi/agent \
             -v {HOME}/.local/share/opencode:{HOME}/.local/share/opencode \
             -v {HOME}/.config/opencode:{HOME}/.config/opencode {IMAGE} claude -p hi"
        ));
        assert_eq!(argv, expected);
        assert_eq!(task_key(Path::new(CWD)), KEY);
    }

    #[test]
    fn read_only_skips_the_docker_socket_even_with_devcontainer() {
        let cwd = scratch("read-only-devcontainer");
        std::fs::create_dir_all(cwd.join(".devcontainer")).unwrap();
        let sample = sample(&[], &[], true);
        let launch = DockerLaunch {
            cwd: &cwd,
            git_common_dir: None,
            ..sample
        };
        let argv = docker_argv(&launch, |_| false);
        assert!(!argv.iter().any(|arg| arg.contains("docker.sock")));
        assert!(!argv.iter().any(|arg| arg == "--group-add"));

        let read_write = DockerLaunch {
            worktree_read_only: false,
            ..launch
        };
        let argv = docker_argv(&read_write, |_| false);
        assert!(argv.iter().any(|arg| arg.contains("docker.sock")));

        let _ = std::fs::remove_dir_all(&cwd);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ajax-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

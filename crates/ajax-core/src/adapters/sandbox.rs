use std::collections::BTreeSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use nix::unistd::{getgid, getuid};

use super::docker_sandbox::{
    agent_cpuset, check_ready_once, clone_parent_volumes, docker_argv, ensure_task_volumes_once,
    image_tag, resolve_docker, stable_hash, task_key, DockerLaunch,
};
use super::trusted_git::{self, TrustedGit};
use crate::commands::child_worktree;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct GitGrants {
    pub read: Vec<PathBuf>,
    pub read_write: Vec<PathBuf>,
    pub read_write_files: Vec<PathBuf>,
}

pub fn sandbox_enabled_from(value: Option<&str>) -> bool {
    !matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("off" | "0" | "false")
    )
}

pub fn sandbox_enabled() -> bool {
    sandbox_enabled_from(env::var("AJAX_SANDBOX").ok().as_deref())
}

#[derive(Debug, PartialEq, Eq)]
struct LinkedWorktree {
    gitdir: PathBuf,
    common: PathBuf,
}

impl LinkedWorktree {
    fn grants(&self) -> GitGrants {
        GitGrants {
            read: vec![self.common.clone()],
            read_write: vec![
                self.gitdir.clone(),
                self.common.join("objects"),
                self.common.join("refs"),
                self.common.join("logs"),
            ],
            read_write_files: vec![
                self.common.join("packed-refs"),
                self.common.join("packed-refs.lock"),
            ],
        }
    }
}

pub fn git_grants(worktree: &Path) -> GitGrants {
    linked_worktree(worktree).map_or_else(GitGrants::default, |linked| linked.grants())
}

fn linked_worktree(worktree: &Path) -> Option<LinkedWorktree> {
    let dot_git = worktree.join(".git");
    if !fs::symlink_metadata(&dot_git).ok()?.file_type().is_file() {
        return None;
    }
    let mut command = Command::new("git");
    command.arg("-C").arg(worktree).args([
        "rev-parse",
        "--path-format=absolute",
        "--git-common-dir",
        "--absolute-git-dir",
    ]);
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let mut lines = text.lines();
    let common = fs::canonicalize(lines.next()?).ok()?;
    let gitdir = fs::canonicalize(lines.next()?).ok()?;
    if common.file_name() != Some(OsStr::new(".git"))
        || gitdir.parent() != Some(common.join("worktrees").as_path())
    {
        return None;
    }
    let back_link = fs::read_to_string(gitdir.join("gitdir")).ok()?;
    let back_link = fs::canonicalize(PathBuf::from(back_link.trim())).ok()?;
    if back_link != fs::canonicalize(worktree).ok()?.join(".git") {
        return None;
    }
    Some(LinkedWorktree { gitdir, common })
}

const HOME_UNSET: &str =
    "agent sandbox is on but HOME is unset, so the agent home cannot be mounted; set HOME or AJAX_SANDBOX=off";
const TRUST_STORE_UNSET: &str =
    "agent sandbox is on but HOME is unset, so no trusted-git store can be found; set HOME or AJAX_SANDBOX=off";
const SSH_AGENT_SOCK: &str = ".config/ajax/ssh/agent.sock";
static LAUNCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static SSH_AGENT_RELAY: OnceLock<Option<String>> = OnceLock::new();
static PARENTS_REPAIRED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
const HOME_REPAIR_FAILED: &str = "agent sandbox could not repair ownership of the ajax-agent-home volume; set AJAX_SANDBOX=off to run unsandboxed";

#[derive(Clone)]
pub struct DockerHost {
    pub resolve: fn() -> Result<PathBuf, String>,
    pub run: fn(&Path, &[&str]) -> io::Result<Output>,
    pub home: Option<PathBuf>,
    pub store: Option<PathBuf>,
    pub uid: u32,
    pub gid: u32,
    pub pass_gh_token: bool,
    pub boot_id: String,
    pub server: String,
}

impl DockerHost {
    pub fn process(boot_id: String, server: String) -> Self {
        Self {
            resolve: resolve_docker,
            run: run_docker,
            home: env::var_os("HOME").map(PathBuf::from),
            store: trusted_git::default_store(),
            uid: getuid().as_raw(),
            gid: getgid().as_raw(),
            pass_gh_token: env::var_os("GH_TOKEN").is_some(),
            boot_id,
            server,
        }
    }
}

fn run_docker(docker: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(docker)
        .args(args)
        .stdin(Stdio::null())
        .output()
}

/// Force-removes the launched container when dropped so killing the `docker run` client never leaves the agent running.
pub struct ContainerReaper {
    docker: PathBuf,
    name: String,
}

impl ContainerReaper {
    pub fn for_launch(docker: &Path, argv: &[String]) -> Option<Self> {
        let index = argv.iter().position(|arg| arg == "--name")?;
        Some(Self {
            docker: docker.to_path_buf(),
            name: argv.get(index + 1)?.clone(),
        })
    }
}

impl Drop for ContainerReaper {
    fn drop(&mut self) {
        let _ = Command::new(&self.docker)
            .args(["rm", "-f", &self.name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub fn ssh_agent_relay(socket: &Path) -> Option<String> {
    if !socket.exists() {
        return None;
    }
    SSH_AGENT_RELAY
        .get_or_init(|| start_ssh_agent_relay(socket))
        .clone()
}

fn start_ssh_agent_relay(socket: &Path) -> Option<String> {
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, stable_relay_port(socket))) {
        Ok(listener) => listener,
        Err(_) => TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?,
    };
    let addr = listener.local_addr().ok()?;
    let socket = socket.to_path_buf();
    thread::Builder::new()
        .name("ajax-ssh-agent-relay".to_string())
        .spawn(move || accept_ssh_agent_connections(&listener, &socket))
        .ok()?;
    Some(addr.to_string())
}

fn stable_relay_port(socket: &Path) -> u16 {
    20_000 + (stable_hash(socket.as_os_str().as_bytes()) % 20_000) as u16
}

fn accept_ssh_agent_connections(listener: &TcpListener, socket: &Path) {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let socket = socket.to_path_buf();
                let _ = thread::Builder::new().spawn(move || {
                    if let Err(err) = relay_ssh_agent_connection(stream, &socket) {
                        tracing::debug!(error = %err, "ssh agent relay connection failed");
                    }
                });
            }
            Err(err) => {
                tracing::debug!(error = %err, "ssh agent relay accept failed");
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn relay_ssh_agent_connection(tcp: TcpStream, socket: &Path) -> io::Result<()> {
    let agent = UnixStream::connect(socket)?;
    let mut tcp_in = tcp.try_clone()?;
    let mut agent_out = agent.try_clone()?;
    let (tcp_hangup, agent_hangup) = (tcp.try_clone()?, agent.try_clone()?);
    let upstream = thread::Builder::new().spawn(move || {
        let _ = io::copy(&mut tcp_in, &mut agent_out);
        let _ = tcp_hangup.shutdown(Shutdown::Both);
        let _ = agent_hangup.shutdown(Shutdown::Both);
    })?;
    let mut agent_in = agent;
    let mut tcp_out = tcp;
    let _ = io::copy(&mut agent_in, &mut tcp_out);
    let _ = tcp_out.shutdown(Shutdown::Both);
    let _ = agent_in.shutdown(Shutdown::Both);
    let _ = upstream.join();
    Ok(())
}

#[allow(clippy::too_many_arguments, reason = "launch inputs")]
pub fn docker_command(
    host: &DockerHost,
    program: &str,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    extra_read_write: &[PathBuf],
    tty: bool,
    worktree_read_only: bool,
) -> Result<(PathBuf, Vec<String>), String> {
    let docker = (host.resolve)()?;
    let image = image_tag();
    check_ready_once(&docker, &host.server, &image, |docker_args| {
        (host.run)(&docker, docker_args)
    })?;
    let common = trust_linked_worktree(host.store.as_deref(), cwd)?;
    let home = host.home.as_deref().ok_or_else(|| HOME_UNSET.to_string())?;
    let relay = if cfg!(test) {
        None
    } else {
        ssh_agent_relay(&home.join(SSH_AGENT_SOCK))
    };
    let mut env: Vec<(String, String)> = env
        .iter()
        .filter(|(key, _)| key.as_str() != "PATH")
        .cloned()
        .collect();
    if child_worktree::parent_worktree(cwd).is_some() {
        apply_child_cargo_limits(&mut env);
    }
    let instance = launch_instance();
    let launch = DockerLaunch {
        home,
        uid: host.uid,
        gid: host.gid,
        cwd,
        git_common_dir: common.as_deref(),
        extra_read_write,
        boot_id: &host.boot_id,
        server: &host.server,
        instance: &instance,
        tty,
        pass_gh_token: host.pass_gh_token,
        ssh_agent_relay: relay.as_deref(),
        image: &image,
        program,
        args,
        env: &env,
        worktree_read_only,
    };
    let mut argv = docker_argv(&launch, Path::exists);
    if let Some(cpuset) = agent_cpuset(|docker_args| (host.run)(&docker, docker_args)) {
        let at = argv
            .iter()
            .position(|arg| arg == &image)
            .unwrap_or(argv.len());
        argv.splice(at..at, ["--cpuset-cpus".to_string(), cpuset]);
    }
    repair_home_once(host, &docker, &image, &argv, home)?;
    clone_parent_volumes(
        &docker,
        &image,
        cwd,
        launch.server,
        (host.uid, host.gid),
        host.run,
    );
    ensure_task_volumes_once(
        &docker,
        &image,
        &task_key(cwd),
        launch.server,
        host.uid,
        host.gid,
        host.run,
    )?;
    Ok((docker, argv))
}

fn apply_child_cargo_limits(env: &mut Vec<(String, String)>) {
    for (key, value) in [("CARGO_BUILD_JOBS", "2"), ("CARGO_INCREMENTAL", "0")] {
        if !env.iter().any(|(existing, _)| existing == key) {
            env.push((key.to_string(), value.to_string()));
        }
    }
}

pub fn home_repair_argv(
    image: &str,
    home: &Path,
    uid: u32,
    gid: u32,
    parents: &[PathBuf],
) -> Vec<String> {
    let home = home.display();
    let script = format!(
        "home=\"$1\"; shift; for dir in \"$@\"; do mkdir -p \"$dir\" || exit 1; done && find \"$home\" -xdev -user 0 -exec chown {uid}:{gid} {{}} +"
    );
    let mut argv: Vec<String> = ["run", "--rm", "--user", "0", "-v"]
        .into_iter()
        .map(String::from)
        .collect();
    argv.push(format!("ajax-agent-home:{home}"));
    argv.extend(
        ["--entrypoint", "sh", image, "-c"]
            .into_iter()
            .map(String::from),
    );
    argv.push(script);
    argv.push("sh".to_string());
    argv.push(home.to_string());
    argv.extend(parents.iter().map(|parent| parent.display().to_string()));
    argv
}

fn home_parents(argv: &[String], image: &str, home: &Path) -> Vec<PathBuf> {
    let mounts = argv
        .iter()
        .position(|arg| arg == image)
        .unwrap_or(argv.len());
    let parents: BTreeSet<PathBuf> = argv[..mounts]
        .windows(2)
        .filter(|pair| pair[0] == "-v")
        .filter_map(|pair| pair[1].split(':').next())
        .map(Path::new)
        .filter(|source| source.starts_with(home))
        .filter_map(Path::parent)
        .map(Path::to_path_buf)
        .collect();
    parents.into_iter().collect()
}

fn repair_home_once(
    host: &DockerHost,
    docker: &Path,
    image: &str,
    argv: &[String],
    home: &Path,
) -> Result<(), String> {
    let parents = home_parents(argv, image, home);
    let mut repaired = PARENTS_REPAIRED
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if parents.iter().all(|parent| repaired.contains(parent)) {
        return Ok(());
    }
    let repair = home_repair_argv(image, home, host.uid, host.gid, &parents);
    let args: Vec<&str> = repair.iter().map(String::as_str).collect();
    if !(host.run)(docker, &args).is_ok_and(|output| output.status.success()) {
        return Err(HOME_REPAIR_FAILED.to_string());
    }
    repaired.extend(parents);
    Ok(())
}

fn launch_instance() -> String {
    let sequence = LAUNCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{sequence:x}", std::process::id())
}

fn trust_linked_worktree(store: Option<&Path>, cwd: &Path) -> Result<Option<PathBuf>, String> {
    let grants = git_grants(cwd);
    let (Some(common), Some(gitdir)) = (grants.read.first(), grants.read_write.first()) else {
        return Ok(None);
    };
    let store = store.ok_or_else(|| TRUST_STORE_UNSET.to_string())?;
    let trusted = TrustedGit {
        git_dir: gitdir.clone(),
        common_dir: common.clone(),
        work_tree: cwd.to_path_buf(),
    };
    trusted_git::record(store, &trusted).map_err(|err| {
        format!(
            "agent sandbox could not record trusted git metadata for {}: {err}; set AJAX_SANDBOX=off to run unsandboxed",
            cwd.display()
        )
    })?;
    Ok(Some(common.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::docker_sandbox::forget_ensured_task_volumes;
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sandbox-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(root: &Path, dir: &Path, args: &[&str]) {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.email=sandbox@example.invalid",
                "-c",
                "user.name=sandbox",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args);
        for (name, _) in env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command.env("GIT_CEILING_DIRECTORIES", ceiling(root));
        let status = command.status().unwrap();
        assert!(status.success(), "git {args:?} failed in {}", dir.display());
    }

    fn ceiling(root: &Path) -> PathBuf {
        fs::canonicalize(root)
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    fn init_repo(root: &Path) -> PathBuf {
        let repo = root.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(root, &repo, &["init", "-q"]);
        git(
            root,
            &repo,
            &["commit", "-q", "--allow-empty", "-m", "init"],
        );
        fs::canonicalize(repo.join(".git")).unwrap()
    }

    #[test]
    fn sandbox_enabled_from_table() {
        let cases = [
            (None, true),
            (Some(""), true),
            (Some("on"), true),
            (Some("1"), true),
            (Some("no"), true),
            (Some("off"), false),
            (Some(" OFF "), false),
            (Some("0"), false),
            (Some("False"), false),
        ];
        for (value, expected) in cases {
            assert_eq!(sandbox_enabled_from(value), expected, "{value:?}");
        }
    }

    #[test]
    fn git_grants_for_linked_worktree_cover_common_dir_and_worktree_metadata() {
        let root = scratch("linked-worktree");
        let common = init_repo(&root);
        let worktree = root.join("wt");
        git(
            &root,
            &root.join("repo"),
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                worktree.to_str().unwrap(),
            ],
        );

        let grants = git_grants(&worktree);

        let gitdir = common.join("worktrees").join("wt");
        assert_eq!(
            grants,
            GitGrants {
                read: vec![common.clone()],
                read_write: vec![
                    gitdir,
                    common.join("objects"),
                    common.join("refs"),
                    common.join("logs"),
                ],
                read_write_files: vec![common.join("packed-refs"), common.join("packed-refs.lock"),],
            }
        );
        let config = common.join("config");
        let hooks = common.join("hooks");
        for path in grants.read_write.iter().chain(&grants.read_write_files) {
            assert!(
                !path.starts_with(&config)
                    && !config.starts_with(path)
                    && !path.starts_with(&hooks)
                    && !hooks.starts_with(path),
                "grant {} covers .git/config or hooks",
                path.display()
            );
        }
    }

    #[test]
    fn git_grants_return_default_when_worktree_link_is_forged() {
        let root = scratch("forged-worktree");
        let common = init_repo(&root);
        let forged = root.join("forged");
        let other = root.join("other");
        let repo = root.join("repo");
        git(
            &root,
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                forged.to_str().unwrap(),
            ],
        );
        git(
            &root,
            &repo,
            &["worktree", "add", "-q", "--detach", other.to_str().unwrap()],
        );
        let other_gitdir = common.join("worktrees").join("other");
        fs::write(
            forged.join(".git"),
            format!("gitdir: {}\n", other_gitdir.display()),
        )
        .unwrap();

        assert_eq!(git_grants(&forged), GitGrants::default());
    }

    #[test]
    fn git_grants_return_default_when_dot_git_is_symlink_to_other_worktree() {
        let root = scratch("symlinked-worktree");
        init_repo(&root);
        let repo = root.join("repo");
        let linked = root.join("linked");
        let other = root.join("other");
        git(
            &root,
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                linked.to_str().unwrap(),
            ],
        );
        git(
            &root,
            &repo,
            &["worktree", "add", "-q", "--detach", other.to_str().unwrap()],
        );
        fs::remove_file(linked.join(".git")).unwrap();
        std::os::unix::fs::symlink(other.join(".git"), linked.join(".git")).unwrap();

        assert_eq!(git_grants(&linked), GitGrants::default());
    }

    #[test]
    fn git_grants_return_default_for_non_git_dir() {
        let dir = scratch("not-git");

        assert_eq!(git_grants(&dir), GitGrants::default());
    }

    fn docker_ok(_: &Path, _: &[&str]) -> io::Result<Output> {
        Ok(Output {
            status: std::os::unix::process::ExitStatusExt::from_raw(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }

    fn fake_docker_host(home: Option<PathBuf>) -> DockerHost {
        DockerHost {
            resolve: || Ok(PathBuf::from("/opt/docker")),
            run: docker_ok,
            home,
            store: None,
            uid: 501,
            gid: 20,
            pass_gh_token: false,
            boot_id: "boot-test".to_string(),
            server: "server-test".to_string(),
        }
    }

    #[test]
    fn docker_command_mounts_extra_read_write_paths_and_allocates_a_tty_when_asked() {
        let host = fake_docker_host(Some(PathBuf::from("/ajax-test-home")));
        let extra = [PathBuf::from("/var/folders/ajax/events")];

        let (program, argv) = docker_command(
            &host,
            "codex",
            &[],
            Path::new("/work/task"),
            &[],
            &extra,
            true,
            false,
        )
        .expect("launch wraps");

        assert_eq!(program, PathBuf::from("/opt/docker"));
        assert_eq!(argv[..4], ["run", "--rm", "-i", "-t"]);
        assert!(argv.windows(2).any(|pair| {
            pair[0] == "-v" && pair[1] == "/var/folders/ajax/events:/var/folders/ajax/events"
        }));
    }

    #[test]
    fn docker_command_without_home_fails_closed_and_mentions_override() {
        let host = fake_docker_host(None);

        let cwd = Path::new("/w");
        let err = docker_command(&host, "claude", &[], cwd, &[], &[], false, false).unwrap_err();

        assert!(err.contains("HOME"), "{err}");
        assert!(err.contains("AJAX_SANDBOX=off"), "{err}");
    }

    #[test]
    fn devcontainer_worktree_alone_gets_docker_socket_and_group() {
        let root = scratch("devcontainer-socket");
        let with = root.join("with");
        let without = root.join("without");
        fs::create_dir_all(with.join(".devcontainer")).unwrap();
        fs::create_dir_all(&without).unwrap();
        let host = fake_docker_host(Some(PathBuf::from("/ajax-test-home")));
        let image = image_tag();
        let socket = "/var/run/docker.sock:/var/run/docker.sock";

        let (_, mounted) = docker_command(&host, "claude", &[], &with, &[], &[], false, false)
            .expect("launch wraps");
        let (_, plain) = docker_command(&host, "claude", &[], &without, &[], &[], false, false)
            .expect("launch wraps");

        let image_at = mounted.iter().position(|arg| *arg == image).unwrap();
        let group_at = mounted.iter().position(|arg| arg == "--group-add").unwrap();
        assert!(group_at < image_at);
        assert!(mounted
            .windows(2)
            .any(|pair| pair[0] == "--group-add" && pair[1] == "0"));
        assert!(mounted
            .windows(2)
            .any(|pair| pair[0] == "-v" && pair[1] == socket));
        assert!(!plain
            .iter()
            .any(|arg| arg == "--group-add" || arg == socket));
    }

    const REPAIR_SCRIPT: &str = "home=\"$1\"; shift; for dir in \"$@\"; do mkdir -p \"$dir\" || exit 1; done && find \"$home\" -xdev -user 0 -exec chown 501:20 {} +";

    #[test]
    fn home_repair_argv_is_exact() {
        let parents = [
            PathBuf::from("/Users/matt/.local/state"),
            PathBuf::from("/Users/matt/Projects"),
        ];

        assert_eq!(
            home_repair_argv(
                "ajax-agent:abc",
                Path::new("/Users/matt"),
                501,
                20,
                &parents
            ),
            [
                "run",
                "--rm",
                "--user",
                "0",
                "-v",
                "ajax-agent-home:/Users/matt",
                "--entrypoint",
                "sh",
                "ajax-agent:abc",
                "-c",
                REPAIR_SCRIPT,
                "sh",
                "/Users/matt",
                "/Users/matt/.local/state",
                "/Users/matt/Projects",
            ]
        );
    }

    thread_local! {
        static DOCKER_CALLS: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
    }

    fn recording_docker(_: &Path, args: &[&str]) -> io::Result<Output> {
        DOCKER_CALLS.with(|calls| {
            calls
                .borrow_mut()
                .push(args.iter().map(|arg| (*arg).to_string()).collect());
        });
        docker_ok(Path::new("/opt/docker"), args)
    }

    fn docker_fails_repair(docker: &Path, args: &[&str]) -> io::Result<Output> {
        if args.contains(&"--entrypoint") {
            return Ok(Output {
                status: std::os::unix::process::ExitStatusExt::from_raw(1 << 8),
                stdout: Vec::new(),
                stderr: Vec::new(),
            });
        }
        docker_ok(docker, args)
    }

    fn is_home_repair(call: &[String]) -> bool {
        call.starts_with(&["run", "--rm", "--user", "0"].map(String::from))
    }

    fn probe_call_counts(calls: &[Vec<String>]) -> (usize, usize, usize) {
        let info = calls
            .iter()
            .filter(|call| call.first().is_some_and(|arg| arg == "info"))
            .count();
        let image = calls
            .iter()
            .filter(|call| call.first().is_some_and(|arg| arg == "image"))
            .count();
        let volume_inspect = calls
            .iter()
            .filter(|call| call.len() >= 2 && call[0] == "volume" && call[1] == "inspect")
            .count();
        (info, image, volume_inspect)
    }

    #[test]
    fn docker_launch_probes_run_once_per_host_and_worktree_issue_1764() {
        let home = PathBuf::from("/ajax-memo-probes-home");
        let host = DockerHost {
            run: recording_docker,
            ..fake_docker_host(Some(home))
        };
        let cwd = Path::new("/ajax-memo-probes-home/w/task");
        let key = task_key(cwd);
        DOCKER_CALLS.with(|calls| calls.borrow_mut().clear());

        docker_command(&host, "claude", &[], cwd, &[], &[], false, false).expect("first launch");
        docker_command(&host, "claude", &[], cwd, &[], &[], false, false).expect("second launch");

        let calls = DOCKER_CALLS.with(|calls| calls.borrow().clone());
        let (info, image, volume_inspect) = probe_call_counts(&calls);
        assert_eq!(info, 1, "{calls:?}");
        assert_eq!(image, 1, "{calls:?}");
        assert_eq!(volume_inspect, 2, "{calls:?}");

        forget_ensured_task_volumes(&key);
        docker_command(&host, "claude", &[], cwd, &[], &[], false, false).expect("third launch");

        let calls_after = DOCKER_CALLS.with(|calls| calls.borrow().clone());
        let (info_after, image_after, volume_inspect_after) = probe_call_counts(&calls_after);
        assert_eq!(info_after, 1, "{calls_after:?}");
        assert_eq!(image_after, 1, "{calls_after:?}");
        assert_eq!(volume_inspect_after, 4, "{calls_after:?}");
    }

    #[test]
    fn home_repair_runs_only_for_parents_not_yet_repaired() {
        let home = PathBuf::from("/ajax-repair-parents-home");
        let host = DockerHost {
            run: recording_docker,
            ..fake_docker_host(Some(home.clone()))
        };
        let first = home.join("Projects/repo__worktrees/a");
        let second = home.join("Other/repo__worktrees/b");
        DOCKER_CALLS.with(|calls| calls.borrow_mut().clear());

        for cwd in [&first, &second, &first] {
            docker_command(&host, "claude", &[], cwd, &[], &[], false, false)
                .expect("launch wraps");
        }

        let repairs = DOCKER_CALLS.with(|calls| {
            calls
                .borrow()
                .iter()
                .filter(|call| is_home_repair(call))
                .cloned()
                .collect::<Vec<_>>()
        });
        assert_eq!(
            repairs,
            [
                home_repair_argv(
                    &image_tag(),
                    &home,
                    501,
                    20,
                    &[home.join("Projects/repo__worktrees")]
                ),
                home_repair_argv(
                    &image_tag(),
                    &home,
                    501,
                    20,
                    &[home.join("Other/repo__worktrees")]
                ),
            ]
        );
    }

    #[test]
    fn a_failed_home_repair_refuses_the_launch() {
        let host = DockerHost {
            run: docker_fails_repair,
            ..fake_docker_host(Some(PathBuf::from("/ajax-repair-failed-home")))
        };

        let cwd = Path::new("/ajax-repair-failed-home/w");
        let err = docker_command(&host, "claude", &[], cwd, &[], &[], false, false).unwrap_err();

        assert!(err.contains("ajax-agent-home"), "{err}");
        assert!(err.contains("AJAX_SANDBOX=off"), "{err}");
    }

    #[test]
    fn ssh_agent_relay_copies_bytes_both_ways() {
        let dir = fs::canonicalize(scratch("relay")).unwrap();
        let socket = dir.join("a.sock");
        let agent = UnixListener::bind(&socket).unwrap();
        thread::spawn(move || {
            for stream in agent.incoming().flatten() {
                thread::spawn(move || {
                    let mut reader = stream.try_clone().unwrap();
                    let mut writer = stream;
                    let _ = io::copy(&mut reader, &mut writer);
                });
            }
        });

        let addr = start_ssh_agent_relay(&socket).expect("relay binds");
        assert!(addr.starts_with("127.0.0.1:"), "{addr}");
        let mut client = TcpStream::connect(&addr).unwrap();
        client.write_all(b"agent-bytes").unwrap();
        let mut echoed = [0u8; 11];
        client.read_exact(&mut echoed).unwrap();
        assert_eq!(&echoed, b"agent-bytes");
    }

    #[test]
    fn ssh_agent_relay_is_none_without_a_socket() {
        let dir = scratch("relay-missing");

        assert_eq!(ssh_agent_relay(&dir.join("agent.sock")), None);
    }

    #[test]
    fn container_reaper_for_launch_reads_the_name_flag() {
        let argv = ["run", "--rm", "--name", "ajax-k-1", "img"]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
        let reaper = ContainerReaper::for_launch(Path::new("/ajax-test-docker-missing"), &argv)
            .expect("reaper from launch argv");
        assert_eq!(reaper.docker, PathBuf::from("/ajax-test-docker-missing"));
        assert_eq!(reaper.name, "ajax-k-1");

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
    fn stable_relay_port_is_deterministic_and_in_range() {
        let socket = Path::new("/ajax/config/ssh/agent.sock");
        let port = stable_relay_port(socket);
        assert_eq!(port, stable_relay_port(socket));
        assert!((20_000..40_000).contains(&port), "port {port} out of range");
    }

    fn has_env(argv: &[String], expected: &str) -> bool {
        argv.windows(2)
            .any(|pair| pair[0] == "-e" && pair[1] == expected)
    }

    fn cargo_argv(cwd: &Path, env: &[(String, String)]) -> Vec<String> {
        let host = fake_docker_host(Some(PathBuf::from("/ajax-test-home")));
        docker_command(&host, "claude", &[], cwd, env, &[], false, false)
            .expect("launch wraps")
            .1
    }

    #[test]
    fn delegate_child_launch_limits_cargo_builds() {
        let argv = cargo_argv(Path::new("/work/task__delegate-ab12"), &[]);
        assert!(has_env(&argv, "CARGO_BUILD_JOBS=2"));
        assert!(has_env(&argv, "CARGO_INCREMENTAL=0"));
    }

    #[test]
    fn ordinary_launch_has_no_cargo_limits() {
        let argv = cargo_argv(Path::new("/work/task"), &[]);
        assert!(!argv.iter().any(|arg| arg.starts_with("CARGO_")));
    }

    #[test]
    fn caller_cargo_env_wins_over_the_child_limit() {
        let env = [
            ("CARGO_BUILD_JOBS".to_string(), "8".to_string()),
            ("CARGO_INCREMENTAL".to_string(), "1".to_string()),
        ];
        let argv = cargo_argv(Path::new("/work/task__delegate-ab12"), &env);
        assert!(has_env(&argv, "CARGO_BUILD_JOBS=8"));
        assert!(has_env(&argv, "CARGO_INCREMENTAL=1"));
        assert!(!has_env(&argv, "CARGO_BUILD_JOBS=2"));
        assert!(!has_env(&argv, "CARGO_INCREMENTAL=0"));
    }
}

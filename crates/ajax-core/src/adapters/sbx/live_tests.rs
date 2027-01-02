use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use crate::adapters::sandbox::{docker_command, ContainerReaper, DockerHost};
use crate::adapters::sbx::leftovers::{kill_stale_argv, processes_argv};
use crate::adapters::sbx::removal::remove_sandbox;
use crate::adapters::sbx::resolve_sbx;
use crate::config::SandboxConfig;

use super::task::{load, save, SbxTask};

struct Cleanup {
    sandbox: String,
    root: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = Command::new("sbx")
            .args(["--no-input", "rm", "--force", &self.sandbox])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct LiveFixture {
    _cleanup: Cleanup,
    repo: PathBuf,
    home: PathBuf,
    worktree: PathBuf,
    task: SbxTask,
    host: DockerHost,
}

struct DelegateServer {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for DelegateServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Ajax Live Test",
            "-c",
            "user.email=ajax-live-test@example.invalid",
        ])
        .args(args);
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command.output().expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git output is utf-8")
}

fn setup_live_fixture(suffix: &str) -> LiveFixture {
    let pid = std::process::id();
    let tag = if suffix.is_empty() {
        pid.to_string()
    } else {
        format!("{pid}-{suffix}")
    };
    let root = env::temp_dir()
        .canonicalize()
        .expect("temp dir canonicalizes")
        .join(format!("ajax-live-test-{tag}"));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create scratch root");
    let sandbox = format!("ajax-live-test-{tag}");
    let _cleanup = Cleanup {
        sandbox: sandbox.clone(),
        root: root.clone(),
    };
    let repo = root.join("repo");
    let home = root.join("home");
    let worktree = root.join("repo__worktrees").join("ajax-live");
    fs::create_dir_all(&repo).expect("create repo");
    fs::create_dir_all(&home).expect("create home");
    git_stdout(&repo, &["init", "-q", "-b", "main"]);
    fs::create_dir_all(repo.join(".git").join("hooks")).expect("create hooks dir");
    fs::write(repo.join("base.txt"), "base\n").expect("write file");
    for args in [
        &["add", "base.txt"][..],
        &["commit", "-q", "-m", "init"][..],
        &["checkout", "-q", "-b", "ajax/live"][..],
    ] {
        git_stdout(&repo, args);
    }
    fs::write(repo.join("marker.txt"), "sandbox marker\n").expect("write file");
    for args in [
        &["add", "marker.txt"][..],
        &["commit", "-q", "-m", "marker"][..],
        &["checkout", "-q", "main"][..],
        &[
            "worktree",
            "add",
            "-q",
            worktree.to_str().expect("worktree path is utf-8"),
            "ajax/live",
        ][..],
    ] {
        git_stdout(&repo, args);
    }
    let repo = fs::canonicalize(&repo).expect("repo canonicalizes");
    let worktree = fs::canonicalize(&worktree).expect("worktree canonicalizes");
    let task = SbxTask {
        sandbox,
        main_checkout: repo.clone(),
        branch: "ajax/live".to_string(),
        resources: SandboxConfig::default(),
        setup: None,
    };
    save(&home, &worktree, &task).expect("save sbx task");
    let mut host = DockerHost::process("live".into(), "live".into());
    host.home = Some(home.clone());
    host.resolve = || panic!("docker must not be used");
    LiveFixture {
        _cleanup,
        repo,
        home,
        worktree,
        task,
        host,
    }
}

fn run_host(host: &DockerHost, program: &Path, argv: &[&str]) -> Output {
    (host.run)(program, argv)
        .unwrap_or_else(|err| panic!("run {} failed: {err}", program.display()))
}

fn launch(
    host: &DockerHost,
    cwd: &Path,
    script: &str,
    extra_env: &[(String, String)],
) -> (PathBuf, Vec<String>) {
    docker_command(
        host,
        "sh",
        &["-c".to_string(), script.to_string()],
        cwd,
        extra_env,
        &[],
        false,
        false,
    )
    .expect("docker_command launches through sbx")
}

fn spawn(program: &Path, argv: &[String]) -> Child {
    Command::new(program)
        .args(argv)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn launch")
}

fn run_capture(program: &Path, argv: &[String]) -> String {
    let output = Command::new(program)
        .args(argv)
        .current_dir("/")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn launch");
    assert!(
        output.status.success(),
        "launch failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("launch output is utf-8")
}

#[rustfmt::skip]
fn start_delegate_server() -> DelegateServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("delegate bind");
    let port = listener.local_addr().expect("delegate addr").port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let thread = thread::spawn(move || {
        listener.set_nonblocking(true).expect("delegate nonblocking");
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 2048];
                    let _ = stream.read(&mut buf);
                    let body = "delegate-ok";
                    let response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = stream.write_all(response.as_bytes());
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(25)),
                Err(_) => break,
            }
        }
    });
    DelegateServer { port, stop, thread: Some(thread) }
}

#[rustfmt::skip]
fn wait_proc_lines(host: &DockerHost, fixture: &LiveFixture, sbx: &Path, want_sleeps: usize, secs: u64) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let argv = processes_argv(&fixture.task.sandbox, &fixture.worktree);
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        let proc_out = run_host(host, sbx, &refs);
        let last = String::from_utf8_lossy(&proc_out.stdout);
        let sleeps = last.lines().filter(|l| l.split_whitespace().last() == Some("sleep")).count();
        let empty = last.lines().filter(|l| !l.trim().is_empty()).count() == 0;
        if (want_sleeps == 0 && empty) || (want_sleeps > 0 && sleeps >= want_sleeps) {
            return;
        }
        if Instant::now() >= deadline {
            panic!("timed out (want {} sleeps); last: {last}", want_sleeps);
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn wait_child(child: &mut Child, secs: u64, label: &str) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {}
            Err(err) => panic!("wait {label} failed: {err}"),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("timed out waiting for {label}");
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn wait_line(child: &mut Child, want: &str, secs: u64) {
    let stdout = child.stdout.take().expect("piped stdout");
    let deadline = Instant::now() + Duration::from_secs(secs);
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        if line == want {
            return;
        }
        if Instant::now() >= deadline {
            break;
        }
    }
    panic!("timed out waiting for {want}");
}

const SLEEP_BG: &str = "setsid sleep 986 & echo STARTED; exec sleep 985";

#[test]
#[ignore = "creates a real Docker Sandbox; needs sbx and a loaded ajax-sbx image"]
fn a_task_runs_and_stops_inside_its_sandbox() {
    let fixture = setup_live_fixture("");
    let worktree = fixture.worktree.clone();
    let repo = fixture.repo.clone();
    let host = fixture.host;
    let script = "uname -s; pwd; git rev-parse --abbrev-ref HEAD; cat marker.txt; if [ ! -d /run/sandbox/source/.git/hooks ]; then echo 'hooks missing'; elif touch /run/sandbox/source/.git/hooks/ajax-probe 2>/tmp/ajax-hook-err; then echo 'hooks writable'; elif grep -q 'Read-only file system' /tmp/ajax-hook-err; then echo 'hooks read-only'; else echo \"hooks other: $(cat /tmp/ajax-hook-err)\"; fi; printf 'sandbox-note\\n' > note.txt; setsid sleep 987 & echo READY; sleep 988";
    let started = Instant::now();
    let (program, argv) = launch(&host, &worktree, script, &[]);
    let mut child = spawn(&program, &argv);
    let (sender, receiver) = mpsc::channel();
    let stdout = child.stdout.take().expect("child stdout is piped");
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut lines = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(remaining) {
            Ok(line) if line == "READY" => break,
            Ok(line) => lines.push(line),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("timed out waiting for READY: {error}");
            }
        }
    }
    assert_eq!(lines.len(), 5, "{lines:?}");
    assert_eq!(lines[0], "Linux", "{lines:?}");
    assert_eq!(lines[1], worktree.display().to_string(), "{lines:?}");
    assert_eq!(lines[2], "ajax/live", "{lines:?}");
    assert_eq!(lines[3], "sandbox marker", "{lines:?}");
    assert_eq!(lines[4], "hooks read-only", "{lines:?}");
    println!("first launch took {:?}", started.elapsed());
    let reaper = ContainerReaper::for_launch(&program, &argv).expect("reaper for launch");
    child.kill().expect("kill client");
    child.wait().expect("wait client");
    drop(reaper);
    let started = Instant::now();
    let (program, argv) = launch(
        &host,
        &worktree,
        r#"pgrep -af "sleep 98[78]" || echo none"#,
        &[],
    );
    let output = run_capture(&program, &argv);
    println!("second launch took {:?}", started.elapsed());
    assert_eq!(output.trim(), "none", "{output}");
    let (program, argv) = launch(&host, &worktree, "cat note.txt", &[]);
    let output = run_capture(&program, &argv);
    assert_eq!(output.trim(), "sandbox-note", "{output}");
    assert!(!worktree.join("note.txt").exists());
    assert!(!repo.join(".git").join("hooks").join("ajax-probe").exists());
    assert!(git_stdout(&worktree, &["status", "--porcelain"])
        .trim()
        .is_empty());
}

#[test]
#[ignore = "creates a real Docker Sandbox; needs sbx and a loaded ajax-sbx image"]
fn a_sandbox_blocks_other_hosts_and_is_removed_only_without_unsaved_work() {
    let fixture = setup_live_fixture("blocks-removal");
    let host = &fixture.host;
    let worktree = fixture.worktree.clone();
    let repo = fixture.repo.clone();
    let home = fixture.home.clone();
    let task = fixture.task.clone();
    let sbx = resolve_sbx().expect("sbx installed");
    let runner = |program: &Path, argv: &[&str]| (fixture.host.run)(program, argv);
    let delegate = start_delegate_server();
    let curl_script = "set -eu; c1=$(curl --max-time 20 -s -o /dev/null -w '%{http_code}' https://index.crates.io/config.json || true); c2=$(curl --max-time 20 -s -o /dev/null -w '%{http_code}' https://example.com || true); c3=$(curl --max-time 20 -s -o /dev/null -w '%{http_code}' http://host.docker.internal:8787 || true); c4=$(curl --max-time 20 -s \"$AJAX_DELEGATE_URL\" || true); printf '%s\\n' \"$c1\" \"$c2\" \"$c3\" \"$c4\"";
    let (program, argv) = launch(
        host,
        &worktree,
        curl_script,
        &[(
            "AJAX_DELEGATE_URL".to_string(),
            format!("http://127.0.0.1:{}", delegate.port),
        )],
    );
    let output = run_capture(&program, &argv);
    let mut curl_lines = output.lines();
    let (c1, c2, c3, c4) = (
        curl_lines.next().unwrap_or(""),
        curl_lines.next().unwrap_or(""),
        curl_lines.next().unwrap_or(""),
        curl_lines.next().unwrap_or(""),
    );
    println!("crates.io code: {c1}\nexample.com code: {c2}\nhost.docker.internal:8787 code: {c3}\ndelegate body: {c4}");
    assert_eq!(c1, "200", "{output}");
    assert_ne!(c2, "200", "{output}");
    assert!(c3 == "000" || c3 == "403", "{output}");
    assert_eq!(c4.trim(), "delegate-ok", "{output}");

    let mut host_old = DockerHost::process("old".into(), "live".into());
    host_old.home = Some(home.clone());
    host_old.resolve = || panic!("docker must not be used");
    let (program_old, argv_old) = launch(&host_old, &worktree, SLEEP_BG, &[]);
    let mut child_old = spawn(&program_old, &argv_old);
    wait_line(&mut child_old, "STARTED", 180);
    wait_proc_lines(host, &fixture, &sbx, 2, 120);
    assert!(
        matches!(child_old.try_wait(), Ok(None)),
        "old boot client should still be running before kill_stale"
    );
    let kill_argv = kill_stale_argv(&task.sandbox, &worktree, "live");
    let kill_refs: Vec<&str> = kill_argv.iter().map(String::as_str).collect();
    let kill_out = run_host(host, &sbx, &kill_refs);
    assert!(
        kill_out.status.success(),
        "kill_stale: {}",
        String::from_utf8_lossy(&kill_out.stderr)
    );
    wait_proc_lines(host, &fixture, &sbx, 0, 120);
    wait_child(&mut child_old, 120, "old boot client");

    let (program_live, argv_live) = launch(host, &worktree, SLEEP_BG, &[]);
    let mut child_live = spawn(&program_live, &argv_live);
    wait_line(&mut child_live, "STARTED", 180);
    wait_proc_lines(host, &fixture, &sbx, 2, 120);
    assert!(
        matches!(child_live.try_wait(), Ok(None)),
        "live boot client should still be running before kill_stale"
    );
    let kill_live_argv = kill_stale_argv(&task.sandbox, &worktree, "live");
    let kill_live_refs: Vec<&str> = kill_live_argv.iter().map(String::as_str).collect();
    let kill_live = run_host(host, &sbx, &kill_live_refs);
    assert!(
        kill_live.status.success(),
        "kill_stale live: {}",
        String::from_utf8_lossy(&kill_live.stderr)
    );
    assert!(
        matches!(child_live.try_wait(), Ok(None)),
        "live boot client should still be running after kill_stale"
    );
    let proc_argv = processes_argv(&task.sandbox, &worktree);
    let proc_refs: Vec<&str> = proc_argv.iter().map(String::as_str).collect();
    let proc_out = run_host(host, &sbx, &proc_refs);
    let after = String::from_utf8_lossy(&proc_out.stdout);
    let sleeps = after
        .lines()
        .filter(|l| l.split_whitespace().last() == Some("sleep"))
        .count();
    assert!(sleeps >= 2, "live sleeps should remain; last: {after}");
    let reaper = ContainerReaper::for_launch(&program_live, &argv_live).expect("reaper");
    child_live.kill().expect("kill live client");
    child_live.wait().expect("wait live client");
    drop(reaper);

    let write_unsaved = launch(
        host,
        &worktree,
        "printf 'unsaved-content\\n' > unsaved.txt",
        &[],
    );
    run_capture(&write_unsaved.0, &write_unsaved.1);
    let err_text = remove_sandbox(&sbx, &home, &worktree, &task, &runner)
        .unwrap_err()
        .join(" ");
    assert!(err_text.contains("unsaved.txt"), "remove err: {err_text}");
    assert!(load(&home, &worktree).expect("record load").is_some());
    let cat_unsaved = launch(host, &worktree, "cat unsaved.txt", &[]);
    let still = run_capture(&cat_unsaved.0, &cat_unsaved.1);
    assert_eq!(still.trim(), "unsaved-content", "{still}");

    let commit_script = "set -eu; git add unsaved.txt; git -c user.name='Ajax Live Test' -c user.email='ajax-live-test@example.invalid' commit -q -m save; git rev-parse HEAD";
    let commit_launch = launch(host, &worktree, commit_script, &[]);
    let commit_out = run_capture(&commit_launch.0, &commit_launch.1);
    let commit_id = commit_out.lines().last().expect("commit id").trim();
    println!("commit id: {commit_id}");
    remove_sandbox(&sbx, &home, &worktree, &task, &runner).expect("remove after commit");
    let ls_out = run_host(host, &sbx, &["--no-input", "ls", "--json"]);
    let list_text = String::from_utf8_lossy(&ls_out.stdout);
    assert!(
        !list_text.contains(&task.sandbox),
        "sandbox still listed: {list_text}"
    );
    assert!(load(&home, &worktree).expect("record load").is_none());
    let refs = git_stdout(&repo, &["for-each-ref", "--contains", commit_id]);
    println!("refs containing commit:\n{refs}");
    assert!(
        !refs.trim().is_empty(),
        "expected refs containing {commit_id}"
    );
    let content = git_stdout(
        &repo,
        &["cat-file", "-p", &format!("{commit_id}:unsaved.txt")],
    );
    println!("unsaved.txt at commit: {}", content.trim());
    assert_eq!(content.trim(), "unsaved-content");
}

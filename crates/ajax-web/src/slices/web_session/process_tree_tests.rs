use super::process_tree::{
    background_shells, cached_table, container_table, has_background_shell,
    has_container_background_shell, is_shell, parse_top, snapshot, ProcessEntry,
};
use std::cell::RefCell;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SDK_SESSION: &str =
    "10 1 docker\n11 10 node\n12 10 log\n13 11 claude\n14 13 iwdp-mcp\n15 13 node\n16 13 node\n";
const BACKGROUND_DELEGATE: &str = "10 1 docker\n11 10 node\n12 10 log\n13 11 claude\n\
    14 13 iwdp-mcp\n15 13 node\n16 13 node\n20 13 /bin/zsh\n21 20 Python\n22 21 Python\n\
    23 22 node\n24 23 node\n25 24 claude\n26 25 /bin/zsh\n27 26 Python\n";
const MONITOR_JOB: &str = "10 1 docker\n11 10 node\n12 10 log\n13 11 claude\n14 13 iwdp-mcp\n\
    15 13 node\n16 13 node\n30 13 zsh\n31 30 /usr/bin/tail\n32 30 claude\n";
const LOGIN_SHELLS: &str = "1 0 docker\n2 1 -zsh\n3 1 /bin/bash\n\
    4 1 /usr/local/bin/-fish\n5 1 Python\n";
const SHELL_UNDER_SHELL: &str = "1 0 docker\n2 1 zsh\n3 2 bash\n4 3 sleep\n";
const OTHER_SESSION_SHELL: &str = "1 0 docker\n2 1 zsh\n100 0 docker\n101 100 zsh\n";
const SHELL_IN_OTHER_SESSION_ONLY: &str = "1 0 docker\n100 0 docker\n101 100 zsh\n";
const ROOT_IS_SHELL: &str = "1 0 zsh\n2 1 zsh\n3 1 node\n";
const PPID_CYCLE: &str = "1 2 docker\n2 1 node\n3 1 zsh\n";
const SHELL_SORTING: &str = "1 0 docker\n9 1 zsh\n4 1 bash\n";
const NODE_THEN_SHELL: &str = "1 0 docker\n2 1 node\n3 2 zsh\n";
const ROOT_IS_ONLY_SHELL: &str = "1 0 zsh\n";
const CONTAINER_SHELL: &str = "101 5 tini\n102 101 claude\n103 102 bash\n";
const CONTAINER_NODE: &str = "101 5 tini\n102 101 claude\n104 102 node\n";
const PS_ARGV: &str = concat!(
    "ps --no-trunc --filter label=ajax.server=srv --filter label=ajax.task_key=key ",
    "--format {{.ID}} {{.Label \"ajax.boot\"}} {{.Label \"ajax.server\"}}",
);

fn table(rows: &[(u32, u32, &str)]) -> Vec<ProcessEntry> {
    rows.iter()
        .map(|&(pid, ppid, comm)| ProcessEntry {
            pid,
            ppid,
            comm: comm.to_string(),
        })
        .collect()
}

fn rows(spec: &str) -> Vec<ProcessEntry> {
    parse_top(spec)
}

fn shell_pids(table: &[ProcessEntry], root: u32) -> Vec<u32> {
    background_shells(table, root)
        .iter()
        .map(|entry| entry.pid)
        .collect()
}

fn docker_output(stdout: &str, code: i32) -> Output {
    Output {
        status: ExitStatus::from_raw(code << 8),
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
    }
}

#[test]
fn background_shells_reports_the_top_shell_of_each_chain_under_the_root() {
    assert_eq!(shell_pids(&rows(SDK_SESSION), 10), Vec::<u32>::new());
    assert_eq!(shell_pids(&rows(BACKGROUND_DELEGATE), 10), vec![20]);
    assert_eq!(shell_pids(&rows(MONITOR_JOB), 10), vec![30]);
    assert_eq!(shell_pids(&rows(LOGIN_SHELLS), 1), vec![2, 3, 4]);
    assert_eq!(shell_pids(&rows(SHELL_UNDER_SHELL), 1), vec![2]);
    assert_eq!(shell_pids(&rows(OTHER_SESSION_SHELL), 1), vec![2]);
    assert_eq!(shell_pids(&rows(ROOT_IS_SHELL), 1), vec![2]);
    assert_eq!(shell_pids(&rows(PPID_CYCLE), 1), vec![3]);
    assert_eq!(shell_pids(&rows(SHELL_SORTING), 1), vec![4, 9]);
}

#[test]
fn has_background_shell_is_true_only_when_a_shell_hangs_under_the_root() {
    assert!(has_background_shell(&rows(NODE_THEN_SHELL), 1));
    assert!(!has_background_shell(&rows(SDK_SESSION), 10));
    assert!(!has_background_shell(&rows(SHELL_IN_OTHER_SESSION_ONLY), 1));
    assert!(!has_background_shell(&rows(ROOT_IS_ONLY_SHELL), 1));
    assert!(!has_background_shell(&[], 1));
}

#[test]
fn is_shell_matches_basename_and_login_dash_only() {
    for name in "zsh -zsh /bin/dash /usr/local/bin/-fish fish sh".split(' ') {
        assert!(is_shell(name), "{name}");
    }
    for name in ["claude", "/Users/matt/.local/bin/claude", ""] {
        assert!(!is_shell(name), "{name:?}");
    }
}

#[test]
fn cached_table_reuses_the_copy_until_max_age_then_reloads() {
    for (elapsed, max_age, reused, expected_loads) in [(59, 60, true, 1), (2, 2, false, 2)] {
        let cache = Mutex::new(None);
        let base = Instant::now();
        let mut loads = 0;
        let mut load = || {
            loads += 1;
            Some(table(&[(1, 0, "docker")]))
        };
        let ttl = Duration::from_secs(max_age);
        let later_at = base + Duration::from_secs(elapsed);
        let first = cached_table(&cache, base, ttl, &mut load).expect("loaded");
        let later = cached_table(&cache, later_at, ttl, &mut load).expect("reloaded");
        assert_eq!(std::sync::Arc::ptr_eq(&first, &later), reused);
        assert_eq!(loads, expected_loads);
    }
}

#[test]
fn cached_table_does_not_cache_a_failed_snapshot() {
    let cache = Mutex::new(None);
    let base = Instant::now();
    let mut loads = 0;
    let mut failing = || {
        loads += 1;
        None
    };
    assert!(cached_table(&cache, base, Duration::from_secs(60), &mut failing).is_none());
    assert!(cached_table(&cache, base, Duration::from_secs(60), &mut failing).is_none());
    assert_eq!(loads, 2);
    let recovered = || Some(table(&[(1, 0, "docker")]));
    assert!(cached_table(&cache, base, Duration::from_secs(60), recovered).is_some());
}

#[test]
fn snapshot_returns_table_containing_this_process() {
    let entries = snapshot().expect("the process table should be readable on this host");
    assert!(!entries.is_empty());
    let own = entries.iter().find(|entry| entry.pid == std::process::id());
    let own = own.expect("this process must be in the table");
    assert_eq!(own.ppid, std::os::unix::process::parent_id());
}

#[test]
fn snapshot_lists_a_spawned_shell_as_a_child_of_this_process() {
    let mut child = Command::new("sh")
        .args(["-c", "read _"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn sh helper");
    let pid = child.id();
    let snapshot_result = snapshot();
    child.kill().expect("kill sh helper");
    child.wait().expect("reap sh helper");
    let entries = snapshot_result.expect("the process table should be readable on this host");
    let found = entries.iter().find(|entry| entry.pid == pid);
    let found = found.expect("the spawned shell must be in the table");
    assert_eq!(found.ppid, std::process::id());
    assert!(is_shell(&found.comm), "unexpected comm {:?}", found.comm);
}

#[test]
fn parse_top_skips_the_header_and_reads_host_pids() {
    let output = "PID PPID COMMAND\n  101     5 tini\n  102   101 claude\n\
        103   102 /bin/bash\n";
    let expected = table(&[
        (101, 5, "tini"),
        (102, 101, "claude"),
        (103, 102, "/bin/bash"),
    ]);
    assert_eq!(parse_top(output), expected);
}

#[test]
fn container_table_reads_top_of_every_container_for_the_task() {
    let calls = RefCell::new(Vec::new());
    let c1_top = "PID PPID COMMAND\n 101 5 tini\n";
    let c2_top = "PID PPID COMMAND\n 201 7 tini\n 202 201 zsh\n";
    let run = |args: &[&str]| -> io::Result<Output> {
        calls.borrow_mut().push(args.join(" "));
        if args[0] == "ps" {
            return Ok(docker_output("c1 boot-1 srv\nc2 boot-1 srv\n", 0));
        }
        match args[1] {
            "c1" => Ok(docker_output(c1_top, 0)),
            _ => Ok(docker_output(c2_top, 0)),
        }
    };
    let expected = rows("101 5 tini\n201 7 tini\n202 201 zsh\n");
    assert_eq!(container_table(&run, "srv", "key"), Some(expected));
    let expected = format!("{PS_ARGV}\ntop c1 -eo pid,ppid,comm\ntop c2 -eo pid,ppid,comm");
    assert_eq!(calls.into_inner().join("\n"), expected);
}

#[test]
fn container_table_is_unknown_when_docker_fails() {
    let daemon_down = |_: &[&str]| -> io::Result<Output> { Err(io::Error::other("no socket")) };
    assert_eq!(container_table(&daemon_down, "srv", "key"), None);
    let list_fails = |_: &[&str]| -> io::Result<Output> { Ok(docker_output("", 1)) };
    assert_eq!(container_table(&list_fails, "srv", "key"), None);
    let top_fails = |args: &[&str]| match args[0] {
        "ps" => Ok(docker_output("c1 boot-1 srv\n", 0)),
        _ => Ok(docker_output("", 1)),
    };
    assert_eq!(container_table(&top_fails, "srv", "key"), None);
}

#[test]
fn container_background_shell_is_found_under_the_init_process() {
    assert!(has_container_background_shell(&rows(CONTAINER_SHELL)));
    assert!(!has_container_background_shell(&rows(CONTAINER_NODE)));
    assert!(!has_container_background_shell(&[]));
}

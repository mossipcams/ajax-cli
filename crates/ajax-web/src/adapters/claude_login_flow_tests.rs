use super::*;
use std::{fs, io::Read, path::Path, path::PathBuf};

type T = ClaudeLoginTarget;

fn flow(link: u64, overall: u64) -> ClaudeLoginFlow {
    ClaudeLoginFlow::new(Duration::from_millis(link), Duration::from_millis(overall))
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/claude-login-flow-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(f: &ClaudeLoginFlow, script: &str, arg: Option<&Path>) -> ClaudeLoginPhase {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", script, "sh"]);
    if let Some(p) = arg {
        cmd.arg(p);
    }
    f.start_command(T::Host, Ok(cmd))
}

fn until(
    f: &ClaudeLoginFlow,
    ms: u64,
    check: impl Fn(&ClaudeLoginPhase) -> bool,
) -> ClaudeLoginPhase {
    let deadline = Instant::now() + Duration::from_millis(ms);
    loop {
        let p = f.phase();
        if check(&p) || Instant::now() >= deadline {
            return p;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn waiting(f: &ClaudeLoginFlow) -> String {
    match until(f, 1500, |p| matches!(p, ClaudeLoginPhase::Waiting { .. })) {
        ClaudeLoginPhase::Waiting { url, .. } => url,
        other => panic!("expected Waiting, got {other:?}"),
    }
}

fn waiting_flow(script: &str, arg: Option<&Path>) -> (ClaudeLoginFlow, String) {
    let f = flow(1000, 2000);
    run(&f, script, arg);
    let url = waiting(&f);
    (f, url)
}

fn failed(f: &ClaudeLoginFlow) -> ClaudeLoginPhase {
    until(f, 1500, |p| matches!(p, ClaudeLoginPhase::Failed { .. }))
}

fn failed_phase(msg: &str) -> ClaudeLoginPhase {
    ClaudeLoginPhase::Failed {
        target: T::Host,
        message: msg.to_string(),
    }
}

fn read(path: &Path) -> String {
    let mut s = String::new();
    fs::File::open(path)
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    s
}

const LINK: &str = "printf 'Opening browser to sign in\\nIf the browser did not open, visit:\\nhttps://claude.ai/oauth/test-123\\nPaste code here if prompted > '; IFS= read -r line; printf '%s\\n' \"$line\" > \"$1\"; exit 0";

#[test]
fn link_appears_and_phase_is_waiting_with_exact_url() {
    let (f, url) = waiting_flow(LINK, Some(&scratch("link").join("received")));
    assert_eq!(url, "https://claude.ai/oauth/test-123");
    let _ = f.cancel();
}

#[test]
fn good_code_gives_succeeded_and_script_received_exactly_the_code_line() {
    let received = scratch("good").join("received");
    let (f, _) = waiting_flow(LINK, Some(&received));
    assert_eq!(
        f.submit_code("CODE123"),
        Ok(ClaudeLoginPhase::Verifying { target: T::Host })
    );
    assert_eq!(
        until(&f, 1500, |p| matches!(
            p,
            ClaudeLoginPhase::Succeeded { .. }
        )),
        ClaudeLoginPhase::Succeeded { target: T::Host }
    );
    assert_eq!(read(&received), "CODE123\n");
}

#[test]
fn bad_code_gives_fixed_message_and_serialized_phase_does_not_contain_code() {
    let received = scratch("bad").join("received");
    let script = "printf 'https://claude.com/oauth/bad-1\\nPaste code here if prompted > '; IFS= read -r line; printf '%s\\n' \"$line\" > \"$1\"; printf \"Couldn't log in: That code wasn't accepted. SECRET-CODE\\n\"; exit 1";
    let (f, url) = waiting_flow(script, Some(&received));
    assert_eq!(url, "https://claude.com/oauth/bad-1");
    let _ = f.submit_code("SECRET-CODE");
    let phase = failed(&f);
    assert_eq!(
        phase,
        failed_phase("That code wasn't accepted. Start again to get a new code.")
    );
    assert!(!serde_json::to_string(&phase)
        .unwrap()
        .contains("SECRET-CODE"));
}

#[test]
fn rejected_code_reported_on_stderr_gives_the_fixed_message() {
    let script = "printf 'https://claude.ai/oauth/stderr-bad\\nPaste code here if prompted > '; IFS= read -r line; printf \"Couldn't log in: That code wasn't accepted. SECRET-CODE\\n\" >&2; exit 1";
    let (f, url) = waiting_flow(script, None);
    assert_eq!(url, "https://claude.ai/oauth/stderr-bad");
    let _ = f.submit_code("SECRET-CODE");
    let phase = failed(&f);
    assert_eq!(
        phase,
        failed_phase("That code wasn't accepted. Start again to get a new code.")
    );
    assert!(!serde_json::to_string(&phase)
        .unwrap()
        .contains("SECRET-CODE"));
}

#[test]
fn non_claude_url_is_ignored_and_link_timeout_fires() {
    let f = flow(200, 2000);
    run(&f, "printf 'https://example.com/nope\\n'; sleep 5", None);
    assert_eq!(
        failed(&f),
        failed_phase("Claude did not return a sign-in link.")
    );
}

#[test]
fn overall_timeout_kills_the_flow() {
    let f = flow(1000, 300);
    run(
        &f,
        "printf 'https://claude.ai/oauth/slow\\n'; sleep 5",
        None,
    );
    assert_eq!(
        failed(&f),
        failed_phase("Claude sign-in timed out. Try again.")
    );
}

#[test]
fn cancel_returns_idle_and_the_script_process_is_dead() {
    let pid_file = scratch("cancel").join("pid");
    let (f, _) = waiting_flow(
        "printf '%s\\n' \"$$\" > \"$1\"; printf 'https://claude.ai/oauth/cancel\\n'; sleep 30",
        Some(&pid_file),
    );
    assert_eq!(f.cancel(), ClaudeLoginPhase::Idle);
    let deadline = Instant::now() + Duration::from_secs(1);
    let pid: i32 = loop {
        if let Some(pid) = fs::read_to_string(&pid_file)
            .ok()
            .and_then(|c| c.trim().parse().ok())
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "pid file not written");
        thread::sleep(Duration::from_millis(10));
    };
    loop {
        let alive = Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !alive || Instant::now() >= deadline {
            assert!(!alive, "process {pid} still alive after cancel");
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(f.phase(), ClaudeLoginPhase::Idle);
}

#[test]
fn second_start_while_in_flight_spawns_nothing() {
    let dir = scratch("second");
    let (marker, other) = (dir.join("marker"), dir.join("other"));
    let (f, _) = waiting_flow(
        "printf 'started\\n' >> \"$1\"; printf 'https://claude.ai/oauth/second\\n'; sleep 5",
        Some(&marker),
    );
    assert!(matches!(
        run(&f, "printf 'other\\n' > \"$1\"; exit 0", Some(&other)),
        ClaudeLoginPhase::Waiting { .. }
    ));
    thread::sleep(Duration::from_millis(100));
    assert!(!other.exists());
    assert_eq!(read(&marker).matches("started").count(), 1);
    let _ = f.cancel();
}

#[test]
fn invalid_codes_are_rejected() {
    let (f, _) = waiting_flow(LINK, Some(&scratch("invalid").join("received")));
    for code in [
        "",
        "ab cd",
        "ab\ncd",
        "ab\u{1}cd",
        "ab\u{e9}cd",
        &"a".repeat(2049),
    ] {
        assert_eq!(
            f.submit_code(code),
            Err(SubmitCodeError::Invalid),
            "{code:?}"
        );
    }
    assert!(matches!(f.phase(), ClaudeLoginPhase::Waiting { .. }));
    let _ = f.cancel();
}

#[test]
fn submit_while_idle_gives_not_waiting() {
    assert_eq!(
        flow(1000, 2000).submit_code("abc"),
        Err(SubmitCodeError::NotWaiting)
    );
}

#[test]
fn spawn_failure_gives_fixed_message() {
    assert_eq!(
        flow(1000, 2000).start_command(
            T::Host,
            Ok(Command::new("/definitely/not/a-real-binary-xyz"))
        ),
        failed_phase("Could not start Claude sign-in.")
    );
}

#[test]
fn serde_shape_of_each_phase() {
    let expected = [
        (ClaudeLoginPhase::Idle, r#"{"phase":"idle"}"#),
        (
            ClaudeLoginPhase::Starting { target: T::Sandbox },
            r#"{"phase":"starting","target":"sandbox"}"#,
        ),
        (
            ClaudeLoginPhase::Waiting {
                target: T::Host,
                url: "https://claude.ai/x".into(),
            },
            r#"{"phase":"waiting","target":"host","url":"https://claude.ai/x"}"#,
        ),
        (
            ClaudeLoginPhase::Verifying { target: T::Host },
            r#"{"phase":"verifying","target":"host"}"#,
        ),
        (
            ClaudeLoginPhase::Succeeded { target: T::Sandbox },
            r#"{"phase":"succeeded","target":"sandbox"}"#,
        ),
        (
            ClaudeLoginPhase::Failed {
                target: T::Host,
                message: "no".into(),
            },
            r#"{"phase":"failed","target":"host","message":"no"}"#,
        ),
    ];
    for (phase, text) in expected {
        assert_eq!(serde_json::to_string(&phase).unwrap(), text);
    }
    assert_eq!(
        serde_json::from_str::<T>(r#""sandbox""#).unwrap(),
        T::Sandbox
    );
    assert_eq!(serde_json::to_string(&T::Host).unwrap(), r#""host""#);
}

#[test]
fn global_flow_allows_ten_minutes_and_waits_thirty_seconds_for_the_link() {
    let flow = ClaudeLoginFlow::global();
    assert_eq!(flow.shared.link_timeout, Duration::from_secs(30));
    assert_eq!(flow.shared.overall_timeout, Duration::from_secs(600));
}

#[test]
fn cancel_right_after_start_kills_the_process() {
    let pid_file = scratch("cancel-early").join("pid");
    let f = flow(5000, 5000);
    let _ = run(
        &f,
        "printf '%s\\n' \"$$\" > \"$1\"; sleep 30",
        Some(&pid_file),
    );
    assert_eq!(f.cancel(), ClaudeLoginPhase::Idle);
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if let Ok(content) = fs::read_to_string(&pid_file) {
            if let Ok(pid) = content.trim().parse::<i32>() {
                let alive = Command::new("kill")
                    .args(["-0", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if !alive {
                    assert_eq!(f.phase(), ClaudeLoginPhase::Idle);
                    return;
                }
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    let alive = fs::read_to_string(&pid_file)
        .ok()
        .and_then(|c| c.trim().parse::<i32>().ok())
        .map(|pid| {
            Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        })
        .unwrap_or(false);
    assert!(!alive, "process still alive after cancel");
    assert_eq!(f.phase(), ClaudeLoginPhase::Idle);
}

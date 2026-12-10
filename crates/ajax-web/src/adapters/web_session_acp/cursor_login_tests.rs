use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{with_test_cursor_sdk_module, CursorCredentialStatus, CursorLogin, CursorLoginPhase};

const FAKE_KEY: &str = "sk-RUST-FAKE-SECRET";
const LOGIN_URL: &str = "https://cursor.test/login?x=1";
const EXPIRES_AT_MS: u64 = 4_102_444_800_000;

const FAKE_SDK: &str = r#"
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const releasePath = join(dirname(fileURLToPath(import.meta.url)), "release");

export class FileCredentialStore {
  constructor(path) { this.path = path; }
  async load() {
    try { return JSON.parse(readFileSync(this.path, "utf8")); } catch { return undefined; }
  }
  async save(creds) { writeFileSync(this.path, JSON.stringify(creds)); }
}

export class InMemoryCredentialStore {
  constructor() { this.creds = null; }
  async load() { return this.creds; }
  async save(creds) { this.creds = creds; }
}

const FAKE_KEY = "sk-RUST-FAKE-SECRET";

export const Cursor = {
  auth: {
    async login(options) {
      options.onLoginUrl("https://cursor.test/login?x=1");
      if (process.argv.join(" ").includes("leak-exit")) {
        process.stderr.write('leak sk-RUST-FAKE-SECRET\n');
        process.exit(3);
      }
      await new Promise((resolve, reject) => {
        const poll = setInterval(() => {
          if (options.signal?.aborted) {
            clearInterval(poll);
            reject(new Error("aborted"));
            return;
          }
          try {
            readFileSync(releasePath);
            clearInterval(poll);
            resolve();
          } catch {}
        }, 20);
      });
      const creds = {
        version: 1,
        backendUrl: "x",
        apiKey: FAKE_KEY,
        apiKeyExpiresAtMs: 4102444800000,
        email: "op@example.com",
        createdAtMs: 1,
      };
      await options.store.save(creds);
      return creds;
    },
  },
  async me(creds) {
    if (creds?.apiKey !== FAKE_KEY) throw new Error("invalid api key");
    return { userEmail: "op@example.com" };
  },
};

export function sdkVersion() { return "0.0.0-fake"; }
"#;

const FAKE_SDK_HANG: &str = r#"
import { writeFileSync } from "node:fs";

setInterval(() => {}, 1000);

export class FileCredentialStore {
  constructor(path) { this.path = path; }
  async load() { return undefined; }
  async save(creds) { writeFileSync(this.path, JSON.stringify(creds)); }
}

export class InMemoryCredentialStore {
  constructor() { this.creds = null; }
  async load() { return this.creds; }
  async save(creds) { this.creds = creds; }
}

export const Cursor = {
  auth: {
    async login(options) {
      options.onLoginUrl("https://cursor.test/login?x=1");
      // Never resolves and ignores options.signal on purpose.
      return new Promise(() => {});
    },
  },
  async me(creds) {
    throw new Error("invalid api key");
  },
};

export function sdkVersion() { return "0.0.0-fake-hang"; }
"#;

fn fresh_dir(label: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "ajax-cursor-login-test-{}-{}",
        std::process::id(),
        label
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    (dir.clone(), dir.join("fake_cursor_sdk.mjs"))
}

fn assert_observed_no_key_leak(observed: &[serde_json::Value]) {
    for value in observed {
        let text = value.to_string();
        assert!(
            !text.contains(FAKE_KEY),
            "serialized phase leaks the key: {text}"
        );
    }
}

fn poll_until(
    login: &CursorLogin,
    matches: impl Fn(&CursorLoginPhase) -> bool,
    deadline: Duration,
    observed: &mut Vec<serde_json::Value>,
) -> CursorLoginPhase {
    let start = Instant::now();
    loop {
        let phase = login.phase();
        observed.push(serde_json::to_value(&phase).expect("phase serializes"));
        if matches(&phase) {
            return phase;
        }
        assert!(
            start.elapsed() < deadline,
            "timed out polling; last phase: {phase:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn poll_status(
    login: &CursorLogin,
    observed: &mut Vec<serde_json::Value>,
) -> CursorCredentialStatus {
    let status = login.status().expect("status() succeeds");
    observed.push(serde_json::to_value(&status).expect("status serializes"));
    status
}

fn with_fake_sdk<F>(label: &str, sdk: &str, run: F)
where
    F: FnOnce(&PathBuf),
{
    let (dir, sdk_path) = fresh_dir(label);
    std::fs::write(&sdk_path, sdk).expect("write fake SDK");
    with_test_cursor_sdk_module(&sdk_path, || run(&dir));
}

fn wait_for_waiting(
    login: &CursorLogin,
    observed: &mut Vec<serde_json::Value>,
) -> CursorLoginPhase {
    poll_until(
        login,
        |p| matches!(p, CursorLoginPhase::Waiting { .. }),
        Duration::from_secs(10),
        observed,
    )
}

fn complete_login_with_release(
    login: &CursorLogin,
    release: &PathBuf,
    observed: &mut Vec<serde_json::Value>,
) -> CursorLoginPhase {
    std::fs::write(release, "go").expect("create release file");
    poll_until(
        login,
        |p| matches!(p, CursorLoginPhase::Succeeded { .. }),
        Duration::from_secs(10),
        observed,
    )
}

#[test]
fn cursor_login_success_phase_status_and_leak_checks() {
    with_fake_sdk("success", FAKE_SDK, |dir| {
        let store = dir.join("auth.json");
        let release = dir.join("release");
        let login = CursorLogin::new(Some(store.clone()), Duration::from_secs(30));
        let mut observed: Vec<serde_json::Value> = Vec::new();

        assert!(!poll_status(&login, &mut observed).present);
        assert!(!serde_json::to_string(&login.phase())
            .unwrap()
            .contains(FAKE_KEY));

        let started = Instant::now();
        login.start();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "start() blocked"
        );

        let waiting = wait_for_waiting(&login, &mut observed);
        match &waiting {
            CursorLoginPhase::Waiting { url } => assert_eq!(url, LOGIN_URL),
            other => panic!("expected Waiting, got {other:?}"),
        }
        assert!(
            !release.exists(),
            "release file must not predate the Waiting assertion"
        );
        let again = login.start();
        assert_eq!(
            again, waiting,
            "second start must return the live Waiting phase"
        );

        let phase = complete_login_with_release(&login, &release, &mut observed);
        match phase {
            CursorLoginPhase::Succeeded {
                email,
                expires_at_ms,
            } => {
                assert_eq!(email.as_deref(), Some("op@example.com"));
                assert_eq!(expires_at_ms, Some(EXPIRES_AT_MS));
            }
            other => panic!("expected Succeeded, got {other:?}"),
        }
        assert!(store.exists(), "store file missing after success");
        assert!(std::fs::read_to_string(&store)
            .expect("store exists")
            .contains(FAKE_KEY));

        let present = poll_status(&login, &mut observed);
        assert!(present.present);
        assert_eq!(present.valid, Some(true));
        assert_eq!(present.error.as_deref(), None);
        for value in &observed {
            let text = serde_json::to_string(value).expect("value serializes");
            assert!(
                !text.contains(FAKE_KEY),
                "serialization leaks the key: {text}"
            );
        }
    });
}

#[test]
fn cursor_login_cancel_and_timeout_failures() {
    with_fake_sdk("cancel", FAKE_SDK, |dir| {
        let store = dir.join("auth.json");
        let login = CursorLogin::new(Some(store.clone()), Duration::from_secs(30));
        let mut observed: Vec<serde_json::Value> = Vec::new();
        login.start();
        wait_for_waiting(&login, &mut observed);
        login.cancel();
        match poll_until(
            &login,
            |p| matches!(p, CursorLoginPhase::Failed { .. }),
            Duration::from_secs(10),
            &mut observed,
        ) {
            CursorLoginPhase::Failed { message } => assert_eq!(message, "cancelled"),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert!(
            !store.exists(),
            "cancelled login must not create the store file"
        );
        assert_observed_no_key_leak(&observed);
    });

    with_fake_sdk("timeout", FAKE_SDK, |dir| {
        let login = CursorLogin::new(Some(dir.join("auth.json")), Duration::from_millis(500));
        let mut observed: Vec<serde_json::Value> = Vec::new();
        login.start();
        match poll_until(
            &login,
            |p| matches!(p, CursorLoginPhase::Failed { .. }),
            Duration::from_secs(10),
            &mut observed,
        ) {
            CursorLoginPhase::Failed { message } => {
                assert!(
                    message.contains("timed out"),
                    "unexpected message: {message}"
                )
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_observed_no_key_leak(&observed);
    });
}

#[test]
fn cancel_with_unresponsive_sidecar_times_out_and_allows_restart() {
    with_fake_sdk("hang-cancel", FAKE_SDK_HANG, |dir| {
        let login = CursorLogin::new(Some(dir.join("auth.json")), Duration::from_millis(800));
        let mut observed: Vec<serde_json::Value> = Vec::new();
        login.start();
        wait_for_waiting(&login, &mut observed);
        login.cancel();
        match poll_until(
            &login,
            |p| matches!(p, CursorLoginPhase::Failed { .. }),
            Duration::from_secs(10),
            &mut observed,
        ) {
            CursorLoginPhase::Failed { message } => assert!(
                message.contains("timed out"),
                "expected a timeout failure, got: {message}"
            ),
            other => panic!("expected Failed after cancel, got {other:?}"),
        }
        let restarted = login.start();
        assert!(
            matches!(
                restarted,
                CursorLoginPhase::Idle
                    | CursorLoginPhase::Waiting { .. }
                    | CursorLoginPhase::Failed { .. }
            ),
            "start() after a timed-out flow returned an unexpected phase: {restarted:?}"
        );
        assert_observed_no_key_leak(&observed);
    });
}

#[test]
fn leaked_stderr_on_exit_never_reaches_failed_phase_message() {
    with_fake_sdk("leak-exit", FAKE_SDK, |dir| {
        let login = CursorLogin::new(Some(dir.join("auth.json")), Duration::from_secs(30));
        let mut observed: Vec<serde_json::Value> = Vec::new();
        login.start();
        let phase = poll_until(
            &login,
            |p| matches!(p, CursorLoginPhase::Failed { .. }),
            Duration::from_secs(10),
            &mut observed,
        );
        match phase {
            CursorLoginPhase::Failed { ref message } => {
                assert_eq!(message.as_str(), "cursor login exited unexpectedly")
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        let text = serde_json::to_string(&phase).expect("phase serializes");
        assert!(
            !text.contains(FAKE_KEY),
            "serialized phase leaks the key: {text}"
        );
        assert_observed_no_key_leak(&observed);
    });
}

#[test]
fn hung_sidecar_exits_after_parent_closes_stdin() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    with_fake_sdk("hang-orphan", FAKE_SDK_HANG, |dir| {
        let store = dir.join("auth.json");
        let (program, args) =
            super::cursor_sdk_spawn::cursor_login_launch("login", Some(store.as_path()))
                .expect("login launch");
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn login sidecar");

        let mut first = String::new();
        BufReader::new(child.stdout.take().expect("stdout piped"))
            .read_line(&mut first)
            .expect("read url line");
        assert!(first.contains("\"url\""), "expected url line, got: {first}");

        drop(child.stdin.take());
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if child.try_wait().expect("try_wait").is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("hung login sidecar outlived its closed stdin");
    });
}

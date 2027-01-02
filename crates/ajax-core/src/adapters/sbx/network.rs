use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::process::Output;
use std::sync::{Mutex, PoisonError};

use super::allow_network_argv;
use super::launch::failure_detail;

const TASK_HOSTS: &[&str] = &[
    "api.anthropic.com",
    "console.anthropic.com",
    "claude.ai",
    "claude.com",
    "platform.claude.com",
    "api.openai.com",
    "chatgpt.com",
    "www.chatgpt.com",
    "auth.openai.com",
    "api2.cursor.sh",
    "api3.cursor.sh",
    "repo42.cursor.sh",
    "cursor.com",
    "opencode.ai",
    "localhost:18000",
    "github.com",
    "api.github.com",
    "codeload.github.com",
    "objects.githubusercontent.com",
    "raw.githubusercontent.com",
    "registry.npmjs.org",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
    "static.rust-lang.org",
];

static ALLOWED_NETWORK: Mutex<BTreeSet<(String, String)>> = Mutex::new(BTreeSet::new());

const DELEGATE_URL_ERR: &str = "delegate URL is not a local address";

fn delegate_host(env: &[(String, String)]) -> Result<Option<String>, String> {
    let Some((_, url)) = env.iter().find(|(key, _)| key == "AJAX_DELEGATE_URL") else {
        return Ok(None);
    };
    parse_delegate_url(url).map(Some)
}

fn parse_delegate_url(url: &str) -> Result<String, String> {
    let Some(rest) = url.strip_prefix("http://") else {
        return Err(DELEGATE_URL_ERR.to_string());
    };
    if rest.contains('@') {
        return Err(DELEGATE_URL_ERR.to_string());
    }
    let authority = match rest.split('/').next() {
        Some(part) if !part.is_empty() => part,
        _ => return Err(DELEGATE_URL_ERR.to_string()),
    };
    let Some((host, port_str)) = authority.rsplit_once(':') else {
        return Err(DELEGATE_URL_ERR.to_string());
    };
    if host.is_empty() || port_str.is_empty() || port_str.contains(':') {
        return Err(DELEGATE_URL_ERR.to_string());
    }
    let port: u16 = port_str.parse().map_err(|_| DELEGATE_URL_ERR.to_string())?;
    if port == 0 {
        return Err(DELEGATE_URL_ERR.to_string());
    }
    match host {
        "host.docker.internal" | "127.0.0.1" | "localhost" => Ok(format!("localhost:{port}")),
        _ => Err(DELEGATE_URL_ERR.to_string()),
    }
}

pub(super) fn sandbox_env(env: &[(String, String)]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::with_capacity(env.len());
    for (key, value) in env {
        if key == "AJAX_DELEGATE_URL" {
            let rewritten = sandbox_delegate_url(value)?;
            out.push((key.clone(), rewritten));
        } else {
            out.push((key.clone(), value.clone()));
        }
    }
    Ok(out)
}

fn sandbox_delegate_url(url: &str) -> Result<String, String> {
    parse_delegate_url(url)?;
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| DELEGATE_URL_ERR.to_string())?;
    let suffix = match rest.find('/') {
        Some(index) => &rest[index..],
        None => "",
    };
    let authority = match rest.split('/').next() {
        Some(part) if !part.is_empty() => part,
        _ => return Err(DELEGATE_URL_ERR.to_string()),
    };
    let port_str = authority
        .rsplit_once(':')
        .map(|(_, port)| port)
        .ok_or_else(|| DELEGATE_URL_ERR.to_string())?;
    Ok(format!("http://host.docker.internal:{port_str}{suffix}"))
}

fn is_github_host(host: &str) -> bool {
    let base = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    base == "github.com" || base.ends_with(".github.com")
}

fn host_list(env: &[(String, String)], separate: Option<&[String]>) -> Result<Vec<String>, String> {
    let mut hosts: Vec<String> = TASK_HOSTS
        .iter()
        .filter(|host| separate.is_none() || !is_github_host(host))
        .map(|host| (*host).to_string())
        .collect();
    if let Some(delegate) = delegate_host(env)? {
        hosts.push(delegate);
    }
    if let Some(extra) = separate {
        for host in extra {
            if is_github_host(host) {
                continue;
            }
            if !hosts.iter().any(|existing| existing == host) {
                hosts.push(host.clone());
            }
        }
    }
    Ok(hosts)
}

pub(super) fn ensure_allowed(
    sbx: &Path,
    sandbox: &str,
    env: &[(String, String)],
    separate: Option<&[String]>,
    created: bool,
    run: &impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<(), String> {
    let hosts = host_list(env, separate)?;
    let joined = hosts.join(",");
    let key = (sandbox.to_string(), joined.clone());
    {
        let mut allowed = ALLOWED_NETWORK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if created {
            allowed.retain(|(name, _)| name != sandbox);
        }
        if allowed.contains(&key) {
            return Ok(());
        }
    }
    let host_refs: Vec<&str> = hosts.iter().map(String::as_str).collect();
    let argv = allow_network_argv(sandbox, &host_refs)?;
    let argv_refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    if let Some(detail) = failure_detail(run(sbx, &argv_refs)) {
        return Err(format!("sandbox network rules could not be set: {detail}"));
    }
    ALLOWED_NETWORK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key);
    Ok(())
}

#[cfg(test)]
pub(super) fn allow_network_argv_for_env(
    sandbox: &str,
    env: &[(String, String)],
    separate: Option<&[String]>,
) -> Result<Vec<String>, String> {
    let hosts = host_list(env, separate)?;
    let host_refs: Vec<&str> = hosts.iter().map(String::as_str).collect();
    allow_network_argv(sandbox, &host_refs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn unique_sandbox() -> String {
        format!("ajax-net-{}", COUNTER.fetch_add(1, Ordering::SeqCst))
    }

    fn output(code: i32, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    fn ok() -> Output {
        output(0, "")
    }

    fn fail(stderr: &str) -> Output {
        output(1, stderr)
    }

    fn strs(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    #[test]
    fn allow_argv_without_delegate() {
        let sandbox = unique_sandbox();
        let argv = allow_network_argv_for_env(&sandbox, &[], None).unwrap();
        let mut want = strs(&[
            "--no-input",
            "policy",
            "allow",
            "network",
            "--sandbox",
            &sandbox,
        ]);
        want.push(TASK_HOSTS.join(","));
        assert_eq!(argv, want);
    }

    #[test]
    fn allow_argv_with_delegate() {
        let sandbox = unique_sandbox();
        let env = vec![(
            "AJAX_DELEGATE_URL".to_string(),
            "http://127.0.0.1:4242/delegate".to_string(),
        )];
        let argv = allow_network_argv_for_env(&sandbox, &env, None).unwrap();
        let mut want = strs(&[
            "--no-input",
            "policy",
            "allow",
            "network",
            "--sandbox",
            &sandbox,
        ]);
        let mut hosts: Vec<String> = TASK_HOSTS.iter().map(|h| (*h).to_string()).collect();
        hosts.push("localhost:4242".to_string());
        want.push(hosts.join(","));
        assert_eq!(argv, want);
    }

    #[test]
    fn delegate_host_table() {
        let ok_cases: &[(&str, &str)] = &[
            ("http://127.0.0.1:1", "localhost:1"),
            ("http://localhost:9", "localhost:9"),
            ("http://host.docker.internal:18000", "localhost:18000"),
            ("http://127.0.0.1:8080/path", "localhost:8080"),
        ];
        for &(url, want) in ok_cases {
            let env = vec![("AJAX_DELEGATE_URL".to_string(), url.to_string())];
            assert_eq!(delegate_host(&env).unwrap().as_deref(), Some(want), "{url}");
        }
        assert!(delegate_host(&[]).unwrap().is_none());

        let reject: &[&str] = &[
            "https://127.0.0.1:1",
            "http://evil.com:1",
            "http://127.0.0.1",
            "http://user@127.0.0.1:1",
            "http://127.0.0.1:65536",
            "not-a-url",
        ];
        for url in reject {
            let env = vec![("AJAX_DELEGATE_URL".to_string(), (*url).to_string())];
            let err = delegate_host(&env).unwrap_err();
            assert_eq!(err, DELEGATE_URL_ERR);
            assert!(!err.contains(url), "{err}");
        }
    }

    #[test]
    fn sandbox_env_rewrites_delegate_url() {
        let cases: &[(&str, &str)] = &[
            ("http://127.0.0.1:4242", "http://host.docker.internal:4242"),
            ("http://localhost:9", "http://host.docker.internal:9"),
            (
                "http://host.docker.internal:18000",
                "http://host.docker.internal:18000",
            ),
            (
                "http://127.0.0.1:8080/path",
                "http://host.docker.internal:8080/path",
            ),
        ];
        for &(input, want) in cases {
            let env = vec![("AJAX_DELEGATE_URL".to_string(), input.to_string())];
            let out = sandbox_env(&env).unwrap();
            assert_eq!(out[0].1, want, "{input}");
        }
        let unchanged = vec![("OTHER".to_string(), "x".to_string())];
        assert_eq!(sandbox_env(&unchanged).unwrap(), unchanged);
        let bad = vec![(
            "AJAX_DELEGATE_URL".to_string(),
            "https://127.0.0.1:1".to_string(),
        )];
        let err = sandbox_env(&bad).unwrap_err();
        assert_eq!(err, DELEGATE_URL_ERR);
        assert!(!err.contains("https://"));
    }

    #[test]
    fn repeat_call_is_skipped() {
        let sandbox = unique_sandbox();
        let calls = AtomicU32::new(0);
        let run = |_sbx: &Path, _argv: &[&str]| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(ok())
        };
        ensure_allowed(Path::new("/sbx"), &sandbox, &[], None, false, &run).unwrap();
        ensure_allowed(Path::new("/sbx"), &sandbox, &[], None, false, &run).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn created_true_runs_again() {
        let sandbox = unique_sandbox();
        let calls = AtomicU32::new(0);
        let run = |_sbx: &Path, _argv: &[&str]| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(ok())
        };
        ensure_allowed(Path::new("/sbx"), &sandbox, &[], None, false, &run).unwrap();
        ensure_allowed(Path::new("/sbx"), &sandbox, &[], None, true, &run).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn changed_delegate_port_runs_again() {
        let sandbox = unique_sandbox();
        let calls = AtomicU32::new(0);
        let run = |_sbx: &Path, _argv: &[&str]| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(ok())
        };
        ensure_allowed(
            Path::new("/sbx"),
            &sandbox,
            &[(
                "AJAX_DELEGATE_URL".to_string(),
                "http://127.0.0.1:1".to_string(),
            )],
            None,
            false,
            &run,
        )
        .unwrap();
        ensure_allowed(
            Path::new("/sbx"),
            &sandbox,
            &[(
                "AJAX_DELEGATE_URL".to_string(),
                "http://127.0.0.1:2".to_string(),
            )],
            None,
            false,
            &run,
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn extra_hosts_append_after_delegate_and_skip_duplicates() {
        let sandbox = unique_sandbox();
        let env = vec![(
            "AJAX_DELEGATE_URL".to_string(),
            "http://127.0.0.1:4242/delegate".to_string(),
        )];
        let extra = vec![
            "example.com".to_string(),
            "github.com".to_string(),
            "api.github.com".to_string(),
            "other.test".to_string(),
        ];
        let argv = allow_network_argv_for_env(&sandbox, &env, Some(&extra)).unwrap();
        let hosts = argv.last().expect("host list");
        let parts: Vec<&str> = hosts.split(',').collect();
        let delegate_idx = parts
            .iter()
            .position(|host| *host == "localhost:4242")
            .expect("delegate host");
        let example_idx = parts
            .iter()
            .position(|host| *host == "example.com")
            .expect("extra host");
        assert!(delegate_idx < example_idx);
        assert!(!parts.contains(&"github.com"));
        assert!(!parts.contains(&"api.github.com"));
        assert!(parts.contains(&"other.test"));
    }

    #[test]
    fn separate_sandbox_skips_github_hosts_with_port_or_case() {
        let sandbox = unique_sandbox();
        let extra = vec![
            "github.com:443".to_string(),
            "GitHub.COM".to_string(),
            "api.github.com:443".to_string(),
            "API.GITHUB.COM".to_string(),
            "*.github.com".to_string(),
            "example.com".to_string(),
        ];
        let argv = allow_network_argv_for_env(&sandbox, &[], Some(&extra)).unwrap();
        let hosts = argv.last().expect("host list");
        let parts: Vec<&str> = hosts.split(',').collect();
        assert!(!parts.iter().any(|host| is_github_host(host)));
        assert!(parts.contains(&"example.com"));
    }

    #[test]
    fn ordinary_sandbox_includes_github_hosts() {
        let sandbox = unique_sandbox();
        let argv = allow_network_argv_for_env(&sandbox, &[], None).unwrap();
        let hosts = argv.last().expect("host list");
        let parts: Vec<&str> = hosts.split(',').collect();
        assert!(parts.contains(&"github.com"));
        assert!(parts.contains(&"api.github.com"));
    }

    #[test]
    fn changed_extra_hosts_runs_again() {
        let sandbox = unique_sandbox();
        let calls = AtomicU32::new(0);
        let run = |_sbx: &Path, _argv: &[&str]| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(ok())
        };
        let first = vec!["one.extra".to_string()];
        ensure_allowed(Path::new("/sbx"), &sandbox, &[], Some(&first), false, &run).unwrap();
        let second = vec!["two.extra".to_string()];
        ensure_allowed(Path::new("/sbx"), &sandbox, &[], Some(&second), false, &run).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn slow_sandbox_does_not_block_other_sandbox() {
        use std::sync::mpsc;
        use std::thread;
        use std::time::Duration;

        let sandbox_slow = unique_sandbox();
        let sandbox_fast = unique_sandbox();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let slow = thread::spawn(move || {
            let run = |_sbx: &Path, _argv: &[&str]| {
                let _ = started_tx.send(());
                match release_rx.recv() {
                    Ok(()) => Ok(ok()),
                    Err(err) => Err(io::Error::other(err.to_string())),
                }
            };
            ensure_allowed(Path::new("/sbx"), &sandbox_slow, &[], None, false, &run)
        });
        started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("slow run did not start");
        let run = |_sbx: &Path, _argv: &[&str]| Ok(ok());
        ensure_allowed(Path::new("/sbx"), &sandbox_fast, &[], None, false, &run).unwrap();
        release_tx.send(()).expect("release slow run");
        slow.join().unwrap().unwrap();
    }

    #[test]
    fn failure_is_retried_on_next_call() {
        let sandbox = unique_sandbox();
        let calls = AtomicU32::new(0);
        let run = |_sbx: &Path, _argv: &[&str]| {
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 1 {
                Ok(fail("policy boom"))
            } else {
                Ok(ok())
            }
        };
        let err = ensure_allowed(Path::new("/sbx"), &sandbox, &[], None, false, &run).unwrap_err();
        assert!(err.starts_with("sandbox network rules could not be set: "));
        assert!(err.contains("policy boom"));
        ensure_allowed(Path::new("/sbx"), &sandbox, &[], None, false, &run).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

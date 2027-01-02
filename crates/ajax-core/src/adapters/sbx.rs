pub mod credentials;
pub mod launch;
pub mod leftovers;
#[cfg(test)]
mod live_tests;
pub mod network;
pub mod read_only;
pub mod ready;
pub mod removal;
pub mod run;
pub mod settings;
pub mod shell;
pub mod task;
pub mod template;

use std::path::Path;

use crate::adapters::docker_sandbox::stable_hash;
use crate::config::SandboxConfig;

pub fn resolve_sbx() -> Result<std::path::PathBuf, String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("sbx"))
        .chain(["/opt/homebrew/bin/sbx", "/usr/local/bin/sbx"].map(std::path::PathBuf::from))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| "agent sandbox is on but sbx is not installed; install Docker Sandboxes (sbx) or set AJAX_SANDBOX=off".to_string())
}

pub fn sandbox_name(task_key: &str) -> String {
    let mut slug = String::new();
    for c in task_key.chars() {
        let mapped = if c.is_ascii_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            '-'
        };
        if mapped == '-' && slug.ends_with('-') {
            continue;
        }
        slug.push(mapped);
    }
    let slug = slug.trim_matches('-');
    let hash = format!("{:016x}", stable_hash(task_key.as_bytes()));
    if slug.is_empty() || slug != task_key || format!("ajax-{slug}").len() > 63 {
        if slug.is_empty() {
            return format!("ajax-{hash}");
        }
        let max_slug = 63usize
            .saturating_sub("ajax-".len())
            .saturating_sub(1 + hash.len());
        let truncated = slug.get(..max_slug).unwrap_or(slug).trim_end_matches('-');
        return format!("ajax-{truncated}-{hash}");
    }
    format!("ajax-{slug}")
}

pub fn create_argv(
    name: &str,
    image: &str,
    main_checkout: &Path,
    resources: &SandboxConfig,
) -> Vec<String> {
    let mut argv = strings(&[
        "--no-input",
        "create",
        "--clone",
        "--no-progress",
        "--skills",
        "off",
        "--pull",
        "never",
        "--cpus",
    ]);
    argv.push(resources.cpus.to_string());
    argv.extend(strings(&["--memory"]));
    argv.push(resources.memory.clone());
    argv.extend(strings(&["--name"]));
    argv.push(name.to_string());
    argv.extend(strings(&["--template"]));
    argv.push(image.to_string());
    argv.extend(strings(&["shell"]));
    argv.push(main_checkout.display().to_string());
    argv
}

pub struct SandboxExec<'a> {
    pub name: &'a str,
    pub tty: bool,
    pub workdir: Option<&'a Path>,
    pub env: &'a [(String, String)],
    pub env_file: Option<&'a Path>,
    pub program: &'a str,
    pub args: &'a [String],
}

pub fn exec_argv(exec: &SandboxExec<'_>) -> Vec<String> {
    let mut argv = strings(&["--no-input", "exec", "-i"]);
    if exec.tty {
        argv.push("-t".to_string());
    }
    if let Some(workdir) = exec.workdir {
        argv.extend(strings(&["-w"]));
        argv.push(workdir.display().to_string());
    }
    for (key, value) in exec.env {
        argv.extend(strings(&["-e"]));
        argv.push(format!("{key}={value}"));
    }
    if let Some(env_file) = exec.env_file {
        argv.extend(strings(&["--env-file"]));
        argv.push(env_file.display().to_string());
    }
    argv.push(exec.name.to_string());
    argv.push(exec.program.to_string());
    argv.extend(exec.args.iter().cloned());
    argv
}

pub fn allow_network_argv(name: &str, hosts: &[&str]) -> Result<Vec<String>, String> {
    if hosts.is_empty() {
        return Err("no network hosts provided: at least one host is required".to_string());
    }
    for host in hosts {
        validate_network_host(host)?;
    }
    let mut argv = strings(&[
        "--no-input",
        "policy",
        "allow",
        "network",
        "--sandbox",
        name,
    ]);
    argv.push(hosts.join(","));
    Ok(argv)
}

fn validate_network_host(host: &str) -> Result<(), String> {
    let reject = |reason: &str| -> Result<(), String> {
        Err(format!("invalid network host '{host}': {reason}"))
    };
    if host.is_empty() {
        return reject("host must not be empty");
    }
    if host.starts_with('-') {
        return reject("host must not start with '-'");
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'*'))
    {
        return reject("host may only contain ASCII letters, digits, '.', '-', ':', and '*'");
    }
    if host.contains('*') {
        return validate_wildcard_host(host)
            .map_err(|reason| format!("invalid network host '{host}': {reason}"));
    }
    Ok(())
}

fn validate_wildcard_host(host: &str) -> Result<(), String> {
    let (prefix_len, expected_stars) = if host.starts_with("**.") {
        (3, 2)
    } else if host.starts_with("*.") {
        (2, 1)
    } else {
        return Err("wildcards must start with '*.' or '**.'".to_string());
    };
    if host.matches('*').count() != expected_stars {
        return Err("wildcards must contain no other '*'".to_string());
    }
    let remainder = &host[prefix_len..];
    if remainder.contains('*') {
        return Err("wildcards must contain no other '*'".to_string());
    }
    let host_part = match remainder.split_once(':') {
        Some((host_part, port)) => {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return Err("wildcard port must be a non-empty number".to_string());
            }
            host_part
        }
        None => remainder,
    };
    let labels: Vec<&str> = host_part.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|label| label.is_empty()) {
        return Err(
            "wildcard host must have at least two non-empty dot-separated labels".to_string(),
        );
    }
    Ok(())
}

pub fn rm_argv(name: &str) -> Vec<String> {
    strings(&["--no-input", "rm", "--force", name])
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RemovalState {
    pub dirty_paths: Vec<String>,
    pub unfetched_branches: Vec<String>,
}

pub fn removal_blockers(state: Option<&RemovalState>) -> Vec<String> {
    let Some(state) = state else {
        return vec!["sandbox removal blocked: sandbox state could not be checked".to_string()];
    };
    let mut blockers = Vec::new();
    if !state.dirty_paths.is_empty() {
        let shown = &state.dirty_paths[..state.dirty_paths.len().min(5)];
        let extra = state.dirty_paths.len() - shown.len();
        blockers.push(format!(
            "{} uncommitted file{}: {}{}",
            state.dirty_paths.len(),
            if state.dirty_paths.len() == 1 {
                ""
            } else {
                "s"
            },
            shown.join(", "),
            if extra > 0 {
                format!(" and {extra} more")
            } else {
                String::new()
            }
        ));
    }
    if !state.unfetched_branches.is_empty() {
        blockers.push(format!(
            "{} branch{} not fetched to the host: {}",
            state.unfetched_branches.len(),
            if state.unfetched_branches.len() == 1 {
                ""
            } else {
                "es"
            },
            state.unfetched_branches.join(", ")
        ));
    }
    blockers
}

fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn create_argv_is_exact() {
        let resources = SandboxConfig {
            cpus: 4,
            memory: "8g".to_string(),
            browse_hosts: Vec::new(),
        };
        assert_eq!(
            create_argv(
                "ajax-fix-login",
                "ajax-agent:test",
                Path::new("/Users/matt/projects/web"),
                &resources,
            ),
            words(
                "--no-input create --clone --no-progress --skills off --pull never --cpus 4 --memory 8g --name ajax-fix-login --template ajax-agent:test shell /Users/matt/projects/web"
            )
        );
    }

    #[test]
    fn exec_argv_minimal_is_exact() {
        let args: Vec<String> = Vec::new();
        let exec = SandboxExec {
            name: "ajax-fix-login",
            tty: false,
            workdir: None,
            env: &[],
            env_file: None,
            program: "sh",
            args: &args,
        };

        assert_eq!(
            exec_argv(&exec),
            words("--no-input exec -i ajax-fix-login sh")
        );
    }

    #[test]
    fn exec_argv_with_every_option_is_exact() {
        let env = vec![
            ("FOO".to_string(), "bar".to_string()),
            ("EMPTY".to_string(), String::new()),
        ];
        let args = vec!["-c".to_string(), "echo hi".to_string()];
        let exec = SandboxExec {
            name: "ajax-fix-login",
            tty: true,
            workdir: Some(Path::new("/work")),
            env: &env,
            env_file: Some(Path::new("/tmp/env")),
            program: "sh",
            args: &args,
        };

        assert_eq!(
            exec_argv(&exec),
            vec![
                "--no-input",
                "exec",
                "-i",
                "-t",
                "-w",
                "/work",
                "-e",
                "FOO=bar",
                "-e",
                "EMPTY=",
                "--env-file",
                "/tmp/env",
                "ajax-fix-login",
                "sh",
                "-c",
                "echo hi",
            ]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn allow_network_argv_is_exact() {
        assert_eq!(
            allow_network_argv("ajax-fix-login", &["example.com", "localhost:18000"]).unwrap(),
            words("--no-input policy allow network --sandbox ajax-fix-login example.com,localhost:18000")
        );
    }

    #[test]
    fn rm_argv_is_exact() {
        assert_eq!(
            rm_argv("ajax-fix-login"),
            words("--no-input rm --force ajax-fix-login")
        );
    }

    #[test]
    fn sandbox_name_plain_key() {
        assert_eq!(sandbox_name("fix-login"), "ajax-fix-login");
    }

    #[test]
    fn sandbox_name_sanitized_key_gets_hash() {
        let name = sandbox_name("Fix/Login_1");
        assert_ne!(name, "ajax-Fix-Login-1");
        assert!(name.starts_with("ajax-fix-login-"));
        assert_eq!(name.len(), "ajax-fix-login-1-".len() + 16);
        assert!(name.ends_with(&format!("{:016x}", stable_hash(b"Fix/Login_1"))));
    }

    #[test]
    fn sandbox_name_distinguishes_slash_and_hyphen() {
        assert_ne!(sandbox_name("a/b"), sandbox_name("a-b"));
    }

    #[test]
    fn sandbox_name_long_key_truncates_and_keeps_hash() {
        let first = sandbox_name(&("a".repeat(199) + "x"));
        let second = sandbox_name(&("a".repeat(199) + "y"));
        assert!(first.len() <= 63, "{first}");
        assert!(second.len() <= 63, "{second}");
        assert_ne!(first, second);
        assert!(first.ends_with(&format!(
            "{:016x}",
            stable_hash(("a".repeat(199) + "x").as_bytes())
        )));
    }

    #[test]
    fn sandbox_name_empty_key() {
        assert_eq!(sandbox_name(""), format!("ajax-{:016x}", stable_hash(b"")));
    }

    #[test]
    fn allow_network_accepts_valid_entries() {
        for hosts in [
            &["*.cursor.sh"][..],
            &["**.example.com"][..],
            &["localhost:18000"][..],
            &["example.com"][..],
            &["*.cursor.sh:443"][..],
        ] {
            assert!(
                allow_network_argv("ajax-fix-login", hosts).is_ok(),
                "expected {hosts:?} to be accepted"
            );
        }
    }

    #[test]
    fn allow_network_rejects_bad_entries() {
        let cases: Vec<Vec<&str>> = vec![
            Vec::new(),
            vec![""],
            vec!["-example.com"],
            vec!["exa mple.com"],
            vec!["example,com"],
            vec!["example/com"],
            vec!["*"],
            vec!["**"],
            vec!["*:443"],
            vec!["*.com"],
            vec!["**.*"],
        ];
        for hosts in cases {
            let error = allow_network_argv("ajax-fix-login", &hosts).unwrap_err();
            if let Some(bad) = hosts.first() {
                assert!(
                    error.contains(bad),
                    "expected error to name {bad:?}, got {error}"
                );
            }
        }
    }

    #[test]
    fn removal_blockers_none_is_blocked() {
        let blockers = removal_blockers(None);
        assert_eq!(blockers.len(), 1);
        assert!(blockers[0].contains("could not be checked"));
    }

    #[test]
    fn removal_blockers_clean_is_empty() {
        assert!(removal_blockers(Some(&RemovalState::default())).is_empty());
    }

    #[test]
    fn removal_blockers_dirty_lists_paths() {
        let state = RemovalState {
            dirty_paths: vec!["src/main.rs".to_string(), "notes.txt".to_string()],
            unfetched_branches: Vec::new(),
        };
        let blockers = removal_blockers(Some(&state));
        assert_eq!(blockers.len(), 1);
        assert!(blockers[0].contains("2"));
        assert!(blockers[0].contains("src/main.rs"));
        assert!(blockers[0].contains("notes.txt"));
    }

    #[test]
    fn removal_blockers_dirty_caps_at_five() {
        let state = RemovalState {
            dirty_paths: (1..=7).map(|n| format!("file{n}.txt")).collect(),
            unfetched_branches: Vec::new(),
        };
        let blockers = removal_blockers(Some(&state));
        assert_eq!(blockers.len(), 1);
        assert!(
            blockers[0].starts_with("7 uncommitted files:"),
            "{}",
            blockers[0]
        );
        assert!(blockers[0].contains("file5.txt"), "{}", blockers[0]);
        assert!(!blockers[0].contains("file6.txt"), "{}", blockers[0]);
        assert!(blockers[0].contains("and 2 more"), "{}", blockers[0]);
    }

    #[test]
    fn removal_blockers_dirty_five_shows_no_more() {
        let state = RemovalState {
            dirty_paths: (1..=5).map(|n| format!("file{n}.txt")).collect(),
            unfetched_branches: Vec::new(),
        };
        let blockers = removal_blockers(Some(&state));
        assert_eq!(blockers.len(), 1);
        assert!(blockers[0].contains("file5.txt"), "{}", blockers[0]);
        assert!(!blockers[0].contains("more"), "{}", blockers[0]);
    }

    #[test]
    fn removal_blockers_unfetched_lists_branches() {
        let state = RemovalState {
            dirty_paths: Vec::new(),
            unfetched_branches: vec!["ajax/fix-login".to_string()],
        };
        let blockers = removal_blockers(Some(&state));
        assert_eq!(blockers.len(), 1);
        assert!(blockers[0].contains("ajax/fix-login"));
    }

    #[test]
    fn removal_blockers_both_reports_two() {
        let state = RemovalState {
            dirty_paths: vec!["src/main.rs".to_string()],
            unfetched_branches: vec!["ajax/fix-login".to_string()],
        };
        assert_eq!(removal_blockers(Some(&state)).len(), 2);
    }
}

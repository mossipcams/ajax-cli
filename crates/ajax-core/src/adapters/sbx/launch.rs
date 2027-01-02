use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Output;

use super::credentials;
use super::network;
use super::ready::ensure_ready;
use super::run::RUN_ENV;
use super::task::SbxTask;
use super::{exec_argv, SandboxExec};
use crate::adapters::docker_sandbox::CODEX_SANDBOX_OVERRIDE;

pub(super) use super::ready::{failure_detail, sandbox_exists};

pub struct SbxLaunch<'a> {
    pub task: &'a SbxTask,
    pub home: &'a Path,
    pub task_folder: &'a Path,
    pub program: &'a str,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a [(String, String)],
    pub tty: bool,
    pub read_only: bool,
    pub run: &'a str,
}

pub fn sbx_command(
    sbx: &Path,
    launch: &SbxLaunch<'_>,
    run: impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<(PathBuf, Vec<String>), String> {
    ensure_ready(
        sbx,
        launch.home,
        launch.task,
        launch.task_folder,
        launch.env,
        &run,
    )?;

    let env: Vec<(String, String)> = network::sandbox_env(launch.env)?
        .into_iter()
        .filter(|(key, _)| !matches!(key.as_str(), "PATH" | "HOME" | RUN_ENV))
        .collect();
    let mut env = credentials::with_placeholders(env);
    env.push((RUN_ENV.to_string(), launch.run.to_string()));

    let file_name = Path::new(launch.program).file_name();
    let program = file_name
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut args = Vec::new();
    if file_name == Some(OsStr::new("codex")) {
        args.extend(
            CODEX_SANDBOX_OVERRIDE
                .iter()
                .map(|part| (*part).to_string()),
        );
    }
    args.extend(launch.args.iter().cloned());

    let (exec_program, exec_args) = if launch.read_only {
        super::read_only::wrap_program_args(
            &program,
            &args,
            launch.cwd,
            &launch.task.main_checkout,
            launch.task_folder,
            &env,
        )
    } else {
        (program, args)
    };

    let argv = exec_argv(&SandboxExec {
        name: &launch.task.sandbox,
        tty: launch.tty,
        workdir: Some(launch.cwd),
        env: &env,
        env_file: None,
        program: &exec_program,
        args: &exec_args,
    });
    Ok((sbx.to_path_buf(), argv))
}

pub fn stop_argv(argv: &[String]) -> Option<Vec<String>> {
    use super::run;
    if argv.len() < 3 || argv[0] != "--no-input" || argv[1] != "exec" || argv[2] != "-i" {
        return None;
    }
    let (mut index, mut run_id) = (3usize, None);
    loop {
        match argv.get(index).map(String::as_str) {
            Some("-t") => index += 1,
            Some("-w") | Some("--env-file") => {
                argv.get(index + 1)?;
                index += 2;
            }
            Some("-e") => {
                let value = argv.get(index + 1)?;
                if run_id.is_none() {
                    run_id = value
                        .strip_prefix(&format!("{RUN_ENV}="))
                        .map(str::to_string);
                }
                index += 2;
            }
            Some(name) => return Some(run::kill_argv(name, &run_id?)),
            None => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::run;
    use super::super::settings;
    use super::super::{create_argv, template};
    use super::*;
    use std::fs;
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::ExitStatus;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn unique_sandbox() -> String {
        format!("ajax-test-{}", COUNTER.fetch_add(1, Ordering::SeqCst))
    }

    fn scratch_home() -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-launch-tests")
            .join(format!(
                "home-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::SeqCst)
            ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn task(sandbox: &str) -> SbxTask {
        SbxTask {
            sandbox: sandbox.to_string(),
            main_checkout: PathBuf::from("/main"),
            branch: "ajax/fix".to_string(),
            resources: crate::config::SandboxConfig {
                cpus: 4,
                memory: "8g".to_string(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        }
    }

    fn template_listing() -> String {
        let reference = template::template_reference(template::REPOSITORY, "harnesses", 42);
        let (repository, tag) = reference.rsplit_once(':').unwrap_or(("", ""));
        format!("{repository} {tag} id1\n")
    }

    fn output(code: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    fn ok(stdout: &str) -> Output {
        output(0, stdout, "")
    }
    fn fail(stderr: &str) -> Output {
        output(1, "", stderr)
    }

    struct Fake {
        sandbox: String,
        calls: Mutex<Vec<Vec<String>>>,
        exists: Mutex<bool>,
        bad_json: bool,
        ls_failure: bool,
        template_failure: bool,
        create_failure: bool,
        create_fails_but_appears: bool,
        prepare_failure: bool,
        network_failure: bool,
        settings_cp_failure: bool,
        settings_apply_failure: bool,
        template_listing: String,
    }

    impl Fake {
        fn new(sandbox: &str, exists: bool) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                exists: Mutex::new(exists),
                bad_json: false,
                ls_failure: false,
                template_failure: false,
                create_failure: false,
                create_fails_but_appears: false,
                prepare_failure: false,
                network_failure: false,
                settings_cp_failure: false,
                settings_apply_failure: false,
                template_listing: if exists {
                    String::new()
                } else {
                    template_listing()
                },
                sandbox: sandbox.to_string(),
            }
        }

        fn is_prepare_exec(argv: &[String]) -> bool {
            argv.len() >= 2 && argv[1] == "exec" && argv.iter().any(|part| part == "/work/task")
        }

        fn is_apply_exec(argv: &[String]) -> bool {
            argv.len() >= 2
                && argv[1] == "exec"
                && argv.iter().any(|part| part == settings::SANDBOX_ARCHIVE)
        }

        fn run(&self, sbx: &Path, argv: &[&str]) -> io::Result<Output> {
            let _ = sbx;
            let argv: Vec<String> = argv.iter().map(|part| (*part).to_string()).collect();
            self.calls.lock().unwrap().push(argv.clone());
            if argv.len() >= 2 && argv[0] == "--no-input" && argv[1] == "ls" {
                if self.bad_json {
                    return Ok(ok("not json"));
                }
                if self.ls_failure {
                    return Ok(fail("list boom\nsecond line\n"));
                }
                if *self.exists.lock().unwrap() {
                    return Ok(ok(&format!(r#"[{{"name":"{}","extra":1}}]"#, self.sandbox)));
                }
                return Ok(ok("[]"));
            }
            if argv.len() >= 3 && argv[1] == "template" && argv[2] == "ls" {
                if self.template_failure {
                    return Ok(fail("template boom\n"));
                }
                return Ok(ok(&self.template_listing));
            }
            if argv.len() >= 4 && argv[1] == "policy" && argv[2] == "allow" && argv[3] == "network"
            {
                return Ok(if self.network_failure {
                    fail("network boom\n")
                } else {
                    ok("")
                });
            }
            if argv.len() >= 2 && argv[1] == "cp" {
                return Ok(if self.settings_cp_failure {
                    fail("cp boom\n")
                } else {
                    ok("")
                });
            }
            if Self::is_apply_exec(&argv) {
                return Ok(if self.settings_apply_failure {
                    fail("apply boom\n")
                } else {
                    ok("")
                });
            }
            if argv.len() >= 2 && argv[1] == "create" {
                if self.create_fails_but_appears {
                    *self.exists.lock().unwrap() = true;
                    return Ok(fail("create raced\n"));
                }
                if self.create_failure {
                    return Ok(fail("create boom\n"));
                }
                *self.exists.lock().unwrap() = true;
                return Ok(ok(""));
            }
            if Self::is_prepare_exec(&argv) {
                if self.prepare_failure {
                    return Ok(fail("prepare boom\n"));
                }
                return Ok(ok(""));
            }
            Ok(ok(""))
        }
    }

    type LaunchResult = (Result<(PathBuf, Vec<String>), String>, Vec<Vec<String>>);

    #[allow(clippy::too_many_arguments)]
    fn launch_with(
        fake: Arc<Fake>,
        home: &Path,
        program: &str,
        args: Vec<String>,
        env: Vec<(String, String)>,
        tty: bool,
        read_only: bool,
        run_id: &str,
    ) -> LaunchResult {
        let start = fake.calls.lock().unwrap().len();
        let task = task(&fake.sandbox);
        let cwd = Path::new("/work/task");
        let launch = SbxLaunch {
            task: &task,
            home,
            task_folder: cwd,
            program,
            args: &args,
            cwd,
            env: &env,
            tty,
            read_only,
            run: run_id,
        };
        let result = sbx_command(Path::new("/usr/local/bin/sbx"), &launch, |sbx, argv| {
            fake.run(sbx, argv)
        });
        let calls = fake.calls.lock().unwrap();
        (result, calls[start..].to_vec())
    }

    fn strs(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    fn words(text: &str, sandbox: &str) -> Vec<String> {
        text.split_whitespace()
            .map(|word| word.replacen("{sandbox}", sandbox, 1))
            .collect()
    }

    fn network_argv(sandbox: &str) -> Vec<String> {
        network::allow_network_argv_for_env(sandbox, &[], None).unwrap()
    }

    fn network_hosts_from_calls(calls: &[Vec<String>]) -> Option<String> {
        calls.iter().find_map(|argv| {
            if argv.len() >= 5
                && argv.first().map(String::as_str) == Some("--no-input")
                && argv.get(1).map(String::as_str) == Some("policy")
                && argv.get(2).map(String::as_str) == Some("allow")
                && argv.get(3).map(String::as_str) == Some("network")
            {
                argv.last().cloned()
            } else {
                None
            }
        })
    }

    fn settings_cp_argv(sandbox: &str, home: &Path) -> Vec<String> {
        let archive = home
            .join(".config/ajax/sbx-settings")
            .join(format!("{sandbox}.{}.tar", std::process::id()));
        settings::copy_argv(sandbox, &archive)
    }

    fn settings_apply_argv(sandbox: &str, home: &Path) -> Vec<String> {
        settings::apply_argv(sandbox, home)
    }

    fn placeholder_env_flags() -> &'static str {
        "-e CLAUDE_CODE_OAUTH_TOKEN=sk-ant-oat01-ajax-sandbox-placeholder -e CURSOR_API_KEY=ajax-sandbox-cursor-placeholder -e OPENCODE_API_KEY=ajax-sandbox-opencode-placeholder"
    }

    fn launch_claude(fake: Arc<Fake>, home: &Path, read_only: bool, run_id: &str) -> LaunchResult {
        launch_with(
            fake,
            home,
            "claude",
            Vec::new(),
            Vec::new(),
            false,
            read_only,
            run_id,
        )
    }

    #[test]
    fn existing_sandbox_is_not_created_again() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let task = task(&sandbox);
        let fake = Arc::new(Fake::new(&sandbox, true));
        let (result, recorded) = launch_with(
            Arc::clone(&fake),
            &home,
            "claude",
            strs(&["-p", "hi"]),
            Vec::new(),
            false,
            false,
            "run-1",
        );
        let (path, argv) = result.unwrap();
        assert_eq!(path, PathBuf::from("/usr/local/bin/sbx"));
        assert_eq!(recorded.len(), 5);
        assert_eq!(recorded[0], strs(&["--no-input", "ls", "--json"]));
        assert_eq!(recorded[1], network_argv(&sandbox));
        assert_eq!(recorded[2], settings_cp_argv(&sandbox, &home));
        assert_eq!(recorded[3], settings_apply_argv(&sandbox, &home));
        assert_eq!(
            recorded[4],
            run::prepare_argv(
                &sandbox,
                Path::new("/work/task"),
                &task.branch,
                task.setup.as_deref(),
            )
        );
        assert_eq!(
            argv,
            words(
                &format!(
                    "--no-input exec -i -w /work/task {} -e AJAX_SBX_RUN=run-1 {{sandbox}} claude -p hi",
                    placeholder_env_flags()
                ),
                &sandbox
            )
        );
    }

    #[test]
    fn missing_sandbox_is_created_with_exact_argv() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let task = task(&sandbox);
        let (_, recorded) =
            launch_claude(Arc::new(Fake::new(&sandbox, false)), &home, false, "run-1");
        assert_eq!(recorded.len(), 7);
        assert_eq!(recorded[0], strs(&["--no-input", "ls", "--json"]));
        assert_eq!(recorded[1], template::list_argv());
        assert_eq!(
            recorded[2],
            create_argv(
                &sandbox,
                &template::template_reference(template::REPOSITORY, "harnesses", 42),
                &task.main_checkout,
                &task.resources
            )
        );
        assert_eq!(recorded[3], network_argv(&sandbox));
        assert_eq!(recorded[4], settings_cp_argv(&sandbox, &home));
        assert_eq!(recorded[5], settings_apply_argv(&sandbox, &home));
        assert_eq!(
            recorded[6],
            run::prepare_argv(
                &sandbox,
                Path::new("/work/task"),
                &task.branch,
                task.setup.as_deref(),
            )
        );
    }

    #[test]
    fn failures_are_errors() {
        type Configure = fn(&mut Fake) -> bool;
        let cases: &[(bool, Configure, &str, &str, usize)] = &[
            (true, |fake| { fake.ls_failure = true; false }, "sbx sandbox list failed: ", "second line", 1),
            (true, |fake| { fake.bad_json = true; false }, "sbx sandbox list failed: ", "", 1),
            (false, |fake| { fake.template_failure = true; false }, "sbx image list failed: ", "template boom", 2),
            (false, |fake| { fake.template_listing = String::new(); false }, "sandbox image is not built yet; it builds when the Ajax web server starts, retry shortly", "not built yet", 2),
            (false, |fake| { fake.create_failure = true; false }, "sandbox could not be created: ", "create boom", 4),
            (true, |fake| { fake.prepare_failure = true; false }, "sandbox worktree could not be prepared: ", "prepare boom", 5),
            (true, |fake| { fake.network_failure = true; false }, "sandbox network rules could not be set: ", "network boom", 2),
        ];
        for &(exists, configure, start, text, expected_calls) in cases {
            let sandbox = unique_sandbox();
            let home = scratch_home();
            let mut fake = Fake::new(&sandbox, exists);
            let read_only = configure(&mut fake);
            let (result, recorded) = launch_claude(Arc::new(fake), &home, read_only, "run-1");
            let err = result.unwrap_err();
            assert!(
                err.starts_with(start) && (text.is_empty() || err.contains(text)),
                "{err}"
            );
            assert_eq!(recorded.len(), expected_calls);
        }
    }

    #[test]
    fn failed_create_continues_when_second_ls_finds_sandbox() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let task = task(&sandbox);
        let mut fake = Fake::new(&sandbox, false);
        fake.create_fails_but_appears = true;
        let (result, recorded) = launch_claude(Arc::new(fake), &home, false, "run-1");
        result.unwrap();
        assert_eq!(recorded.len(), 8);
        assert_eq!(recorded[4], network_argv(&sandbox));
        assert_eq!(recorded[5], settings_cp_argv(&sandbox, &home));
        assert_eq!(recorded[6], settings_apply_argv(&sandbox, &home));
        assert_eq!(
            recorded[7],
            run::prepare_argv(
                &sandbox,
                Path::new("/work/task"),
                &task.branch,
                task.setup.as_deref(),
            )
        );
    }

    fn final_argv(program: &str) -> (String, Vec<String>) {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let fake = Arc::new(Fake::new(&sandbox, true));
        let env = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("HOME".to_string(), "/home/me".to_string()),
            ("KEEP".to_string(), "yes".to_string()),
            ("AJAX_SBX_RUN".to_string(), "caller".to_string()),
        ];
        let (result, _) = launch_with(
            fake,
            &home,
            program,
            strs(&["-p", "hi"]),
            env,
            true,
            false,
            "run-42",
        );
        let (_path, argv) = result.unwrap();
        assert!(argv.contains(&sandbox));
        (sandbox, argv)
    }

    #[test]
    fn final_argv_for_claude_and_codex() {
        let cases = [
            ("/opt/homebrew/bin/claude", "claude -p hi"),
            (
                "/opt/homebrew/bin/codex",
                "codex -c sandbox_mode=\"danger-full-access\" -p hi",
            ),
        ];
        for (program, tail) in cases {
            let (sandbox, argv) = final_argv(program);
            let want = format!(
                "--no-input exec -i -t -w /work/task -e KEEP=yes {} -e AJAX_SBX_RUN=run-42 {{sandbox}} {tail}",
                placeholder_env_flags()
            );
            assert_eq!(argv, words(&want, &sandbox), "{program}");
        }
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let env = vec![(
            "AJAX_DELEGATE_URL".to_string(),
            "http://127.0.0.1:4242".to_string(),
        )];
        let (result, recorded) = launch_with(
            Arc::new(Fake::new(&sandbox, true)),
            &home,
            "claude",
            Vec::new(),
            env,
            false,
            false,
            "run-1",
        );
        let (_, argv) = result.unwrap();
        assert!(recorded
            .iter()
            .any(|a| a.iter().any(|p| p.contains("localhost:4242"))));
        assert!(argv
            .join(" ")
            .contains("-e AJAX_DELEGATE_URL=http://host.docker.internal:4242"));
    }

    #[test]
    fn read_only_launch_argv_is_exact() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let task = task(&sandbox);
        let (result, recorded) = launch_with(
            Arc::new(Fake::new(&sandbox, true)),
            &home,
            "claude",
            strs(&["-p", "hello world"]),
            vec![("KEEP".to_string(), "yes".to_string())],
            false,
            true,
            "run-ro",
        );
        let (_, argv) = result.unwrap();
        assert_eq!(recorded.len(), 5);
        let mut launch_env = super::super::credentials::with_placeholders(vec![(
            "KEEP".to_string(),
            "yes".to_string(),
        )]);
        launch_env.push((run::RUN_ENV.to_string(), "run-ro".to_string()));
        let (sh_program, sh_args) = super::super::read_only::wrap_program_args(
            "claude",
            &strs(&["-p", "hello world"]),
            Path::new("/work/task"),
            &task.main_checkout,
            Path::new("/work/task"),
            &launch_env,
        );
        let want = exec_argv(&SandboxExec {
            name: &sandbox,
            tty: false,
            workdir: Some(Path::new("/work/task")),
            env: &launch_env,
            env_file: None,
            program: &sh_program,
            args: &sh_args,
        });
        assert_eq!(argv, want);
        let run_flag = argv
            .iter()
            .position(|part| part == &format!("{}=run-ro", run::RUN_ENV))
            .unwrap();
        assert!(run_flag < argv.iter().position(|part| part == &sandbox).unwrap());
    }

    #[test]
    fn stop_argv_recovers_kill_or_none() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let (_, argv) = launch_claude(Arc::new(Fake::new(&sandbox, true)), &home, false, "run-42")
            .0
            .unwrap();
        assert_eq!(stop_argv(&argv), Some(run::kill_argv(&sandbox, "run-42")));
        let (_, read_only_argv) =
            launch_claude(Arc::new(Fake::new(&sandbox, true)), &home, true, "run-42")
                .0
                .unwrap();
        assert_eq!(
            stop_argv(&read_only_argv),
            Some(run::kill_argv(&sandbox, "run-42"))
        );
        let position = argv.iter().position(|arg| arg == &sandbox).unwrap();
        let mut with_env_file = argv;
        with_env_file.splice(
            position..position,
            ["--env-file".to_string(), "/tmp/env".to_string()],
        );
        assert_eq!(
            stop_argv(&with_env_file),
            Some(run::kill_argv(&sandbox, "run-42"))
        );
        for bad in [
            "run --rm -i -e AJAX_SBX_RUN=run-1 image claude",
            "--no-input exec -i ajax-test claude -e AJAX_SBX_RUN=evil",
        ] {
            assert_eq!(stop_argv(&words(bad, "")), None);
        }
    }

    #[test]
    fn two_threads_launching_same_missing_sandbox_create_once() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let fake = Arc::new(Fake::new(&sandbox, false));
        let spawn = |fake: Arc<Fake>| {
            let home = home.clone();
            thread::spawn(move || launch_claude(fake, &home, false, "run-1").0)
        };
        let first = spawn(Arc::clone(&fake));
        let second = spawn(Arc::clone(&fake));
        assert!(first.join().unwrap().is_ok());
        assert!(second.join().unwrap().is_ok());
        let recorded = fake.calls.lock().unwrap().clone();
        let count = |kind: &str| {
            recorded
                .iter()
                .filter(|argv| argv.len() >= 2 && argv[1] == kind)
                .count()
        };
        assert_eq!(count("create"), 1);
        assert_eq!(count("cp"), 1);
        assert_eq!(
            recorded
                .iter()
                .filter(|argv| Fake::is_prepare_exec(argv))
                .count(),
            2
        );
    }

    #[test]
    fn launch_strips_real_credentials_and_uses_placeholders() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let env = vec![
            ("GH_TOKEN".to_string(), "real-secret".to_string()),
            ("ANTHROPIC_API_KEY".to_string(), "real-secret".to_string()),
        ];
        let (result, recorded) = launch_with(
            Arc::new(Fake::new(&sandbox, true)),
            &home,
            "claude",
            Vec::new(),
            env,
            false,
            false,
            "run-1",
        );
        let (_path, argv) = result.unwrap();
        for part in argv.iter().chain(recorded.iter().flatten()) {
            assert!(
                !part.contains("real-secret"),
                "credential leaked in argv part: {part:?}"
            );
        }
        assert!(argv.join(" ").contains(placeholder_env_flags()));
    }

    #[test]
    fn settings_copied_once_per_sandbox_until_recreated() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let fake = Arc::new(Fake::new(&sandbox, true));
        let (_, first) = launch_claude(Arc::clone(&fake), &home, false, "run-1");
        assert_eq!(
            first
                .iter()
                .filter(|argv| argv.get(1).map(String::as_str) == Some("cp"))
                .count(),
            1
        );
        let (_, second) = launch_claude(Arc::clone(&fake), &home, false, "run-2");
        assert_eq!(
            second
                .iter()
                .filter(|argv| argv.get(1).map(String::as_str) == Some("cp"))
                .count(),
            0
        );
        let (_, third) = launch_claude(Arc::new(Fake::new(&sandbox, false)), &home, false, "run-3");
        assert!(third
            .iter()
            .any(|argv| argv.get(1).map(String::as_str) == Some("create")));
        assert_eq!(
            third
                .iter()
                .filter(|argv| argv.get(1).map(String::as_str) == Some("cp"))
                .count(),
            1
        );
    }

    #[test]
    fn settings_copy_and_apply_failures_leave_no_archive_and_retry() {
        for (cp_fail, apply_fail, boom) in [(true, false, "cp boom"), (false, true, "apply boom")] {
            let sandbox = unique_sandbox();
            let home = scratch_home();
            let archive = home
                .join(".config/ajax/sbx-settings")
                .join(format!("{sandbox}.{}.tar", std::process::id()));
            let mut fake = Fake::new(&sandbox, true);
            fake.settings_cp_failure = cp_fail;
            fake.settings_apply_failure = apply_fail;
            let (result, _) = launch_claude(Arc::new(fake), &home, false, "run-1");
            let err = result.unwrap_err();
            assert!(
                err.starts_with("sandbox settings could not be copied: ") && err.contains(boom),
                "{err}"
            );
            assert!(!archive.exists());
            let (_, retry) =
                launch_claude(Arc::new(Fake::new(&sandbox, true)), &home, false, "run-2");
            assert_eq!(
                retry
                    .iter()
                    .filter(|argv| argv.get(1).map(String::as_str) == Some("cp"))
                    .count(),
                1
            );
        }
    }

    #[test]
    fn ensure_ready_does_not_launch_agent() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let fake = Arc::new(Fake::new(&sandbox, true));
        let task = task(&sandbox);
        super::super::ready::ensure_ready(
            Path::new("/usr/local/bin/sbx"),
            &home,
            &task,
            Path::new("/work/task"),
            &[],
            &|sbx, argv| fake.run(sbx, argv),
        )
        .unwrap();
        let recorded = fake.calls.lock().unwrap();
        assert!(recorded
            .iter()
            .all(|argv| argv.last().map(String::as_str) != Some("claude")));
    }

    #[test]
    fn ensure_ready_ordinary_task_ignores_browse_hosts() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let fake = Arc::new(Fake::new(&sandbox, true));
        let mut task = task(&sandbox);
        task.resources.browse_hosts = vec![
            "browse-only.example".to_string(),
            "github.com".to_string(),
            "api.github.com".to_string(),
        ];
        super::super::ready::ensure_ready(
            Path::new("/usr/local/bin/sbx"),
            &home,
            &task,
            Path::new("/work/task"),
            &[],
            &|sbx, argv| fake.run(sbx, argv),
        )
        .unwrap();
        let hosts = network_hosts_from_calls(&fake.calls.lock().unwrap()).expect("network policy");
        assert!(!hosts.contains("browse-only.example"));
        let parts: Vec<&str> = hosts.split(',').collect();
        assert!(parts.contains(&"github.com"));
        assert!(parts.contains(&"api.github.com"));
    }

    #[test]
    fn ensure_ready_delegate_sandbox_gets_browse_hosts() {
        let sandbox = unique_sandbox();
        let home = scratch_home();
        let fake = Arc::new(Fake::new(&sandbox, true));
        let mut task = task(&sandbox);
        task.resources.browse_hosts = vec![
            "browse-only.example".to_string(),
            "github.com".to_string(),
            "API.GITHUB.COM:443".to_string(),
        ];
        super::super::ready::ensure_ready(
            Path::new("/usr/local/bin/sbx"),
            &home,
            &task,
            Path::new("/wt/ajax-task__delegate-abc"),
            &[],
            &|sbx, argv| fake.run(sbx, argv),
        )
        .unwrap();
        let hosts = network_hosts_from_calls(&fake.calls.lock().unwrap()).expect("network policy");
        assert!(hosts.contains("browse-only.example"));
        let parts: Vec<&str> = hosts.split(',').collect();
        assert!(!parts.contains(&"github.com"));
        assert!(!parts.contains(&"api.github.com"));
        assert!(!parts.iter().any(|host| {
            let base = host.split(':').next().unwrap_or("");
            base.eq_ignore_ascii_case("github.com") || base.eq_ignore_ascii_case("api.github.com")
        }));
    }
}

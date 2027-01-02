use ajax_core::{
    models::{AgentClient, LifecycleStatus, SideFlag, Task, TaskId},
    registry::{InMemoryRegistry, Registry, SqliteRegistryStore},
};
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn ajax_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ajax-cli"))
}

struct IsolatedAjaxHome {
    root: PathBuf,
    config_file: PathBuf,
    state_file: PathBuf,
}

impl IsolatedAjaxHome {
    fn new(test_name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("ajax-live-cli-{test_name}-{}", std::process::id()));
        if root.exists() {
            std::fs::remove_dir_all(&root).unwrap_or_else(|error| {
                panic!("failed to remove old temp home {}: {error}", root.display())
            });
        }
        std::fs::create_dir_all(&root).unwrap_or_else(|error| {
            panic!("failed to create temp home {}: {error}", root.display())
        });

        Self {
            config_file: root.join("config.toml"),
            state_file: root.join("ajax.db"),
            root,
        }
    }

    fn base_command<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut command = Command::new(ajax_binary());
        command
            .args(args)
            .env("HOME", &self.root)
            .env("AJAX_CONFIG", &self.config_file)
            .env("AJAX_STATE", &self.state_file)
            .env("AJAX_PROFILE", "stable")
            .env("AJAX_SANDBOX", "off")
            .env_remove("AJAX_HOME")
            .env_remove("AJAX_WORKTREE_ROOT")
            .env_remove("TMUX");
        command
    }

    fn ajax<I, S>(&self, args: I) -> Output
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.base_command(args)
            .output()
            .unwrap_or_else(|error| panic!("failed to run live ajax binary: {error}"))
    }

    fn ajax_with_fake_tools<I, S>(&self, args: I) -> Output
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let path = format!(
            "{}:{}",
            self.fake_bin_dir().display(),
            std::env::var("PATH").unwrap_or_default()
        );

        self.base_command(args)
            .env("AJAX_FAKE_LIFECYCLE_LOG", self.fake_lifecycle_log())
            .env("PATH", path)
            .output()
            .unwrap_or_else(|error| panic!("failed to run live ajax binary: {error}"))
    }

    fn create_managed_repo(&self, name: &str) -> PathBuf {
        let path = self.root.join("repos").join(name);
        fs::create_dir_all(&path).unwrap_or_else(|error| {
            panic!("failed to create managed repo {}: {error}", path.display())
        });
        path
    }

    fn write_config(&self, contents: &str) {
        fs::write(&self.config_file, contents).unwrap_or_else(|error| {
            panic!(
                "failed to write isolated config {}: {error}",
                self.config_file.display()
            )
        });
    }

    fn install_fake_native_lifecycle_tools(&self) -> PathBuf {
        let fake_bin = self.fake_bin_dir();
        fs::create_dir_all(&fake_bin).unwrap_or_else(|error| {
            panic!(
                "failed to create fake tool directory {}: {error}",
                fake_bin.display()
            )
        });
        self.write_executable(
            "git",
            r#"#!/bin/sh
{
  printf 'tool=git\n'
  printf 'args='
  first=1
  for arg in "$@"; do
    if [ "$first" = 1 ]; then
      first=0
      printf '%s' "$arg"
    else
      printf ' %s' "$arg"
    fi
  done
  printf '\n'
} >> "$AJAX_FAKE_LIFECYCLE_LOG"
case "$*" in
  *" show-ref --verify --quiet "*)
    # Start planning probes whether ajax/<handle> already exists; absent ⇒ exit 1.
    exit 1
    ;;
  *" fetch origin "*)
    printf 'fake git fetch'
    ;;
  *" worktree add "*)
    printf 'fake git worktree add'
    ;;
  *" switch main")
    printf 'fake git switch'
    ;;
  *" merge --ff-only ajax/fix-login")
    printf 'fake git merge'
    ;;
  *)
    printf 'unexpected git args: %s\n' "$*" >&2
    exit 2
    ;;
esac
"#,
        );
        self.write_executable(
            "tmux",
            r#"#!/bin/sh
printf 'tool=tmux\nargs=%s\n' "$*" >> "$AJAX_FAKE_LIFECYCLE_LOG"
case "$1" in
  new-session)
    exit 0
    ;;
  send-keys)
    exit 0
    ;;
  select-window)
    exit 0
    ;;
  attach-session)
    exit 0
    ;;
  switch-client)
    exit 0
    ;;
  list-sessions)
    exit 0
    ;;
  *)
    printf 'unexpected tmux args: %s\n' "$*" >&2
    exit 2
    ;;
esac
"#,
        );
        self.write_executable(
            "codex",
            r#"#!/bin/sh
{
  printf 'tool=codex\n'
  printf 'args='
  first=1
  for arg in "$@"; do
    if [ "$first" = 1 ]; then
      first=0
      printf '%s' "$arg"
    else
      printf ' %s' "$arg"
    fi
  done
  printf '\n'
} >> "$AJAX_FAKE_LIFECYCLE_LOG"
printf 'fake codex'
"#,
        );

        self.fake_lifecycle_log()
    }

    fn write_hook_status(&self, task_id: &str, value: &str) {
        let stem = task_id.replace('/', "__");
        let cache = self.root.join(".cache/ajax");
        let events_dir = cache.join("agent-events");
        let runtime_dir = cache.join("agent-runtime");
        fs::create_dir_all(&events_dir).unwrap();
        fs::create_dir_all(&runtime_dir).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();

        let state = match value {
            "done" => "exited_success",
            "failed" => "exited_failure",
            _ => "running",
        };
        fs::write(
            runtime_dir.join(format!("{stem}.json")),
            serde_json::json!({
                "task_id": task_id,
                "state": state,
                "observed_at_unix_millis": now,
                "pid": 1,
                "exit_code": null,
                "message": null,
            })
            .to_string(),
        )
        .unwrap_or_else(|error| panic!("failed to write runtime snapshot for {task_id}: {error}"));

        let (kind, detail) = match value {
            "ask" => (
                "attention_requested",
                serde_json::json!({"attention": {"attention": "permission"}}),
            ),
            "wait" => (
                "attention_requested",
                serde_json::json!({"attention": {"attention": "question"}}),
            ),
            "done" => (
                "turn_settled",
                serde_json::json!({"outcome": {"outcome": "completed"}}),
            ),
            "failed" => (
                "turn_settled",
                serde_json::json!({"outcome": {"outcome": "failed"}}),
            ),
            _ => ("turn_started", serde_json::Value::Null),
        };
        let mut envelope = serde_json::json!({
            "schema_version": 1,
            "kind": kind,
            "received_at_unix_millis": now,
            "occurred_at_unix_millis": now,
        });
        if !detail.is_null() {
            envelope["detail"] = detail;
        }
        fs::write(
            events_dir.join(format!("{stem}.jsonl")),
            format!("{envelope}\n"),
        )
        .unwrap_or_else(|error| panic!("failed to write hook status for {task_id}: {error}"));
    }

    fn install_fake_live_status_tools(&self, session: &str, worktree_path: &Path) {
        let fake_bin = self.fake_bin_dir();
        fs::create_dir_all(&fake_bin).unwrap_or_else(|error| {
            panic!(
                "failed to create fake tool directory {}: {error}",
                fake_bin.display()
            )
        });
        self.write_executable(
            "tmux",
            &format!(
                r#"#!/bin/sh
case "$1" in
  list-sessions)
    printf '%s\n' '{session}'
    ;;
  list-windows)
    printf 'task\t%s\n' '{worktree_path}'
    ;;
  *)
    printf 'unexpected tmux args: %s\n' "$*" >&2
    exit 2
    ;;
esac
"#,
                session = session,
                worktree_path = worktree_path.display(),
            ),
        );
        self.write_executable(
            "git",
            r#"#!/bin/sh
case "$*" in
  *" status --porcelain=v1 --branch"*)
    printf '## ajax/fix-login...origin/ajax/fix-login\n'
    ;;
  *" merge-base --is-ancestor "*)
    exit 1
    ;;
  *)
    printf 'unexpected git args: %s\n' "$*" >&2
    exit 2
    ;;
esac
"#,
        );
        self.warm_up_fake_tool("tmux");
        self.warm_up_fake_tool("git");
    }

    fn warm_up_fake_tool(&self, name: &str) {
        let script = self.fake_bin_dir().join(name);
        Command::new(&script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap_or_else(|error| {
                panic!("failed to warm up fake tool {}: {error}", script.display())
            });
    }

    fn write_executable(&self, name: &str, contents: &str) {
        fs::create_dir_all(self.fake_bin_dir()).unwrap_or_else(|error| {
            panic!(
                "failed to create fake tool directory {}: {error}",
                self.fake_bin_dir().display()
            )
        });
        let script = self.fake_bin_dir().join(name);
        fs::write(&script, contents).unwrap_or_else(|error| {
            panic!("failed to write fake tool {}: {error}", script.display())
        });
        let mut permissions = fs::metadata(&script)
            .unwrap_or_else(|error| {
                panic!("failed to stat fake tool {}: {error}", script.display())
            })
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).unwrap_or_else(|error| {
            panic!(
                "failed to make fake tool {} executable: {error}",
                script.display()
            )
        });
    }

    fn seed_risky_reviewable_task(&self, repo: &str, repo_path: &Path) {
        let mut registry = InMemoryRegistry::default();
        let mut task = Task::new(
            TaskId::new(format!("{repo}/fix-login")),
            repo,
            "fix-login",
            "Fix login",
            "ajax/fix-login",
            "main",
            repo_path
                .parent()
                .unwrap_or(repo_path)
                .join("web__worktrees/ajax-fix-login"),
            "ajax-web-fix-login",
            "task",
            AgentClient::Codex,
        );
        task.lifecycle_status = LifecycleStatus::Reviewable;
        task.add_side_flag(SideFlag::NeedsInput);
        registry
            .create_task(task)
            .expect("fixture task should be inserted");
        SqliteRegistryStore::new(&self.state_file)
            .save(&registry)
            .expect("fixture task should be saved to SQLite state");
    }

    fn fake_bin_dir(&self) -> PathBuf {
        self.root.join("fake-bin")
    }

    fn fake_lifecycle_log(&self) -> PathBuf {
        self.root.join("lifecycle.log")
    }

    fn state_file(&self) -> &Path {
        &self.state_file
    }
}

impl Drop for IsolatedAjaxHome {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.root) {
            if error.kind() != std::io::ErrorKind::NotFound {
                panic!(
                    "failed to remove temp home {} during cleanup: {error}",
                    self.root.display()
                );
            }
        }
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("ajax stdout should be valid UTF-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("ajax stderr should be valid UTF-8")
}

#[test]
fn live_cockpit_json_refreshes_recorded_state_from_tmux_without_repair() {
    let home = IsolatedAjaxHome::new("cockpit-live-status");
    let repo_path = home.create_managed_repo("web");
    home.write_config(&format!(
        r#"
        [[repos]]
        name = "web"
        path = "{}"
        default_branch = "main"

        [[test_commands]]
        repo = "web"
        command = "cargo test"
        "#,
        repo_path.display()
    ));
    let worktree_path = repo_path
        .parent()
        .unwrap()
        .join("web__worktrees/ajax-fix-login");
    fs::create_dir_all(&worktree_path).unwrap_or_else(|error| {
        panic!(
            "failed to create fake task worktree {}: {error}",
            worktree_path.display()
        )
    });
    home.seed_risky_reviewable_task("web", &repo_path);
    home.write_hook_status("web/fix-login", "ask");
    home.install_fake_live_status_tools("ajax-web-fix-login", &worktree_path);

    let output = home.ajax_with_fake_tools(["cockpit", "--json"]);

    assert!(
        output.status.success(),
        "ajax cockpit --json should succeed, stderr:\n{}",
        stderr(&output)
    );
    assert_eq!(stderr(&output), "");
    let body: Value =
        serde_json::from_str(&stdout(&output)).expect("ajax cockpit --json should emit valid JSON");
    assert_eq!(
        body["tasks"]["tasks"][0]["live_status"]["summary"],
        "waiting for approval"
    );
    assert!(body["inbox"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| {
            item["reason"]
                .as_str()
                .is_some_and(|reason| reason == "waiting_for_approval")
        }));
}

#[test]
fn live_supervise_json_streams_codex_jsonl_as_monitor_events() {
    let home = IsolatedAjaxHome::new("supervise-json");
    home.write_executable(
        "codex",
        "#!/bin/sh\nprintf '{\"type\":\"started\"}\\n'\nprintf '{\"type\":\"approval_request\",\"command\":\"cargo test\"}\\n'\n",
    );

    let output = home.ajax_with_fake_tools(["supervise", "--prompt", "fix tests", "--json"]);

    assert!(
        output.status.success(),
        "ajax supervise --json should succeed, stderr:\n{}",
        stderr(&output)
    );
    assert_eq!(stderr(&output), "");
    let lines = stdout(&output)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("monitor event should be JSON"))
        .collect::<Vec<_>>();

    assert_eq!(lines[1]["Agent"]["Started"]["agent"], "codex");
    assert_eq!(
        lines[2]["Agent"]["WaitingForApproval"]["command"],
        "cargo test"
    );
    assert_eq!(lines.last().unwrap()["Process"]["Exited"]["code"], 0);
}

#[test]
fn live_help_exposes_the_scriptable_command_surface() {
    let home = IsolatedAjaxHome::new("help");

    let output = home.ajax(["--help"]);

    assert!(
        output.status.success(),
        "ajax --help should succeed, stderr:\n{}",
        stderr(&output)
    );
    assert_eq!(stderr(&output), "");
    let stdout = stdout(&output);
    assert!(
        stdout.contains("Usage: ajax-cli [OPTIONS] [COMMAND]"),
        "{stdout}"
    );
    for command in [
        "repos",
        "tasks",
        "inspect",
        "start",
        "resume",
        "repair",
        "review",
        "ship",
        "drop",
        "tidy",
        "next",
        "inbox",
        "review",
        "status",
        "doctor",
        "supervise",
        "cockpit",
    ] {
        assert!(
            stdout.contains(command),
            "ajax --help should list `{command}` in:\n{stdout}"
        );
    }
    assert!(
        !stdout.contains("reconcile"),
        "ajax --help should not list removed reconcile command:\n{stdout}"
    );
}

#[test]
fn live_cockpit_json_uses_isolated_empty_context_without_creating_state() {
    let home = IsolatedAjaxHome::new("cockpit-json");

    let output = home.ajax(["cockpit", "--json"]);

    assert!(
        output.status.success(),
        "ajax cockpit --json should succeed, stderr:\n{}",
        stderr(&output)
    );
    assert_eq!(stderr(&output), "");
    let body: Value =
        serde_json::from_str(&stdout(&output)).expect("ajax cockpit --json should emit valid JSON");
    assert_eq!(body["repos"]["repos"], Value::Array(vec![]));
    assert_eq!(body["tasks"]["tasks"], Value::Array(vec![]));
    assert_eq!(body["review"]["tasks"], Value::Array(vec![]));
    assert_eq!(body["inbox"]["items"], Value::Array(vec![]));
    assert!(
        !home.state_file().exists(),
        "read-only cockpit JSON should not create isolated state at {}",
        home.state_file().display()
    );
}

#[test]
fn live_new_execute_records_task_and_persists_it_to_sqlite_state() {
    let home = IsolatedAjaxHome::new("new-execute");
    let repo_path = home.create_managed_repo("web");
    let lifecycle_log = home.install_fake_native_lifecycle_tools();
    home.write_config(&format!(
        r#"
        [[repos]]
        name = "web"
        path = "{}"
        default_branch = "main"

        [[test_commands]]
        repo = "web"
        command = "cargo test"
        "#,
        repo_path.display()
    ));

    let output = home.ajax_with_fake_tools([
        "start",
        "--repo",
        "web",
        "--title",
        "Fix Login!",
        "--agent",
        "codex",
        "--execute",
    ]);

    assert!(
        output.status.success(),
        "ajax start --execute should succeed, stderr:\n{}",
        stderr(&output)
    );
    assert_eq!(stderr(&output), "");
    assert_eq!(
        stdout(&output),
        "exit:0\nstdout:fake git fetch\nstderr:\nexit:0\nstdout:fake git worktree add\nstderr:\nexit:0\nstdout:\nstderr:\nexit:0\nstdout:\nstderr:\nexit:0\nstdout:\nstderr:\nexit:0\nstdout:\nstderr:\nrecorded task: web/fix-login\n"
    );
    let lifecycle_log = std::fs::read_to_string(&lifecycle_log)
        .expect("fake lifecycle tools should record invocation");
    let worktree = repo_path
        .parent()
        .unwrap()
        .join("web__worktrees/ajax-fix-login");
    assert!(lifecycle_log.contains(&format!(
        "args=-C {repo} worktree add -b ajax/fix-login {worktree} origin/main",
        repo = repo_path.display(),
        worktree = worktree.display()
    )));
    assert!(lifecycle_log.contains(&format!(
        "args=new-session -d -s ajax-web-fix-login -n task -c {worktree}",
        worktree = worktree.display()
    )));
    assert!(lifecycle_log.contains(&format!(
        "args=send-keys -t =ajax-web-fix-login:=task if [ -f package.json ] && [ -f .husky/pre-commit ]; then npm exec --yes husky; fi; ajax-cli __agent-runtime --task-id web/fix-login --state-root {state_root} -- codex --cd {worktree} Enter",
        state_root = home.root.join(".cache/ajax/agent-runtime").display(),
        worktree = worktree.display()
    )));
    assert!(
        !lifecycle_log.contains("'Fix Login!'"),
        "ajax start should not send the task title as the initial agent prompt:\n{lifecycle_log}"
    );
    assert!(lifecycle_log.contains("args=select-window -t =ajax-web-fix-login:=task"));
    assert!(
        lifecycle_log.contains("args=attach-session -t =ajax-web-fix-login")
            || lifecycle_log.contains("args=switch-client -t =ajax-web-fix-login")
    );
    assert!(
        home.state_file().exists(),
        "ajax start --execute should create SQLite state at {}",
        home.state_file().display()
    );

    let tasks_output = home.ajax_with_fake_tools(["tasks", "--json"]);

    assert!(
        tasks_output.status.success(),
        "ajax tasks --json should load persisted state, stderr:\n{}",
        stderr(&tasks_output)
    );
    assert_eq!(stderr(&tasks_output), "");
    let body: Value = serde_json::from_str(&stdout(&tasks_output))
        .expect("ajax tasks --json should emit valid JSON");
    assert_eq!(body["tasks"][0]["qualified_handle"], "web/fix-login");
    assert_eq!(body["tasks"][0]["title"], "Fix Login!");
    assert_eq!(body["tasks"][0]["lifecycle_status"], "Active");
    assert_eq!(body["tasks"][0]["needs_attention"], false);
}

#[test]
fn public_operator_verbs_accept_qualified_task_selection() {
    for command in ["resume", "review", "ship", "drop", "repair"] {
        assert_task_verb_succeeds(command);
    }
}

#[test]
fn tidy_returns_operator_visible_cleanup_plan() {
    let home = home_with_seeded_reviewable_task("tidy-dispatch");

    let output = home.ajax(["tidy", "--json"]);

    assert!(
        output.status.success(),
        "ajax tidy --json should dispatch like sweep, stderr:\n{}",
        stderr(&output)
    );
    let body: Value =
        serde_json::from_str(&stdout(&output)).expect("ajax tidy --json should emit JSON");
    assert_eq!(body["title"], "sweep cleanup");
    assert!(
        body["commands"].is_array(),
        "tidy --json should expose a commands array: {body}"
    );
}

#[test]
fn ready_lists_reviewable_tasks() {
    let home = home_with_seeded_reviewable_task("ready-dispatch");

    let output = home.ajax(["ready", "--json"]);

    assert!(
        output.status.success(),
        "ajax ready --json should dispatch like review list, stderr:\n{}",
        stderr(&output)
    );
    let body: Value =
        serde_json::from_str(&stdout(&output)).expect("ajax ready --json should emit JSON");
    assert_eq!(body["tasks"][0]["qualified_handle"], "web/fix-login");
}

#[test]
fn removed_cli_verbs_fail_instead_of_silently_dispatching() {
    let home = home_with_seeded_reviewable_task("reject-old-verbs");

    for args in [
        vec!["new", "--help"],
        vec!["open", "web/fix-login"],
        vec!["trunk", "web/fix-login"],
        vec!["check", "web/fix-login"],
        vec!["diff", "web/fix-login"],
        vec!["merge", "web/fix-login"],
        vec!["clean", "web/fix-login"],
        vec!["cleanup", "web/fix-login"],
        vec!["remove", "web/fix-login"],
        vec!["sweep"],
        vec!["review", "--json"],
    ] {
        let output = home.ajax(args.clone());

        assert!(
            !output.status.success(),
            "ajax {} should reject the old verb",
            args.join(" ")
        );
    }
}

fn assert_task_verb_succeeds(command: &str) {
    let home = home_with_seeded_reviewable_task(command);

    let output = home.ajax([command, "web/fix-login", "--json"]);

    assert!(
        output.status.success(),
        "ajax {command} web/fix-login --json should succeed, stderr:\n{}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("web/fix-login"));
}

fn home_with_seeded_reviewable_task(test_name: &str) -> IsolatedAjaxHome {
    let home = IsolatedAjaxHome::new(test_name);
    let repo_path = home.create_managed_repo("web");
    home.write_config(&format!(
        r#"
        [[repos]]
        name = "web"
        path = "{}"
        default_branch = "main"

        [[test_commands]]
        repo = "web"
        command = "cargo test"
        "#,
        repo_path.display()
    ));
    home.seed_risky_reviewable_task("web", &repo_path);
    home
}

#[test]
fn missing_start_title_returns_operator_error_without_side_effects() {
    let home = IsolatedAjaxHome::new("new-execute-missing-title");
    let repo_path = home.create_managed_repo("web");
    let lifecycle_log = home.install_fake_native_lifecycle_tools();
    home.write_config(&format!(
        r#"
        [[repos]]
        name = "web"
        path = "{}"
        default_branch = "main"
        "#,
        repo_path.display()
    ));

    let output = home.ajax_with_fake_tools(["start", "--repo", "web", "--execute"]);

    assert!(
        !output.status.success(),
        "ajax start --execute without a title should fail"
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert_eq!(stderr(&output), "task title is required; pass --title\n");
    assert!(
        !lifecycle_log.exists(),
        "lifecycle tools must not run until Ajax has a completed task title"
    );
    assert!(
        !home.state_file().exists(),
        "failed new task input should not create SQLite state at {}",
        home.state_file().display()
    );
}

#[test]
fn live_merge_execute_requires_yes_before_running_git_and_persists_success() {
    let home = IsolatedAjaxHome::new("merge-execute");
    let repo_path = home.create_managed_repo("web");
    let lifecycle_log = home.install_fake_native_lifecycle_tools();
    home.write_config(&format!(
        r#"
        [[repos]]
        name = "web"
        path = "{}"
        default_branch = "main"
        "#,
        repo_path.display()
    ));
    home.seed_risky_reviewable_task("web", &repo_path);

    let rejected = home.ajax_with_fake_tools(["ship", "web/fix-login", "--execute"]);

    assert!(
        !rejected.status.success(),
        "ajax ship --execute should fail without --yes for risky task"
    );
    assert_eq!(stdout(&rejected), "");
    assert!(
        stderr(&rejected).contains("confirmation required; pass --yes"),
        "stderr should explain confirmation requirement:\n{}",
        stderr(&rejected)
    );
    assert!(
        !lifecycle_log.exists(),
        "git should not run before confirmation"
    );

    let merged = home.ajax_with_fake_tools(["ship", "web/fix-login", "--execute", "--yes"]);

    assert!(
        merged.status.success(),
        "ajax ship --execute --yes should succeed, stderr:\n{}",
        stderr(&merged)
    );
    assert_eq!(stderr(&merged), "");
    assert_eq!(
        stdout(&merged),
        "exit:0\nstdout:fake git switch\nstderr:\nexit:0\nstdout:fake git merge\nstderr:\n"
    );
    assert_eq!(
        fs::read_to_string(&lifecycle_log).expect("fake git should record confirmed merge"),
        format!(
            "tool=git\nargs=-C {repo} switch main\ntool=git\nargs=-C {repo} merge --ff-only ajax/fix-login\n",
            repo = repo_path.display()
        )
    );

    let tasks_output = home.ajax(["tasks", "--json"]);

    assert!(
        tasks_output.status.success(),
        "ajax tasks --json should load merged state, stderr:\n{}",
        stderr(&tasks_output)
    );
    let body: Value = serde_json::from_str(&stdout(&tasks_output))
        .expect("ajax tasks --json should emit valid JSON");
    assert_eq!(body["tasks"][0]["qualified_handle"], "web/fix-login");
    assert_eq!(body["tasks"][0]["lifecycle_status"], "Merged");
    assert_eq!(body["tasks"][0]["needs_attention"], true);
}

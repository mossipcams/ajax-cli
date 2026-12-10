fn task_handles(output: &str) -> Vec<String> {
    let parsed: serde_json::Value = serde_json::from_str(output).unwrap();
    let tasks = parsed["tasks"].as_array().unwrap();
    let handle = |task: &serde_json::Value| task["qualified_handle"].as_str().unwrap().to_string();
    tasks.iter().map(handle).collect()
}
fn has_task(registry: &InMemoryRegistry, handle: &str) -> bool {
    let tasks = registry.list_tasks();
    tasks.iter().any(|task| task.qualified_handle() == handle)
}
#[test]
fn command_flow_fixture_records_partial_success_before_failure() {
    let mut plan = ajax_core::commands::CommandPlan::new("partial failure");
    let git_status = CommandSpec::new("git", ["status"]);
    let tmux_attach = CommandSpec::new("tmux", ["attach-session", "-t", "missing"]);
    plan.commands.push(git_status.clone());
    plan.commands.push(tmux_attach.clone());
    let mut failed = output(7, "");
    failed.stderr = "missing session".to_string();
    let mut runner = command_flow_runner(vec![output(0, "clean"), failed]);
    let error = ajax_core::commands::execute_plan(&plan, true, &mut runner).unwrap_err();
    let expected = ajax_core::commands::CommandError::CommandRun(CommandRunError::NonZeroExit {
        program: "tmux".to_string(),
        status_code: 7,
        stderr: "missing session".to_string(),
        cwd: None,
    });
    assert_eq!(error, expected);
    assert_eq!(runner.commands, vec![git_status, tmux_attach]);
}
#[test]
fn cli_error_display_omits_internal_enum_wrapping() {
    let error = CliError::CommandFailed("task title is required; pass --title".to_string());
    assert_eq!(error.to_string(), "task title is required; pass --title");
}
#[test]
fn binary_prints_cli_errors_with_display_formatting() {
    let directory =
        std::env::temp_dir().join(format!("ajax-cli-empty-context-{}", std::process::id()));
    let output = std::process::Command::new(ajax_binary_path())
        .args(["start", "--execute"])
        .env("AJAX_CONFIG", directory.join("missing-config.toml"))
        .env("AJAX_STATE", directory.join("missing-state.db"))
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success());
    assert_eq!(stderr.trim(), "task title is required; pass --title");
}
#[test]
fn reads_use_only_the_selected_profile_db() {
    let (directory, stable_paths, dev_paths) = seeded_profile_homes("selected-db-read");
    for (paths, expected) in [
        (&dev_paths, "web/dev-task"),
        (&stable_paths, "web/stable-task"),
    ] {
        let mut runner = RecordingCommandRunner::default();
        let args = ["ajax-cli", "tasks", "--json"];
        let output = run_with_context_paths_and_runner(args, paths, &mut runner).unwrap();
        assert_eq!(task_handles(&output), vec![expected.to_string()]);
    }
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn writes_persist_only_to_the_selected_profile_db() {
    let (directory, stable_paths, dev_paths) = seeded_profile_homes("selected-db-write");
    let mut write_runner = RecordingCommandRunner::default();
    run_with_context_paths_and_runner(
        [
            "ajax-cli",
            "start",
            "--repo",
            "web",
            "--title",
            "new dev task",
            "--agent",
            "codex",
            "--execute",
        ],
        &dev_paths,
        &mut write_runner,
    )
    .unwrap();
    let stable_store = SqliteRegistryStore::new(&stable_paths.state_file);
    let stable_after = stable_store.load().unwrap();
    let dev_store = SqliteRegistryStore::new(&dev_paths.state_file);
    let dev_after = dev_store.load().unwrap();
    assert!(has_task(&stable_after, "web/stable-task"));
    assert!(!has_task(&stable_after, "web/new-dev-task"));
    assert!(has_task(&dev_after, "web/dev-task"));
    assert!(has_task(&dev_after, "web/new-dev-task"));
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn writer_entrypoint_uses_selected_runtime_paths() {
    let directory = std::env::temp_dir().join(format!(
        "ajax-cli-writer-selected-db-{}",
        std::process::id()
    ));
    let home = directory.join("home");
    let stable_paths = CliContextPaths::from_runtime_paths(
        RuntimePathRequest::new(&home)
            .with_cli_profile("stable")
            .resolve(),
    );
    let dev_paths = CliContextPaths::from_runtime_paths(
        RuntimePathRequest::new(&home)
            .with_cli_profile("dev")
            .resolve(),
    );
    let config = r#"
            [[repos]]
            name = "web"
            path = "/Users/matt/projects/web"
            default_branch = "main"
            "#;
    std::fs::create_dir_all(stable_paths.config_file.parent().unwrap()).unwrap();
    std::fs::create_dir_all(stable_paths.state_file.parent().unwrap()).unwrap();
    std::fs::create_dir_all(dev_paths.config_file.parent().unwrap()).unwrap();
    std::fs::write(&stable_paths.config_file, config).unwrap();
    std::fs::write(&dev_paths.config_file, config).unwrap();
    let mut stable_registry = registry_with_task("stable-task");
    let fresh_runtime = RuntimeProjection::new(
        RuntimeHealth::Healthy,
        SystemTime::now(),
        RuntimeObservationSource::TmuxProbe,
    );
    stable_registry
        .get_task_mut(&TaskId::new("web/stable-task"))
        .unwrap()
        .runtime_projection = fresh_runtime.clone();
    let mut dev_registry = registry_with_task("dev-task");
    dev_registry
        .get_task_mut(&TaskId::new("web/dev-task"))
        .unwrap()
        .runtime_projection = fresh_runtime;
    SqliteRegistryStore::new(&stable_paths.state_file)
        .save(&stable_registry)
        .unwrap();
    SqliteRegistryStore::new(&dev_paths.state_file)
        .save(&dev_registry)
        .unwrap();
    let mut output = Vec::new();
    run_with_args_to_writer(
        [
            "ajax-cli",
            "--config",
            dev_paths.config_file.to_str().unwrap(),
            "--state",
            dev_paths.state_file.to_str().unwrap(),
            "tasks",
            "--json",
        ],
        &mut output,
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
    let handles = parsed["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["qualified_handle"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(handles, vec!["web/dev-task"]);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn writer_entrypoint_initializes_logs_dir_and_records_command() {
    let directory =
        std::env::temp_dir().join(format!("ajax-cli-writer-logging-{}", std::process::id()));
    let home = directory.join("home");
    let paths = CliContextPaths::from_runtime_paths(
        RuntimePathRequest::new(&home)
            .with_cli_home(&home)
            .with_cli_profile("dev")
            .resolve(),
    );
    let config = r#"
            [[repos]]
            name = "web"
            path = "/Users/matt/projects/web"
            default_branch = "main"
            "#;
    std::fs::create_dir_all(paths.config_file.parent().unwrap()).unwrap();
    std::fs::create_dir_all(paths.state_file.parent().unwrap()).unwrap();
    std::fs::write(&paths.config_file, config).unwrap();
    SqliteRegistryStore::new(&paths.state_file)
        .save(&InMemoryRegistry::default())
        .unwrap();
    let mut output = Vec::new();
    run_with_args_to_writer(
        [
            "ajax-cli",
            "--home",
            home.to_str().unwrap(),
            "--profile",
            "dev",
            "--config",
            paths.config_file.to_str().unwrap(),
            "--state",
            paths.state_file.to_str().unwrap(),
            "tasks",
            "--json",
        ],
        &mut output,
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert!(parsed["tasks"].as_array().is_some());
    let log_path = paths.runtime_paths.logs_dir.join("ajax.log");
    assert!(
        log_path.is_file(),
        "expected {} to exist",
        log_path.display()
    );
    let log_contents = std::fs::read_to_string(&log_path).unwrap();
    assert!(
        log_contents.contains("command="),
        "log should contain command= field: {log_contents}"
    );
    assert!(
        log_contents.contains("tasks"),
        "log should contain subcommand name: {log_contents}"
    );
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn command_surface_parses_mvp_commands_and_rejects_removed_flags() {
    for args in [
        vec!["ajax", "repos"],
        vec!["ajax", "tasks"],
        vec!["ajax", "inspect", "web/fix-login"],
        vec!["ajax", "start"],
        vec!["ajax", "resume", "web/fix-login"],
        vec!["ajax", "repair", "web/fix-login"],
        vec!["ajax", "review", "web/fix-login"],
        vec!["ajax", "ship", "web/fix-login"],
        vec!["ajax", "drop", "web/fix-login"],
        vec!["ajax", "tidy"],
        vec!["ajax", "next"],
        vec!["ajax", "inbox"],
        vec!["ajax", "ready"],
        vec!["ajax", "status"],
        vec!["ajax", "doctor"],
        vec!["ajax", "supervise", "--prompt", "fix tests"],
        vec!["ajax", "stable"],
        vec!["ajax", "dev"],
        vec!["ajax", "cockpit"],
    ] {
        let matches = build_cli().try_get_matches_from(args.clone());
        assert!(matches.is_ok(), "{args:?} should parse");
    }
    for args in [
        vec!["ajax", "reconcile"],
        vec!["ajax", "cockpit", "--textual"],
    ] {
        let matches = build_cli().try_get_matches_from(args.clone());
        assert!(matches.is_err(), "{args:?} should be rejected");
    }
}
#[test]
fn read_only_cockpit_rejects_interactive_mode_before_navigation_only_tui() {
    let matches = build_cli()
        .try_get_matches_from(["ajax", "cockpit"])
        .unwrap();
    let Some(("cockpit", subcommand)) = matches.subcommand() else {
        panic!("expected cockpit subcommand");
    };
    let error = render_cockpit_command(&sample_context(), subcommand).unwrap_err();
    let expected = "interactive cockpit requires command execution support".to_string();
    assert_eq!(error, CliError::CommandFailed(expected));
}
#[test]
fn cockpit_watch_renders_dashboard_frames_from_backend_state() {
    let context = sample_context();
    let snapshot = crate::cockpit_backend::build_cockpit_snapshot(&context);
    let card = &snapshot.cards[0];
    assert_eq!(snapshot.cards.len(), 1);
    assert_eq!(card.qualified_handle, "web/fix-login");
    assert_eq!(card.status_explanation.as_deref(), Some("Ready for review"));
    assert_eq!(snapshot.inbox.items.len(), 1);
    assert_eq!(snapshot.inbox.items[0].task_handle, "web/fix-login");
    for (iterations, frames) in [("1", 1), ("2", 2)] {
        let output = run_with_context(
            [
                "ajax",
                "cockpit",
                "--watch",
                "--iterations",
                iterations,
                "--interval-ms",
                "0",
            ],
            &context,
        )
        .unwrap();
        assert_eq!(output.matches("Ajax Cockpit").count(), frames);
        if frames == 1 {
            assert!(output.lines().any(|line| line == "Inbox"));
        }
    }
}
#[test]
fn cockpit_rejects_invalid_watch_arguments() {
    let context = sample_context();
    for (flag, value, expected) in [
        ("--interval-ms", "nope", "invalid --interval-ms value: nope"),
        ("--iterations", "many", "invalid --iterations value: many"),
    ] {
        let args = ["ajax", "cockpit", "--watch", flag, value];
        let error = run_with_context(args, &context).unwrap_err();
        assert_eq!(error, CliError::CommandFailed(expected.to_string()));
    }
}
#[test]
fn cockpit_json_returns_single_startup_snapshot() {
    let context = sample_context();
    let output = run_with_context(["ajax", "cockpit", "--json"], &context).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(parsed["repos"]["repos"][0]["name"], "web");
    let task = &parsed["tasks"]["tasks"][0];
    let review = &parsed["review"]["tasks"][0];
    assert_eq!(task["qualified_handle"], "web/fix-login");
    assert_eq!(review["qualified_handle"], "web/fix-login");
    assert_eq!(parsed["inbox"]["items"][0]["task_handle"], "web/fix-login");
    assert_eq!(parsed["next"]["item"]["task_handle"], "web/fix-login");
}
#[test]
fn cockpit_json_refreshes_live_status_from_tmux() {
    let mut context = sample_context();
    let cache_dir = prepare_active_task_agent_status(&mut context, "task-1", "ask");
    let mut runner = QueuedRunner::new(tmux_live_outputs());
    runner.outputs.extend(ci_monitor_live_outputs());
    let args = ["ajax", "cockpit", "--json"];
    let output = run_with_context_and_runner(args, &mut context, &mut runner).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
    let task = &parsed["tasks"]["tasks"][0];
    assert_eq!(task["qualified_handle"], "web/fix-login");
    assert_eq!(task["live_status"]["summary"], "waiting for approval");
    assert_eq!(parsed["inbox"]["items"][0]["task_handle"], "web/fix-login");
    let mut expected = tmux_live_commands();
    extend_expected_ci_monitor_commands(&mut expected);
    assert_eq!(runner.commands, expected);
    let _ = std::fs::remove_dir_all(cache_dir);
}

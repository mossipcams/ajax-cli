use super::*;

struct BlockedWorktree {
    root: std::path::PathBuf,
    repo: String,
}

fn git(repo: &str, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(["-C", repo])
        .args(args)
        .env_clear()
        .envs([("PATH", "/usr/bin:/bin"), ("HOME", "/tmp")])
        .output()
        .expect("git failed to spawn in test");
    assert!(output.status.success(), "git {args:?} failed");
}

fn blocked_worktree() -> BlockedWorktree {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("ajax-drop-1260-{}-{nanos}", std::process::id()));
    let repo_path = root.join("web");
    std::fs::create_dir_all(&repo_path).unwrap();
    let repo = repo_path.to_str().unwrap().to_owned();
    git(root.to_str().unwrap(), &["init", "--bare", "origin.git"]);
    git(&repo, &["init"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "test"]);
    git(&repo, &["remote", "add", "origin", "../origin.git"]);
    std::fs::write(repo_path.join("README.md"), "init\n").unwrap();
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "-m", "init"]);
    let worktree = root.join("blocked-checkout");
    let worktree = worktree.to_str().unwrap();
    let branch = "ajax/fix-login";
    let add = ["worktree", "add", "-b", branch, worktree, "HEAD"];
    git(&repo, &add);
    BlockedWorktree { root, repo }
}

#[test]
fn drop_delete_branch_step_reports_git_stdout_diagnostics_when_deletion_is_blocked() {
    let fixture = blocked_worktree();
    let mut context = context_with_cleanable_task();
    context.config.repos = vec![ManagedRepo::new("web", &fixture.repo, "main")];
    let decision =
        drop_op_execution_decision(&context, "web/fix-login", DropOp::EnsureBranchAbsent, true)
            .unwrap();
    let DropExecutionDecision::Command(command) = decision else {
        panic!("expected delete-branch command, got {decision:?}");
    };
    assert_eq!(command.args[2], "ajax-delete-branch");
    let mut runner = crate::adapters::ProcessCommandRunner;
    let output = runner.run(&command).unwrap();
    let _ = std::fs::remove_dir_all(&fixture.root);
    assert_eq!(
        output.status_code, 1,
        "blocked branch deletion must fail; stdout: {} stderr: {}",
        output.stdout, output.stderr
    );
    assert!(
        output.stderr.contains("cannot delete branch"),
        "git diagnostics (issue #1260); stderr: {} stdout: {}",
        output.stderr,
        output.stdout
    );
}

#[test]
fn failed_delete_branch_step_persists_stdout_detail_when_stderr_is_empty() {
    let mut context = context_with_cleanable_task();
    let mut outputs = present_drop_observation_outputs();
    outputs.push(output(0, "", ""));
    outputs.push(output(
        1,
        "error: cannot delete branch 'ajax/fix-login' used by worktree at \"/repo/web__worktrees/ajax-fix-login\"\n",
        "",
    ));
    outputs.extend(absent_drop_observation_outputs());
    let mut runner = RecordingQueuedRunner::new(outputs);
    let operation = plan_drop_task_operation(&mut context, "web/fix-login", &mut runner).unwrap();
    execute_drop_task_operation(&mut context, "web/fix-login", operation, true, &mut runner)
        .unwrap_err();
    let task_id = TaskId::new("web/fix-login");
    let task = context.registry.get_task(&task_id).unwrap();
    assert_eq!(task.lifecycle_status, LifecycleStatus::TeardownIncomplete);
    let metadata = &task.metadata;
    let step_key = metadata.get("drop_failed_step_key").map(String::as_str);
    assert_eq!(step_key, Some("branch_absent"));
    let detail = metadata.get("drop_failed_detail").cloned();
    let detail = detail.expect("drop failure detail must be recorded");
    assert!(
        detail.contains("cannot delete branch"),
        "delete-branch failure detail must carry the stdout diagnostic, got: {detail:?}"
    );
}

use super::{
    assess_diff_judgment, classify_diff_path, merge_pull_request_lists, parse_unified_diff,
    project_task_diff, remember_pull_requests, select_default_pr, stored_pull_requests, DiffFile,
    DiffFileRole, DiffFlagKind, DiffFlagSeverity, DiffHunk, PullRequestRef, PullRequestState,
};
use crate::adapters::{
    process::ProcessCommandRunner, CommandOutput, CommandRunError, CommandRunner, CommandSpec,
    GithubChecksAdapter,
};
use crate::models::{AgentClient, Task, TaskId};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

fn sample_pr(number: u64, state: PullRequestState, title: &str) -> PullRequestRef {
    PullRequestRef {
        number,
        title: title.to_string(),
        url: format!("https://github.com/org/repo/pull/{number}"),
        state,
        head_ref: "feature".to_string(),
        head_sha: Some(format!("sha{number}")),
    }
}

fn sample_task() -> Task {
    Task::new(
        TaskId::new("task-1"),
        "web",
        "fix-login",
        "Fix login",
        "ajax/fix-login",
        "main",
        "/tmp/worktrees/web-fix-login",
        "ajax-web-fix-login",
        "task",
        AgentClient::Codex,
    )
}

#[test]
fn merge_pull_request_lists_keeps_merged_and_open_for_same_branch_history() {
    let stored = vec![
        sample_pr(10, PullRequestState::Merged, "First attempt"),
        sample_pr(8, PullRequestState::Merged, "Earlier"),
    ];
    let live = vec![sample_pr(12, PullRequestState::Open, "Retry")];

    let merged = merge_pull_request_lists(&stored, &live);

    assert_eq!(merged.len(), 3);
    assert_eq!(merged[0].number, 12);
    assert_eq!(merged[0].state, PullRequestState::Open);
    assert!(merged.iter().any(|pr| pr.number == 10));
    assert!(merged.iter().any(|pr| pr.number == 8));
}

#[test]
fn merge_pull_request_lists_prefers_live_fields_on_conflict() {
    let stored = vec![PullRequestRef {
        number: 5,
        title: "stale title".to_string(),
        url: "https://example.com/old".to_string(),
        state: PullRequestState::Open,
        head_ref: "old-branch".to_string(),
        head_sha: Some("old-sha".to_string()),
    }];
    let live = vec![PullRequestRef {
        number: 5,
        title: "fresh title".to_string(),
        url: "https://example.com/new".to_string(),
        state: PullRequestState::Merged,
        head_ref: "new-branch".to_string(),
        head_sha: Some("new-sha".to_string()),
    }];

    let merged = merge_pull_request_lists(&stored, &live);

    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].title, "fresh title");
    assert_eq!(merged[0].state, PullRequestState::Merged);
    assert_eq!(merged[0].head_sha.as_deref(), Some("new-sha"));
}

#[test]
fn select_default_pr_prefers_open_over_higher_numbered_merged() {
    let prs = vec![
        sample_pr(20, PullRequestState::Merged, "merged newer"),
        sample_pr(15, PullRequestState::Open, "open retry"),
        sample_pr(10, PullRequestState::Merged, "merged older"),
    ];

    let selected = select_default_pr(&prs).expect("expected a default pr");

    assert_eq!(selected.number, 15);
    assert_eq!(selected.state, PullRequestState::Open);
}

#[test]
fn select_default_pr_picks_highest_number_when_none_open() {
    let prs = vec![
        sample_pr(10, PullRequestState::Merged, "older"),
        sample_pr(20, PullRequestState::Closed, "newer closed"),
    ];

    let selected = select_default_pr(&prs).expect("expected a default pr");

    assert_eq!(selected.number, 20);
}

#[test]
fn parse_unified_diff_parses_multi_file_patch_with_hunks_and_counts() {
    let patch = "\
diff --git a/src/foo.rs b/src/foo.rs
index 1111111..2222222 100644
--- a/src/foo.rs
+++ b/src/foo.rs
@@ -1,3 +1,4 @@
 fn foo() {
     let x = 1;
+    let y = 2;
     let z = 3;
 }
diff --git a/src/bar.rs b/src/bar.rs
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/src/bar.rs
@@ -0,0 +1,2 @@
+alpha
+beta
";

    let files = parse_unified_diff(patch);

    assert_eq!(files.len(), 2);

    let foo = &files[0];
    assert_eq!(foo.path, "src/foo.rs");
    assert_eq!(foo.status, "modified");
    assert_eq!(foo.additions, 1);
    assert_eq!(foo.deletions, 0);
    assert_eq!(foo.hunks.len(), 1);
    assert_eq!(foo.hunks[0].header, "@@ -1,3 +1,4 @@");
    assert!(foo.hunks[0]
        .lines
        .iter()
        .any(|line| line == "+    let y = 2;"));
    assert_eq!(foo.role, DiffFileRole::Signal);

    let bar = &files[1];
    assert_eq!(bar.path, "src/bar.rs");
    assert_eq!(bar.status, "added");
    assert_eq!(bar.additions, 2);
    assert_eq!(bar.deletions, 0);
    assert_eq!(bar.hunks.len(), 1);
    assert_eq!(bar.role, DiffFileRole::Signal);
}

#[test]
fn classify_diff_path_marks_lockfiles_and_generated_paths_as_noise() {
    assert_eq!(classify_diff_path("Cargo.lock"), DiffFileRole::Noise);
    assert_eq!(classify_diff_path("package-lock.json"), DiffFileRole::Noise);
    assert_eq!(classify_diff_path("yarn.lock"), DiffFileRole::Noise);
    assert_eq!(classify_diff_path("pnpm-lock.yaml"), DiffFileRole::Noise);
    assert_eq!(classify_diff_path("foo.lock"), DiffFileRole::Noise);
    assert_eq!(
        classify_diff_path("crates/app/target/debug/app"),
        DiffFileRole::Noise
    );
    assert_eq!(classify_diff_path("dist/bundle.js"), DiffFileRole::Noise);
    assert_eq!(
        classify_diff_path(".next/static/chunk.js"),
        DiffFileRole::Noise
    );
    assert_eq!(classify_diff_path("web/app.min.js"), DiffFileRole::Noise);
    assert_eq!(classify_diff_path("web/app.js.map"), DiffFileRole::Noise);
    assert_eq!(classify_diff_path("src/lib.rs"), DiffFileRole::Signal);
}

#[test]
fn classify_diff_path_marks_logs_and_tool_dot_dirs_as_noise() {
    assert_eq!(
        classify_diff_path(".pi-lens-probe-home/latency.log"),
        DiffFileRole::Noise
    );
    assert_eq!(
        classify_diff_path(".pi-lens-probe-home/state.json"),
        DiffFileRole::Noise
    );
    assert_eq!(classify_diff_path("logs/app.log"), DiffFileRole::Noise);
    assert_eq!(classify_diff_path("app.log"), DiffFileRole::Noise);
    assert_eq!(classify_diff_path(".git/HEAD"), DiffFileRole::Noise);
    assert_eq!(classify_diff_path(".cache/file.bin"), DiffFileRole::Noise);
    assert_eq!(
        classify_diff_path(".github/workflows/ci.yml"),
        DiffFileRole::Signal
    );
    assert_eq!(classify_diff_path(".gitlab/ci.yml"), DiffFileRole::Signal);
    assert_eq!(
        classify_diff_path(".circleci/config.yml"),
        DiffFileRole::Signal
    );
    assert_eq!(
        classify_diff_path(".husky/pre-commit"),
        DiffFileRole::Signal
    );
    assert_eq!(
        classify_diff_path(".vscode/settings.json"),
        DiffFileRole::Signal
    );
    assert_eq!(
        classify_diff_path(".cargo/config.toml"),
        DiffFileRole::Signal
    );
    assert_eq!(classify_diff_path(".config/app.toml"), DiffFileRole::Signal);
    assert_eq!(
        classify_diff_path(".claude/settings.json"),
        DiffFileRole::Signal
    );
    assert_eq!(classify_diff_path(".cursor/rules.md"), DiffFileRole::Signal);
    assert_eq!(
        classify_diff_path(".storybook/main.ts"),
        DiffFileRole::Signal
    );
    assert_eq!(classify_diff_path(".agents/rules.md"), DiffFileRole::Signal);
    assert_eq!(
        classify_diff_path(".codex/config.toml"),
        DiffFileRole::Signal
    );
    assert_eq!(
        classify_diff_path(".planning/agent-plans/x.md"),
        DiffFileRole::Signal
    );
    assert_eq!(
        classify_diff_path(".devcontainer/devcontainer.json"),
        DiffFileRole::Signal
    );
    assert_eq!(
        classify_diff_path(".changeset/config.json"),
        DiffFileRole::Signal
    );
    assert_eq!(
        classify_diff_path(".githooks/pre-commit"),
        DiffFileRole::Signal
    );
    assert_eq!(
        classify_diff_path(".impeccable/config.json"),
        DiffFileRole::Signal
    );
    assert_eq!(
        classify_diff_path("src/.hidden/file.rs"),
        DiffFileRole::Signal
    );
    assert_eq!(classify_diff_path("cart.py"), DiffFileRole::Signal);
    assert_eq!(classify_diff_path("test_cart.py"), DiffFileRole::Signal);
}

#[test]
fn parse_unified_diff_preserves_file_order_while_annotating_roles() {
    let patch = "\
diff --git a/Cargo.lock b/Cargo.lock
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -1 +1,2 @@
 keep
+new
diff --git a/src/main.rs b/src/main.rs
--- a/src/main.rs
+++ b/src/main.rs
@@ -1 +1,2 @@
 keep
+code
";

    let files = parse_unified_diff(patch);

    assert_eq!(files.len(), 2);
    assert_eq!(files[0].path, "Cargo.lock");
    assert_eq!(files[0].role, DiffFileRole::Noise);
    assert_eq!(files[1].path, "src/main.rs");
    assert_eq!(files[1].role, DiffFileRole::Signal);
}

#[test]
fn remember_pull_requests_round_trips_through_task_metadata() {
    let mut task = sample_task();
    let refs = vec![
        sample_pr(7, PullRequestState::Open, "Open PR"),
        sample_pr(3, PullRequestState::Merged, "Merged PR"),
    ];

    remember_pull_requests(&mut task, &refs);

    let stored = stored_pull_requests(&task);
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0].number, 7);
    assert_eq!(stored[1].number, 3);
}

#[test]
fn empty_stored_pull_requests_returns_empty_vec() {
    let task = sample_task();

    assert!(stored_pull_requests(&task).is_empty());
}

struct QueuedRunner {
    outputs: VecDeque<Result<CommandOutput, CommandRunError>>,
}

impl QueuedRunner {
    fn new(outputs: Vec<Result<CommandOutput, CommandRunError>>) -> Self {
        Self {
            outputs: outputs.into(),
        }
    }
}

impl CommandRunner for QueuedRunner {
    fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        self.outputs
            .pop_front()
            .unwrap_or(Err(CommandRunError::SpawnFailed(
                "queued runner exhausted".into(),
            )))
    }
}

fn ok(stdout: &str) -> Result<CommandOutput, CommandRunError> {
    Ok(CommandOutput {
        status_code: 0,
        stdout: stdout.to_string(),
        stderr: String::new(),
    })
}

#[test]
fn project_task_diff_hybrid_fallback_sets_fell_back_from_pr() {
    let mut task = sample_task();
    remember_pull_requests(&mut task, &[sample_pr(12, PullRequestState::Open, "Retry")]);
    let patch = "\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -1 +1,2 @@
 keep
+new
";
    let mut runner = QueuedRunner::new(vec![
        Err(CommandRunError::SpawnFailed(
            "gh pr diff unavailable".into(),
        )),
        ok(patch),
    ]);
    let github = GithubChecksAdapter::new("gh");

    let projection =
        project_task_diff(&task, &mut runner, &github, Some(12), false).expect("hybrid fallback");

    assert_eq!(projection.source, super::DiffSource::Local);
    assert_eq!(projection.fell_back_from_pr, Some(12));
    assert_eq!(projection.files.len(), 1);
}

#[test]
fn project_task_diff_force_local_does_not_set_fell_back_from_pr() {
    let task = sample_task();
    let patch = "\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -1 +1,2 @@
 keep
+new
";
    let mut runner = QueuedRunner::new(vec![ok(patch)]);
    let github = GithubChecksAdapter::new("gh");

    let projection =
        project_task_diff(&task, &mut runner, &github, None, true).expect("local diff");

    assert_eq!(projection.source, super::DiffSource::Local);
    assert_eq!(projection.fell_back_from_pr, None);
}

fn file(
    path: &str,
    status: &str,
    additions: u32,
    deletions: u32,
    role: DiffFileRole,
    hunks: Vec<DiffHunk>,
) -> DiffFile {
    DiffFile {
        path: path.to_string(),
        status: status.to_string(),
        additions,
        deletions,
        role,
        hunks,
    }
}

#[test]
fn assess_diff_judgment_empty_files_is_zeroed() {
    let judgment = assess_diff_judgment(&[]);
    assert_eq!(judgment.totals.files, 0);
    assert_eq!(judgment.totals.signal, 0);
    assert_eq!(judgment.totals.noise, 0);
    assert_eq!(judgment.totals.additions, 0);
    assert_eq!(judgment.totals.deletions, 0);
    assert!(judgment.reading_order.is_empty());
    assert!(judgment.flags.is_empty());
}

#[test]
fn assess_diff_judgment_reading_order_sorts_signal_by_churn_then_path() {
    let files = vec![
        file(
            "crates/b.rs",
            "modified",
            1,
            0,
            DiffFileRole::Signal,
            vec![],
        ),
        file("Cargo.lock", "modified", 50, 0, DiffFileRole::Noise, vec![]),
        file(
            "crates/a.rs",
            "modified",
            5,
            5,
            DiffFileRole::Signal,
            vec![],
        ),
        file(
            "crates/c.rs",
            "modified",
            5,
            5,
            DiffFileRole::Signal,
            vec![],
        ),
    ];

    let judgment = assess_diff_judgment(&files);

    assert_eq!(
        judgment.reading_order,
        vec![
            "crates/a.rs".to_string(),
            "crates/c.rs".to_string(),
            "crates/b.rs".to_string()
        ]
    );
    assert_eq!(judgment.totals.files, 4);
    assert_eq!(judgment.totals.signal, 3);
    assert_eq!(judgment.totals.noise, 1);
    assert_eq!(judgment.totals.additions, 61);
}

#[test]
fn assess_diff_judgment_flags_deleted_test_and_manifest() {
    let files = vec![
        file(
            "crates/ajax-core/src/foo_test.rs",
            "deleted",
            0,
            10,
            DiffFileRole::Signal,
            vec![],
        ),
        file("Cargo.toml", "modified", 1, 0, DiffFileRole::Signal, vec![]),
        file(
            "tmp/scratch.rs",
            "added",
            2,
            0,
            DiffFileRole::Signal,
            vec![],
        ),
    ];

    let judgment = assess_diff_judgment(&files);
    assert!(judgment.flags.iter().any(|flag| {
        flag.kind == DiffFlagKind::DeletedTest
            && flag.severity == DiffFlagSeverity::Warn
            && flag.path == "crates/ajax-core/src/foo_test.rs"
    }));
    assert!(judgment.flags.iter().any(|flag| {
        flag.kind == DiffFlagKind::DependencyManifest && flag.path == "Cargo.toml"
    }));
}

#[test]
fn assess_diff_judgment_does_not_flag_paths_by_layout_1841() {
    let files = vec![
        file("README.md", "modified", 1, 0, DiffFileRole::Signal, vec![]),
        file("notes.txt", "added", 1, 0, DiffFileRole::Signal, vec![]),
        file("src/lib.rs", "modified", 3, 1, DiffFileRole::Signal, vec![]),
        file(
            "packages/web/app/page.tsx",
            "added",
            10,
            0,
            DiffFileRole::Signal,
            vec![],
        ),
    ];

    let judgment = assess_diff_judgment(&files);

    assert!(
        judgment.flags.is_empty(),
        "ordinary paths must not be flagged: {:?}",
        judgment.flags
    );
}

#[test]
fn assess_diff_judgment_flags_critical_secret_in_added_line() {
    let files = vec![file(
        "crates/ajax-cli/src/main.rs",
        "modified",
        1,
        0,
        DiffFileRole::Signal,
        vec![DiffHunk {
            header: "@@ -1 +1,2 @@".to_string(),
            lines: vec![
                " keep".to_string(),
                "+token = \"ghp_abcdefghijklmnopqrstuvwxyz\"".to_string(),
            ],
        }],
    )];

    let judgment = assess_diff_judgment(&files);
    let secret = judgment
        .flags
        .iter()
        .find(|flag| flag.kind == DiffFlagKind::SecretPattern)
        .expect("secret flag");
    assert_eq!(secret.severity, DiffFlagSeverity::Critical);
}

#[test]
fn assess_diff_judgment_flags_permission_widen_and_deleted_workflow() {
    let files = vec![
        file(
            "scripts/setup.sh",
            "modified",
            1,
            0,
            DiffFileRole::Signal,
            vec![DiffHunk {
                header: "@@ -1 +1,2 @@".to_string(),
                lines: vec!["+chmod 777 /tmp/x".to_string()],
            }],
        ),
        file(
            ".github/workflows/ci.yml",
            "deleted",
            0,
            20,
            DiffFileRole::Signal,
            vec![],
        ),
    ];

    let judgment = assess_diff_judgment(&files);
    assert!(judgment.flags.iter().any(|flag| {
        flag.kind == DiffFlagKind::PermissionWiden && flag.severity == DiffFlagSeverity::Warn
    }));
    assert!(judgment.flags.iter().any(|flag| {
        flag.kind == DiffFlagKind::DeletedCheckPath && flag.path == ".github/workflows/ci.yml"
    }));
}

struct HeadRecordingRunner {
    commands: Vec<CommandSpec>,
}

impl CommandRunner for HeadRecordingRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        self.commands.push(command.clone());
        ok("[]")
    }
}

fn pr_list_head(runner: &HeadRecordingRunner) -> Option<String> {
    runner.commands.iter().find_map(|c| {
        let head = c.args.iter().position(|arg| arg == "--head")?;
        c.args.get(head + 1).cloned()
    })
}

fn task_on_worktree_branch(current_branch: Option<&str>) -> Task {
    let mut task = sample_task();
    task.git_status = Some(crate::models::GitStatus {
        worktree_exists: true,
        branch_exists: true,
        current_branch: current_branch.map(str::to_string),
        dirty: false,
        ahead: 0,
        behind: 0,
        merged: false,
        untracked_files: 0,
        unpushed_commits: 0,
        conflicted: false,
        last_commit: None,
    });
    task
}

#[test]
fn observe_task_pull_requests_uses_observed_branch_when_worktree_is_switched() {
    let mut task = task_on_worktree_branch(Some("fix/web/login"));
    let mut runner = HeadRecordingRunner { commands: vec![] };
    let github = GithubChecksAdapter::new("gh");

    super::observe_task_pull_requests(&mut task, &mut runner, &github).expect("observe");

    assert_eq!(pr_list_head(&runner).as_deref(), Some("fix/web/login"));
}

#[test]
fn observe_task_pull_requests_uses_task_branch_when_worktree_is_on_it_or_unknown() {
    for current_branch in [Some("ajax/fix-login"), None] {
        let mut task = task_on_worktree_branch(current_branch);
        let mut runner = HeadRecordingRunner { commands: vec![] };
        let github = GithubChecksAdapter::new("gh");

        super::observe_task_pull_requests(&mut task, &mut runner, &github).expect("observe");

        assert_eq!(pr_list_head(&runner).as_deref(), Some("ajax/fix-login"));
    }
}

struct TempGitRoot(PathBuf);

impl TempGitRoot {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "ajax-diff-review-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).expect("temp git root");
        Self(path)
    }
}

impl Drop for TempGitRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const GIT_TEST_USER_NAME: &str = "Ajax Test";
const GIT_TEST_USER_EMAIL: &str = "ajax-test@example.invalid";

fn hermetic_git_command(dir: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", GIT_TEST_USER_NAME)
        .env("GIT_AUTHOR_EMAIL", GIT_TEST_USER_EMAIL)
        .env("GIT_COMMITTER_NAME", GIT_TEST_USER_NAME)
        .env("GIT_COMMITTER_EMAIL", GIT_TEST_USER_EMAIL)
        .args([
            "-c",
            "user.name=Ajax Test",
            "-c",
            "user.email=ajax-test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ]);
    cmd
}

fn git_configured(dir: &Path, args: &[&str]) {
    let output = hermetic_git_command(dir)
        .args(["-c", "init.defaultBranch=main"])
        .args(args)
        .output()
        .expect("git spawn");
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_in(dir: &Path, args: &[&str]) {
    let output = hermetic_git_command(dir)
        .args(args)
        .output()
        .expect("git spawn");
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn index_snapshot(worktree: &Path) -> String {
    let output = hermetic_git_command(worktree)
        .args(["ls-files", "-s"])
        .output()
        .expect("git ls-files");
    assert!(output.status.success());
    let mut lines = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    lines.sort();
    lines.join("\n")
}

fn run_local_diff(worktree: &Path, base_branch: &str) -> String {
    let github = GithubChecksAdapter::new("gh");
    let command = github.local_diff(&worktree.display().to_string(), base_branch);
    let mut runner = ProcessCommandRunner;
    let output = runner.run(&command).expect("local diff");
    assert_eq!(
        output.status_code, 0,
        "local diff failed: {}",
        output.stderr
    );
    output.stdout
}

#[test]
fn local_diff_includes_worktree_changes_without_touching_index_1834() {
    let root = TempGitRoot::new("1834");
    let origin = root.0.join("origin.git");
    let repo = root.0.join("repo");
    let worktree = root.0.join("task");
    let origin_str = origin.to_str().unwrap();
    let repo_str = repo.to_str().unwrap();
    let worktree_str = worktree.to_str().unwrap();

    git_configured(&root.0, &["init", "--bare", origin_str]);
    git_configured(&root.0, &["init", repo_str]);
    std::fs::write(repo.join("committed.txt"), "committed-base\n").unwrap();
    std::fs::write(repo.join("staged.txt"), "staged-base\n").unwrap();
    std::fs::write(repo.join("unstaged.txt"), "unstaged-base\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "ignored.txt\n").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-m", "base"]);
    git_in(&repo, &["remote", "add", "origin", origin_str]);
    git_in(&repo, &["push", "-u", "origin", "main"]);
    git_in(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "ajax/feature",
            worktree_str,
            "origin/main",
        ],
    );

    std::fs::write(worktree.join("committed.txt"), "committed-head\n").unwrap();
    git_in(&worktree, &["add", "committed.txt"]);
    git_in(&worktree, &["commit", "-m", "committed"]);

    std::fs::write(worktree.join("staged.txt"), "staged-head\n").unwrap();
    git_in(&worktree, &["add", "staged.txt"]);

    std::fs::write(worktree.join("unstaged.txt"), "unstaged-head\n").unwrap();
    std::fs::write(worktree.join("untracked.txt"), "untracked\n").unwrap();
    std::fs::write(worktree.join("ignored.txt"), "ignored\n").unwrap();

    let before_index = index_snapshot(&worktree);
    let patch = run_local_diff(&worktree, "main");
    let after_index = index_snapshot(&worktree);
    assert_eq!(
        before_index, after_index,
        "local diff must not mutate the real index"
    );

    let files = parse_unified_diff(&patch);
    let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "committed.txt",
            "staged.txt",
            "unstaged.txt",
            "untracked.txt"
        ],
        "patch:\n{patch}"
    );
    assert!(paths.iter().all(|path| *path != "ignored.txt"));
    assert_eq!(files[0].additions, 1);
    assert_eq!(files[0].deletions, 1);
    assert_eq!(files[1].additions, 1);
    assert_eq!(files[1].deletions, 1);
    assert_eq!(files[2].additions, 1);
    assert_eq!(files[2].deletions, 1);
    assert_eq!(files[3].additions, 1);
    assert_eq!(files[3].deletions, 0);
    assert_eq!(
        files.iter().map(|file| file.additions).sum::<u32>(),
        4,
        "staged changes must not be double-counted"
    );

    git_in(&worktree, &["reset", "--hard", "origin/main"]);
    git_in(&worktree, &["clean", "-fd"]);
    std::fs::write(worktree.join("README.md"), "draft\n").unwrap();
    std::fs::write(worktree.join("notes.txt"), "note\n").unwrap();
    let dirty_only = run_local_diff(&worktree, "main");
    let dirty_files = parse_unified_diff(&dirty_only);
    let dirty_paths: Vec<&str> = dirty_files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(dirty_paths, vec!["README.md", "notes.txt"]);
}

use super::super::fixtures::delegate_run;
use super::super::{
    apply_checked, delegate_routes, insert_for_test, isolation, plan, spawn, ParentTask,
    SpawnRequest,
};
use super::{discard, retry};
use crate::slices::web_session::{
    test_support::BlockingSessionDirectory, SessionStorage, TaskSessionDirectory,
};
use ajax_core::{
    adapters::agent::PI_DEFAULT_MODEL,
    commands::child_worktree::{
        base_commit, create, has_result, save_result, save_shared_result, seeded_base_commit,
    },
    models::AgentClient,
    registry::{DelegateAccess, DelegateRun, DelegateRunState},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

const HANDLE: &str = "web/swarm";

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.email=delegate@example.invalid",
            "-c",
            "user.name=delegate followup",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

struct Repo {
    root: PathBuf,
    state: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ajax-delegate-followup-{name}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let parent = root.join("parent");
        fs::create_dir_all(&parent).unwrap();
        git(&parent, &["init", "-q"]);
        fs::write(parent.join("tracked.txt"), "alpha\nbeta\ngamma\n").unwrap();
        fs::write(parent.join("scoped.txt"), "in scope\n").unwrap();
        fs::write(parent.join("outside.txt"), "outside\n").unwrap();
        git(&parent, &["add", "--all"]);
        git(&parent, &["commit", "-q", "-m", "init"]);
        let state = root.join("state");
        Self { root, state }
    }

    fn parent(&self) -> PathBuf {
        self.root.join("parent")
    }

    fn parent_task(&self) -> ParentTask {
        ParentTask {
            handle: HANDLE.to_string(),
            worktree_path: self.parent(),
        }
    }

    fn directory(&self) -> BlockingSessionDirectory {
        fs::create_dir_all(&self.state).unwrap();
        BlockingSessionDirectory::new(self.state.clone())
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn completed_run(id: &str, model: &str, auto: bool, isolation_mode: &str) -> DelegateRun {
    let mut run = delegate_run(HANDLE, id, DelegateRunState::Completed);
    run.model = model.to_string();
    run.harness = if model == "composer-2.5" {
        "cursor".to_string()
    } else {
        "pi".to_string()
    };
    run.isolation = isolation_mode.to_string();
    run.scope_json = serde_json::to_string(&["scoped.txt".to_string()]).unwrap();
    run.artifacts_json = serde_json::json!({ "prompt": "do the work" }).to_string();
    run.routing_json = serde_json::json!({
        "ajax": {
            "auto": auto,
            "reason": if auto { "local first" } else { "named by the caller" },
        }
    })
    .to_string();
    run
}

#[test]
fn retry_starts_over_at_local_and_keeps_the_scope() {
    let repo = Repo::new("retry-starts-over");
    let directory = repo.directory();
    let base = base_commit(&repo.parent()).unwrap().as_str().to_string();
    let child = repo.root.join("child-a");
    create(&repo.parent(), &child, "ajax/a", &base).unwrap();
    fs::write(child.join("scoped.txt"), "edited\n").unwrap();
    save_result(&child, &base, "run-a").unwrap();
    let mut run = completed_run("run-a", PI_DEFAULT_MODEL, true, isolation::WORKTREE);
    run.base_commit = Some(base);
    run.worktree_path = Some(child.display().to_string());
    insert_for_test(directory.inner(), &run);
    let retried = directory
        .runtime_handle()
        .block_on(retry(
            directory.inner(),
            &repo.parent_task(),
            "run-a",
            "fix the findings",
            None,
        ))
        .expect("retry should succeed");
    assert_eq!(retried.model, PI_DEFAULT_MODEL);
    assert_eq!(retried.harness, "pi");
    assert_eq!(retried.parent_run_id.as_deref(), Some("run-a"));
    let scope: Vec<String> = serde_json::from_str(&retried.scope_json).unwrap();
    assert_eq!(scope, vec!["scoped.txt".to_string()]);
    let native = super::super::native::Native::from_routing(&retried.routing_json);
    assert!(native.auto);
    assert_eq!(native.reason, "retry starts over at local");
    let stored = directory
        .inner()
        .storage
        .registry_store()
        .delegate_run("run-a")
        .unwrap()
        .unwrap();
    assert_eq!(stored.apply_state.as_deref(), Some("superseded"));

    let cursor_run = completed_run("run-a-cursor", "composer-2.5", true, isolation::SHARED);
    insert_for_test(directory.inner(), &cursor_run);
    let retried_cursor = directory
        .runtime_handle()
        .block_on(retry(
            directory.inner(),
            &repo.parent_task(),
            "run-a-cursor",
            "fix the findings",
            None,
        ))
        .expect("retry should succeed");
    assert_eq!(retried_cursor.model, PI_DEFAULT_MODEL);
    assert_eq!(retried_cursor.harness, "pi");
}

#[test]
fn retry_keeps_a_named_route() {
    let repo = Repo::new("retry-named");
    let directory = repo.directory();
    let base = base_commit(&repo.parent()).unwrap().as_str().to_string();
    let child = repo.root.join("child-b");
    create(&repo.parent(), &child, "ajax/b", &base).unwrap();
    save_result(&child, &base, "run-b").unwrap();
    let mut run = completed_run("run-b", "composer-2.5", false, isolation::WORKTREE);
    run.base_commit = Some(base);
    run.worktree_path = Some(child.display().to_string());
    insert_for_test(directory.inner(), &run);
    let retried = directory
        .runtime_handle()
        .block_on(retry(
            directory.inner(),
            &repo.parent_task(),
            "run-b",
            "fix it",
            None,
        ))
        .expect("retry should succeed");
    assert_eq!(retried.model, "composer-2.5");
    assert_eq!(retried.harness, "cursor");
    let native = super::super::native::Native::from_routing(&retried.routing_json);
    assert!(!native.auto);
}

#[test]
fn third_round_is_refused() {
    let repo = Repo::new("retry-third");
    let directory = repo.directory();
    let mut run = completed_run("run-c", PI_DEFAULT_MODEL, true, isolation::SHARED);
    run.parent_run_id = Some("run-parent".to_string());
    insert_for_test(directory.inner(), &run);
    let error = directory
        .runtime_handle()
        .block_on(retry(
            directory.inner(),
            &repo.parent_task(),
            "run-c",
            "again",
            None,
        ))
        .unwrap_err();
    assert!(error.contains("already a retry"));
}

#[test]
fn retry_starts_from_the_rejected_worktree_result() {
    let repo = Repo::new("retry-seed");
    let directory = repo.directory();
    let child = repo.root.join("child");
    let base = base_commit(&repo.parent()).unwrap().as_str().to_string();
    create(&repo.parent(), &child, "ajax/seed", &base).unwrap();
    fs::write(child.join("scoped.txt"), "edited\n").unwrap();
    save_result(&child, &base, "run-d").unwrap();
    let mut run = completed_run("run-d", PI_DEFAULT_MODEL, true, isolation::WORKTREE);
    run.base_commit = Some(base);
    run.worktree_path = Some(child.display().to_string());
    insert_for_test(directory.inner(), &run);
    let retried = directory
        .runtime_handle()
        .block_on(retry(
            directory.inner(),
            &repo.parent_task(),
            "run-d",
            "keep going",
            None,
        ))
        .expect("retry should succeed");
    assert_eq!(retried.parent_run_id.as_deref(), Some("run-d"));
    assert!(has_result(&repo.parent(), "run-d").unwrap());
}

#[test]
fn superseded_result_cannot_be_applied() {
    let repo = Repo::new("superseded-apply");
    let directory = repo.directory();
    let base = base_commit(&repo.parent()).unwrap().as_str().to_string();
    let child = repo.root.join("child-apply");
    create(&repo.parent(), &child, "ajax/apply", &base).unwrap();
    let mut run = completed_run("run-e", PI_DEFAULT_MODEL, true, isolation::WORKTREE);
    run.base_commit = Some(base);
    run.worktree_path = Some(child.display().to_string());
    run.apply_state = Some("superseded".to_string());
    insert_for_test(directory.inner(), &run);
    let error = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &repo.parent_task(),
            "run-e",
            false,
        ))
        .unwrap_err();
    assert!(error.contains("superseded"));
}

#[test]
fn discard_restores_shared_edits() {
    let repo = Repo::new("discard-shared");
    let directory = repo.directory();
    let seeded = seeded_base_commit(&repo.parent()).unwrap();
    fs::write(repo.parent().join("scoped.txt"), "changed\n").unwrap();
    save_shared_result(&repo.parent(), &seeded.commit, &seeded.skipped, "run-f").unwrap();
    let mut run = completed_run("run-f", "composer-2.5", false, isolation::SHARED);
    run.base_commit = Some(seeded.commit.clone());
    run.routing_json = serde_json::json!({
        "ajax": { "kind": "research", "auto": false }
    })
    .to_string();
    insert_for_test(directory.inner(), &run);
    directory
        .runtime_handle()
        .block_on(discard(directory.inner(), &repo.parent_task(), "run-f"))
        .expect("discard should succeed");
    assert_eq!(
        fs::read_to_string(repo.parent().join("scoped.txt")).unwrap(),
        "in scope\n"
    );
    assert!(!has_result(&repo.parent(), "run-f").unwrap());
}

#[test]
fn discard_refuses_when_files_changed_since() {
    let repo = Repo::new("discard-changed");
    let directory = repo.directory();
    let seeded = seeded_base_commit(&repo.parent()).unwrap();
    fs::write(repo.parent().join("scoped.txt"), "changed\n").unwrap();
    save_shared_result(&repo.parent(), &seeded.commit, &seeded.skipped, "run-g").unwrap();
    let mut run = completed_run("run-g", "composer-2.5", false, isolation::SHARED);
    run.base_commit = Some(seeded.commit);
    insert_for_test(directory.inner(), &run);
    fs::write(repo.parent().join("scoped.txt"), "different\n").unwrap();
    let error = directory
        .runtime_handle()
        .block_on(discard(directory.inner(), &repo.parent_task(), "run-g"))
        .unwrap_err();
    assert!(error.contains("nothing was restored"));
}

#[test]
fn discard_refuses_edits_outside_the_scope() {
    let repo = Repo::new("discard-outside");
    let directory = repo.directory();
    let seeded = seeded_base_commit(&repo.parent()).unwrap();
    fs::write(repo.parent().join("scoped.txt"), "changed\n").unwrap();
    fs::write(repo.parent().join("outside.txt"), "also changed\n").unwrap();
    save_shared_result(&repo.parent(), &seeded.commit, &seeded.skipped, "run-h").unwrap();
    let mut run = completed_run("run-h", "composer-2.5", false, isolation::SHARED);
    run.base_commit = Some(seeded.commit);
    insert_for_test(directory.inner(), &run);
    let error = directory
        .runtime_handle()
        .block_on(discard(directory.inner(), &repo.parent_task(), "run-h"))
        .unwrap_err();
    assert!(error.contains("other files changed during the run"));
    assert!(error.contains("outside.txt"));
}

#[test]
fn out_of_scope_edits_block_apply() {
    let repo = Repo::new("apply-outside");
    let directory = repo.directory();
    let base = base_commit(&repo.parent()).unwrap().as_str().to_string();
    let child = repo.root.join("child-out");
    create(&repo.parent(), &child, "ajax/out", &base).unwrap();
    fs::write(child.join("outside.txt"), "edited\n").unwrap();
    let mut run = completed_run("run-i", PI_DEFAULT_MODEL, false, isolation::WORKTREE);
    run.base_commit = Some(base);
    run.worktree_path = Some(child.display().to_string());
    run.routing_json = serde_json::json!({
        "ajax": { "kind": "implement", "auto": false }
    })
    .to_string();
    insert_for_test(directory.inner(), &run);
    let error = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &repo.parent_task(),
            "run-i",
            false,
        ))
        .unwrap_err();
    assert!(error.contains("outside scope"));
    assert!(error.contains("--allow-out-of-scope"));
}

#[test]
fn busy_local_model_queues_a_fourth_child() {
    let repo = Repo::new("local-cap");
    let directory = repo.directory();
    for n in 1..=3 {
        let mut run = delegate_run(HANDLE, &format!("local{n}"), DelegateRunState::Running);
        run.model = PI_DEFAULT_MODEL.to_string();
        run.harness = "pi".to_string();
        insert_for_test(directory.inner(), &run);
    }
    let request = SpawnRequest {
        harness: AgentClient::Pi,
        model: PI_DEFAULT_MODEL.to_string(),
        prompt: "queued local".to_string(),
        scope: vec![],
        routing: serde_json::json!({ "ajax": { "auto": true, "reason": "local first" } }),
        report_path: None,
        access: DelegateAccess::ReadOnly,
        isolation: isolation::SHARED,
        budget_seconds: None,
        group_id: None,
    };
    let spawned = directory
        .runtime_handle()
        .block_on(spawn(directory.inner(), &repo.parent_task(), request))
        .expect("spawn should succeed");
    assert_eq!(spawned.state, DelegateRunState::Queued);
    let runs = directory
        .inner()
        .storage
        .registry_store()
        .delegate_runs_for_task(HANDLE)
        .unwrap();
    assert_eq!(
        plan::plan_starts(&runs, plan::DEFAULT_SUBAGENT_CAP),
        Vec::<String>::new()
    );
    let value = directory
        .runtime_handle()
        .block_on(delegate_routes(directory.inner(), &repo.parent_task()));
    assert_eq!(value["local"]["running"], 3);
    assert_eq!(value["local"]["queued"], 1);
    assert_eq!(value["local"]["limit"], plan::LOCAL_CAP);
}

#[tokio::test]
async fn concurrent_retries_start_one_child() {
    let repo = Repo::new("concurrent-retry");
    let inner = Arc::new(TaskSessionDirectory::new(SessionStorage::under(
        repo.state.clone(),
    )));
    let base = base_commit(&repo.parent()).unwrap().as_str().to_string();
    let child = repo.root.join("child-concurrent");
    create(&repo.parent(), &child, "ajax/concurrent", &base).unwrap();
    fs::write(child.join("scoped.txt"), "edited\n").unwrap();
    save_result(&child, &base, "run-concurrent").unwrap();
    let mut run = completed_run(
        "run-concurrent",
        PI_DEFAULT_MODEL,
        true,
        isolation::WORKTREE,
    );
    run.base_commit = Some(base);
    run.worktree_path = Some(child.display().to_string());
    insert_for_test(inner.as_ref(), &run);
    let parent = repo.parent_task();
    let first = retry(&inner, &parent, "run-concurrent", "findings one", None);
    let second = retry(&inner, &parent, "run-concurrent", "findings two", None);
    let (ok, err) = tokio::join!(first, second);
    assert!(
        ok.is_ok() ^ err.is_ok(),
        "expected exactly one Ok and one Err"
    );
    let runs = inner
        .storage
        .registry_store()
        .delegate_runs_for_task(HANDLE)
        .unwrap();
    assert_eq!(runs.len(), 2);
}

#[test]
fn retry_works_before_the_result_is_saved() {
    let repo = Repo::new("retry-before-save");
    let directory = repo.directory();
    let base = base_commit(&repo.parent()).unwrap().as_str().to_string();
    let child = repo.root.join("child-before-retry");
    create(&repo.parent(), &child, "ajax/before-retry", &base).unwrap();
    fs::write(child.join("scoped.txt"), "edited\n").unwrap();
    let mut run = completed_run(
        "run-before-retry",
        PI_DEFAULT_MODEL,
        true,
        isolation::WORKTREE,
    );
    run.base_commit = Some(base);
    run.worktree_path = Some(child.display().to_string());
    insert_for_test(directory.inner(), &run);
    assert!(!has_result(&repo.parent(), "run-before-retry").unwrap());
    let retried = directory
        .runtime_handle()
        .block_on(retry(
            directory.inner(),
            &repo.parent_task(),
            "run-before-retry",
            "fix the findings",
            None,
        ))
        .expect("retry should succeed once the result is materialized");
    assert_eq!(retried.parent_run_id.as_deref(), Some("run-before-retry"));
    assert!(has_result(&repo.parent(), "run-before-retry").unwrap());
}

#[test]
fn discard_works_before_the_result_is_saved() {
    let repo = Repo::new("discard-before-save");
    let directory = repo.directory();
    let seeded = seeded_base_commit(&repo.parent()).unwrap();
    fs::write(repo.parent().join("scoped.txt"), "changed\n").unwrap();
    let mut run = completed_run(
        "run-before-discard",
        "composer-2.5",
        false,
        isolation::SHARED,
    );
    run.base_commit = Some(seeded.commit.clone());
    run.routing_json = serde_json::json!({
        "ajax": { "kind": "research", "auto": false }
    })
    .to_string();
    insert_for_test(directory.inner(), &run);
    assert!(!has_result(&repo.parent(), "run-before-discard").unwrap());
    directory
        .runtime_handle()
        .block_on(discard(
            directory.inner(),
            &repo.parent_task(),
            "run-before-discard",
        ))
        .expect("discard should succeed once the result is materialized");
    assert_eq!(
        fs::read_to_string(repo.parent().join("scoped.txt")).unwrap(),
        "in scope\n"
    );
    assert!(!has_result(&repo.parent(), "run-before-discard").unwrap());
}

#[test]
fn list_routes_reports_named_entries() {
    let repo = Repo::new("routes-list");
    let directory = repo.directory();
    let _guard = super::super::route_health::set_local_server_result(Ok(()));
    let value = directory
        .runtime_handle()
        .block_on(delegate_routes(directory.inner(), &repo.parent_task()));
    let routes = value["routes"].as_array().expect("routes array");
    assert!(routes.iter().any(|route| route["name"] == "local"));
    assert!(routes.iter().any(|route| route["name"] == "cursor"));
}

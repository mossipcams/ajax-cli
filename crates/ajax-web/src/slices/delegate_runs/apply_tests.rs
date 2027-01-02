use super::super::fixtures::delegate_run;
use super::super::{insert_for_test, ParentTask};
use super::{apply_checked, set_apply_probe};
use crate::slices::web_session::test_support::BlockingSessionDirectory;
use ajax_core::{
    commands::child_worktree::{base_commit, create, has_result, remove, save_result},
    registry::{DelegateRun, DelegateRunState},
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

const PARENT_HANDLE: &str = "web/swarm";
const ORIGINAL: &str = "alpha\nbeta\ngamma\n";

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ajax-delegate-apply-{name}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let fixture = Self { root };
        fs::create_dir_all(fixture.state()).unwrap();
        let parent = fixture.parent();
        fs::create_dir_all(&parent).unwrap();
        git(&parent, &["init", "-q"]);
        git(&parent, &["config", "user.email", "apply@example.invalid"]);
        git(&parent, &["config", "user.name", "delegate apply"]);
        git(&parent, &["config", "commit.gpgsign", "false"]);
        fs::write(parent.join("tracked.txt"), ORIGINAL).unwrap();
        git(&parent, &["add", "--all"]);
        git(&parent, &["commit", "-q", "-m", "init"]);
        fixture
    }

    fn parent(&self) -> PathBuf {
        self.root.join("parent")
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    fn child(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn parent_task(&self) -> ParentTask {
        ParentTask {
            handle: PARENT_HANDLE.to_string(),
            worktree_path: self.parent(),
        }
    }

    fn child_worktree(&self, name: &str) -> (PathBuf, String) {
        let base = base_commit(&self.parent()).unwrap().as_str().to_string();
        let child = self.child(name);
        create(
            &self.parent(),
            &child,
            &format!("ajax/{name}"),
            base.as_str(),
        )
        .unwrap();
        (child, base)
    }

    fn run(&self, run_id: &str, child: &Path, base: &str) -> DelegateRun {
        let mut run = delegate_run(PARENT_HANDLE, run_id, DelegateRunState::Completed);
        run.isolation = "worktree".to_string();
        run.worktree_path = Some(child.display().to_string());
        run.base_commit = Some(base.to_string());
        run
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.email=apply@example.invalid",
            "-c",
            "user.name=delegate apply",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    collect(root, root, &mut files);
    files
}

fn collect(root: &Path, dir: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".git") {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            let key = path.strip_prefix(root).unwrap().display().to_string();
            files.insert(key, fs::read(&path).unwrap());
        }
    }
}

fn artifacts(run: &DelegateRun) -> serde_json::Value {
    serde_json::from_str(&run.artifacts_json).expect("artifacts json")
}

#[test]
fn apply_lands_the_child_change_in_the_parent_working_tree() {
    let _serial = serial();
    let fixture = Fixture::new("applied");
    let (child, base) = fixture.child_worktree("child");
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(child.join("new.txt"), "brand new\n").unwrap();
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(
        directory.inner(),
        &fixture.run("run-applied", &child, &base),
    );

    let applied = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-applied",
            false,
        ))
        .expect("apply should succeed");

    assert_eq!(applied.apply_state.as_deref(), Some("applied"));
    assert_eq!(
        artifacts(&applied)["apply"]["files"],
        serde_json::json!(["new.txt", "tracked.txt"])
    );
    assert_eq!(
        fs::read_to_string(fixture.parent().join("tracked.txt")).unwrap(),
        "alpha\nCHILD\ngamma\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.parent().join("new.txt")).unwrap(),
        "brand new\n"
    );
    assert_eq!(
        git(&fixture.parent(), &["diff", "--cached", "--name-only"]),
        ""
    );
}

#[test]
fn apply_accepts_a_completed_sandbox_isolated_run() {
    let _serial = serial();
    let fixture = Fixture::new("sandbox-applied");
    let (child, base) = fixture.child_worktree("child");
    fs::write(child.join("tracked.txt"), "alpha\nSANDBOX\ngamma\n").unwrap();
    let directory = BlockingSessionDirectory::new(fixture.state());
    let mut run = fixture.run("run-sandbox", &child, &base);
    run.isolation = super::super::isolation::SANDBOX.to_string();
    insert_for_test(directory.inner(), &run);

    let applied = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-sandbox",
            false,
        ))
        .expect("sandbox isolation should be eligible for apply");

    assert_eq!(applied.apply_state.as_deref(), Some("applied"));
}

#[test]
fn conflict_records_the_files_and_leaves_the_parent_untouched() {
    let _serial = serial();
    let fixture = Fixture::new("conflict");
    let (child, base) = fixture.child_worktree("child");
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(
        fixture.parent().join("tracked.txt"),
        "alpha\nPARENT\ngamma\n",
    )
    .unwrap();
    let before = snapshot(&fixture.parent());
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(
        directory.inner(),
        &fixture.run("run-conflict", &child, &base),
    );

    let conflicted = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-conflict",
            false,
        ))
        .expect("a conflict is a recorded outcome, not an error");

    assert_eq!(conflicted.apply_state.as_deref(), Some("conflict"));
    assert_eq!(
        artifacts(&conflicted)["apply"]["conflict_files"],
        serde_json::json!(["tracked.txt"])
    );
    assert_eq!(snapshot(&fixture.parent()), before);
    assert_eq!(
        git(&fixture.parent(), &["diff", "--cached", "--name-only"]),
        ""
    );
}

#[test]
fn apply_conflict_pushes_one_phone_alert_listing_the_files() {
    let _serial = serial();
    let fixture = Fixture::new("conflict-push");
    let files = ["one.txt", "two.txt", "three.txt", "four.txt"];
    for name in files {
        fs::write(fixture.parent().join(name), ORIGINAL).unwrap();
    }
    git(&fixture.parent(), &["add", "--all"]);
    git(&fixture.parent(), &["commit", "-q", "-m", "extra"]);
    let (child, base) = fixture.child_worktree("child");
    for name in files {
        fs::write(child.join(name), "child\n").unwrap();
        fs::write(fixture.parent().join(name), "parent\n").unwrap();
    }
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(
        directory.inner(),
        &fixture.run("run-conflict-push", &child, &base),
    );

    let recorder = crate::slices::push::record_pushes();
    let conflicted = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-conflict-push",
            false,
        ))
        .expect("a conflict is a recorded outcome, not an error");

    assert_eq!(conflicted.apply_state.as_deref(), Some("conflict"));
    let pushes = recorder.matching("run-conflict-push");
    assert_eq!(
        pushes.len(),
        1,
        "one push per recorded conflict: {pushes:?}"
    );
    assert_eq!(pushes[0].title, "Delegate apply conflict");
    let listed = pushes[0].body.split(", ").collect::<Vec<_>>();
    assert_eq!(
        listed.len(),
        3,
        "the push lists at most 3 files: {listed:?}"
    );
    for name in &listed {
        assert!(files.contains(name), "unexpected file in {listed:?}");
    }
}

#[test]
fn clean_apply_pushes_nothing() {
    let _serial = serial();
    let fixture = Fixture::new("clean-push");
    let (child, base) = fixture.child_worktree("child");
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(
        directory.inner(),
        &fixture.run("run-clean-push", &child, &base),
    );

    let recorder = crate::slices::push::record_pushes();
    let applied = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-clean-push",
            false,
        ))
        .expect("a clean diff applies");

    assert_eq!(applied.apply_state.as_deref(), Some("applied"));
    let pushes = recorder.matching("run-clean-push");
    assert!(pushes.is_empty(), "a clean apply stays silent: {pushes:?}");
}

#[test]
fn child_without_changes_records_applied_without_files() {
    let _serial = serial();
    let fixture = Fixture::new("empty");
    let (child, base) = fixture.child_worktree("child");
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(directory.inner(), &fixture.run("run-empty", &child, &base));

    let applied = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-empty",
            false,
        ))
        .expect("an empty diff applies cleanly");

    assert_eq!(applied.apply_state.as_deref(), Some("applied"));
    assert_eq!(artifacts(&applied)["apply"]["files"], serde_json::json!([]));
    assert_eq!(
        fs::read_to_string(fixture.parent().join("tracked.txt")).unwrap(),
        ORIGINAL
    );
    assert_eq!(
        git(&fixture.parent(), &["diff", "--cached", "--name-only"]),
        ""
    );
}

#[test]
fn runs_that_cannot_be_applied_are_rejected() {
    let _serial = serial();
    let fixture = Fixture::new("rejected");
    let (child, base) = fixture.child_worktree("child");
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    let directory = BlockingSessionDirectory::new(fixture.state());

    let mut shared = fixture.run("run-shared", &child, &base);
    shared.isolation = "shared".to_string();
    insert_for_test(directory.inner(), &shared);
    let mut running = fixture.run("run-running", &child, &base);
    running.state = DelegateRunState::Running;
    insert_for_test(directory.inner(), &running);
    let mut repeated = fixture.run("run-repeated", &child, &base);
    repeated.apply_state = Some("applied".to_string());
    insert_for_test(directory.inner(), &repeated);
    let mut unwindowed = fixture.run("run-unwindowed", &child, &base);
    unwindowed.worktree_path = None;
    insert_for_test(directory.inner(), &unwindowed);

    let runtime = directory.runtime_handle();
    let parent = fixture.parent_task();
    for (run_id, expected) in [
        ("run-shared", "needs a worktree run"),
        ("run-running", "needs a completed run"),
        ("run-repeated", "already recorded an apply outcome"),
        ("run-unwindowed", "has no worktree_path"),
        ("run-missing", "delegate run not found"),
    ] {
        let error = runtime
            .block_on(apply_checked(directory.inner(), &parent, run_id, false))
            .expect_err("apply should be rejected");
        assert!(error.contains(expected), "{run_id}: {error}");
    }

    assert_eq!(
        fs::read_to_string(fixture.parent().join("tracked.txt")).unwrap(),
        ORIGINAL
    );
}

#[test]
fn applies_for_one_parent_do_not_overlap() {
    let _serial = serial();
    let fixture = Fixture::new("serialized");
    let (first, base) = fixture.child_worktree("first");
    fs::write(first.join("tracked.txt"), "alpha\nFIRST\ngamma\n").unwrap();
    let (second, _) = fixture.child_worktree("second");
    fs::write(second.join("other.txt"), "other\n").unwrap();
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(directory.inner(), &fixture.run("run-first", &first, &base));
    insert_for_test(
        directory.inner(),
        &fixture.run("run-second", &second, &base),
    );

    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    set_apply_probe(Some(Arc::new({
        let inflight = Arc::clone(&inflight);
        let peak = Arc::clone(&peak);
        move || {
            let current = inflight.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(current, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(200));
            inflight.fetch_sub(1, Ordering::SeqCst);
        }
    })));

    let runtime = directory.runtime_handle();
    let parent = fixture.parent_task();
    let outcomes = runtime.block_on(async {
        let first_directory = Arc::clone(directory.inner());
        let second_directory = Arc::clone(directory.inner());
        let first_parent = parent.clone();
        let second_parent = parent.clone();
        let first_task = tokio::spawn(async move {
            apply_checked(&first_directory, &first_parent, "run-first", false).await
        });
        let second_task = tokio::spawn(async move {
            apply_checked(&second_directory, &second_parent, "run-second", false).await
        });
        (first_task.await.unwrap(), second_task.await.unwrap())
    });
    set_apply_probe(None);

    assert_eq!(peak.load(Ordering::SeqCst), 1, "applies overlapped");
    let states: Vec<String> = [&outcomes.0, &outcomes.1]
        .iter()
        .map(|outcome| {
            outcome
                .as_ref()
                .expect("both applies succeed")
                .apply_state
                .clone()
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(states, ["applied", "applied"]);
    assert_eq!(
        fs::read_to_string(fixture.parent().join("tracked.txt")).unwrap(),
        "alpha\nFIRST\ngamma\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.parent().join("other.txt")).unwrap(),
        "other\n"
    );
    assert_eq!(
        git(&fixture.parent(), &["diff", "--cached", "--name-only"]),
        ""
    );
}

#[test]
fn apply_uses_the_saved_result_after_the_child_worktree_is_gone() {
    let _serial = serial();
    let fixture = Fixture::new("saved-applied");
    let (child, base) = fixture.child_worktree("child");
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(child.join("new.txt"), "brand new\n").unwrap();
    save_result(&child, &base, "run-saved").unwrap();
    assert!(has_result(&fixture.parent(), "run-saved").unwrap());
    remove(&child).unwrap();
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(directory.inner(), &fixture.run("run-saved", &child, &base));
    let applied = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-saved",
            false,
        ))
        .expect("apply should succeed from the saved result");
    assert_eq!(applied.apply_state.as_deref(), Some("applied"));
    assert_eq!(
        artifacts(&applied)["apply"]["files"],
        serde_json::json!(["new.txt", "tracked.txt"])
    );
    assert_eq!(
        fs::read_to_string(fixture.parent().join("tracked.txt")).unwrap(),
        "alpha\nCHILD\ngamma\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.parent().join("new.txt")).unwrap(),
        "brand new\n"
    );
    assert!(!has_result(&fixture.parent(), "run-saved").unwrap());
}

#[test]
fn conflict_keeps_the_saved_result() {
    let _serial = serial();
    let fixture = Fixture::new("saved-conflict");
    let (child, base) = fixture.child_worktree("child");
    fs::write(child.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(
        fixture.parent().join("tracked.txt"),
        "alpha\nPARENT\ngamma\n",
    )
    .unwrap();
    save_result(&child, &base, "run-saved-conflict").unwrap();
    remove(&child).unwrap();
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(
        directory.inner(),
        &fixture.run("run-saved-conflict", &child, &base),
    );
    let conflicted = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-saved-conflict",
            false,
        ))
        .expect("a conflict is a recorded outcome, not an error");
    assert_eq!(conflicted.apply_state.as_deref(), Some("conflict"));
    assert_eq!(
        artifacts(&conflicted)["apply"]["conflict_files"],
        serde_json::json!(["tracked.txt"])
    );
    assert!(has_result(&fixture.parent(), "run-saved-conflict").unwrap());
    assert_eq!(
        fs::read_to_string(fixture.parent().join("tracked.txt")).unwrap(),
        "alpha\nPARENT\ngamma\n"
    );
}

fn scoped_run(
    fixture: &Fixture,
    run_id: &str,
    child: &Path,
    base: &str,
    scope: Vec<String>,
) -> DelegateRun {
    let mut run = fixture.run(run_id, child, base);
    run.routing_json =
        serde_json::json!({ "ajax": { "kind": "implement", "auto": false } }).to_string();
    run.scope_json = serde_json::to_string(&scope).expect("scope json");
    run
}

#[test]
fn scope_check_blocks_rename_from_outside_path() {
    let _serial = serial();
    let fixture = Fixture::new("rename-outside");
    fs::write(fixture.parent().join("outside.txt"), "outside\n").unwrap();
    fs::write(fixture.parent().join("scoped.txt"), "scoped\n").unwrap();
    git(&fixture.parent(), &["add", "--all"]);
    git(&fixture.parent(), &["commit", "-q", "-m", "layout"]);
    let (child, base) = fixture.child_worktree("child");
    git(&child, &["rm", "scoped.txt"]);
    git(&child, &["mv", "outside.txt", "scoped.txt"]);
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(
        directory.inner(),
        &scoped_run(
            &fixture,
            "run-rename",
            &child,
            &base,
            vec!["scoped.txt".to_string()],
        ),
    );
    let error = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-rename",
            false,
        ))
        .unwrap_err();
    assert!(error.contains("outside scope"));
    assert!(error.contains("outside.txt"));
}

#[test]
fn scope_check_lists_non_ascii_changed_paths() {
    let _serial = serial();
    let fixture = Fixture::new("unicode-outside");
    let (child, base) = fixture.child_worktree("child");
    fs::write(child.join("café.txt"), "unicode\n").unwrap();
    let directory = BlockingSessionDirectory::new(fixture.state());
    insert_for_test(
        directory.inner(),
        &scoped_run(
            &fixture,
            "run-unicode",
            &child,
            &base,
            vec!["tracked.txt".to_string()],
        ),
    );
    let error = directory
        .runtime_handle()
        .block_on(apply_checked(
            directory.inner(),
            &fixture.parent_task(),
            "run-unicode",
            false,
        ))
        .unwrap_err();
    assert!(error.contains("outside scope"));
    assert!(error.contains("café.txt"));
}

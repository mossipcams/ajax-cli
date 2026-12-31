use super::{
    apply, changed_files, create, diff, diff_result, revert, save_shared_result,
    seeded_base_commit, shared_changed_files, shared_diff, ApplyOutcome,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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
            "ajax-child-worktree-seed-{name}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let fixture = Self { root };
        let repo = fixture.repo();
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "seed@example.invalid"]);
        git(&repo, &["config", "user.name", "seed worktree"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        fs::write(repo.join("tracked.txt"), "alpha\nbeta\ngamma\n").unwrap();
        fs::write(repo.join("keep.txt"), "keep\n").unwrap();
        git(&repo, &["add", "--all"]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        fixture
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn child(&self) -> PathBuf {
        self.root.join("child")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn plain_git(dir: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.email=seed@example.invalid",
            "-c",
            "user.name=seed worktree",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command.output().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = plain_git(dir, args);
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn seeded_base_includes_untracked_and_skips_secrets_and_large_files() {
    let fixture = Fixture::new("seeded");
    let repo = fixture.repo();
    fs::write(repo.join(".gitignore"), "ignored.log\n").unwrap();
    fs::write(repo.join("untracked.txt"), "untracked\n").unwrap();
    fs::write(repo.join("ignored.log"), "ignored\n").unwrap();
    fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
    fs::write(repo.join("large.bin"), vec![b'x'; 6 * 1024 * 1024 + 1]).unwrap();
    let before = git(&repo, &["status", "--porcelain"]);

    let seeded = seeded_base_commit(&repo).unwrap();

    assert!(seeded.skipped.contains(&".env".to_string()));
    assert!(seeded.skipped.contains(&"large.bin".to_string()));
    assert_eq!(
        git(
            &repo,
            &["show", &format!("{}:untracked.txt", seeded.commit)]
        ),
        "untracked\n"
    );
    assert!(!git(&repo, &["status", "--porcelain"]).is_empty());
    assert_eq!(git(&repo, &["status", "--porcelain"]), before);
}

#[test]
fn seeded_base_child_edit_applies_and_parent_file_stays_untracked() {
    let fixture = Fixture::new("seeded-apply");
    let repo = fixture.repo();
    fs::write(repo.join("seeded.txt"), "seeded one\n").unwrap();
    let seeded = seeded_base_commit(&repo).unwrap();
    create(&repo, &fixture.child(), "ajax/seeded", &seeded.commit).unwrap();
    fs::write(fixture.child().join("seeded.txt"), "seeded two\n").unwrap();
    let patch = diff(&fixture.child(), &seeded.commit).unwrap();

    let outcome = apply(&repo, &patch).unwrap();

    assert!(matches!(outcome, ApplyOutcome::Applied { .. }));
    assert_eq!(
        fs::read_to_string(repo.join("seeded.txt")).unwrap(),
        "seeded two\n"
    );
    assert_eq!(git(&repo, &["status", "--porcelain"]), "?? seeded.txt\n");
    assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn apply_creating_existing_untracked_file_with_other_content_conflicts() {
    let fixture = Fixture::new("seeded-create-conflict");
    let repo = fixture.repo();
    let head = git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    create(&repo, &fixture.child(), "ajax/create", &head).unwrap();
    fs::write(fixture.child().join("created.txt"), "child\n").unwrap();
    let patch = diff(&fixture.child(), &head).unwrap();
    fs::write(repo.join("created.txt"), "parent\n").unwrap();

    let outcome = apply(&repo, &patch).unwrap();

    assert!(matches!(outcome, ApplyOutcome::Conflict { .. }));
    assert_eq!(
        fs::read_to_string(repo.join("created.txt")).unwrap(),
        "parent\n"
    );
    assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn changed_files_lists_modified_new_and_deleted() {
    let fixture = Fixture::new("changed-files");
    let repo = fixture.repo();
    let head = git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    create(&repo, &fixture.child(), "ajax/changed", &head).unwrap();
    fs::write(fixture.child().join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(fixture.child().join("new.txt"), "brand new\n").unwrap();
    fs::remove_file(fixture.child().join("keep.txt")).unwrap();

    let mut files = changed_files(&fixture.child(), &head).unwrap();
    files.sort();
    assert_eq!(files, vec!["keep.txt", "new.txt", "tracked.txt"]);
}

#[test]
fn revert_restores_and_refuses_after_later_edit() {
    let fixture = Fixture::new("revert");
    let repo = fixture.repo();
    let head = git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    create(&repo, &fixture.child(), "ajax/revert", &head).unwrap();
    fs::write(fixture.child().join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    let patch = diff(&fixture.child(), &head).unwrap();
    assert!(matches!(
        apply(&repo, &patch).unwrap(),
        ApplyOutcome::Applied { .. }
    ));
    assert!(revert(&repo, &patch).unwrap());
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "alpha\nbeta\ngamma\n"
    );
    assert!(matches!(
        apply(&repo, &patch).unwrap(),
        ApplyOutcome::Applied { .. }
    ));
    fs::write(repo.join("tracked.txt"), "alpha\nDIFFERENT\ngamma\n").unwrap();
    assert!(!revert(&repo, &patch).unwrap());
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "alpha\nDIFFERENT\ngamma\n"
    );
    assert!(revert(&repo, &[]).unwrap());
}

#[test]
fn shared_diff_leaves_out_likely_secrets() {
    let fixture = Fixture::new("shared-diff");
    let repo = fixture.repo();
    fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
    fs::write(repo.join("normal.txt"), "visible\n").unwrap();
    let head = git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    let skipped = vec![".env".to_string()];
    let bytes = shared_diff(&repo, &head, &skipped).unwrap();
    let patch = String::from_utf8_lossy(&bytes);
    assert!(!patch.contains(".env"));
    assert!(patch.contains("normal.txt"));
}

#[test]
fn shared_result_excludes_base_skipped_files_and_revert_preserves_them() {
    let fixture = Fixture::new("shared-skipped");
    let repo = fixture.repo();
    fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
    let large = vec![b'x'; 6 * 1024 * 1024 + 1];
    fs::write(repo.join("large.bin"), &large).unwrap();
    let seeded = seeded_base_commit(&repo).unwrap();
    assert!(seeded.skipped.contains(&".env".to_string()));
    assert!(seeded.skipped.contains(&"large.bin".to_string()));
    fs::write(repo.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(repo.join("new.txt"), "brand new\n").unwrap();
    let mut files = shared_changed_files(&repo, &seeded.commit, &seeded.skipped).unwrap();
    files.sort();
    assert_eq!(files, vec!["new.txt", "tracked.txt"]);
    save_shared_result(&repo, &seeded.commit, &seeded.skipped, "shared-run-1").unwrap();
    let patch = diff_result(&repo, &seeded.commit, "shared-run-1").unwrap();
    assert!(revert(&repo, &patch).unwrap());
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "alpha\nbeta\ngamma\n"
    );
    assert!(!repo.join("new.txt").exists());
    assert_eq!(fs::read(repo.join(".env")).unwrap(), b"SECRET=1\n");
    assert_eq!(fs::read(repo.join("large.bin")).unwrap(), large);
}

#[test]
fn seeded_base_skips_extended_secret_names_and_allows_source_files() {
    let fixture = Fixture::new("secret-names");
    let repo = fixture.repo();
    fs::write(repo.join("production.env"), "SECRET=1\n").unwrap();
    fs::write(repo.join("vars.tfvars"), "key=1\n").unwrap();
    fs::write(repo.join("token.json"), "{}\n").unwrap();
    fs::write(repo.join("secrets.json"), "{}\n").unwrap();
    fs::write(repo.join("secrets.yaml"), "k: v\n").unwrap();
    fs::write(repo.join("secrets.yml"), "k: v\n").unwrap();
    fs::write(repo.join("secrets.toml"), "k = \"v\"\n").unwrap();
    fs::write(
        repo.join("service-account-key.json"),
        "{\"type\":\"service_account\"}\n",
    )
    .unwrap();
    fs::write(repo.join(".env.example"), "EXAMPLE=1\n").unwrap();
    fs::write(repo.join(".env.sample"), "SAMPLE=1\n").unwrap();
    fs::write(repo.join(".env.template"), "TEMPLATE=1\n").unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/secrets.rs"), "pub fn secrets() {}\n").unwrap();
    fs::write(repo.join("src/token.rs"), "pub fn token() {}\n").unwrap();
    fs::write(repo.join("plain.txt"), "visible\n").unwrap();

    let seeded = seeded_base_commit(&repo).unwrap();

    for skipped in [
        "production.env",
        "vars.tfvars",
        "token.json",
        "secrets.json",
        "secrets.yaml",
        "secrets.yml",
        "secrets.toml",
        "service-account-key.json",
    ] {
        assert!(
            seeded.skipped.contains(&skipped.to_string()),
            "expected {skipped} to be skipped"
        );
    }
    for allowed in [".env.example", ".env.sample", ".env.template", "plain.txt"] {
        assert!(
            !seeded.skipped.contains(&allowed.to_string()),
            "expected {allowed} to be seeded"
        );
    }
    assert_eq!(
        git(
            &repo,
            &["show", &format!("{}:src/secrets.rs", seeded.commit)]
        ),
        "pub fn secrets() {}\n"
    );
    assert_eq!(
        git(&repo, &["show", &format!("{}:src/token.rs", seeded.commit)]),
        "pub fn token() {}\n"
    );
}

#[test]
fn shared_result_still_skips_a_file_that_shrinks_after_base() {
    let fixture = Fixture::new("shared-shrunk");
    let repo = fixture.repo();
    fs::write(repo.join("large.bin"), vec![b'x'; 6 * 1024 * 1024 + 1]).unwrap();
    let seeded = seeded_base_commit(&repo).unwrap();
    assert!(seeded.skipped.contains(&"large.bin".to_string()));
    fs::write(repo.join("large.bin"), b"1234567890").unwrap();
    fs::write(repo.join("tracked.txt"), "alpha\nCHILD\ngamma\n").unwrap();
    fs::write(repo.join("new.txt"), "brand new\n").unwrap();
    let mut files = shared_changed_files(&repo, &seeded.commit, &seeded.skipped).unwrap();
    files.sort();
    assert_eq!(files, vec!["new.txt", "tracked.txt"]);
    save_shared_result(&repo, &seeded.commit, &seeded.skipped, "shared-run-2").unwrap();
    let patch = diff_result(&repo, &seeded.commit, "shared-run-2").unwrap();
    assert!(revert(&repo, &patch).unwrap());
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "alpha\nbeta\ngamma\n"
    );
    assert!(!repo.join("new.txt").exists());
    assert_eq!(fs::read(repo.join("large.bin")).unwrap(), b"1234567890");
}

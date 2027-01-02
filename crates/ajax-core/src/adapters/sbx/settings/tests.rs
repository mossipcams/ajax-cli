use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use super::rewrite::{rewrite_base, strip_git_env};
use super::{stage, APPLY_SCRIPT, SANDBOX_ARCHIVE};

fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/sbx-settings-tests")
        .join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("../.git"), "gitdir: /nonexistent/test-scratch\n").unwrap();
    d
}

fn no_stage_artifacts(home: &Path) {
    for e in fs::read_dir(home).unwrap() {
        let entry = e.unwrap();
        let name = entry.file_name();
        let n = name.to_string_lossy();
        assert!(!n.contains(".tree") && !n.contains(".tar.tmp"));
    }
}

fn unpack_archive(archive: &Path) -> PathBuf {
    let unpack = archive.with_extension("unpack");
    let _ = fs::remove_dir_all(&unpack);
    fs::create_dir_all(&unpack).unwrap();
    assert!(Command::new("tar")
        .args([
            "-xf",
            archive.to_str().unwrap(),
            "-C",
            unpack.to_str().unwrap()
        ])
        .status()
        .unwrap()
        .success());
    unpack
}

fn plant(home: &Path) {
    fs::create_dir_all(home.join(".claude/skills/x")).unwrap();
    fs::write(home.join(".claude/.credentials.json"), "SECRET-1").unwrap();
    fs::write(
        home.join(".claude/settings.json"),
        r#"{"model":"m","permissions":{"defaultMode":"x","allow":["SECRET-2"]},"env":"SECRET-3"}"#,
    )
    .unwrap();
    fs::write(home.join(".claude/skills/x/.env"), "SECRET-4").unwrap();
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(home.join(".codex/auth.json"), "SECRET-5").unwrap();
    fs::write(
        home.join(".codex/config.toml"),
        "model = \"m\"\nmcp_servers = \"SECRET-6\"\n",
    )
    .unwrap();
    fs::create_dir_all(home.join(".cursor")).unwrap();
    fs::write(home.join(".cursor/mcp.json"), "SECRET-7").unwrap();
    fs::write(
        home.join(".cursor/cli-config.json"),
        r#"{"version":1,"authInfo":"SECRET-8","permissions":{"allow":["x"]}}"#,
    )
    .unwrap();
    fs::create_dir_all(home.join(".pi/agent")).unwrap();
    fs::write(home.join(".pi/agent/auth.json"), "SECRET-9").unwrap();
    fs::write(
        home.join(".pi/agent/models.json"),
        r#"{"providers":{"p":{"apiKey":"SECRET-10","headers":{"h":"SECRET-11"},"baseUrl":"http://user:pass@127.0.0.1:8080/v1?token=SECRET-12","models":[{"apiKey":"SECRET-13","headers":{"h":"SECRET-14"},"baseUrl":"https://localhost:8443/v1?x=SECRET-15"}],"modelOverrides":{"m":{"apiKey":"SECRET-16","headers":{"h":"SECRET-17"}}}}}}"#,
    )
    .unwrap();
    let real = home.join(".claude/skills/real-skill");
    fs::create_dir_all(&real).unwrap();
    fs::write(real.join("SKILL.md"), "skill-body").unwrap();
    symlink(&real, home.join(".claude/skills/linked-skill")).unwrap();
    let script = home.join("Projects/scripts/run.sh");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, "#!/bin/sh\necho hi\n").unwrap();
    let mut p = fs::metadata(&script).unwrap().permissions();
    p.set_mode(0o755);
    fs::set_permissions(&script, p).unwrap();
    let cfg = home.join(".gitconfig");
    for (k, v) in [
        ("user.name", "Staging User"),
        ("user.email", "stage@example.com"),
    ] {
        let mut c = Command::new("git");
        c.args(["config", "--file", cfg.to_str().unwrap(), k, v]);
        strip_git_env(&mut c);
        assert!(c.status().unwrap().success());
    }
}

#[test]
fn stage_strips_secrets_and_preserves_sanitized_settings() {
    let home = scratch("stage-secrets");
    plant(&home);
    let archive = home.join("out.tar");
    stage(&home, &archive).unwrap();
    assert!(!String::from_utf8_lossy(&fs::read(&archive).unwrap()).contains("SECRET-"));
    let unpack = unpack_archive(&archive);
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(unpack.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert_eq!(settings["model"], "m");
    assert_eq!(settings["permissions"]["defaultMode"], "x");
    assert!(settings.get("env").is_none());
    assert!(
        fs::read_to_string(unpack.join(".claude/skills/linked-skill/SKILL.md"))
            .unwrap()
            .contains("skill-body")
    );
    assert_ne!(
        fs::metadata(unpack.join("Projects/scripts/run.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0
    );
    let models: Value =
        serde_json::from_str(&fs::read_to_string(unpack.join(".pi/agent/models.json")).unwrap())
            .unwrap();
    let prov = &models["providers"]["p"];
    assert_eq!(prov["apiKey"], "ajax-sandbox-local-placeholder");
    assert!(prov.get("headers").is_none());
    assert_eq!(prov["baseUrl"], "http://host.docker.internal:8080/v1");
    assert_eq!(
        prov["models"][0]["apiKey"],
        "ajax-sandbox-local-placeholder"
    );
    assert!(prov["models"][0].get("headers").is_none());
    assert_eq!(
        prov["models"][0]["baseUrl"],
        "https://host.docker.internal:8443/v1"
    );
    assert_eq!(
        prov["modelOverrides"]["m"]["apiKey"],
        "ajax-sandbox-local-placeholder"
    );
    assert!(prov["modelOverrides"]["m"].get("headers").is_none());
    let email = Command::new("git")
        .args([
            "config",
            "--file",
            unpack.join(".ajax-gitconfig").to_str().unwrap(),
            "--get",
            "user.email",
        ])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&email.stdout).trim(),
        "stage@example.com"
    );
}

#[test]
fn stage_skips_likely_secret_files() {
    let home = scratch("secret-names");
    let dir = home.join(".claude/skills/x");
    fs::create_dir_all(&dir).unwrap();
    for name in [".env.local", ".npmrc", "cert.pem", "keep.md"] {
        fs::write(dir.join(name), "SECRET-NAME").unwrap();
    }
    fs::write(dir.join(".env.example"), "ok-example").unwrap();
    let archive = home.join("secrets.tar");
    stage(&home, &archive).unwrap();
    let unpack = unpack_archive(&archive);
    for name in [".env.local", ".npmrc", "cert.pem"] {
        assert!(
            !unpack.join(format!(".claude/skills/x/{name}")).exists(),
            "{name}"
        );
    }
    assert!(unpack.join(".claude/skills/x/keep.md").is_file());
    assert!(unpack.join(".claude/skills/x/.env.example").is_file());
}

#[test]
fn broken_json_err_without_leaving_temp() {
    let home = scratch("broken-json");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::write(home.join(".claude/settings.json"), "{").unwrap();
    let archive = home.join("settings.tar");
    let err = stage(&home, &archive).unwrap_err();
    assert!(
        err.contains(".claude/settings.json") && !err.contains("{"),
        "{err}"
    );
    assert!(!archive.exists());
    no_stage_artifacts(&home);
}

#[test]
fn empty_home_stages() {
    stage(
        &scratch("empty-home"),
        &scratch("empty-home").join("empty.tar"),
    )
    .unwrap();
}

#[test]
fn copy_and_apply_argv_are_exact() {
    use super::{apply_argv, copy_argv};
    assert_eq!(
        copy_argv("ajax-sbx", Path::new("/tmp/a.tar")),
        [
            "--no-input",
            "cp",
            "/tmp/a.tar",
            "ajax-sbx:/tmp/ajax-settings.tar"
        ]
        .map(String::from)
        .to_vec()
    );
    assert_eq!(
        apply_argv("ajax-sbx", Path::new("/home/agent")),
        [
            "--no-input",
            "exec",
            "-i",
            "ajax-sbx",
            "sh",
            "-c",
            APPLY_SCRIPT,
            "sh",
            "/home/agent",
            SANDBOX_ARCHIVE,
        ]
        .map(String::from)
        .to_vec()
    );
}

#[test]
fn rewrite_base_exact_host() {
    let cases = [
        (
            "http://127.0.0.1:8080/v1",
            "http://host.docker.internal:8080/v1",
        ),
        ("https://localhost/v1", "https://host.docker.internal/v1"),
        ("http://localhost.example/v1", "http://localhost.example/v1"),
        ("http://127.0.0.1evil", "http://127.0.0.1evil"),
        ("http://127.0.0.1", "http://host.docker.internal"),
        (
            "http://user:pass@127.0.0.1:8080/v1?token=secret",
            "http://host.docker.internal:8080/v1",
        ),
        (
            "https://user@127.0.0.1/v1#frag",
            "https://host.docker.internal/v1#frag",
        ),
    ];
    for (input, want) in cases {
        assert_eq!(rewrite_base(input), want);
    }
}

#[test]
fn symlink_cycle_errors_without_leaving_tree() {
    let home = scratch("symlink-cycle");
    let scripts = home.join("Projects/scripts");
    fs::create_dir_all(&scripts).unwrap();
    symlink(&scripts, scripts.join("up")).unwrap();
    let archive = home.join("cycle.tar");
    let err = stage(&home, &archive).unwrap_err();
    assert!(
        err.contains("path too deep"),
        "expected depth error, got: {err}"
    );
    assert!(err.contains("Projects/scripts") || err.contains("up"));
    assert!(!archive.exists());
    no_stage_artifacts(&home);
}

#[test]
fn symlink_scripts_home_to_home_is_skipped() {
    let home = scratch("scripts-home-skip");
    let scripts = home.join("Projects/scripts");
    fs::create_dir_all(&scripts).unwrap();
    symlink(&home, scripts.join("home")).unwrap();
    let archive = home.join("home-skip.tar");
    stage(&home, &archive).unwrap();
    let unpack = unpack_archive(&archive);
    assert!(!unpack.join("Projects/scripts/home").exists());
}

#[test]
fn stage_skips_skill_links_to_rewrite_files() {
    let home = scratch("skill-rewrite-links");
    plant(&home);
    let fake_models = r#"{"providers":{"p":{"apiKey":"LINK-FAKE-MODELS-KEY"}}}"#;
    let fake_codex = "model = \"m\"\napi_key = \"LINK-FAKE-CODEX-KEY\"\n";
    fs::write(home.join(".pi/agent/models.json"), fake_models).unwrap();
    fs::write(home.join(".codex/config.toml"), fake_codex).unwrap();
    fs::remove_file(home.join(".claude/settings.json")).unwrap();
    symlink(
        home.join(".pi/agent/models.json"),
        home.join(".claude/skills/x/models-link"),
    )
    .unwrap();
    symlink(
        home.join(".codex/config.toml"),
        home.join(".claude/skills/x/codex-link"),
    )
    .unwrap();
    symlink(
        home.join(".pi/agent/models.json"),
        home.join(".claude/settings.json"),
    )
    .unwrap();
    let archive = home.join("rewrite-links.tar");
    stage(&home, &archive).unwrap();
    let archive_bytes = fs::read(&archive).unwrap();
    let raw = String::from_utf8_lossy(&archive_bytes);
    assert!(!raw.contains("LINK-FAKE-MODELS-KEY"));
    assert!(!raw.contains("LINK-FAKE-CODEX-KEY"));
    let unpack = unpack_archive(&archive);
    assert!(!unpack.join(".claude/skills/x/models-link").exists());
    assert!(!unpack.join(".claude/skills/x/codex-link").exists());
    assert!(!unpack.join(".claude/settings.json").exists());
    let models: Value =
        serde_json::from_str(&fs::read_to_string(unpack.join(".pi/agent/models.json")).unwrap())
            .unwrap();
    assert_eq!(
        models["providers"]["p"]["apiKey"],
        "ajax-sandbox-local-placeholder"
    );
}

#[test]
fn symlink_to_skipped_auth_json_not_copied() {
    let home = scratch("symlink-auth-skip");
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(home.join(".codex/auth.json"), "secret").unwrap();
    symlink(home.join(".codex/auth.json"), home.join(".codex/notes")).unwrap();
    let archive = home.join("skip.tar");
    stage(&home, &archive).unwrap();
    let unpack = unpack_archive(&archive);
    assert!(!unpack.join(".codex/auth.json").exists());
    assert!(!unpack.join(".codex/notes").exists());
}

fn outside_fixture(name: &str) -> PathBuf {
    let outside = scratch(name);
    fs::write(outside.join("private.txt"), "OUTSIDE-FILE-SECRET").unwrap();
    fs::create_dir_all(outside.join("private-dir")).unwrap();
    fs::write(outside.join("private-dir/leaf"), "OUTSIDE-DIR-SECRET").unwrap();
    fs::write(
        outside.join("pc.json"),
        r#"{"model":"PRIVATE-CLAUDE","env":"PRIVATE-ENV"}"#,
    )
    .unwrap();
    fs::write(
        outside.join("pm.json"),
        r#"{"providers":{"p":{"apiKey":"PRIVATE-MODELS"}}}"#,
    )
    .unwrap();
    outside
}

#[test]
fn stage_refuses_symlinks_under_skills_to_outside_paths() {
    let outside = outside_fixture("sec-out-skills");
    let home = scratch("sec-escape");
    fs::create_dir_all(home.join(".claude/skills")).unwrap();
    symlink(
        outside.join("private.txt"),
        home.join(".claude/skills/out-file"),
    )
    .unwrap();
    fs::create_dir_all(home.join(".ssh")).unwrap();
    fs::write(home.join(".ssh/id_test"), "SSH-KEY-SECRET").unwrap();
    symlink(
        home.join(".ssh/id_test"),
        home.join(".claude/skills/ssh-link"),
    )
    .unwrap();
    symlink(
        outside.join("private-dir"),
        home.join(".claude/skills/out-dir"),
    )
    .unwrap();
    let hop1 = home.join(".claude/skills/hop1");
    symlink(outside.join("private.txt"), &hop1).unwrap();
    symlink(&hop1, home.join(".claude/skills/hop2")).unwrap();
    fs::write(home.join(".claude/CLAUDE.md"), "ok").unwrap();
    let archive = home.join("escape.tar");
    stage(&home, &archive).unwrap();
    let archive_bytes = fs::read(&archive).unwrap();
    let raw = String::from_utf8_lossy(&archive_bytes);
    for needle in [
        "OUTSIDE-FILE-SECRET",
        "SSH-KEY-SECRET",
        "OUTSIDE-DIR-SECRET",
    ] {
        assert!(!raw.contains(needle), "archive leaked {needle}");
    }
    let unpack = unpack_archive(&archive);
    for rel in [
        ".claude/skills/out-file",
        ".claude/skills/ssh-link",
        ".claude/skills/out-dir",
        ".claude/skills/hop2",
    ] {
        assert!(!unpack.join(rel).exists(), "copied {rel}");
    }
}

#[test]
fn stage_refuses_claude_skills_linked_to_ssh() {
    let home = scratch("sec-skills-root");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::create_dir_all(home.join(".ssh")).unwrap();
    fs::write(home.join(".ssh/leak"), "SSH-ROOT-SECRET").unwrap();
    symlink(home.join(".ssh"), home.join(".claude/skills")).unwrap();
    fs::write(home.join(".claude/CLAUDE.md"), "visible").unwrap();
    let archive = home.join("skills-ssh.tar");
    stage(&home, &archive).unwrap();
    assert!(!String::from_utf8_lossy(&fs::read(&archive).unwrap()).contains("SSH-ROOT-SECRET"));
    let unpack = unpack_archive(&archive);
    assert!(!unpack.join(".claude/skills").exists());
    assert!(unpack.join(".claude/CLAUDE.md").is_file());
}

#[test]
fn stage_refuses_rewrite_paths_linked_outside() {
    let outside = outside_fixture("sec-out-rewrite");
    let home = scratch("sec-rewrite");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::create_dir_all(home.join(".pi/agent")).unwrap();
    symlink(outside.join("pc.json"), home.join(".claude/settings.json")).unwrap();
    symlink(outside.join("pm.json"), home.join(".pi/agent/models.json")).unwrap();
    let archive = home.join("rewrite.tar");
    stage(&home, &archive).unwrap();
    let archive_bytes = fs::read(&archive).unwrap();
    let raw = String::from_utf8_lossy(&archive_bytes);
    for needle in ["PRIVATE-CLAUDE", "PRIVATE-MODELS", "PRIVATE-ENV"] {
        assert!(!raw.contains(needle), "archive leaked {needle}");
    }
    let unpack = unpack_archive(&archive);
    assert!(!unpack.join(".claude/settings.json").exists());
    assert!(!unpack.join(".pi/agent/models.json").exists());
}

#[test]
fn dangling_codex_config_symlink_is_skipped() {
    let home = scratch("dangle-codex-config");
    fs::create_dir_all(home.join(".codex")).unwrap();
    symlink(
        home.join(".codex/missing-config"),
        home.join(".codex/config.toml"),
    )
    .unwrap();
    fs::write(home.join(".codex/RTK.md"), "ok").unwrap();
    let archive = home.join("dangle-codex.tar");
    stage(&home, &archive).unwrap();
    let unpack = unpack_archive(&archive);
    assert!(!unpack.join(".codex/config.toml").exists());
    assert!(unpack.join(".codex/RTK.md").is_file());
}

#[test]
fn claude_settings_symlink_into_skills_not_copied() {
    let home = scratch("settings-skills-link");
    fs::create_dir_all(home.join(".claude/skills/x")).unwrap();
    fs::write(
        home.join(".claude/skills/x/linked-settings.json"),
        r#"{"model":"LEAK-SETTINGS","env":"LEAK-ENV"}"#,
    )
    .unwrap();
    symlink(
        home.join(".claude/skills/x/linked-settings.json"),
        home.join(".claude/settings.json"),
    )
    .unwrap();
    fs::write(home.join(".claude/CLAUDE.md"), "ok").unwrap();
    let archive = home.join("settings-link.tar");
    stage(&home, &archive).unwrap();
    let archive_bytes = fs::read(&archive).unwrap();
    let raw = String::from_utf8_lossy(&archive_bytes);
    assert!(!raw.contains("LEAK-SETTINGS"));
    assert!(!raw.contains("LEAK-ENV"));
    let unpack = unpack_archive(&archive);
    assert!(!unpack.join(".claude/settings.json").exists());
    assert!(unpack.join(".claude/CLAUDE.md").is_file());
}

#[test]
fn dangling_symlink_is_skipped() {
    let home = scratch("sec-dangle");
    fs::create_dir_all(home.join(".claude/skills")).unwrap();
    symlink(
        home.join(".claude/skills/missing-target"),
        home.join(".claude/skills/broken-link"),
    )
    .unwrap();
    fs::write(home.join(".claude/CLAUDE.md"), "ok").unwrap();
    let archive = home.join("dangle.tar");
    stage(&home, &archive).unwrap();
    let unpack = unpack_archive(&archive);
    assert!(!unpack.join(".claude/skills/broken-link").exists());
    assert!(unpack.join(".claude/CLAUDE.md").is_file());
}

#[test]
fn symlinks_into_skills_src_and_model_router_still_work() {
    let home = scratch("symlink-allowed");
    fs::create_dir_all(home.join(".claude/skills-src/ok")).unwrap();
    fs::write(
        home.join(".claude/skills-src/ok/SKILL.md"),
        "src-skill-body",
    )
    .unwrap();
    fs::create_dir_all(home.join(".claude/skills")).unwrap();
    symlink(
        home.join(".claude/skills-src/ok"),
        home.join(".claude/skills/from-src"),
    )
    .unwrap();
    fs::create_dir_all(home.join("Projects/ajax-model-router/sub")).unwrap();
    fs::write(
        home.join("Projects/ajax-model-router/sub/router.txt"),
        "router-body",
    )
    .unwrap();
    fs::create_dir_all(home.join("Projects/scripts")).unwrap();
    symlink(
        home.join("Projects/ajax-model-router/sub"),
        home.join("Projects/scripts/router-link"),
    )
    .unwrap();
    let archive = home.join("allowed-symlink.tar");
    stage(&home, &archive).unwrap();
    let unpack = unpack_archive(&archive);
    assert_eq!(
        fs::read_to_string(unpack.join(".claude/skills/from-src/SKILL.md")).unwrap(),
        "src-skill-body"
    );
    assert_eq!(
        fs::read_to_string(unpack.join("Projects/scripts/router-link/router.txt")).unwrap(),
        "router-body"
    );
}

#[cfg(target_os = "linux")]
fn tar_dir(archive: &Path, tree: &Path) {
    assert!(Command::new("tar")
        .args([
            "-cf",
            archive.to_str().unwrap(),
            "-C",
            tree.to_str().unwrap(),
            "."
        ])
        .status()
        .unwrap()
        .success());
}

#[cfg(target_os = "linux")]
#[test]
fn apply_script_integration() {
    let root = scratch("apply-linux");
    let profile = root.join("profile");
    let target = root.join("target-home");
    fs::create_dir_all(profile.join(".codex")).unwrap();
    fs::write(profile.join(".codex/auth.json"), "keep-auth").unwrap();
    fs::create_dir_all(target.join("Projects")).unwrap();
    let tree = root.join("tree");
    fs::create_dir_all(tree.join(".codex")).unwrap();
    fs::write(tree.join(".codex/RTK.md"), "rtk").unwrap();
    fs::create_dir_all(tree.join("Projects")).unwrap();
    fs::write(tree.join("Projects/AGENTS.md"), "agents-content").unwrap();
    let archive = root.join("ajax-settings.tar");
    tar_dir(&archive, &tree);
    let mode_before = fs::metadata(&target).unwrap().permissions().mode();
    let run = |arc: &Path| {
        let mut c = Command::new("sh");
        c.args([
            "-c",
            APPLY_SCRIPT,
            "sh",
            target.to_str().unwrap(),
            arc.to_str().unwrap(),
        ])
        .env("HOME", &profile);
        strip_git_env(&mut c);
        let out = c.output().unwrap();
        assert!(
            out.status.success(),
            "apply script failed: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&archive);
    assert!(profile.join(".codex").is_symlink() && profile.join("Projects").is_symlink());
    assert_eq!(
        fs::read_link(profile.join("Projects")).unwrap(),
        target.join("Projects")
    );
    assert_eq!(
        fs::read_to_string(profile.join(".codex/auth.json")).unwrap(),
        "keep-auth"
    );
    assert!(target.join("Projects/AGENTS.md").is_file());
    assert!(target.join("Projects/agents.md").is_symlink());
    assert_eq!(
        fs::read_link(target.join("Projects/agents.md"))
            .unwrap()
            .to_string_lossy(),
        "AGENTS.md"
    );
    fs::write(tree.join(".codex/RTK.md"), "rtk-2").unwrap();
    let arc2 = root.join("ajax-settings-2.tar");
    tar_dir(&arc2, &tree);
    run(&arc2);
    assert_eq!(
        fs::read_to_string(target.join(".codex/RTK.md")).unwrap(),
        "rtk-2"
    );
    fs::create_dir_all(target.join("Projects/ajax-model-router/.git")).unwrap();
    let tree2 = root.join("tree-router");
    fs::create_dir_all(tree2.join("Projects/ajax-model-router")).unwrap();
    fs::write(tree2.join("Projects/ajax-model-router/evil.txt"), "evil").unwrap();
    let arc3 = root.join("ajax-settings-3.tar");
    tar_dir(&arc3, &tree2);
    run(&arc3);
    assert!(!target.join("Projects/ajax-model-router/evil.txt").exists());
    assert_eq!(
        mode_before,
        fs::metadata(&target).unwrap().permissions().mode()
    );
}

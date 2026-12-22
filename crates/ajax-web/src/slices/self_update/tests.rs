use super::*;

#[test]
fn version_output_round_trips_dev_release_and_local_builds() {
    assert_eq!(
        parse_version_output("ajax-cli 0.61.0 (dev 0123456789abcdef)\n"),
        Some(InstalledBuild {
            version: "0.61.0".to_string(),
            channel: "dev".to_string(),
            commit: Some("0123456789abcdef".to_string()),
        })
    );
    assert_eq!(
        parse_version_output("ajax-cli 0.62.0 (release abc)"),
        Some(InstalledBuild {
            version: "0.62.0".to_string(),
            channel: "release".to_string(),
            commit: Some("abc".to_string()),
        })
    );
    assert_eq!(
        parse_version_output("ajax-cli 0.61.0 (local)"),
        Some(InstalledBuild {
            version: "0.61.0".to_string(),
            channel: "local".to_string(),
            commit: None,
        })
    );
    assert_eq!(parse_version_output("ajax-cli 0.61.0"), None);
    let label = format!("ajax-cli {}", build_label("1.2.3"));
    assert_eq!(
        parse_version_output(&label).map(|b| b.version),
        Some("1.2.3".to_string())
    );
}

#[test]
fn only_strictly_newer_numeric_versions_count() {
    assert!(is_newer("0.62.0", "0.61.0"));
    assert!(is_newer("1.0.0", "0.99.9"));
    assert!(is_newer("0.61.10", "0.61.9"));
    assert!(!is_newer("0.61.0", "0.61.0"));
    assert!(!is_newer("0.60.0", "0.61.0"));
    assert!(!is_newer("0.62.0-rc.1", "0.61.0"));
    assert!(!is_newer("dev", "0.61.0"));
}

fn release(tag: &str, prerelease: bool, assets: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "tag_name": tag,
        "prerelease": prerelease,
        "draft": false,
        "assets": assets.iter().map(|name| serde_json::json!({ "name": name })).collect::<Vec<_>>(),
    })
}

#[test]
fn latest_release_requires_stable_tag_binary_and_checksum() {
    let asset = "ajax-cli-aarch64-macos";
    let checksum = "ajax-cli-aarch64-macos.sha256";
    assert_eq!(
        parse_latest_release(
            &release("ajax-cli-v0.62.0", false, &[asset, checksum]),
            asset
        ),
        Some(ReleaseInfo {
            version: "0.62.0".to_string(),
            tag: "ajax-cli-v0.62.0".to_string(),
        })
    );
    assert_eq!(
        parse_latest_release(
            &release("ajax-cli-v0.62.0", true, &[asset, checksum]),
            asset
        ),
        None,
        "prereleases are never stable updates"
    );
    assert_eq!(
        parse_latest_release(&release("dev", false, &[asset, checksum]), asset),
        None,
        "the rolling dev build is never a stable update"
    );
    assert_eq!(
        parse_latest_release(&release("ajax-cli-v0.62.0", false, &[asset]), asset),
        None,
        "a release without a checksum cannot be verified"
    );
    assert_eq!(
        parse_latest_release(&release("ajax-cli-v0.61.0", false, &[]), asset),
        None,
        "older releases without binaries are not installable"
    );
}

#[test]
fn service_plist_yields_binary_global_args_port_and_isolated_env() {
    let json = serde_json::json!({
        "ProgramArguments": [
            "/Users/me/.cargo/bin/ajax-cli", "--home", "/h",
            "--profile", "stable", "web", "--host", "0.0.0.0", "--port", "8787"
        ],
        "EnvironmentVariables": { "PATH": "/bin", "AJAX_HOME": "/h", "AJAX_WEB_SUPERVISOR": "launchd" }
    })
    .to_string();
    let target = parse_service_plist(&json).expect("target");
    assert_eq!(
        target.binary,
        PathBuf::from("/Users/me/.cargo/bin/ajax-cli")
    );
    assert_eq!(target.global_args, vec!["--home", "/h"]);
    assert_eq!(target.port, "8787");
    assert_eq!(target.health_host, "127.0.0.1");
    assert_eq!(
        target.env,
        vec![("AJAX_HOME".to_string(), "/h".to_string())]
    );
}

#[test]
fn status_survives_round_trip_and_dead_updaters_read_as_failed() {
    let dir = std::env::temp_dir().join(format!("ajax-update-status-{}", std::process::id()));
    let path = status_path(&dir, "stable");
    assert_eq!(read_status(&path), UpdateStatus::default());

    let running = UpdateStatus {
        phase: UpdatePhase::Downloading,
        channel: Some(UpdateChannel::Dev),
        pid: Some(std::process::id()),
        ..UpdateStatus::default()
    };
    write_status(&path, &running).expect("write");
    assert_eq!(read_status(&path).phase, UpdatePhase::Downloading);

    let orphaned = UpdateStatus {
        pid: Some(u32::MAX - 1),
        ..running
    };
    write_status(&path, &orphaned).expect("write");
    let status = read_status(&path);
    assert_eq!(status.phase, UpdatePhase::Failed);
    assert!(status.message.is_some());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn health_checks_target_the_address_the_service_binds() {
    let plist = |host: &str| {
        serde_json::json!({
            "ProgramArguments": ["/bin/ajax-cli", "--profile", "stable", "web", "--host", host, "--port", "8787"],
        })
        .to_string()
    };
    let host = |bind: &str| {
        parse_service_plist(&plist(bind))
            .expect("target")
            .health_host
    };
    assert_eq!(host("0.0.0.0"), "127.0.0.1");
    assert_eq!(host("::"), "127.0.0.1");
    assert_eq!(host("100.64.0.2"), "100.64.0.2");
    assert_eq!(host("fd00::2"), "[fd00::2]");
}

#[test]
fn auto_update_only_starts_for_a_newer_release_when_no_update_is_running_or_rolled_back() {
    let overview = |update_available, phase| UpdateOverview {
        installed: None,
        available: None,
        update_available,
        check_error: None,
        status: UpdateStatus {
            phase,
            ..UpdateStatus::default()
        },
    };
    assert!(wants_auto_update(&overview(true, UpdatePhase::Idle)));
    assert!(wants_auto_update(&overview(true, UpdatePhase::Failed)));
    assert!(wants_auto_update(&overview(true, UpdatePhase::Succeeded)));
    assert!(!wants_auto_update(&overview(false, UpdatePhase::Idle)));
    assert!(!wants_auto_update(&overview(true, UpdatePhase::Installing)));
    assert!(!wants_auto_update(&overview(true, UpdatePhase::RolledBack)));
}

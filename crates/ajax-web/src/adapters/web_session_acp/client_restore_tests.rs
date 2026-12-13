use super::client::{
    AcpSpawnError, AcpStdioClient, RestoreFailure, RestoreMethod, SpawnReport,
    RESTORE_UNAVAILABLE_MARKER,
};
use super::{
    with_test_acp_extra_args, with_test_acp_program, with_test_handshake_timeout, LaunchPolicy,
};
use ajax_core::models::AgentClient;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

fn fake_acp_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_acp.js")
}

fn scratch_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ajax-web-acp-restore-tests-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn session_new_count(dir: &Path) -> usize {
    fs::read_to_string(dir.join(".fake-acp-session-new-count"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

fn spawn_error(
    result: Result<(AcpStdioClient, SpawnReport), AcpSpawnError>,
    context: &str,
) -> AcpSpawnError {
    match result {
        Ok(_) => panic!("{context}: spawn unexpectedly succeeded"),
        Err(error) => error,
    }
}

fn seed_session(dir: &Path) -> String {
    let (client, _) =
        AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("first spawn");
    let resume_id = client.session_id().to_string();
    drop(client);
    resume_id
}

fn with_restore_harness(label: &str, body: impl FnOnce(&PathBuf)) {
    let dir = scratch_dir(label);
    let script = fake_acp_fixture();
    with_test_acp_program(&script, || body(&dir));
    let _ = fs::remove_dir_all(dir);
}

fn seeded_restore(label: &str, extra_args: &[&str], body: impl FnOnce(&Path, &str)) {
    with_restore_harness(label, |dir| {
        let resume_id = seed_session(dir);
        with_test_acp_extra_args(extra_args, || body(dir, &resume_id));
        assert_eq!(session_new_count(dir), 1);
    });
}

fn assert_load_rejected(error: AcpSpawnError, resume_id: &str) {
    assert!(matches!(
        error,
        AcpSpawnError::Restore(RestoreFailure::Rejected {
            session_id: ref id,
            method: RestoreMethod::Load,
            ..
        }) if id == resume_id
    ));
}

#[test]
fn shutdown_close_prevents_resume_when_advertised() {
    with_restore_harness("shutdown-close-no-resume", |dir| {
        let marker = dir.join(".fake-acp-session-close-called");
        with_test_acp_extra_args(&["--session-close"], || {
            let (mut client, first_report) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, None).expect("first spawn");
            assert!(first_report.close_advertised);
            let session_id = client.session_id().to_string();
            assert!(client.shutdown().is_none());
            assert!(marker.exists(), "shutdown must send session/close");
            assert_load_rejected(
                spawn_error(
                    AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(&session_id)),
                    "spawn after close must fail closed",
                ),
                &session_id,
            );
        });
    });
}

#[test]
fn fake_load_fail_errors_without_session_new_issue_1151() {
    with_restore_harness("load-fail-restore", |dir| {
        let resume_id = seed_session(dir);
        assert_eq!(session_new_count(dir), 1);
        with_test_acp_extra_args(&["--load-fail"], || {
            assert_load_rejected(
                spawn_error(
                    AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(&resume_id)),
                    "restore spawn must fail closed on session/load failure",
                ),
                &resume_id,
            );
        });
        assert_eq!(
            session_new_count(dir),
            1,
            "failed restore must not silently send session/new (#1151)"
        );
    });
}

#[test]
fn restore_requires_resume_or_load_capability_issue_1151() {
    with_restore_harness("no-load-session", |dir| {
        let resume_id = seed_session(dir);
        assert_eq!(session_new_count(dir), 1);
        with_test_acp_extra_args(&["--no-load-session"], || {
            let error = spawn_error(
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(&resume_id)),
                "spawn must fail closed without restore capabilities",
            )
            .to_string();
            assert!(error.contains(RESTORE_UNAVAILABLE_MARKER));
            assert!(error.contains("does not advertise"));
        });
        assert_eq!(session_new_count(dir), 1);
    });
}

#[test]
fn restored_session_survives_unproven_pin_issue_1151() {
    with_restore_harness("restore-pin-refused", |dir| {
        let resume_id = seed_session(dir);
        assert_eq!(session_new_count(dir), 1);
        with_test_acp_extra_args(&["--model-refuse"], || {
            let (client2, report) = AcpStdioClient::spawn_with_operator_pin(
                AgentClient::Cursor,
                dir,
                "composer-2.5",
                Some(&resume_id),
                LaunchPolicy::default(),
            )
            .expect("restored spawn must keep the session");
            assert!(
                report.resumed,
                "a successful restore must survive an unproven model pin"
            );
            assert_eq!(client2.session_id(), resume_id);
            assert!(
                report.model_apply_error.is_some(),
                "the refused pin must surface as a model apply error"
            );
        });
        assert_eq!(
            session_new_count(dir),
            1,
            "an unproven pin must not respawn a fresh session behind a restored one (#1151)"
        );
    });
}

#[test]
fn restore_success_paths_issue_1151() {
    seeded_restore("load-delay", &["--load-delay=250"], |dir, resume_id| {
        let (client2, report) =
            AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(resume_id))
                .expect("slow load must restore within the restore budget");
        assert!(report.resumed);
        assert_eq!(client2.session_id(), resume_id);
    });

    with_restore_harness("restore-after-handshake", |dir| {
        let resume_id = seed_session(dir);
        with_test_handshake_timeout(1000, || {
            super::client::with_test_restore_timeout(3000, || {
                with_test_acp_extra_args(&["--load-delay=2000"], || {
                    let (_client, report) =
                        AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(&resume_id))
                            .expect("restore may exceed the initial handshake budget");
                    assert!(report.resumed);
                });
            });
        });
        assert_eq!(session_new_count(dir), 1);
    });
}

#[test]
fn restore_spawn_edge_cases_issue_1151() {
    with_restore_harness("resume-timeout", |dir| {
        let resume_id = seed_session(dir);
        super::client::with_test_restore_timeout(50, || {
            with_test_acp_extra_args(&["--resume", "--resume-delay=200"], || {
                let error = spawn_error(
                    AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(&resume_id)),
                    "timed out resume must fail closed",
                );
                assert!(matches!(
                    error,
                    AcpSpawnError::Restore(RestoreFailure::TimedOut {
                        session_id: ref id,
                        method: RestoreMethod::Resume,
                    }) if id == &resume_id
                ));
            });
        });
        assert_eq!(session_new_count(dir), 1);
    });

    seeded_restore(
        "resume-rejected-load",
        &["--resume-fail"],
        |dir, resume_id| {
            let (_client, report) =
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(resume_id))
                    .expect("explicit resume rejection may use load");
            assert!(report.resumed);
        },
    );

    seeded_restore(
        "resume-transport-loss",
        &["--resume", "--resume-transport-die"],
        |dir, resume_id| {
            let error = spawn_error(
                AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(resume_id)),
                "transport loss must fail closed",
            );
            assert!(matches!(
                error,
                AcpSpawnError::Restore(RestoreFailure::TransportLost {
                    session_id: ref id,
                    method: RestoreMethod::Resume,
                    ..
                }) if id == resume_id
            ));
        },
    );

    with_restore_harness("load-timeout", |dir| {
        let resume_id = seed_session(dir);
        super::client::with_test_restore_timeout(100, || {
            with_test_acp_extra_args(&["--load-delay=2000"], || {
                let error = spawn_error(
                    AcpStdioClient::spawn(AgentClient::Cursor, dir, None, Some(&resume_id)),
                    "a load exceeding the restore budget must fail closed",
                );
                assert!(matches!(
                    error,
                    AcpSpawnError::Restore(RestoreFailure::TimedOut {
                        session_id: ref id,
                        method: RestoreMethod::Load,
                    }) if id == &resume_id
                ));
            });
        });
        assert_eq!(session_new_count(dir), 1);
    });
}

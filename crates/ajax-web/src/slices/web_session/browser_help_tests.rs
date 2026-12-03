use super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::{
    set_browser_help_hook, SessionActivity, SessionServerEvent, BROWSER_HELP_REQUEST_PREFIX,
};
use crate::adapters::web_session_acp::with_test_acp_program;
use ajax_core::models::AgentClient;
use std::sync::{Arc, Mutex, OnceLock};

fn hook_log() -> &'static Mutex<Vec<(String, bool)>> {
    static LOG: OnceLock<Mutex<Vec<(String, bool)>>> = OnceLock::new();
    LOG.get_or_init(|| Mutex::new(Vec::new()))
}

fn init_browser_help_hook() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        set_browser_help_hook(Box::new(|handle, approved| {
            hook_log().lock().unwrap().push((handle, approved));
        }));
    });
}

#[test]
fn inject_help_without_live_session_returns_err() {
    let directory = BlockingSessionDirectory::new(scratch_dir("inject-help-no-session"));
    let err = directory
        .runtime_handle()
        .block_on(directory.inner().inject_help(
            "web/missing",
            "Help in the browser".into(),
            "need login".into(),
            false,
        ));
    assert!(err.is_err(), "expected error for missing session slot");
}

#[test]
fn inject_help_appends_permission_request_visible_in_outbound() {
    let dir = scratch_dir("inject-help-outbound");
    let handle = "web/inject-help";
    let directory = BlockingSessionDirectory::new(dir.clone());
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        directory
            .acquire(handle, &dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        directory.record(
            handle,
            SessionServerEvent::PromptAccepted {
                client_message_id: "m1".into(),
            },
        );
        directory.record(
            handle,
            SessionServerEvent::TurnEnd {
                stop_reason: Some("end_turn".into()),
            },
        );

        let request_id = directory
            .runtime_handle()
            .block_on(directory.inner().inject_help(
                handle,
                "Help in the browser".into(),
                "CAPTCHA".into(),
                false,
            ))
            .expect("inject");

        assert!(
            request_id.starts_with(&format!("{BROWSER_HELP_REQUEST_PREFIX}help:")),
            "request id was {request_id}"
        );

        let generation = directory.generation(handle);
        let batch = directory.collect_outbound(handle, 0, generation);
        let permission = batch
            .events
            .iter()
            .find_map(|envelope| match &envelope.payload {
                SessionServerEvent::PermissionRequest {
                    request_id,
                    title,
                    detail,
                } => Some((request_id.clone(), title.clone(), detail.clone())),
                _ => None,
            });
        assert!(
            permission.is_some(),
            "outbound batch missing permission request"
        );
        let (id, title, detail) = permission.unwrap();
        assert_eq!(id, request_id);
        assert_eq!(title.as_deref(), Some("Help in the browser"));
        assert_eq!(detail.as_deref(), Some("CAPTCHA"));

        let attach = directory
            .runtime_handle()
            .block_on(
                directory
                    .inner()
                    .attach_snapshot(handle, "auto".into(), None),
            );
        assert_eq!(
            attach
                .snapshot
                .pending_permission
                .as_ref()
                .map(|pending| pending.request_id.as_str()),
            Some(request_id.as_str())
        );
    });

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn inject_help_after_turn_end_reports_awaiting_input() {
    let dir = scratch_dir("inject-help-activity");
    let handle = "web/inject-help-activity";
    let directory = BlockingSessionDirectory::new(dir.clone());
    let script = fake_acp_fixture();
    let reported = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&reported);
    directory
        .inner()
        .set_report_session_activity(Arc::new(move |qualified_handle, activity| {
            sink.lock()
                .unwrap()
                .push((qualified_handle.to_string(), activity));
            true
        }));

    with_test_acp_program(&script, || {
        directory
            .acquire(handle, &dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        directory.record(
            handle,
            SessionServerEvent::PromptAccepted {
                client_message_id: "m1".into(),
            },
        );
        directory.record(
            handle,
            SessionServerEvent::TurnEnd {
                stop_reason: Some("end_turn".into()),
            },
        );
        reported.lock().unwrap().clear();

        directory
            .runtime_handle()
            .block_on(directory.inner().inject_help(
                handle,
                "Help in the browser".into(),
                "MFA".into(),
                false,
            ))
            .expect("inject");

        let activities: Vec<_> = reported
            .lock()
            .unwrap()
            .iter()
            .map(|(_, activity)| *activity)
            .collect();
        assert!(
            activities.contains(&SessionActivity::AwaitingInput),
            "expected AwaitingInput after help injection post turn end; got {activities:?}"
        );
    });

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn answer_browser_help_permission_resolves_without_harness() {
    init_browser_help_hook();
    hook_log().lock().unwrap().clear();

    let dir = scratch_dir("answer-browser-help");
    let handle = "web/answer-help";
    let directory = BlockingSessionDirectory::new(dir.clone());
    let script = fake_acp_fixture();
    let reported = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&reported);
    directory
        .inner()
        .set_report_session_activity(Arc::new(move |qualified_handle, activity| {
            sink.lock()
                .unwrap()
                .push((qualified_handle.to_string(), activity));
            true
        }));

    with_test_acp_program(&script, || {
        directory
            .acquire(handle, &dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        directory.record(
            handle,
            SessionServerEvent::PromptAccepted {
                client_message_id: "m1".into(),
            },
        );
        directory.record(
            handle,
            SessionServerEvent::TurnEnd {
                stop_reason: Some("end_turn".into()),
            },
        );
        reported.lock().unwrap().clear();

        for approved in [true, false] {
            hook_log().lock().unwrap().clear();
            reported.lock().unwrap().clear();

            let request_id = directory
                .runtime_handle()
                .block_on(directory.inner().inject_help(
                    handle,
                    "Help in the browser".into(),
                    "stuck".into(),
                    false,
                ))
                .expect("inject");

            directory
                .runtime_handle()
                .block_on(
                    directory
                        .inner()
                        .answer_permission(handle, &request_id, approved, None),
                )
                .expect("answer");

            let (events, _) = directory.read_from(handle, 0);
            assert!(
                events.iter().any(|event| matches!(
                    event,
                    SessionServerEvent::PermissionResolved {
                        request_id: id,
                        approved: value,
                    } if id == &request_id && *value == approved
                )),
                "missing PermissionResolved approved={approved}"
            );

            let calls = hook_log().lock().unwrap().clone();
            assert_eq!(calls, vec![(handle.to_string(), approved)]);

            let activities: Vec<_> = reported
                .lock()
                .unwrap()
                .iter()
                .map(|(_, activity)| *activity)
                .collect();
            assert!(
                activities
                    .last()
                    .is_some_and(|activity| *activity != SessionActivity::AwaitingInput),
                "expected latest activity after help resolution to leave WaitingForInput; got {activities:?}"
            );
        }
    });

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn inject_help_needs_headed_uses_headed_request_id_and_resolves() {
    init_browser_help_hook();
    hook_log().lock().unwrap().clear();

    let dir = scratch_dir("inject-headed-help");
    let handle = "web/inject-headed";
    let directory = BlockingSessionDirectory::new(dir.clone());
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        directory
            .acquire(handle, &dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        directory.record(
            handle,
            SessionServerEvent::PromptAccepted {
                client_message_id: "m1".into(),
            },
        );
        directory.record(
            handle,
            SessionServerEvent::TurnEnd {
                stop_reason: Some("end_turn".into()),
            },
        );

        let request_id = directory
            .runtime_handle()
            .block_on(directory.inner().inject_help(
                handle,
                "Help in the browser".into(),
                "blocked on MFA".into(),
                true,
            ))
            .expect("inject");

        assert!(
            request_id.starts_with(&format!("{BROWSER_HELP_REQUEST_PREFIX}headed:")),
            "request id was {request_id}"
        );

        directory
            .runtime_handle()
            .block_on(
                directory
                    .inner()
                    .answer_permission(handle, &request_id, true, None),
            )
            .expect("answer headed help");
    });

    let _ = std::fs::remove_dir_all(dir);
}

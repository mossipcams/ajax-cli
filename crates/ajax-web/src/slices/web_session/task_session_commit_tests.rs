use super::task_session::offload_tool_images;
use super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::{SessionServerEvent, ToolContent};
use crate::adapters::web_session_acp::with_test_acp_program;
use crate::adapters::web_session_store::{self, encode_handle, WEB_SESSION_DIR};
use ajax_core::models::AgentClient;
use base64::Engine;

#[test]
fn forced_ledger_failure_leaves_no_user_bubble() {
    let dir = scratch_dir("commit-ledger-fail");
    let handle = "web/commit-ledger-fail";
    let directory = BlockingSessionDirectory::new(dir.clone());
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        directory
            .acquire(handle, &dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        let (before, cursor) = directory.read_from(handle, 0);

        crate::adapters::web_session_store::prompt_ledger::set_force_persist_fail(true);
        let result = directory.submit_prompt_with_id(handle, "p1".to_string(), "hello".to_string());
        crate::adapters::web_session_store::prompt_ledger::set_force_persist_fail(false);

        assert!(
            result.is_err(),
            "a failed ledger commit must reject the prompt"
        );

        let (after, next) = directory.read_from(handle, 0);
        assert_eq!(
            (after, next),
            (before, cursor),
            "a forced persistence failure must leave the transcript untouched"
        );
    });
    drop(directory);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn admitted_prompt_and_user_bubble_survive_a_restart() {
    let dir = scratch_dir("commit-restart");
    let handle = "web/commit-restart";
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        directory
            .acquire(handle, &dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        directory
            .submit_prompt_with_id(handle, "p1".to_string(), "hello".to_string())
            .expect("prompt with a client id is admitted atomically");
        drop(directory);
    });

    let reloaded = BlockingSessionDirectory::new(dir.clone());
    with_test_acp_program(&script, || {
        let ledger = crate::adapters::web_session_store::prompt_ledger::load(&dir, handle)
            .expect("ledger survived the restart");
        assert!(
            ledger.entry("p1").is_some(),
            "the ledger must still own p1 after restart"
        );

        let transcript = web_session_store::load::<SessionServerEvent>(&dir, handle);
        assert!(
            transcript.events.iter().any(|event| matches!(
                event,
                SessionServerEvent::Message { role, item_id, .. } if role == "user" && item_id == "u:p1"
            )),
            "the user bubble for p1 must be in the durable transcript; events={:?}",
            transcript.events
        );
    });
    drop(reloaded);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn offload_tool_images_rewrites_png_and_leaves_others_inline() {
    let dir = scratch_dir("offload-tool-images");
    let handle = "web/offload-tool-images";
    let png_bytes = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    let svg_b64 = base64::engine::general_purpose::STANDARD.encode(b"<svg/>");
    let existing_uri = "/api/tasks/example/session/images/0123456789abcdef0123456789abcdef.png";

    let mut events = vec![SessionServerEvent::ToolCall {
        call_id: "call_1".to_string(),
        title: "screenshot".to_string(),
        kind: "read".to_string(),
        status: "completed".to_string(),
        locations: Vec::new(),
        content: vec![
            ToolContent::Text {
                text: "unchanged".to_string(),
            },
            ToolContent::Image {
                mime_type: "image/png".to_string(),
                uri: None,
                data: Some(png_b64.clone()),
            },
            ToolContent::Image {
                mime_type: "image/svg+xml".to_string(),
                uri: None,
                data: Some(svg_b64.clone()),
            },
            ToolContent::Image {
                mime_type: "image/png".to_string(),
                uri: Some(existing_uri.to_string()),
                data: Some(png_b64),
            },
        ],
    }];

    offload_tool_images(&dir, handle, &mut events);

    let SessionServerEvent::ToolCall { content, .. } = &events[0] else {
        panic!("expected tool call");
    };
    assert!(matches!(&content[0], ToolContent::Text { text } if text == "unchanged"));
    let ToolContent::Image {
        mime_type,
        uri,
        data,
    } = &content[1]
    else {
        panic!("expected png image block");
    };
    assert_eq!(mime_type, "image/png");
    let uri = uri.as_ref().expect("uri for offloaded png");
    assert!(uri.starts_with(&format!("/api/tasks/{handle}/session/images/")));
    assert!(data.is_none());
    let file_name = uri.rsplit('/').next().unwrap();
    let file_path = dir
        .join(WEB_SESSION_DIR)
        .join(format!("{}.images", encode_handle(handle)))
        .join(file_name);
    assert_eq!(std::fs::read(&file_path).unwrap(), png_bytes);

    let ToolContent::Image { data, uri, .. } = &content[2] else {
        panic!("expected svg image block");
    };
    assert!(uri.is_none());
    assert_eq!(data.as_deref(), Some(svg_b64.as_str()));

    let ToolContent::Image { uri, data, .. } = &content[3] else {
        panic!("expected uri-only image block");
    };
    assert_eq!(uri.as_deref(), Some(existing_uri));
    assert!(data.is_some());

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn issue_1773_transcript_write_frees_the_worker_while_it_blocks() {
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let blocking = tokio::spawn(async move {
        super::task_session_commit::off_worker(|| {
            entered_tx.send(()).unwrap();
            done_rx.recv_timeout(std::time::Duration::from_secs(5))
        })
    });
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    tokio::spawn(async move { done_tx.send(()).unwrap() });
    assert!(
        blocking.await.unwrap().is_ok(),
        "a blocking transcript write must not hold the only tokio worker"
    );
}

#[tokio::test]
async fn issue_1773_transcript_write_runs_inline_on_current_thread_runtime() {
    assert_eq!(super::task_session_commit::off_worker(|| 7), 7);
}

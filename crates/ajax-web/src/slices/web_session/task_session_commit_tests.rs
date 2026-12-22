use super::task_session::offload_tool_images;
use super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::{SessionServerEvent, ToolContent};
use crate::adapters::web_session_acp::with_test_acp_program;
use crate::adapters::web_session_store::{self, encode_handle, prompt_ledger, WEB_SESSION_DIR};
use ajax_core::models::AgentClient;
use base64::Engine;

fn image(mime_type: &str, uri: Option<&str>, data: Option<&str>) -> ToolContent {
    ToolContent::Image {
        mime_type: mime_type.to_string(),
        uri: uri.map(str::to_string),
        data: data.map(str::to_string),
    }
}

fn admitted(dir: &std::path::Path, handle: &str, run: impl FnOnce(&BlockingSessionDirectory)) {
    let directory = BlockingSessionDirectory::new(dir.to_path_buf());
    with_test_acp_program(&fake_acp_fixture(), || {
        directory
            .acquire(handle, dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        run(&directory);
    });
}

#[test]
fn forced_ledger_failure_leaves_no_user_bubble() {
    let dir = scratch_dir("commit-ledger-fail");
    let handle = "web/commit-ledger-fail";
    admitted(&dir, handle, |session| {
        let before = session.read_from(handle, 0);
        prompt_ledger::set_force_persist_fail(true);
        let rejected = session.submit_prompt_with_id(handle, "p1".into(), "hello".into());
        prompt_ledger::set_force_persist_fail(false);
        assert!(rejected.is_err(), "the failed commit rejects the prompt");
        let after = session.read_from(handle, 0);
        assert_eq!(after, before, "the transcript is untouched");
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn admitted_prompt_and_user_bubble_survive_a_restart() {
    let dir = scratch_dir("commit-restart");
    let handle = "web/commit-restart";
    admitted(&dir, handle, |session| {
        session
            .submit_prompt_with_id(handle, "p1".into(), "hello".into())
            .expect("a prompt with a client id is admitted atomically");
    });
    let ledger = prompt_ledger::load(&dir, handle).expect("ledger survived the restart");
    assert!(ledger.entry("p1").is_some(), "the ledger still owns p1");
    let transcript = web_session_store::load::<SessionServerEvent>(&dir, handle);
    assert!(
        transcript.events.iter().any(|event| matches!(
            event,
            SessionServerEvent::Message { role, item_id, ..  } if role == "user" && item_id == "u:p1"
        )),
        "the user bubble for p1 must be durable"
    );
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
            image("image/png", None, Some(&png_b64)),
            image("image/svg+xml", None, Some(&svg_b64)),
            image("image/png", Some(existing_uri), Some(&png_b64)),
        ],
    }];
    let SessionServerEvent::ToolCall { content: base, .. } = &events[0] else {
        panic!("expected tool call");
    };
    let mut expected = base.clone();
    offload_tool_images(&dir, handle, &mut events);
    let SessionServerEvent::ToolCall { content, .. } = &events[0] else {
        panic!("expected tool call");
    };
    let ToolContent::Image { uri, .. } = &content[1] else {
        panic!("expected png image block");
    };
    let uri = uri.as_ref().expect("uri for offloaded png");
    assert!(uri.starts_with(&format!("/api/tasks/{handle}/session/images/")));
    let file_path = dir
        .join(WEB_SESSION_DIR)
        .join(format!("{}.images", encode_handle(handle)))
        .join(uri.rsplit('/').next().unwrap());
    assert_eq!(std::fs::read(&file_path).unwrap(), png_bytes);
    expected[1] = image("image/png", Some(uri), None);
    assert_eq!(content, &expected);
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

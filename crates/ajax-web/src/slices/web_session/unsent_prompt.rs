use super::prompt_content::{self, PromptContentBlockWire};
use super::task_session::TaskSessionState;
use super::task_session_exit::wire_blocks_to_json;
use super::{wall_clock_ms, SessionError, SessionServerEvent};

pub(super) fn hold_unsent_prompt(
    state: &mut TaskSessionState,
    client_message_id: String,
    text: String,
    content_blocks: Vec<PromptContentBlockWire>,
    error: String,
) -> Result<(), SessionError> {
    let prompt = text.trim().to_string();
    if prompt.is_empty() || client_message_id.is_empty() {
        return Ok(());
    }
    if let Some(reason) = &state.prompts.ledger_unusable {
        return Err(SessionError::persist(format!(
            "prompt ownership unavailable: {reason}"
        )));
    }
    if state
        .prompts
        .prompt_ledger
        .entry(&client_message_id)
        .is_some()
    {
        return Ok(());
    }
    let caps = state
        .acp
        .session_prompt_capabilities
        .clone()
        .unwrap_or_else(prompt_content::default_prompt_capabilities);
    let payload = prompt_content::build_prompt_payload(&text, &content_blocks, &caps)
        .map_err(SessionError::protocol)?;
    let blocks_json = wire_blocks_to_json(&content_blocks);
    let events = vec![
        SessionServerEvent::Message {
            role: "user".to_string(),
            text: payload.transcript_text.clone(),
            content_blocks: Vec::new(),
            item_id: format!("u:{client_message_id}"),
            message_id: None,
            at_ms: Some(wall_clock_ms()),
        },
        SessionServerEvent::Error {
            message: format!(
                "The agent couldn't start: {error}. Your message is saved and will be sent when it starts."
            ),
        },
    ];
    state.commit_ledger_with_events(
        |ledger| {
            ledger.upsert_queued(
                client_message_id.clone(),
                payload.transcript_text.clone(),
                prompt,
                blocks_json,
            );
        },
        events,
    )?;
    state.evidence.report(
        &state.qualified_handle.clone(),
        super::SessionActivity::TurnFailed,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{
        agent_pong_count, fake_acp_fixture, has_message, pump_until, scratch_dir,
        BlockingSessionDirectory,
    };
    use super::super::{SessionActivity, SessionServerEvent};
    use crate::adapters::web_session_acp::with_test_acp_program;
    use crate::adapters::web_session_store;
    use crate::adapters::web_session_store::prompt_ledger;
    use ajax_core::models::AgentClient;
    use std::{
        path::PathBuf,
        sync::{Arc, Mutex},
        time::Duration,
    };

    struct Harness {
        dir: PathBuf,
        handle: String,
        directory: BlockingSessionDirectory,
    }

    impl Harness {
        fn new(label: &str) -> Self {
            let dir = scratch_dir(label);
            Self {
                handle: format!("web/{label}"),
                directory: BlockingSessionDirectory::new(dir.clone()),
                dir,
            }
        }
        fn acquire(&self) {
            self.directory
                .acquire(&self.handle, &self.dir, "auto", AgentClient::Cursor)
                .expect("acquire");
        }
        fn read(&self) -> Vec<SessionServerEvent> {
            self.directory.read_from(&self.handle, 0).0
        }
        fn pump_until_pong(&self) {
            pump_until(
                &self.directory,
                &self.handle,
                Duration::from_secs(5),
                |events| has_message(events, "agent", "pong"),
            );
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn stored_events(dir: &std::path::Path, handle: &str) -> Vec<SessionServerEvent> {
        web_session_store::load::<SessionServerEvent>(dir, handle).events
    }

    fn user_message_count(events: &[SessionServerEvent]) -> usize {
        events
            .iter()
            .filter(
                |event| matches!(event, SessionServerEvent::Message { role, .. } if role == "user"),
            )
            .count()
    }

    fn has_couldnt_start(events: &[SessionServerEvent]) -> bool {
        events.iter().any(|event| {
            matches!(
                event,
                SessionServerEvent::Error { message } if message.contains("couldn't start")
            )
        })
    }

    fn user_messages(events: &[SessionServerEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|event| match event {
                SessionServerEvent::Message { role, text, .. } if role == "user" => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn saves_queued_prompt_with_user_and_error_events() {
        let dir = scratch_dir("unsent-save");
        let handle = "web/unsent-save";
        let directory = BlockingSessionDirectory::new(dir.clone());
        directory
            .hold_unsent_prompt(handle, "req-1", "hello", "agent failed")
            .expect("save unsent prompt");

        let ledger = prompt_ledger::load(&dir, handle).expect("load ledger");
        assert_eq!(ledger.entries.len(), 1);
        let entry = ledger.entry("req-1").expect("queued entry");
        assert_eq!(entry.transcript_text, "hello");
        assert_eq!(entry.prompt_text, "hello");
        let stored = web_session_store::load::<SessionServerEvent>(&dir, handle);
        assert_eq!(user_messages(&stored.events), ["hello"]);
        assert!(
            stored.events.iter().any(|event| matches!(
                event,
                SessionServerEvent::Message { item_id, .. } if item_id == "u:req-1"
            )),
            "user event must use the queued item id: {:?}",
            stored.events
        );
        assert!(
            stored.events.iter().any(|event| matches!(
                event,
                SessionServerEvent::Error { message }
                    if message == "The agent couldn't start: agent failed. Your message is saved and will be sent when it starts."
            )),
            "error event must explain the failure: {:?}",
            stored.events
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn does_not_store_empty_prompt_or_duplicate_row() {
        let dir = scratch_dir("unsent-empty-dup");
        let handle = "web/unsent-empty-dup";
        let directory = BlockingSessionDirectory::new(dir.clone());
        directory
            .hold_unsent_prompt(handle, "req-empty", "  ", "boom")
            .expect("empty prompt");
        assert!(prompt_ledger::load(&dir, handle)
            .expect("load ledger")
            .entries
            .is_empty());
        directory
            .hold_unsent_prompt(handle, "req-1", "hello", "boom")
            .expect("first save");
        directory
            .hold_unsent_prompt(handle, "req-1", "hello", "boom")
            .expect("second save");
        assert_eq!(
            prompt_ledger::load(&dir, handle)
                .expect("load ledger")
                .entries
                .len(),
            1
        );
        let stored = web_session_store::load::<SessionServerEvent>(&dir, handle);
        assert_eq!(user_messages(&stored.events), ["hello"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_prompt_dispatches_exactly_once_on_next_successful_acquire() {
        let dir = scratch_dir("unsent-dispatch");
        let handle = "web/unsent-dispatch";
        let missing = dir.join("missing-acp-program");
        with_test_acp_program(&missing, || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            assert!(
                directory
                    .acquire(handle, &dir, "auto", AgentClient::Cursor)
                    .is_err(),
                "missing agent program must fail acquire"
            );
            directory
                .hold_unsent_prompt(handle, "req-1", "hello saved", "agent failed")
                .expect("save unsent prompt");
        });
        with_test_acp_program(&fake_acp_fixture(), || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            directory
                .acquire(handle, &dir, "auto", AgentClient::Cursor)
                .expect("acquire with healthy agent");
            pump_until(&directory, handle, Duration::from_secs(5), |events| {
                agent_pong_count(events) >= 1
            });
            let events = directory.read_from(handle, 0).0;
            assert_eq!(user_messages(&events), ["hello saved"]);
            assert_eq!(agent_pong_count(&events), 1);
            directory.release(handle);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_acquire_then_hold_then_successful_acquire_replays_stored_events_in_order() {
        let harness = Harness::new("unsent-failed-acquire-same-dir");
        let missing = std::path::Path::new("/nonexistent/unsent-fake-acp.js");
        with_test_acp_program(missing, || {
            assert!(
                harness
                    .directory
                    .acquire(&harness.handle, &harness.dir, "auto", AgentClient::Cursor)
                    .is_err(),
                "acquire with a missing fake agent must fail"
            );
        });
        harness
            .directory
            .hold_unsent_prompt(&harness.handle, "req-1", "hello", "agent failed")
            .expect("hold unsent prompt");
        harness.directory.flush_all();
        let stored = stored_events(&harness.dir, &harness.handle);
        assert!(!stored.is_empty());
        with_test_acp_program(&fake_acp_fixture(), || {
            harness.acquire();
            harness.pump_until_pong();
        });
        let events = harness.read();
        assert_eq!(
            &events[..stored.len()],
            stored.as_slice(),
            "read_from must start with the stored events in the same order"
        );
        assert_eq!(user_message_count(&events), 1);
        assert_eq!(agent_pong_count(&events), 1);
        assert!(
            !events.iter().any(|event| matches!(
                event,
                SessionServerEvent::Message { item_id, .. } if item_id == "context-reset"
            )),
            "first start after a failed acquire must not emit a context-reset note: {events:?}"
        );
    }

    #[test]
    fn hold_with_live_client_dispatches_exactly_once_without_couldnt_start_error() {
        let harness = Harness::new("unsent-live-client-hold");
        with_test_acp_program(&fake_acp_fixture(), || {
            harness.acquire();
            harness
                .directory
                .hold_unsent_prompt(&harness.handle, "req-1", "hello", "agent failed")
                .expect("hold unsent prompt");
            harness.pump_until_pong();
        });
        let events = harness.read();
        assert_eq!(user_message_count(&events), 1);
        assert_eq!(agent_pong_count(&events), 1);
        assert!(
            !has_couldnt_start(&events),
            "live hold must not report couldn't start: {events:?}"
        );
        assert!(
            !has_couldnt_start(&stored_events(&harness.dir, &harness.handle)),
            "store must not record couldn't start"
        );
    }

    #[test]
    fn hold_reports_turn_failed() {
        let harness = Harness::new("unsent-hold-turn-failed");
        let reported = Arc::new(Mutex::new(Vec::<(String, SessionActivity)>::new()));
        let captured = Arc::clone(&reported);
        harness
            .directory
            .inner()
            .set_report_session_activity(Arc::new(move |handle, activity| {
                captured
                    .lock()
                    .expect("reported lock")
                    .push((handle.to_string(), activity));
                true
            }));
        harness
            .directory
            .hold_unsent_prompt(&harness.handle, "req-1", "hello", "agent failed")
            .expect("hold unsent prompt");
        assert!(reported
            .lock()
            .expect("reported lock")
            .contains(&(harness.handle.clone(), SessionActivity::TurnFailed)));
    }

    #[test]
    fn delivered_message_then_failed_acquire_and_hold_still_gets_context_reset_note() {
        let harness = Harness::new("unsent-delivered-then-failed-acquire");
        harness.directory.record(
            &harness.handle,
            SessionServerEvent::Message {
                role: "user".to_string(),
                text: "delivered before restart".to_string(),
                content_blocks: Vec::new(),
                item_id: "u:delivered-1".to_string(),
                message_id: None,
                at_ms: None,
            },
        );
        let missing = std::path::Path::new("/nonexistent/unsent-fake-acp.js");
        with_test_acp_program(missing, || {
            assert!(
                harness
                    .directory
                    .acquire(&harness.handle, &harness.dir, "auto", AgentClient::Cursor)
                    .is_err(),
                "acquire with a missing fake agent must fail"
            );
        });
        harness
            .directory
            .hold_unsent_prompt(&harness.handle, "req-1", "hello", "agent failed")
            .expect("hold unsent prompt");
        with_test_acp_program(&fake_acp_fixture(), || {
            harness.acquire();
            harness.pump_until_pong();
        });
        let events = harness.read();
        assert!(
            has_message(
                &events,
                "note",
                "Model context reset after restart. Prior turns are still visible here."
            ),
            "fresh start after a delivered message must emit a context-reset note: {events:?}"
        );
    }
}

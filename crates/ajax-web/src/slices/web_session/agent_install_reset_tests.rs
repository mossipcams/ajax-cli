use std::path::{Path, PathBuf};
use std::time::Duration;

use ajax_core::models::AgentClient;

use super::task_session_exit::{ledger_phase, ACP_PROCESS_EXITED};
use super::test_support::{fake_acp_fixture, pump_until, scratch_dir, BlockingSessionDirectory};
use super::SessionServerEvent;
use crate::adapters::web_session_acp::{
    with_test_acp_extra_args, with_test_acp_program, with_test_cursor_sdk_module,
};
use crate::adapters::web_session_store::prompt_ledger::PromptPhase;

fn exit_error_count(events: &[SessionServerEvent]) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                SessionServerEvent::Error { message } if message == ACP_PROCESS_EXITED
            )
        })
        .count()
}

fn interrupted_error_present(events: &[SessionServerEvent], prompt_id: &str) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            SessionServerEvent::Error { message }
                if message.contains(prompt_id) && message.contains("interrupted")
        )
    })
}

fn assert_crash_during_prompt(directory: &BlockingSessionDirectory, handle: &str, dir: &Path) {
    directory
        .submit_prompt_with_id(handle, "p1".into(), "hold".into())
        .expect("submit p1");
    directory.kill_host_for_test(handle);
    pump_until(directory, handle, Duration::from_secs(5), |events| {
        exit_error_count(events) == 1 && interrupted_error_present(events, "p1")
    });
    assert_eq!(
        ledger_phase(dir, handle, "p1"),
        Some(PromptPhase::Interrupted)
    );
}

fn assert_idle_crash(directory: &BlockingSessionDirectory, handle: &str) {
    directory.kill_host_for_test(handle);
    pump_until(directory, handle, Duration::from_secs(5), |events| {
        exit_error_count(events) == 1
    });
}

fn write_drop_cancel_proxy(state_dir: &Path) -> PathBuf {
    let proxy = state_dir.join("drop-cancel.js");
    std::fs::write(
        &proxy,
        format!(
            "const {{ spawn }} = require('child_process');\n\
             const child = spawn(process.execPath, [{fixture}, ...process.argv.slice(2)], {{ stdio: ['pipe', 'inherit', 'inherit'] }});\n\
             require('readline').createInterface({{ input: process.stdin }}).on('line', (line) => {{\n\
               if (!line.includes('session/cancel')) child.stdin.write(line + '\\n');\n\
             }});\n\
             process.stdin.on('end', () => child.stdin.end());\n\
             child.on('exit', (code) => process.exit(code ?? 0));\n",
            fixture = serde_json::to_string(&fake_acp_fixture()).unwrap(),
        ),
    )
    .expect("write cancel-dropping proxy");
    proxy
}

fn assert_pending_stop_does_not_kill(
    directory: &BlockingSessionDirectory,
    handle: &str,
    dir: &Path,
    reset: impl FnOnce(&BlockingSessionDirectory, &str, &Path),
) {
    directory
        .submit_prompt_with_id(handle, "p1".into(), "hold".into())
        .expect("submit p1");
    pump_until(directory, handle, Duration::from_secs(10), |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionServerEvent::PromptAccepted { .. }))
    });
    directory.cancel(handle, true).expect("cancel");
    reset(directory, handle, dir);
    let child = directory.child_id(handle);
    directory
        .submit_prompt_with_id(handle, "p2".into(), "hello".into())
        .expect("submit p2");
    std::thread::sleep(Duration::from_secs(4));
    directory.pump(handle);
    let (events, _) = directory.read_from(handle, 0);
    assert_eq!(directory.child_id(handle), child);
    assert!(
        !events.iter().any(|event| {
            matches!(event, SessionServerEvent::Message { text, .. } if text.contains("didn't stop"))
        }),
        "pending stop must not kill the agent: {events:?}"
    );
}

#[test]
fn crash_during_prompt_after_harness_switch_is_reported_1908() {
    let dir = scratch_dir("crash-harness-switch");
    let handle = "web/crash-harness-switch";
    let cursor_fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_cursor_sdk.mjs");
    with_test_cursor_sdk_module(&cursor_fixture, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        directory
            .acquire(handle, &dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        with_test_acp_program(&fake_acp_fixture(), || {
            with_test_acp_extra_args(&["--hold-prompt"], || {
                directory
                    .runtime_handle()
                    .block_on(directory.inner().reset_harness_context(
                        handle,
                        &dir,
                        AgentClient::Codex,
                        "auto",
                    ))
                    .expect("harness switch");
                assert_crash_during_prompt(&directory, handle, &dir);
            });
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn crash_during_prompt_after_clear_context_is_reported_1908() {
    let dir = scratch_dir("crash-clear-context");
    let handle = "web/crash-clear-context";
    let directory = BlockingSessionDirectory::new(dir.clone());
    with_test_acp_program(&fake_acp_fixture(), || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            directory
                .acquire(handle, &dir, "auto", AgentClient::Codex)
                .expect("acquire");
            directory
                .runtime_handle()
                .block_on(directory.inner().clear_context(handle, &dir))
                .expect("clear context");
            assert_crash_during_prompt(&directory, handle, &dir);
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn idle_crash_after_harness_switch_is_reported_1908() {
    let dir = scratch_dir("idle-crash-harness-switch");
    let handle = "web/idle-crash-harness-switch";
    let cursor_fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_cursor_sdk.mjs");
    with_test_cursor_sdk_module(&cursor_fixture, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        directory
            .acquire(handle, &dir, "auto", AgentClient::Cursor)
            .expect("acquire");
        with_test_acp_program(&fake_acp_fixture(), || {
            with_test_acp_extra_args(&["--hold-prompt"], || {
                directory
                    .runtime_handle()
                    .block_on(directory.inner().reset_harness_context(
                        handle,
                        &dir,
                        AgentClient::Codex,
                        "auto",
                    ))
                    .expect("harness switch");
                assert_idle_crash(&directory, handle);
            });
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn idle_crash_after_clear_context_is_reported_1908() {
    let dir = scratch_dir("idle-crash-clear-context");
    let handle = "web/idle-crash-clear-context";
    let directory = BlockingSessionDirectory::new(dir.clone());
    with_test_acp_program(&fake_acp_fixture(), || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            directory
                .acquire(handle, &dir, "auto", AgentClient::Codex)
                .expect("acquire");
            directory
                .runtime_handle()
                .block_on(directory.inner().clear_context(handle, &dir))
                .expect("clear context");
            assert_idle_crash(&directory, handle);
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pending_stop_does_not_kill_the_agent_after_clear_context_1909() {
    let dir = scratch_dir("pending-stop-clear-context");
    let handle = "web/pending-stop-clear-context";
    let proxy = write_drop_cancel_proxy(&dir);
    let directory = BlockingSessionDirectory::new(dir.clone());
    with_test_acp_program(&proxy, || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            directory
                .acquire(handle, &dir, "auto", AgentClient::Codex)
                .expect("acquire");
            assert_pending_stop_does_not_kill(
                &directory,
                handle,
                &dir,
                |directory, handle, dir| {
                    directory
                        .runtime_handle()
                        .block_on(directory.inner().clear_context(handle, dir))
                        .expect("clear context");
                },
            );
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pending_stop_does_not_kill_the_agent_after_restart_1909() {
    let dir = scratch_dir("pending-stop-restart");
    let handle = "web/pending-stop-restart";
    let proxy = write_drop_cancel_proxy(&dir);
    let directory = BlockingSessionDirectory::new(dir.clone());
    with_test_acp_program(&proxy, || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            directory
                .acquire(handle, &dir, "auto", AgentClient::Codex)
                .expect("acquire");
            assert_pending_stop_does_not_kill(
                &directory,
                handle,
                &dir,
                |directory, handle, dir| {
                    directory
                        .runtime_handle()
                        .block_on(directory.inner().restart_agent(handle, dir))
                        .expect("restart agent");
                },
            );
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

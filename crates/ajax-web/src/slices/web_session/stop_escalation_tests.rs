use std::path::{Path, PathBuf};
use std::time::Duration;

use ajax_core::models::AgentClient;

use crate::adapters::web_session_acp::{
    with_test_acp_extra_args, with_test_acp_program, with_test_claude_sdk_module,
};

use super::test_support::{self, BlockingSessionDirectory};
use super::SessionServerEvent;

const HANDLE: &str = "web/claude-stop";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_claude_sdk.mjs")
}

fn restarted_note(events: &[SessionServerEvent]) -> bool {
    events.iter().any(|event| {
        matches!(event, SessionServerEvent::Message { role, text, ..  }
            if role == "note" && text.contains("restarted"))
    })
}

fn agent_said(events: &[SessionServerEvent], expected: &str) -> bool {
    events.iter().any(|event| {
        matches!(event, SessionServerEvent::Message { role, text, ..  }
            if role == "agent" && text.contains(expected))
    })
}

fn cancelled_turn_ends(events: &[SessionServerEvent]) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(event, SessionServerEvent::TurnEnd { stop_reason }
                if stop_reason.as_deref() == Some("cancelled"))
        })
        .count()
}

#[test]
fn stop_kills_a_turn_that_ignores_interrupt() {
    with_test_claude_sdk_module(&fixture(), || {
        let state_dir = test_support::scratch_dir("claude-stop");
        let dir = BlockingSessionDirectory::new(state_dir.clone());
        let worktree = state_dir.join("wt");
        std::fs::create_dir_all(&worktree).expect("create worktree dir");
        dir.acquire(HANDLE, &worktree, "auto", AgentClient::Claude)
            .expect("acquire must succeed");
        dir.submit_prompt_with_id(HANDLE, "p1".into(), "please WEDGE".into())
            .expect("submit p1");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(10), |events| {
            agent_said(events, "wedged")
        });

        dir.cancel(HANDLE, true).expect("cancel");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(4), |events| {
            cancelled_turn_ends(events) == 1
        });
        let (events, _) = dir.read_from(HANDLE, 0);
        assert!(
            restarted_note(&events),
            "a forced stop must say the agent was restarted: {events:?}"
        );

        dir.submit_prompt_with_id(HANDLE, "p2".into(), "hello".into())
            .expect("submit p2 after the forced stop");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(10), |events| {
            agent_said(events, "ok")
        });
    });
}

#[test]
fn stop_kills_an_acp_turn_that_ignores_session_cancel() {
    let state_dir = test_support::scratch_dir("acp-stop");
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
            fixture = serde_json::to_string(&test_support::fake_acp_fixture()).unwrap(),
        ),
    )
    .expect("write cancel-dropping proxy");
    let dir = BlockingSessionDirectory::new(state_dir.clone());
    with_test_acp_program(&proxy, || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            dir.acquire(HANDLE, &state_dir, "auto", AgentClient::Cursor)
                .expect("acquire");
            let first_child = dir.child_id(HANDLE);
            dir.submit_prompt_with_id(HANDLE, "p1".into(), "first".into())
                .expect("submit p1");
            test_support::pump_until(&dir, HANDLE, Duration::from_secs(10), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, SessionServerEvent::PromptAccepted { .. }))
            });

            dir.cancel(HANDLE, true).expect("cancel");
            test_support::pump_until(&dir, HANDLE, Duration::from_secs(4), |events| {
                cancelled_turn_ends(events) == 1 && restarted_note(events)
            });
            let second_child = dir.child_id(HANDLE);
            assert!(second_child.is_some(), "agent must be respawned");
            assert_ne!(
                first_child, second_child,
                "the stuck agent must be replaced"
            );
        });
    });
    let _ = std::fs::remove_dir_all(state_dir);
}

#[test]
fn stop_kills_a_harness_started_turn_that_ignores_interrupt() {
    let state_dir = test_support::scratch_dir("claude-unprompted-stop");
    let wrapper = state_dir.join("endless-wakeup.mjs");
    std::fs::write(
        &wrapper,
        format!(
            "import * as fake from {fixture};\n\
             export const getSessionInfo = fake.getSessionInfo;\n\
             export function query(args) {{\n\
               const q = fake.query(args);\n\
               const inner = q[Symbol.asyncIterator]();\n\
               let woke = false;\n\
               q[Symbol.asyncIterator] = () => ({{ async next() {{\n\
                 if (woke) {{\n\
                   await new Promise((resolve) => setTimeout(resolve, 40));\n\
                   return {{ done: false, value: {{ type: 'stream_event', parent_tool_use_id: null,\n\
                     event: {{ type: 'content_block_delta', index: 0, delta: {{ type: 'text_delta', text: 'wake' }} }} }} }};\n\
                 }}\n\
                 const item = await inner.next();\n\
                 if (item.value?.type === 'result') woke = true;\n\
                 return item;\n\
               }} }});\n\
               q.interrupt = () => new Promise(() => {{}});\n\
               return q;\n\
             }}\n",
            fixture = serde_json::to_string(&fixture().to_string_lossy()).unwrap(),
        ),
    )
    .expect("write endless wakeup sdk");
    with_test_claude_sdk_module(&wrapper, || {
        let dir = BlockingSessionDirectory::new(state_dir.clone());
        let worktree = state_dir.join("wt");
        std::fs::create_dir_all(&worktree).expect("create worktree dir");
        dir.acquire(HANDLE, &worktree, "auto", AgentClient::Claude)
            .expect("acquire must succeed");
        dir.submit_prompt_with_id(HANDLE, "p1".into(), "hello".into())
            .expect("submit p1");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(10), |events| {
            agent_said(events, "wake")
        });

        dir.cancel(HANDLE, true).expect("cancel");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(4), |events| {
            cancelled_turn_ends(events) == 1 && restarted_note(events)
        });
    });
    let _ = std::fs::remove_dir_all(state_dir);
}

#[test]
fn stop_and_send_follow_up_is_not_killed_by_the_stop_deadline() {
    with_test_claude_sdk_module(&fixture(), || {
        let state_dir = test_support::scratch_dir("claude-stop-and-send");
        let dir = BlockingSessionDirectory::new(state_dir.clone());
        let worktree = state_dir.join("wt");
        std::fs::create_dir_all(&worktree).expect("create worktree dir");
        dir.acquire(HANDLE, &worktree, "auto", AgentClient::Claude)
            .expect("acquire must succeed");
        dir.submit_prompt_with_id(HANDLE, "p1".into(), "please SLOW down".into())
            .expect("submit p1");
        dir.submit_prompt_with_id(HANDLE, "p2".into(), "SLOW follow-up".into())
            .expect("queue p2");
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(10), |events| {
            agent_said(events, "tick")
        });

        dir.cancel(HANDLE, true).expect("cancel");
        let follow_up_child = dir.child_id(HANDLE);
        test_support::pump_until(&dir, HANDLE, Duration::from_secs(10), |events| {
            events.iter().any(|event| {
                matches!(event, SessionServerEvent::PromptAccepted { client_message_id }
                    if client_message_id == "p2")
            })
        });
        std::thread::sleep(Duration::from_secs(4));
        dir.pump(HANDLE);
        let (events, _) = dir.read_from(HANDLE, 0);
        assert!(
            !restarted_note(&events),
            "the follow-up turn must not be force-stopped: {events:?}"
        );
        assert_eq!(cancelled_turn_ends(&events), 1);
        assert_eq!(dir.child_id(HANDLE), follow_up_child);
        dir.cancel(HANDLE, false).expect("stop the follow-up");
    });
}

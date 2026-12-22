use std::path::Path;
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{ContentBlock, TextContent};
use ajax_core::models::AgentClient;

use crate::adapters::web_session_acp::{
    with_test_acp_program, with_test_claude_sdk_module, with_test_cursor_sdk_module,
    with_test_pi_program, LaunchPolicy, SessionClient,
};

use super::acp_drain::{drain_acp_events, PromptTerminal, PromptTerminalOutcome};
use super::acp_usage::UsageDeduper;
use super::{test_support, SessionServerEvent};

const CONTRACT_ROWS: [(&str, AgentClient); 4] = [
    ("acp", AgentClient::Codex),
    ("pi-rpc", AgentClient::Pi),
    ("claude-sdk", AgentClient::Claude),
    ("cursor-sdk", AgentClient::Cursor),
];

fn fixture(file: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(file)
}

fn with_agent_fixture(agent: AgentClient, body: &dyn Fn()) {
    match agent {
        AgentClient::Codex => with_test_acp_program(&test_support::fake_acp_fixture(), body),
        AgentClient::Pi => with_test_pi_program(&fixture("fake_pi_rpc.js"), &[], body),
        AgentClient::Claude => with_test_claude_sdk_module(&fixture("fake_claude_sdk.mjs"), body),
        AgentClient::Cursor => with_test_cursor_sdk_module(&fixture("fake_cursor_sdk.mjs"), body),
        AgentClient::Other => unreachable!(),
    }
}

fn run_contract(name: &str, agent: AgentClient) {
    let work_dir = test_support::scratch_dir(&format!("harness-contract-{name}"));
    let (mut client, _report) = SessionClient::spawn_with_operator_pin(
        agent,
        &work_dir,
        "default",
        None,
        LaunchPolicy::default(),
    )
    .unwrap_or_else(|err| panic!("{name}: spawn_with_operator_pin must succeed: {err}"));
    assert!(!client.session_id().is_empty(), "{name}: session id set");
    assert!(client.child_pid().is_some(), "{name}: child pid live");

    let request_id = client
        .begin_prompt(&[ContentBlock::Text(TextContent::new("hello"))])
        .unwrap_or_else(|err| panic!("{name}: begin_prompt must succeed: {err}"));

    let mut deduper = UsageDeduper::default();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut events: Vec<SessionServerEvent> = Vec::new();
    let mut terminals: Vec<PromptTerminal> = Vec::new();
    while terminals.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
        let outcome = drain_acp_events(&client, &mut deduper);
        if outcome.host_exited {
            break;
        }
        events.extend(outcome.events);
        terminals.extend(outcome.prompt_terminals);
    }
    if terminals.is_empty() {
        panic!(
            "{name}: no prompt terminal within 10s (events: {})",
            events.len()
        );
    }

    assert_eq!(terminals.len(), 1, "{name}: one terminal only");
    assert_eq!(terminals[0].request_id, request_id, "{name}: request id");
    assert_eq!(terminals[0].outcome, PromptTerminalOutcome::Success);
    assert!(events.iter().any(|event| {
        matches!(event, SessionServerEvent::Message { role, ..  } if role == "agent")
    }));
    assert!(!client.prompt_in_flight(), "{name}: prompt in flight");

    let cancel = client
        .cancel()
        .unwrap_or_else(|err| panic!("{name}: idle cancel must succeed: {err}"));
    assert!(
        cancel.permissions.is_empty() && cancel.elicitations.is_empty(),
        "{name}: cancel for an idle prompt reports nothing pending (issue 1272)"
    );

    assert!(client.shutdown().is_none(), "{name}: shutdown none");
    assert!(client.detach().is_none(), "{name}: detach none");

    let _ = std::fs::remove_dir_all(&work_dir);
}

#[test]
fn harness_execution_contract_rows_follow_core_session_contract() {
    for (name, agent) in CONTRACT_ROWS {
        with_agent_fixture(agent, &|| run_contract(name, agent));
    }
}

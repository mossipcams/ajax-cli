use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{ContentBlock, TextContent};
use ajax_core::models::AgentClient;

use crate::adapters::program::{global_npm_root, resolve_program};
use crate::adapters::web_session_acp::{
    with_test_claude_sdk_module, with_test_cursor_sdk_module, with_test_pi_program,
    with_test_restore_timeout, LaunchPolicy, NeutralConfigCategory, NeutralConfigKind,
    SessionClient, SessionConfigValue, RESTORE_HANDSHAKE_TIMEOUT,
};

use super::acp_drain::{drain_acp_events, PromptTerminal, PromptTerminalOutcome};
use super::acp_usage::UsageDeduper;
use super::{test_support, SessionServerEvent};

const TURN_BUDGET: Duration = Duration::from_secs(240);
const CANCEL_AFTER: Duration = Duration::from_secs(6);
const SECRET_NOTES: &str = "the secret word is pineapple\n";
const TOOL_PROMPT: &str = "Using your tools, briefly: run the shell command `echo probe-ok`, \
    read notes.txt, and create out.txt containing 'written'. Then reply with the secret word \
    from notes.txt.";
const TASK_PROMPT: &str = "Use the TaskCreate tool to create two tasks: 'read notes.txt' and \
    'write out.txt'. Then reply with just: tasks-created";
const LONG_PROMPT: &str = "Write the numbers 1 to 400, one per line, no tools.";
const CLAUDE_SDK: &str = "@anthropic-ai/claude-agent-sdk/sdk.mjs";
const CURSOR_SDK: &str = "@cursor/sdk/dist/esm/index.js";

type Harness = (&'static str, AgentClient);

const HARNESSES: [Harness; 4] = [
    ("claude", AgentClient::Claude),
    ("pi", AgentClient::Pi),
    ("cursor", AgentClient::Cursor),
    ("codex", AgentClient::Codex),
];

fn selected_harnesses() -> Vec<Harness> {
    let spec = std::env::var("AJAX_LIVE_HARNESS").unwrap_or_else(|_| "claude,pi,codex".into());
    spec.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| {
            *HARNESSES
                .iter()
                .find(|(label, _)| *label == name)
                .unwrap_or_else(|| {
                    panic!(
                        "unknown AJAX_LIVE_HARNESS entry `{name}`: use claude, pi, cursor or codex"
                    )
                })
        })
        .collect()
}

fn npm_package(relative: &str) -> PathBuf {
    let root =
        global_npm_root().unwrap_or_else(|| panic!("global npm root not found; is npm installed?"));
    let path = root.join(relative);
    assert!(path.is_file(), "{} missing", path.display());
    path
}

fn with_real_harness<R>(harness: Harness, run: impl FnOnce() -> R) -> R {
    match harness.0 {
        "claude" => with_test_claude_sdk_module(&npm_package(CLAUDE_SDK), run),
        "cursor" => with_test_cursor_sdk_module(&npm_package(CURSOR_SDK), run),
        "pi" => {
            let pi = resolve_program("pi").unwrap_or_else(|| panic!("`pi` is not on PATH"));
            with_test_pi_program(&pi, &[], run)
        }
        _ => run(),
    }
}

struct Turn {
    label: &'static str,
    events: Vec<SessionServerEvent>,
    terminals: Vec<PromptTerminal>,
}

impl Turn {
    fn all_events(&self) -> impl Iterator<Item = &SessionServerEvent> {
        self.events
            .iter()
            .chain(self.terminals.iter().flat_map(|t| t.events.iter()))
    }

    fn outcome(&self) -> PromptTerminalOutcome {
        self.terminals[0].outcome
    }

    fn stop_reason(&self) -> Option<&str> {
        self.all_events().find_map(|event| match event {
            SessionServerEvent::TurnEnd { stop_reason } => stop_reason.as_deref(),
            _ => None,
        })
    }

    fn assert_success(&self) {
        assert_eq!(
            self.outcome(),
            PromptTerminalOutcome::Success,
            "{}: no Success terminal",
            self.label
        );
    }

    fn assert_tool_call(&self) {
        let found = self
            .all_events()
            .any(|e| matches!(e, SessionServerEvent::ToolCall { .. }));
        assert!(found, "{}: no tool_call event", self.label);
    }

    fn assert_plan(&self) {
        let found = self
            .all_events()
            .any(|e| matches!(e, SessionServerEvent::Plan { .. }));
        assert!(found, "{}: no plan event", self.label);
    }

    fn assert_agent_message(&self) {
        let found = self.all_events().any(
            |event| matches!(event, SessionServerEvent::Message { role, ..  } if role == "agent"),
        );
        assert!(found, "{}: no agent message", self.label);
    }
}

fn print_transcript(turn: &Turn) {
    for event in turn.all_events() {
        match event {
            SessionServerEvent::Message { role, text, .. } => println!("  [{role}] {text}"),
            other => println!("  {}", serde_json::to_string(other).unwrap_or_default()),
        }
    }
}

struct LiveSession {
    label: &'static str,
    client: SessionClient,
    deduper: UsageDeduper,
}

impl LiveSession {
    fn start(label: &'static str, client: SessionClient) -> LiveSession {
        LiveSession {
            label,
            client,
            deduper: UsageDeduper::default(),
        }
    }

    fn turn(&mut self, text: &str, cancel_after: Option<Duration>) -> Turn {
        let label = self.label;
        println!("\n=== {label}: {text}");
        let request_id = self
            .client
            .begin_prompt(&[ContentBlock::Text(TextContent::new(text))])
            .unwrap_or_else(|err| panic!("{label}: begin_prompt failed: {err}"));
        let started = Instant::now();
        let mut cancel_pending = cancel_after;
        let mut turn = Turn {
            label,
            events: Vec::new(),
            terminals: Vec::new(),
        };
        while turn.terminals.is_empty() {
            assert!(started.elapsed() <= TURN_BUDGET);
            std::thread::sleep(Duration::from_millis(50));
            if cancel_pending.is_some_and(|after| started.elapsed() >= after) {
                cancel_pending = None;
                self.client
                    .cancel()
                    .unwrap_or_else(|err| panic!("{label}: cancel failed: {err}"));
            }
            let out = drain_acp_events(&self.client, &mut self.deduper);
            assert!(!out.host_exited, "{label}: host exited mid-turn");
            turn.events.extend(out.events);
            turn.terminals.extend(out.prompt_terminals);
        }
        assert_eq!(turn.terminals.len(), 1, "{label}: one terminal expected");
        assert_eq!(
            turn.terminals[0].request_id, request_id,
            "{label}: the terminal belongs to another prompt"
        );
        print_transcript(&turn);
        println!("  terminal: {:?}", turn.outcome());
        turn
    }

    fn resume(mut self, agent: AgentClient, dir: &Path) -> LiveSession {
        let label = self.label;
        let session_id = self.client.session_id().to_string();
        self.client.shutdown();
        let restore = RESTORE_HANDSHAKE_TIMEOUT.as_millis() as u64;
        let spawn = || {
            SessionClient::spawn_with_operator_pin(
                agent,
                dir,
                "default",
                Some(&session_id),
                LaunchPolicy::default(),
            )
        };
        let (client, _) = with_test_restore_timeout(restore, spawn)
            .unwrap_or_else(|err| panic!("{label}: resume failed: {err}"));
        assert_eq!(
            client.session_id(),
            session_id,
            "{label}: resume changed the id"
        );
        LiveSession::start(label, client)
    }
}

fn check_harness(harness: Harness) {
    let (label, agent) = harness;
    let dir = test_support::scratch_dir(&format!("live-harness-{label}"));
    std::fs::write(dir.join("notes.txt"), SECRET_NOTES).expect("write notes.txt");
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .expect("run git init");
    assert!(git.success(), "{label}: git init failed");
    let (client, report) = SessionClient::spawn_with_operator_pin(
        agent,
        &dir,
        "default",
        None,
        LaunchPolicy::default(),
    )
    .unwrap_or_else(|err| panic!("{label}: spawn failed: {err}"));
    assert!(!client.session_id().is_empty(), "{label}: empty session id");
    let mut session = LiveSession::start(label, client);

    let tools = session.turn(TOOL_PROMPT, None);
    tools.assert_success();
    tools.assert_tool_call();
    if label == "claude" {
        let plan = session.turn(TASK_PROMPT, None);
        plan.assert_success();
        plan.assert_plan();
        session.turn("/context", None).assert_agent_message();
    }
    let cancelled = session.turn(LONG_PROMPT, Some(CANCEL_AFTER));
    let stopped = cancelled.outcome() == PromptTerminalOutcome::Cancelled
        && cancelled.stop_reason() == Some("cancelled");
    assert!(
        stopped || cancelled.outcome() == PromptTerminalOutcome::Success,
        "{label}: cancelled turn must end Cancelled with stopReason \"cancelled\" \
         (or Success if the model finished first); got {:?} {:?}",
        cancelled.outcome(),
        cancelled.stop_reason()
    );
    session
        .turn("Reply with just: still-alive", None)
        .assert_success();

    let switches = report
        .config_options
        .unwrap_or_default()
        .into_iter()
        .filter(|option| !matches!(option.category, Some(NeutralConfigCategory::Model)))
        .filter_map(|option| {
            let NeutralConfigKind::Select {
                current_value,
                choices,
            } = option.kind
            else {
                return None;
            };
            let other = choices
                .into_iter()
                .find(|choice| choice.value != current_value)?;
            Some((option.id, other.value))
        });
    for (id, value) in switches {
        let select = SessionConfigValue::Select(value);
        let applied = session.client.apply_config_option(&id, select);
        let outcome = applied.unwrap_or_else(|err| panic!("{label}: set {id} failed: {err}"));
        assert!(outcome.error.is_none(), "{label}: {id} switch failed");
    }

    let mut resumed = session.resume(agent, &dir);
    resumed
        .turn("Reply with just: resumed", None)
        .assert_success();
    resumed.client.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "drives the real installed harnesses; see module docs for the run command"]
fn live_harness_parity() {
    let mut failures = Vec::new();
    for harness in selected_harnesses() {
        let run = AssertUnwindSafe(|| with_real_harness(harness, || check_harness(harness)));
        if let Err(payload) = catch_unwind(run) {
            let text: Option<&str> = payload.downcast_ref::<String>().map(String::as_str);
            let text = text.or_else(|| payload.downcast_ref::<&str>().copied());
            failures.push(format!("{}: {}", harness.0, text.unwrap_or("panicked")));
        }
    }
    assert!(
        failures.is_empty(),
        "live harness parity failed:\n{}",
        failures.join("\n")
    );
}

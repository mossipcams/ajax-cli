use std::path::{Path, PathBuf};
use std::time::Duration;

use super::agent_event::{AgentEvent, NativeCommand, NativeEvent};
use super::claude_sdk_client::{
    adopted_selection, sidecar_launch_args, ClaudeSdkClient, DEFAULT_EFFORT, EFFORT_LEVELS,
};

const TIMEOUT: Duration = Duration::from_secs(10);

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fake_sdk_path() -> PathBuf {
    manifest_dir().join("tests/fixtures/fake_claude_sdk.mjs")
}

fn spawn_client(model: Option<&str>, resume: Option<&str>) -> ClaudeSdkClient {
    let sidecar = manifest_dir().join("sidecar/claude_sdk_sidecar.mjs");
    ClaudeSdkClient::spawn(
        Path::new("node"),
        &[
            sidecar.to_string_lossy().into_owned(),
            "--sdk-module".to_string(),
            fake_sdk_path().to_string_lossy().into_owned(),
        ],
        manifest_dir(),
        model,
        resume,
        TIMEOUT,
    )
    .expect("claude sdk sidecar must spawn against the fake fixture (is node installed?)")
}

fn collect_until_finished(client: &ClaudeSdkClient) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    loop {
        let event = client
            .core()
            .wait_event(TIMEOUT)
            .expect("event before RequestFinished");
        let finished = matches!(event, AgentEvent::Native(NativeEvent::TurnFinished { .. }));
        events.push(event);
        if finished {
            return events;
        }
    }
}

fn wait_for_agent_text(client: &ClaudeSdkClient) {
    loop {
        let event = client
            .core()
            .wait_event(TIMEOUT)
            .expect("event while waiting for agent text");
        if matches!(&event, AgentEvent::Native(NativeEvent::AgentText(_))) {
            break;
        }
    }
}

fn select_current(options: &[super::NeutralConfigOption], id: &str) -> String {
    let option = options
        .iter()
        .find(|option| option.id == id)
        .unwrap_or_else(|| panic!("config option {id} must be advertised"));
    match &option.kind {
        super::NeutralConfigKind::Select { current_value, .. } => current_value.clone(),
        other => panic!("config option {id} must be a select, got {other:?}"),
    }
}

fn finish_pair(events: &[AgentEvent]) -> (&u64, &str) {
    let AgentEvent::Native(NativeEvent::TurnFinished {
        request_id,
        result: Ok(stop),
    }) = events.last().expect("finished")
    else {
        panic!("expected finish");
    };
    (request_id, stop.as_str())
}

fn spawn_wrapped_usage_sdk(label: &str, usage: &str) -> ClaudeSdkClient {
    let wrapper = std::env::temp_dir().join(format!(
        "ajax-claude-usage-{label}-{}.mjs",
        std::process::id()
    ));
    std::fs::write(
        &wrapper,
        format!(
            "import * as fake from {};\nexport const query = (args) => {{\n  const q = fake.query(args);\n  q.getContextUsage = async () => {usage};\n  return q;\n}};\nexport const getSessionInfo = fake.getSessionInfo;\n",
            serde_json::to_string(&fake_sdk_path().to_string_lossy()).unwrap(),
        ),
    )
    .expect("write wrapped sdk module");
    let sidecar = manifest_dir().join("sidecar/claude_sdk_sidecar.mjs");
    let client = ClaudeSdkClient::spawn(
        Path::new("node"),
        &[
            sidecar.to_string_lossy().into_owned(),
            "--sdk-module".to_string(),
            wrapper.to_string_lossy().into_owned(),
        ],
        manifest_dir(),
        None,
        None,
        TIMEOUT,
    )
    .expect("wrapped sdk spawn");
    let _ = std::fs::remove_file(&wrapper);
    client
}

fn error_result_sidecar() -> &'static str {
    r#"
const readline = require("node:readline");
const send = (record) => process.stdout.write(JSON.stringify(record) + "\n");
readline.createInterface({ input: process.stdin }).on("line", (line) => {
  const cmd = JSON.parse(line);
  if (cmd.type === "init") {
    send({ type: "response", id: cmd.id, success: true,
      data: { sessionId: "error-session", models: [], commands: [], initialization: {} } });
  } else if (cmd.type === "prompt") {
    send({ type: "response", id: cmd.id, success: true, data: { disposition: "started" } });
    send({ type: "result", subtype: "success", is_error: true,
      result: "API Error: overloaded", stop_reason: null });
  } else {
    send({ type: "response", id: cmd.id, success: true, data: null });
  }
});
"#
}

#[test]
fn spawn_handshake_model_resume_shutdown_and_commands() {
    let client = spawn_client(None, None);
    let session_id = client.core().session_id();
    assert_eq!(session_id.len(), 36, "uuid session id length");
    assert!(
        session_id.contains('-'),
        "uuid session id must contain a hyphen"
    );
    let options = client.config_options();
    assert_eq!(options.len(), 2);
    for (id, category, current, values) in [
        (
            "model",
            super::NeutralConfigCategory::Model,
            "default",
            vec!["default", "haiku"],
        ),
        (
            "effort",
            super::NeutralConfigCategory::ThoughtLevel,
            DEFAULT_EFFORT,
            EFFORT_LEVELS.map(|level| level).to_vec(),
        ),
    ] {
        let option = options
            .iter()
            .find(|option| option.id == id)
            .unwrap_or_else(|| panic!("{id} option"));
        assert_eq!(option.category, Some(category));
        assert_eq!(select_current(&options, id), current);
        let got: Vec<&str> = match &option.kind {
            super::NeutralConfigKind::Select { choices, .. } => {
                choices.iter().map(|choice| choice.value.as_str()).collect()
            }
            other => panic!("{id} select expected, got {other:?}"),
        };
        assert_eq!(got, values);
    }
    assert_eq!(
        client.core().take_available_commands(),
        [NativeCommand {
            name: "compact".to_string(),
            description: "Compact the conversation".to_string(),
            input_hint: None,
        }],
        "the fake SDK fixture advertises exactly one command"
    );
    assert!(
        client.core().take_available_commands().is_empty(),
        "the second take must not re-deliver the handshake commands"
    );
    client.set_model("haiku").expect("set_model");
    assert_eq!(client.applied_model(), "haiku");
    assert_eq!(select_current(&client.config_options(), "model"), "haiku");
    client.set_effort("xhigh").expect("set_effort");
    assert_eq!(select_current(&client.config_options(), "effort"), "xhigh");
    let err = client
        .set_effort("bogus")
        .expect_err("unknown effort level must fail");
    assert!(err.contains("unknown effort level"), "error text: {err}");
    assert_eq!(
        select_current(&client.config_options(), "effort"),
        "xhigh",
        "failed set_effort must not change the option"
    );
    assert_eq!(client.core().shutdown(), Some(session_id));
    assert_eq!(client.core().shutdown(), None);
    assert!(client.core().host_exited());
    let haiku_client = spawn_client(Some("haiku"), None);
    assert_eq!(haiku_client.applied_model(), "haiku");
    assert_eq!(
        select_current(&haiku_client.config_options(), "model"),
        "haiku"
    );
    assert_eq!(spawn_client(None, Some("r-1")).core().session_id(), "r-1");
}

#[test]
fn sidecar_args_embedded_launch_and_error_result_1275() {
    let args = sidecar_launch_args(None);
    assert_eq!(args.len(), 3);
    assert_eq!(args[0], "--input-type=module");
    assert_eq!(args[1], "-e");
    assert!(args[2].contains("resolveSdk"), "embedded script: {args:?}");
    let args = sidecar_launch_args(Some("/x"));
    assert_eq!(&args[args.len() - 3..], &["--", "--sdk-module", "/x"]);

    let client = ClaudeSdkClient::spawn(
        Path::new("node"),
        &sidecar_launch_args(Some(&fake_sdk_path().to_string_lossy())),
        manifest_dir(),
        None,
        None,
        TIMEOUT,
    )
    .expect("sidecar must launch via the production embedded-script path (is node installed?)");
    let id = client.core().begin_prompt("hello").expect("begin_prompt");
    let events = collect_until_finished(&client);
    let (finished_id, stop) = finish_pair(&events);
    assert_eq!(*finished_id, id);
    assert_eq!(stop, "end_turn");
    assert!(!client.core().prompt_in_flight());

    let client = ClaudeSdkClient::spawn(
        Path::new("node"),
        &["-e".to_string(), error_result_sidecar().to_string()],
        manifest_dir(),
        None,
        None,
        TIMEOUT,
    )
    .expect("inline fake sidecar must spawn (is node installed?)");
    let id = client.core().begin_prompt("hello").expect("begin_prompt");
    match collect_until_finished(&client).last().expect("finished") {
        AgentEvent::Native(NativeEvent::TurnFinished {
            request_id,
            result: Err(message),
        }) => {
            assert_eq!(*request_id, id);
            assert!(
                message.contains("API Error: overloaded"),
                "failure must carry the provider text: {message}"
            );
        }
        other => panic!("error result must finish the prompt as failed, got {other:?}"),
    }
    assert!(!client.core().prompt_in_flight());
}

#[test]
fn prompt_and_context_usage_cases_issue_1334() {
    let client = spawn_client(None, None);
    assert_eq!(
        client.core().begin_prompt("hello").expect("begin_prompt"),
        1
    );
    let events = collect_until_finished(&client);
    assert_eq!(
        events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Native(NativeEvent::AgentText(text)) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["ok"]
    );
    let usage_index = events
        .iter()
        .position(|event| matches!(event, AgentEvent::Native(NativeEvent::Usage { .. })))
        .expect("a UsageUpdate must arrive: {events:?}");
    assert!(events
        .iter()
        .skip(usage_index + 1)
        .all(|event| { !matches!(event, AgentEvent::Native(NativeEvent::Usage { .. })) }));
    let AgentEvent::Native(NativeEvent::Usage { used, size }) = &events[usage_index] else {
        panic!("usage slot");
    };
    assert_eq!(*size, 200000);
    assert!(*used > 0, "usage.used must be non-zero: {used}");
    assert_eq!((*used, *size), (25730, 200000));
    let finish_index = events
        .iter()
        .rposition(|event| matches!(event, AgentEvent::Native(NativeEvent::TurnFinished { .. })))
        .expect("RequestFinished must arrive");
    assert!(usage_index < finish_index);
    let (finished_id, stop) = finish_pair(&events);
    assert_eq!(*finished_id, 1);
    assert_eq!(stop, "end_turn");
    assert!(!client.core().prompt_in_flight());
    for (label, usage) in [
        (
            "throws",
            "(() => { throw new Error(\"usage unavailable\"); })()",
        ),
        ("zero", "({ totalTokens: 0, maxTokens: 0 })"),
        ("missing", "({})"),
    ] {
        let client = spawn_wrapped_usage_sdk(label, usage);
        assert_eq!(
            client.core().begin_prompt("hello").expect("begin_prompt"),
            1
        );
        let events = collect_until_finished(&client);
        assert!(events
            .iter()
            .all(|event| { !matches!(event, AgentEvent::Native(NativeEvent::Usage { .. })) }));
        let unknown_index = events
            .iter()
            .position(|event| matches!(event, AgentEvent::Native(NativeEvent::UsageUnknown)))
            .unwrap_or_else(|| panic!("{label}: a UsageUnknown must arrive: {events:?}"));
        let finish_index = events
            .iter()
            .rposition(|event| {
                matches!(event, AgentEvent::Native(NativeEvent::TurnFinished { .. }))
            })
            .expect("RequestFinished must arrive");
        assert!(unknown_index < finish_index, "{label}: usage before finish");
    }
}

#[test]
fn cancel_abort_busy_and_sdk_initiated_cases() {
    let client = spawn_client(None, None);
    assert_eq!(
        client
            .core()
            .begin_prompt("please SLOW down")
            .expect("begin_prompt"),
        1
    );
    wait_for_agent_text(&client);
    client.core().cancel().expect("cancel in-flight");
    let events = collect_until_finished(&client);
    let (finished_id, stop) = finish_pair(&events);
    assert_eq!(*finished_id, 1);
    assert_eq!(stop, "cancelled");
    assert_eq!(
        client.core().begin_prompt("hello").expect("second prompt"),
        2
    );
    let events = collect_until_finished(&client);
    let (finished_id, stop) = finish_pair(&events);
    assert_eq!(*finished_id, 2);
    assert_eq!(stop, "end_turn");
    assert!(!client.core().prompt_in_flight());

    let client = spawn_client(None, None);
    assert_eq!(
        client
            .core()
            .begin_prompt("please SLOW down")
            .expect("busy"),
        1
    );
    wait_for_agent_text(&client);
    assert!(!client
        .core()
        .begin_prompt("again")
        .expect_err("second prompt while one is in flight must fail")
        .is_empty());
    client.core().cancel().expect("cancel in-flight");
    collect_until_finished(&client);
    assert!(!client
        .core()
        .cancel()
        .expect_err("cancel with no active run must fail")
        .is_empty());

    let client = spawn_client(None, None);
    assert_eq!(
        client.core().begin_prompt("please WEDGE").expect("wedge"),
        1
    );
    wait_for_agent_text(&client);
    let _ = client.core().cancel();
    loop {
        let event = client.core().wait_event(TIMEOUT).unwrap_or_else(|| {
            panic!("Stop must end a wedged turn within TIMEOUT; harness never answered interrupt")
        });
        if let AgentEvent::Native(NativeEvent::TurnFinished { request_id, .. }) = &event {
            assert_eq!(*request_id, 1);
            break;
        }
    }
    let deadline = std::time::Instant::now() + TIMEOUT;
    while !client.core().host_exited() {
        if std::time::Instant::now() >= deadline {
            panic!("sidecar must exit after wedged stop recovery");
        }
        let _ = client.core().wait_event(Duration::from_millis(50));
    }

    let client = spawn_client(None, None);
    client.core().begin_prompt("WAKEUP go").expect("wakeup");
    collect_until_finished(&client);
    assert!(!client.core().prompt_in_flight());
    wait_for_agent_text(&client);
    client
        .core()
        .cancel()
        .expect("Stop during an SDK-initiated turn must reach the harness");
}

#[test]
fn adopted_client_restores_stored_pin_issue_1815() {
    for (pin, model, effort) in [
        ("default|effort=xhigh", "default", "xhigh"),
        ("haiku|effort=low", "haiku", "low"),
        ("auto", "default", DEFAULT_EFFORT),
        ("default|effort=bogus", "default", DEFAULT_EFFORT),
        ("", "default", DEFAULT_EFFORT),
    ] {
        assert_eq!(
            adopted_selection(pin),
            (model.to_string(), effort.to_string()),
            "issue #1815: adopted Claude session must show the stored pin {pin:?}"
        );
    }
}

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::agent_event::{AgentEvent, NativeEvent};
use super::cursor_sdk_client::{sidecar_launch_args, CursorSdkClient};

const TIMEOUT: Duration = Duration::from_secs(10);
const FIXTURE: &str = "tests/fixtures/fake_cursor_sdk.mjs";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ajax-cursor-sdk-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn try_spawn_with_sdk(
    cwd: &Path,
    sdk_module: &Path,
    model: Option<&str>,
    resume: Option<&str>,
    policy: super::launch_policy::LaunchPolicy,
) -> Result<CursorSdkClient, String> {
    let args = vec![
        manifest()
            .join("sidecar/cursor_sdk_sidecar.mjs")
            .to_string_lossy()
            .into_owned(),
        "--sdk-module".to_string(),
        sdk_module.to_string_lossy().into_owned(),
    ];
    CursorSdkClient::spawn_policy(
        Path::new("node"),
        &args,
        cwd,
        model,
        resume,
        TIMEOUT,
        policy,
    )
}

fn spawn_with_sdk(
    cwd: &Path,
    sdk_module: &Path,
    model: Option<&str>,
    resume: Option<&str>,
) -> CursorSdkClient {
    try_spawn_with_sdk(
        cwd,
        sdk_module,
        model,
        resume,
        super::launch_policy::LaunchPolicy::default(),
    )
    .expect("spawn session")
}

fn try_spawn_in(
    cwd: &Path,
    model: Option<&str>,
    resume: Option<&str>,
    policy: super::launch_policy::LaunchPolicy,
) -> Result<CursorSdkClient, String> {
    try_spawn_with_sdk(cwd, &manifest().join(FIXTURE), model, resume, policy)
}

fn spawn_in(cwd: &Path, model: Option<&str>, resume: Option<&str>) -> CursorSdkClient {
    try_spawn_in(
        cwd,
        model,
        resume,
        super::launch_policy::LaunchPolicy::default(),
    )
    .expect("spawn session")
}

fn drain_turn(client: &CursorSdkClient) -> Vec<NativeEvent> {
    let started = Instant::now();
    let mut events = Vec::new();
    while started.elapsed() < TIMEOUT {
        if let Some(AgentEvent::Native(event)) = client.core().wait_event(Duration::from_millis(50))
        {
            let done = matches!(
                event,
                NativeEvent::TurnFinished { .. } | NativeEvent::TurnRateLimited { .. }
            );
            events.push(event);
            if done {
                break;
            }
        }
    }
    events
}

fn with_client(
    name: &str,
    model: Option<&str>,
    resume: Option<&str>,
    f: impl FnOnce(&CursorSdkClient),
) {
    let client = spawn_in(&scratch(name), model, resume);
    f(&client);
    client.core().shutdown();
}

fn option_ids(client: &CursorSdkClient) -> Vec<String> {
    client.config_options().into_iter().map(|o| o.id).collect()
}

fn select_view(client: &CursorSdkClient, id: &str) -> Option<(String, Vec<(String, String)>)> {
    let option = client.config_options().into_iter().find(|o| o.id == id)?;
    match option.kind {
        super::NeutralConfigKind::Select {
            current_value,
            choices,
        } => Some((
            current_value,
            choices.into_iter().map(|c| (c.value, c.name)).collect(),
        )),
        _ => None,
    }
}

#[test]
fn cursor_sdk_client_integration_table() {
    for (name, model, resume, session_id, applied, prompt) in [
        ("default", None, None, "agent-fake-1", "default", None),
        (
            "bare-parameterised",
            Some("grok-4.6"),
            None,
            "agent-fake-1",
            "grok-4.6|effort=high",
            None,
        ),
        (
            "encoded-model",
            Some("grok-4.6|effort=low"),
            None,
            "agent-fake-1",
            "grok-4.6|effort=low",
            Some("echo[grok-4.6]: hi"),
        ),
        (
            "resume-other",
            None,
            Some("agent-other"),
            "agent-other",
            "default",
            None,
        ),
    ] {
        with_client(name, model, resume, |client| {
            assert_eq!(client.core().session_id(), session_id, "{name}");
            assert_eq!(client.applied_model(), applied, "{name}");
            if let Some(needle) = prompt {
                client.core().begin_prompt("hi").expect("begin prompt");
                let joined = format!("{:?}", drain_turn(client));
                assert!(joined.contains(needle), "events: {joined}");
            }
        });
    }
}

#[test]
fn prompt_turn_outcomes() {
    with_client("stream", None, None, |client| {
        client.core().begin_prompt("hi").expect("begin prompt");
        let events = drain_turn(client);
        assert!(events
            .iter()
            .any(|e| matches!(e, NativeEvent::AgentThought { .. })));
        let joined = format!("{events:?}");
        assert!(joined.contains("echo[default]: hi"), "events: {joined}");
        assert!(joined.contains("call-1\\nfc_1"), "tool call id missing");
        assert!(joined.contains("\"completed\""), "no completed tool update");
        match events.last().expect("drained at least one event") {
            NativeEvent::TurnFinished { result, .. } => assert!(result.is_ok(), "{result:?}"),
            other => panic!("last event is not TurnFinished: {other:?}"),
        }
        assert!(!client.core().prompt_in_flight());
    });

    with_client("failing", None, None, |client| {
        client
            .core()
            .begin_prompt("FAIL please")
            .expect("begin prompt");
        let events = drain_turn(client);
        assert!(
            matches!(
                events.last(),
                Some(NativeEvent::TurnRateLimited { message, .. }) if message.contains("out of usage")
            ),
            "no out-of-usage rate limit terminal in {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, NativeEvent::Error(text) if text.contains("out of usage"))),
            "out-of-usage limit must not surface as chat Error: {events:?}"
        );
        assert!(!client.core().prompt_in_flight());
    });

    with_client("cancel", None, None, |client| {
        client.core().begin_prompt("SLOW").expect("begin prompt");
        std::thread::sleep(Duration::from_millis(200));
        client.core().cancel().expect("cancel prompt");
        assert!(
            matches!(
                drain_turn(client).last(),
                Some(NativeEvent::TurnFinished { .. })
            ),
            "no TurnFinished after cancel"
        );
        client
            .core()
            .begin_prompt("again")
            .expect("begin second prompt");
        let joined = format!("{:?}", drain_turn(client));
        assert!(joined.contains("again"), "second turn events: {joined}");
    });
}

#[test]
fn commands_resume_and_launch_args() {
    let cwd = scratch("commands");
    std::fs::create_dir_all(cwd.join(".cursor/commands")).expect("create .cursor/commands");
    std::fs::write(cwd.join(".cursor/commands/greet.md"), "# Greet\nSay hi\n")
        .expect("write command file");
    let client = spawn_in(&cwd, None, None);
    let first = client.core().take_available_commands();
    assert!(
        first.iter().any(|c| c.name == "greet"),
        "no greet in {first:?}"
    );
    assert!(
        client.core().take_available_commands().is_empty(),
        "not one-shot"
    );
    client.core().shutdown();

    match try_spawn_in(
        &scratch("resume-missing"),
        None,
        Some("agent-missing"),
        super::launch_policy::LaunchPolicy::default(),
    ) {
        Ok(_) => panic!("resume of missing agent must fail"),
        Err(err) => assert!(err.contains("not found"), "error text: {err}"),
    }

    let args = sidecar_launch_args(Some("/x/sdk.mjs"));
    assert_eq!(
        args.first().map(String::as_str),
        Some("--input-type=module")
    );
    assert_eq!(
        &args[args.len() - 3..],
        ["--", "--sdk-module", "/x/sdk.mjs"]
    );
}

#[test]
fn config_model_mode_and_catalog() {
    with_client("config-default", None, None, |client| {
        assert_eq!(option_ids(client), ["model", "mode"]);
        let (current, choices) = select_view(client, "model").expect("model select");
        assert_eq!(current, "default");
        assert_eq!(choices.len(), 2);
        assert_eq!(
            select_view(client, "mode").map(|(c, _)| c),
            Some("agent".to_string())
        );
    });

    with_client("set-model-defaults", None, None, |client| {
        client.set_model("grok-4.6").expect("set model");
        assert_eq!(client.applied_model(), "grok-4.6|effort=high");
        assert_eq!(option_ids(client), ["model", "effort", "mode"]);
        assert_eq!(
            select_view(client, "effort").map(|(c, _)| c),
            Some("high".to_string())
        );
        client.core().begin_prompt("hi").expect("begin prompt");
        let joined = format!("{:?}", drain_turn(client));
        assert!(joined.contains("echo[grok-4.6]: hi"), "events: {joined}");
    });

    with_client("set-option", None, None, |client| {
        client.set_model("grok-4.6").expect("set model");
        client.set_option("effort", "low").expect("set effort low");
        assert_eq!(client.applied_model(), "grok-4.6|effort=low");
        let err = client
            .set_option("effort", "bogus")
            .expect_err("bogus effort");
        assert!(err.contains("unknown effort value"), "error: {err}");
        let err = client.set_option("nope", "x").expect_err("unknown option");
        assert!(err.contains("unsupported Cursor option"), "error: {err}");
    });

    with_client("set-model-unknown", None, None, |client| {
        let err = client.set_model("nope").expect_err("unknown model");
        assert!(err.contains("unknown model"), "error: {err}");
    });

    with_client("set-mode", None, None, |client| {
        client.set_mode("plan").expect("set mode plan");
        client.core().begin_prompt("hi").expect("begin prompt");
        let joined = format!("{:?}", drain_turn(client));
        assert!(joined.contains("mode=plan"), "events: {joined}");
        let err = client.set_mode("bogus").expect_err("bogus mode");
        assert!(err.contains("unknown mode"), "error: {err}");
    });

    with_client("catalog", None, None, |client| {
        let catalog = client.model_catalog();
        let auto = catalog.iter().find(|m| m.id == "auto").expect("auto entry");
        assert_eq!(auto.label, "Auto");
        assert!(auto.efforts.is_empty());
        assert!(!auto.has_fast);
        let grok = catalog
            .iter()
            .find(|m| m.id == "grok-4.6")
            .expect("grok entry");
        assert_eq!(grok.efforts, ["low".to_string(), "high".to_string()]);
        assert!(!grok.has_fast);
    });
}

#[test]
fn read_only_init_forces_plan_mode() {
    let policy = super::launch_policy::LaunchPolicy { read_only: true };
    let client = crate::adapters::delegate_channel::with_launch_context(
        "repo/task~ro",
        policy.env(),
        || try_spawn_in(&scratch("read-only"), None, None, policy).expect("read-only spawn"),
    );
    client.core().begin_prompt("hi").expect("begin prompt");
    let joined = format!("{:?}", drain_turn(&client));
    assert!(joined.contains("mode=plan"), "events: {joined}");
    let err = client.set_mode("agent").expect_err("agent mode locked");
    assert!(
        err.contains("read-only session is locked to plan mode"),
        "error: {err}"
    );
    client.set_mode("plan").expect("plan mode still allowed");
    client.core().shutdown();

    with_client("normal-mode", None, None, |client| {
        client.set_mode("agent").expect("agent mode");
        client.core().begin_prompt("hi").expect("begin prompt");
        let joined = format!("{:?}", drain_turn(client));
        assert!(joined.contains("mode=agent"), "events: {joined}");
    });
}
#[path = "cursor_sdk_grok_issue_tests.rs"]
mod cursor_sdk_grok_issue_tests;

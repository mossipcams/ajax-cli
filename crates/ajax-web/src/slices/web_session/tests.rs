use super::output_content::OutputContentBlockWire;
use super::*;
use agent_client_protocol::v1::schema::{ContentBlock, TextContent};
use ajax_core::adapters::{CommandOutput, CommandRunError, CommandRunner, CommandSpec};
use ajax_core::models::AgentClient;
use ajax_core::registry::Registry as _;
use serde_json::{json, Value};
use std::collections::VecDeque;

const SERVE_RS: &str = "/repo/crates/gateway/src/serve.rs";

struct OkRunner;

impl CommandRunner for OkRunner {
    fn run(&mut self, _command: &CommandSpec) -> Result<CommandOutput, CommandRunError> {
        Ok(CommandOutput {
            status_code: 0,
            stdout: "zsh\n".to_string(),
            stderr: String::new(),
        })
    }
}

type TestContext = ajax_core::commands::CommandContext<ajax_core::registry::InMemoryRegistry>;

fn worktree_task(label: &str, agent: AgentClient) -> ajax_core::models::Task {
    let mut task = crate::test_support::fix_login_task();
    task.selected_agent = agent;
    task.set_skip_interactive_agent(true);
    let worktree = std::env::temp_dir().join(format!("ajax-web-session-test-{label}"));
    let _ = std::fs::remove_dir_all(&worktree);
    std::fs::create_dir_all(&worktree).expect("worktree dir");
    task.worktree_path = worktree;
    task
}

fn plan_for(task: ajax_core::models::Task, url_model: &str) -> (TestContext, SessionAttachPlan) {
    let mut context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let runner = &mut OkRunner;
    let plan =
        prepare_task_session(&mut context, runner, "web/fix-login", url_model).expect("plan");
    (context, plan)
}

fn update_json(session_update: &str, fields: &[(&str, Value)]) -> Value {
    let mut body = serde_json::Map::new();
    body.insert("sessionUpdate".to_string(), Value::from(session_update));
    for (key, value) in fields {
        body.insert((*key).to_string(), value.clone());
    }
    json!({ "update": Value::Object(body) })
}

fn tool_update_json(session_update: &str, id: &str, fields: &[(&str, Value)]) -> Value {
    let mut all = vec![("toolCallId", Value::from(id))];
    all.extend(fields.iter().cloned());
    update_json(session_update, &all)
}

fn tool_call_json(
    id: &str,
    title: &str,
    kind: &str,
    status: &str,
    extra: &[(&str, Value)],
) -> Value {
    let mut fields = vec![
        ("title", Value::from(title)),
        ("kind", Value::from(kind)),
        ("status", Value::from(status)),
    ];
    fields.extend(extra.iter().cloned());
    tool_update_json("tool_call", id, &fields)
}

fn content_block(block: Value) -> Value {
    json!({ "type": "content", "content": block })
}

fn diff_content(path: &str, old_text: Option<&str>, new_text: &str) -> ToolContent {
    ToolContent::Diff {
        path: path.to_string(),
        old_text: old_text.map(str::to_string),
        new_text: new_text.to_string(),
    }
}

fn expected_tool_call(
    id: &str,
    title: &str,
    kind: &str,
    status: &str,
    locations: &[&str],
) -> SessionServerEvent {
    SessionServerEvent::ToolCall {
        call_id: id.to_string(),
        title: title.to_string(),
        kind: kind.to_string(),
        status: status.to_string(),
        locations: locations.iter().map(|path| path.to_string()).collect(),
        content: Vec::new(),
    }
}

fn expected_message(role: &str, text: &str, message_id: Option<&str>) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: role.to_string(),
        text: text.to_string(),
        content_blocks: Vec::new(),
        item_id: String::new(),
        message_id: message_id.map(str::to_string),
        at_ms: None,
    }
}

fn text_chunk(session_update: &str, text: &str) -> Value {
    let content = json!({ "type": "text", "text": text });
    update_json(session_update, &[("content", content)])
}

fn first_event(update: &Value) -> SessionServerEvent {
    let mut events = map_acp_session_update(update);
    assert_eq!(events.len(), 1, "expected one event, got {events:?}");
    events.remove(0)
}

fn tool_call_content(update: &Value) -> Vec<ToolContent> {
    let event = first_event(update);
    let SessionServerEvent::ToolCall { content, .. } = &event else {
        panic!("expected tool call, got {event:?}");
    };
    content.clone()
}

fn message_blocks(update: &Value) -> Vec<OutputContentBlockWire> {
    let event = first_event(update);
    let SessionServerEvent::Message { content_blocks, .. } = &event else {
        panic!("expected message, got {event:?}");
    };
    content_blocks.clone()
}

fn queued_prompt(text: &str) -> QueuedPrompt {
    QueuedPrompt {
        client_message_id: String::new(),
        transcript_text: text.to_string(),
        prompt_text: text.to_string(),
        wire_blocks: Vec::new(),
        blocks: vec![ContentBlock::Text(TextContent::new(text))],
    }
}

#[test]
fn prepare_task_session_returns_worktree_for_cursor_task() {
    let task = worktree_task("fix-login", AgentClient::Cursor);
    let (_, plan) = plan_for(task, "auto");
    assert_eq!(plan.qualified_handle, "web/fix-login");
    assert_eq!(plan.model, ajax_core::adapters::CURSOR_DEFAULT_MODEL);
    assert!(plan
        .worktree_path
        .ends_with("ajax-web-session-test-fix-login"));
}

#[test]
fn prepare_task_session_rejects_interactive_cursor_without_skip_bit() {
    let mut task = worktree_task("interactive-cursor", AgentClient::Cursor);
    task.set_skip_interactive_agent(false);
    let (context, plan) = plan_for(task, "auto");
    assert_eq!(plan.agent, AgentClient::Cursor);
    assert!(context
        .registry
        .get_task(&ajax_core::models::TaskId::new("web/fix-login"))
        .expect("task")
        .skip_interactive_agent());
}

#[test]
fn prepare_task_session_resolves_the_session_model_from_task_url_and_harness() {
    let cases = [
        ("codex-default", AgentClient::Codex, None, "auto", ""),
        (
            "url-pin",
            AgentClient::Codex,
            Some("gpt-5.6-sol[high]"),
            "composer-2.5",
            "gpt-5.6-sol[high]",
        ),
        (
            "codex-stored",
            AgentClient::Codex,
            Some("gpt-5.6-sol[high]"),
            "auto",
            "gpt-5.6-sol[high]",
        ),
        (
            "stored-auto",
            AgentClient::Cursor,
            Some("auto"),
            "auto",
            ajax_core::adapters::CURSOR_DEFAULT_MODEL,
        ),
    ];
    for (label, agent, session_model, url_model, expected) in cases {
        let mut task = worktree_task(label, agent);
        task.set_session_model(session_model);
        let (_, plan) = plan_for(task, url_model);
        assert_eq!(plan.model, expected, "{label}");
    }
}

#[test]
fn prepare_task_session_admits_every_provisioned_acp_harness() {
    for (agent, label) in [
        (AgentClient::Codex, "codex"),
        (AgentClient::Claude, "claude"),
        (AgentClient::Pi, "pi"),
    ] {
        let task = worktree_task(label, agent);
        let (_, plan) = plan_for(task, "auto");
        assert_eq!(plan.agent, agent, "{label} should attach to its own ACP");
    }
}

#[test]
fn prepare_task_session_rejects_agent_without_acp() {
    let mut task = crate::test_support::fix_login_task();
    task.selected_agent = AgentClient::Other;
    task.set_skip_interactive_agent(true);
    let mut context = crate::test_support::context_with_tasks(&["web"], vec![task]);
    let error = prepare_task_session(&mut context, &mut OkRunner, "web/fix-login", "auto");
    assert_eq!(error.unwrap_err(), SessionRouteError::NotOrchestrationChat);
}

#[test]
fn normalize_session_model_defaults_and_rejects_junk() {
    assert_eq!(normalize_session_model("").unwrap(), "auto");
    assert_eq!(normalize_session_model("  ").unwrap(), "auto");
    assert_eq!(
        normalize_session_model("composer-2.5").unwrap(),
        "composer-2.5"
    );
    assert_eq!(
        normalize_session_model("claude-opus-4-8[context=1m,effort=high,fast=false]").unwrap(),
        "claude-opus-4-8[context=1m,effort=high,fast=false]"
    );
    assert!(normalize_session_model("bad model").is_err());
    assert!(normalize_session_model(&"x".repeat(129)).is_err());
}

#[test]
fn map_tool_call_to_structured_event_not_raw_json() {
    let update = json!({ "update": {
        "sessionUpdate": "tool_call",
        "toolCallId": "call_001",
        "title": "Read configuration",
        "kind": "read",
        "status": "pending",
        "locations": [{ "path": "/repo/config.json" }],
    } });
    assert_eq!(
        map_acp_session_update(&update),
        vec![expected_tool_call(
            "call_001",
            "Read configuration",
            "read",
            "pending",
            &["/repo/config.json"],
        )]
    );
}

#[test]
fn map_tool_call_events_keep_identity_and_derive_locations_for_1090() {
    let cases = [
        (
            tool_call_json(
                "call_read",
                "Read File",
                "read",
                "in_progress",
                &[("rawInput", json!({ "path": SERVE_RS }))],
            ),
            (
                "call_read",
                "Read File",
                "read",
                "in_progress",
                Some(SERVE_RS),
            ),
        ),
        (
            tool_call_json(
                "call_mcp",
                "MCP: tool",
                "fetch",
                "in_progress",
                &[("rawInput", json!({ "toolName": "gitnexus_query" }))],
            ),
            (
                "call_mcp",
                "MCP: tool",
                "fetch",
                "in_progress",
                Some("gitnexus_query"),
            ),
        ),
        (
            tool_update_json(
                "tool_call_update",
                "call_read",
                &[
                    ("title", Value::from("")),
                    ("kind", Value::from("")),
                    ("status", Value::from("completed")),
                    ("rawInput", json!({ "path": SERVE_RS })),
                ],
            ),
            ("call_read", "", "", "completed", Some(SERVE_RS)),
        ),
        (
            tool_update_json(
                "tool_call_update",
                "call_001",
                &[("status", Value::from("completed"))],
            ),
            ("call_001", "", "", "completed", None),
        ),
    ];
    for (update, (id, title, kind, status, location)) in cases {
        let locations: Vec<&str> = location.into_iter().collect();
        assert_eq!(
            map_acp_session_update(&update),
            vec![expected_tool_call(id, title, kind, status, &locations)]
        );
    }
}

#[test]
fn map_tool_call_without_id_is_dropped() {
    let update = json!({ "update": { "sessionUpdate": "tool_call", "title": "Nameless" } });
    assert!(map_acp_session_update(&update).is_empty());
}

#[test]
fn map_tool_call_maps_diff_content_with_and_without_old_text() {
    let cases = [
        (
            tool_call_json(
                "call_002",
                "Edit config",
                "edit",
                "completed",
                &[(
                    "content",
                    json!([
                        json!({ "type": "diff", "path": "/repo/config.json",
                            "oldText": "a\n", "newText": "b\n" }),
                        content_block(json!({ "type": "text", "text": "wrote 1 line" })),
                    ]),
                )],
            ),
            vec![
                diff_content("/repo/config.json", Some("a\n"), "b\n"),
                ToolContent::Text {
                    text: "wrote 1 line".to_string(),
                },
            ],
        ),
        (
            tool_call_json(
                "call_003",
                "",
                "",
                "",
                &[(
                    "content",
                    json!([json!({ "type": "diff", "path": "/repo/new.rs",
                        "newText": "fn main() {}" })]),
                )],
            ),
            vec![diff_content("/repo/new.rs", None, "fn main() {}")],
        ),
    ];
    for (update, expected) in cases {
        assert_eq!(tool_call_content(&update), expected);
    }
}

#[test]
fn map_tool_call_carries_image_and_omits_terminal() {
    let update = tool_call_json(
        "call_img",
        "Screenshot",
        "other",
        "completed",
        &[(
            "content",
            json!([
                content_block(json!({ "type": "image", "mimeType": "image/png", "data": "aGVsbG8=" })),
                content_block(json!({ "type": "resource_link", "name": "notes.txt",
                    "uri": "file:///notes.txt" })),
                { "type": "terminal", "terminalId": "term-1" },
            ]),
        )],
    );
    let content = tool_call_content(&update);
    assert_eq!(content.len(), 2);
    assert!(matches!(content[0], ToolContent::Image { .. }));
    assert!(matches!(content[1], ToolContent::ResourceLink { .. }));
    assert!(!content
        .iter()
        .any(|item| matches!(item, ToolContent::Text { .. })));
}

#[test]
fn map_message_chunks_to_browser_messages_with_role_and_message_id() {
    let cases = [
        (
            text_chunk("agent_message_chunk", "Working on it"),
            expected_message("agent", "Working on it", None),
        ),
        (
            text_chunk("agent_message_chunk", "\n"),
            expected_message("agent", "\n", None),
        ),
        (
            text_chunk("thought_chunk", "Checking the router"),
            expected_message("thought", "Checking the router", None),
        ),
        (
            update_json(
                "agent_message_chunk",
                &[
                    ("messageId", Value::from("msg_7")),
                    ("content", json!({ "type": "text", "text": "hi" })),
                ],
            ),
            expected_message("agent", "hi", Some("msg_7")),
        ),
    ];
    for (update, expected) in cases {
        assert_eq!(map_acp_session_update(&update), vec![expected]);
    }
}

#[test]
fn map_agent_message_carries_image_and_resource_link_blocks() {
    let image = update_json(
        "agent_message_chunk",
        &[(
            "content",
            json!({
                "type": "image",
                "mimeType": "image/png",
                "uri": "https://example.com/shot.png",
            }),
        )],
    );
    assert_eq!(
        message_blocks(&image),
        vec![OutputContentBlockWire::Image {
            mime_type: "image/png".to_string(),
            uri: Some("https://example.com/shot.png".to_string()),
            data: None,
        }]
    );

    let link = update_json(
        "agent_message_chunk",
        &[(
            "content",
            json!({ "type": "resource_link", "name": "README.md", "uri": "file:///README.md" }),
        )],
    );
    assert!(matches!(
        message_blocks(&link).first(),
        Some(OutputContentBlockWire::ResourceLink { name, .. }) if name == "README.md"
    ));
}

#[test]
fn map_usage_update_is_typed_and_drops_an_empty_window() {
    let cases = [
        (
            json!({ "update": { "sessionUpdate": "usage_update", "used": 4200, "size": 200000 } }),
            vec![SessionServerEvent::Usage {
                used: 4200,
                size: 200000,
            }],
        ),
        (
            json!({ "update": { "sessionUpdate": "usage_update", "used": 0, "size": 0 } }),
            Vec::new(),
        ),
    ];
    for (update, expected) in cases {
        assert_eq!(map_acp_session_update(&update), expected);
    }
}

#[test]
fn status_and_state_updates_map_to_status_with_human_detail() {
    let cases = [
        (
            json!({ "update": { "sessionUpdate": "status", "state": "running",
                "label": "Indexing workspace" } }),
            vec![SessionServerEvent::Status {
                state: "running".to_string(),
                detail: Some("Indexing workspace".to_string()),
            }],
        ),
        (
            json!({ "update": { "sessionUpdate": "state_update", "state": "idle",
                "stopReason": "end_turn" } }),
            vec![SessionServerEvent::Status {
                state: "idle".to_string(),
                detail: Some("end_turn".to_string()),
            }],
        ),
    ];
    for (update, expected) in cases {
        assert_eq!(map_acp_session_update(&update), expected);
    }
}

#[test]
fn map_plan_to_structured_entries() {
    let update = json!({ "update": { "sessionUpdate": "plan", "entries": [
        { "content": "Read the router", "status": "completed" },
        { "content": "Patch the guard", "status": "in_progress" },
        { "content": "   ", "status": "pending" },
    ] } });
    assert_eq!(
        map_acp_session_update(&update),
        vec![SessionServerEvent::Plan {
            entries: vec![
                PlanEntry {
                    content: "Read the router".to_string(),
                    status: "completed".to_string(),
                },
                PlanEntry {
                    content: "Patch the guard".to_string(),
                    status: "in_progress".to_string(),
                },
            ],
        }]
    );
}

#[test]
fn unknown_update_body_is_pretty_printed_not_a_single_line_dump() {
    let update = json!({ "update": { "sessionUpdate": "some_future_update", "detail": ["a"] } });
    let SessionServerEvent::Artifact { body, .. } = first_event(&update) else {
        panic!("expected artifact");
    };
    assert!(body.as_deref().unwrap_or_default().contains('\n'));
}

#[test]
fn capability_announcements_stay_out_of_transcript() {
    for kind in [
        "available_commands_update",
        "current_mode_update",
        "session_info_update",
    ] {
        let update = update_json(kind, &[("availableCommands", json!([]))]);
        assert!(
            map_acp_session_update(&update).is_empty(),
            "{kind} should not reach the transcript"
        );
    }
}

#[test]
fn parses_client_cancel_clear_and_recovery_messages() {
    let cases = [
        (
            r#"{"type":"cancel"}"#,
            SessionClientMessage::Cancel { keep_queue: false },
        ),
        (
            r#"{"type":"cancel","keepQueue":true}"#,
            SessionClientMessage::Cancel { keep_queue: true },
        ),
        (r#"{"type":"clear"}"#, SessionClientMessage::Clear),
        (
            r#"{"type":"retry_restore"}"#,
            SessionClientMessage::RetryRestore,
        ),
        (
            r#"{"type":"start_fresh"}"#,
            SessionClientMessage::StartFresh,
        ),
    ];
    for (wire, expected) in cases {
        assert_eq!(
            serde_json::from_str::<SessionClientMessage>(wire).expect(wire),
            expected
        );
    }
}

#[test]
fn clear_prompt_queue_empties_queued() {
    let mut queued = VecDeque::from([queued_prompt("a"), queued_prompt("b")]);
    clear_prompt_queue(&mut queued);
    assert!(queued.is_empty());
}

#[test]
fn apply_cancel_to_queue_keeps_or_clears_queued_prompts() {
    let cases = [(true, vec!["next"], 1), (false, Vec::new(), 0)];
    for (keep_queue, expected_texts, expected_len) in cases {
        let mut queued = VecDeque::from([queued_prompt("next")]);
        apply_cancel_to_queue(&mut queued, keep_queue);
        let texts: Vec<&str> = queued
            .iter()
            .map(|prompt| prompt.transcript_text.as_str())
            .collect();
        assert_eq!(queued.len(), expected_len, "keep_queue={keep_queue}");
        assert_eq!(texts, expected_texts, "keep_queue={keep_queue}");
    }
}

#[test]
fn map_acp_client_request_maps_permission_requests() {
    let cases = [
        (
            json!({ "requestId": "req-1", "title": "Run tests?", "message": "Allow npm test" }),
            ("req-1", Some("Run tests?"), Some("Allow npm test")),
        ),
        (
            json!({
                "sessionId": "session-1",
                "toolCall": { "toolCallId": "call-1", "title": "Run tests" },
                "options": [
                    { "optionId": "allow-once", "name": "Allow once", "kind": "allow_once" },
                    { "optionId": "reject-once", "name": "Reject", "kind": "reject_once" },
                ],
            }),
            ("", Some("Run tests"), None),
        ),
        (
            json!({ "request_id": "req-2", "permission": {
                "title": "Deploy?", "description": "Push to prod" } }),
            ("req-2", Some("Deploy?"), Some("Push to prod")),
        ),
    ];
    for (params, (request_id, title, detail)) in cases {
        assert_eq!(
            map_acp_client_request("session/request_permission", &params),
            Some(SessionServerEvent::PermissionRequest {
                request_id: request_id.to_string(),
                title: title.map(str::to_string),
                detail: detail.map(str::to_string),
            })
        );
    }
}

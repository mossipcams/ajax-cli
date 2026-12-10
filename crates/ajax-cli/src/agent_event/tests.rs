use std::fs;
use std::path::{Path, PathBuf};

use ajax_core::canonical_agent_event::CanonicalEventKind::{self, *};
use ajax_core::canonical_agent_event::{
    ActivityKind, AttentionReason, CanonicalEventDetail, TurnOutcome,
};

use crate::agent_runtime::{self, AgentRuntimeSnapshot, AgentRuntimeState};

use super::{
    resolve_cursor_identity, run_agent_event, session_start_env_stdout, translate_native_event,
    AgentEventIdentity, AgentEventOutcome,
};

const TASK: &str = "web/fix-login";
const TASK_STEM: &str = "web__fix-login";

fn kind(client: &str, event: &str, payload: &serde_json::Value) -> Option<CanonicalEventKind> {
    translate_native_event(client, event, payload).map(|canonical| canonical.kind)
}

fn detail(client: &str, event: &str, payload: &serde_json::Value) -> Option<CanonicalEventDetail> {
    translate_native_event(client, event, payload).and_then(|canonical| canonical.detail)
}

fn attention(reason: &AttentionReason) -> Option<CanonicalEventDetail> {
    Some(CanonicalEventDetail::Attention {
        attention: reason.clone(),
    })
}

fn turn_outcome(expected: TurnOutcome) -> Option<CanonicalEventDetail> {
    Some(CanonicalEventDetail::Outcome { outcome: expected })
}

fn assert_attention(
    client: &str,
    event: &str,
    payload: &serde_json::Value,
    reason: &AttentionReason,
) {
    assert_eq!(kind(client, event, payload), Some(AttentionRequested));
    assert_eq!(detail(client, event, payload), attention(reason));
}
fn temp_root(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ajax-agent-event-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn temp_events_fixture(label: &str) -> (PathBuf, PathBuf) {
    let root = temp_root(label);
    let events_dir = root.join("agent-events");
    fs::create_dir_all(&events_dir).unwrap();
    (root, events_dir)
}

fn test_identity(dir: &Path, task_id: &str) -> AgentEventIdentity {
    let run_id = "primary".to_string();
    AgentEventIdentity {
        task_id: task_id.to_string(),
        run_id,
        events_dir: dir.to_path_buf(),
    }
}

fn write_test_runtime_snapshot(
    events_dir: &Path,
    task_id: &str,
    state: AgentRuntimeState,
    observed_at_unix_millis: u128,
) {
    let runtime_root = events_dir.parent().unwrap().join("agent-runtime");
    fs::create_dir_all(&runtime_root).unwrap();
    let snapshot = AgentRuntimeSnapshot {
        task_id: task_id.to_string(),
        state,
        observed_at_unix_millis,
        pid: Some(42),
        exit_code: None,
        message: None,
    };
    let stem = agent_runtime::task_file_stem(task_id);
    let encoded = serde_json::to_vec(&snapshot).unwrap();
    fs::write(runtime_root.join(format!("{stem}.json")), encoded).unwrap();
}

fn append_running_event(events_dir: &Path, client: &str, event: &str) {
    write_test_runtime_snapshot(events_dir, TASK, AgentRuntimeState::Running, 1);
    let identity = test_identity(events_dir, TASK);
    run_agent_event(Some(&identity), client, event, &serde_json::json!({})).unwrap();
}

fn jsonl_lines(events_dir: &Path) -> Vec<String> {
    let path = events_dir.join(format!("{TASK_STEM}.jsonl"));
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn claude_stop_kind_depends_on_background_tasks() {
    let with_tasks = serde_json::json!({"background_tasks":[{"id":1}]});
    let empty_tasks = serde_json::json!({"background_tasks":[]});
    let no_tasks = serde_json::json!({});
    for (payload, expected) in [
        (&with_tasks, Some(TurnStarted)),
        (&empty_tasks, Some(TurnSettled)),
        (&no_tasks, Some(TurnSettled)),
    ] {
        assert_eq!(kind("claude", "Stop", payload), expected);
    }
}

#[test]
fn cursor_stop_error_is_a_failed_turn_settled() {
    let payload = serde_json::json!({"status":"error"});
    let canonical = translate_native_event("cursor", "stop", &payload).unwrap();
    assert_eq!(canonical.kind, TurnSettled);
    assert_eq!(canonical.detail, turn_outcome(TurnOutcome::Failed));
}

#[test]
fn claude_notification_events_project_attention_or_outcome() {
    let message = serde_json::json!({"message": "Claude needs your permission to run Bash"});
    let empty = serde_json::json!({});
    let perm = AttentionReason::Permission;
    let ask = AttentionReason::Question;
    for (event, payload, reason) in [
        ("Notification", &message, &perm),
        ("Notification:permission_prompt", &empty, &perm),
        ("Notification:elicitation_dialog", &empty, &ask),
        ("Notification:agent_needs_input", &empty, &ask),
        ("Notification:idle_prompt", &empty, &ask),
    ] {
        assert_attention("claude", event, payload, reason);
    }
    let completed = "Notification:agent_completed";
    let canonical = translate_native_event("claude", completed, &empty).unwrap();
    assert_eq!(canonical.kind, TurnSettled);
    assert_eq!(canonical.detail, turn_outcome(TurnOutcome::Completed));
}

#[test]
fn claude_ask_user_question_pretooluse_requests_attention() {
    let ask = serde_json::json!({"tool_name": "AskUserQuestion"});
    assert_attention("claude", "PreToolUse", &ask, &AttentionReason::Question);
    let bash = serde_json::json!({"tool_name": "Bash"});
    assert_eq!(kind("claude", "PreToolUse", &bash), Some(ActivityStarted));
}

#[test]
fn claude_ask_user_question_posttooluse_clears_attention() {
    let ask = serde_json::json!({"tool_name": "AskUserQuestion"});
    let canonical = translate_native_event("claude", "PostToolUse", &ask).unwrap();
    assert_eq!(canonical.kind, AttentionCleared);
    assert_eq!(canonical.detail, None);
    let bash = serde_json::json!({"tool_name": "Bash"});
    assert_eq!(kind("claude", "PostToolUse", &bash), Some(ActivityFinished));
}

#[test]
fn claude_stop_failure_settles_as_interrupted_not_failed() {
    let canonical =
        translate_native_event("claude", "StopFailure", &serde_json::json!({})).unwrap();
    assert_eq!(canonical.kind, TurnSettled);
    assert_eq!(canonical.detail, turn_outcome(TurnOutcome::Interrupted));
    assert_ne!(canonical.detail, turn_outcome(TurnOutcome::Failed));
}

#[test]
fn cursor_permission_and_elicitation_events_request_attention() {
    let empty = serde_json::json!({});
    let perm = AttentionReason::Permission;
    for event in [
        "beforeShellExecution",
        "beforeMCPExecution",
        "Notification:permission_prompt",
    ] {
        assert_attention("cursor", event, &empty, &perm);
    }
    let notification = "Notification:elicitation_dialog";
    let question = AttentionReason::Question;
    assert_attention("cursor", notification, &empty, &question);
}

#[test]
fn cursor_elicitation_result_starts_turn() {
    let empty = serde_json::json!({});
    let canonical = translate_native_event("cursor", "ElicitationResult", &empty).unwrap();
    assert_eq!(canonical.kind, TurnStarted);
    assert_eq!(canonical.detail, None);
}

#[test]
fn cursor_tool_and_subagent_events_finish_and_settle_children() {
    let payload = serde_json::json!({"tool_call_id": "t1"});
    let canonical = translate_native_event("cursor", "postToolUseFailure", &payload).unwrap();
    assert_eq!(canonical.kind, ActivityFinished);
    let tool = ActivityKind::Tool;
    let tool_id = Some("t1".to_string());
    assert_eq!(
        canonical.detail,
        Some(CanonicalEventDetail::Activity {
            activity: tool,
            activity_id: tool_id
        })
    );
    let empty = serde_json::json!({});
    assert_eq!(kind("cursor", "subagentStart", &empty), Some(ChildStarted));
    assert_eq!(kind("cursor", "subagentStop", &empty), Some(ChildSettled));
}

#[test]
fn four_client_event_mappings_to_canonical_kinds() {
    let empty = serde_json::json!({});
    for (client, event, expected) in [
        ("claude", "UserPromptSubmit", Some(TurnStarted)),
        ("claude", "SessionStart", Some(SessionOpened)),
        ("claude", "SessionEnd", Some(SessionClosed)),
        ("codex", "UserPromptSubmit", Some(TurnStarted)),
        ("codex", "Stop", Some(TurnSettled)),
        ("codex", "PermissionRequest", Some(AttentionRequested)),
        ("cursor", "preToolUse", Some(ActivityStarted)),
        ("cursor", "postToolUse", Some(ActivityFinished)),
        ("cursor", "sessionStart", Some(SessionOpened)),
        ("pi", "before_agent_start", Some(TurnStarted)),
        ("pi", "agent_settled", Some(TurnSettled)),
        ("pi", "agent_end", None),
        ("nope", "stop", None),
    ] {
        assert_eq!(kind(client, event, &empty), expected, "{client} {event}");
    }
}

#[test]
fn run_agent_event_appends_jsonl_only_no_scalar_snapshot() {
    let (root, dir) = temp_events_fixture("jsonl-only");
    append_running_event(&dir, "claude", "UserPromptSubmit");
    let lines = jsonl_lines(&dir);
    assert_eq!(lines.len(), 1);
    let envelope: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(envelope["schema_version"], 1);
    assert_eq!(envelope["kind"], "turn_started");
    assert!(!dir.join(format!("{TASK_STEM}.json")).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn run_agent_event_accepts_fresh_exit_for_turn_settled() {
    let (root, dir) = temp_events_fixture("runtime-fresh-exit-settle");
    let now = agent_runtime::now_millis().unwrap();
    write_test_runtime_snapshot(&dir, TASK, AgentRuntimeState::ExitedSuccess, now);
    let identity = test_identity(&dir, TASK);
    run_agent_event(Some(&identity), "cursor", "stop", &serde_json::json!({})).unwrap();
    let lines = jsonl_lines(&dir);
    assert_eq!(lines.len(), 1);
    let envelope: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(envelope["kind"], "turn_settled");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn run_agent_event_rejects_when_runtime_admission_fails() {
    let payload = serde_json::json!({});
    let stale_at = agent_runtime::now_millis().unwrap().saturating_sub(60_000);
    let stale = (AgentRuntimeState::ExitedSuccess, stale_at);
    for (label, snapshot, event) in [
        ("runtime-stale-exit", Some(stale), "preToolUse"),
        ("runtime-missing", None, "beforeSubmitPrompt"),
    ] {
        let (root, dir) = temp_events_fixture(label);
        if let Some((state, observed_at)) = snapshot {
            write_test_runtime_snapshot(&dir, TASK, state, observed_at);
        }
        let identity = test_identity(&dir, TASK);
        let outcome = run_agent_event(Some(&identity), "cursor", event, &payload);
        assert!(matches!(outcome, Ok(AgentEventOutcome::RejectedByRuntime)));
        assert!(!dir.join(format!("{TASK_STEM}.jsonl")).exists());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn cursor_resolves_identity_from_xdg_cache_ajax_without_ajax_home() {
    let home = temp_root("ajax-xdg-home");
    let events_dir = home.join(".cache/ajax/agent-events");
    fs::create_dir_all(&events_dir).unwrap();
    let project_dir = home.join("worktrees/web-fix-login");
    fs::create_dir_all(&project_dir).unwrap();
    agent_runtime::publish_cwd_index(&events_dir, TASK, "primary", &project_dir).unwrap();
    let payload = serde_json::json!({});
    let project = project_dir.to_string_lossy();
    let identity = resolve_cursor_identity(&project, &payload, Some(&home), None);
    let identity = identity.expect("stable XDG ~/.cache/ajax must resolve without AJAX_HOME");
    assert_eq!(identity.task_id, TASK);
    assert_eq!(identity.events_dir, events_dir.canonicalize().unwrap());
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn cursor_session_start_stdout_includes_session_env() {
    let (_, events_dir) = temp_events_fixture("session-start-env");
    let identity = test_identity(&events_dir, TASK);
    let stdout = session_start_env_stdout(&identity);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["env"]["AJAX_TASK_ID"], TASK);
    assert_eq!(parsed["env"]["AJAX_RUN_ID"], "primary");
    let events = parsed["env"]["AJAX_AGENT_EVENTS_DIR"].as_str().unwrap();
    assert_eq!(events, events_dir.to_string_lossy());
}

#[test]
fn cursor_without_index_still_noops() {
    let ajax_home = temp_root("ajax-home-missing-index");
    let events_dir = ajax_home.join("cache/agent-events");
    fs::create_dir_all(&events_dir).unwrap();
    let project_dir = ajax_home.join("worktrees/web-fix-login");
    fs::create_dir_all(&project_dir).unwrap();
    let payload = serde_json::json!({});
    let project = project_dir.to_string_lossy();
    assert!(resolve_cursor_identity(&project, &payload, None, Some(&ajax_home)).is_none());
    write_test_runtime_snapshot(&events_dir, TASK, AgentRuntimeState::Running, 1);
    let outcome = run_agent_event(None, "cursor", "beforeSubmitPrompt", &payload);
    assert!(matches!(outcome, Ok(AgentEventOutcome::NoIdentity)));
    assert!(!events_dir.join(format!("{TASK_STEM}.jsonl")).exists());
    fs::remove_dir_all(ajax_home).unwrap();
}

#[test]
fn run_agent_event_noop_without_identity() {
    assert!(matches!(
        run_agent_event(
            None,
            "claude",
            "Stop",
            &serde_json::json!({"background_tasks":[]}),
        ),
        Ok(AgentEventOutcome::NoIdentity)
    ));
}

#[test]
fn cursor_event_resolves_identity_from_cwd_index_without_ajax_env() {
    let ajax_home = std::env::temp_dir().join(format!(
        "ajax-home-cwd-index-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let events_dir = ajax_home.join("cache/agent-events");
    fs::create_dir_all(&events_dir).unwrap();
    let project_dir = ajax_home.join("worktrees/web-fix-login");
    fs::create_dir_all(&project_dir).unwrap();
    agent_runtime::publish_cwd_index(&events_dir, "web/fix-login", "primary", &project_dir)
        .unwrap();

    let identity = resolve_cursor_identity(
        &project_dir.to_string_lossy(),
        &serde_json::json!({}),
        None,
        Some(&ajax_home),
    )
    .unwrap();
    assert_eq!(identity.task_id, "web/fix-login");
    assert_eq!(identity.run_id, "primary");
    assert_eq!(identity.events_dir, events_dir.canonicalize().unwrap());

    write_test_runtime_snapshot(&events_dir, "web/fix-login", AgentRuntimeState::Running, 1);
    run_agent_event(
        Some(&identity),
        "cursor",
        "beforeSubmitPrompt",
        &serde_json::json!({}),
    )
    .unwrap();

    let stem = "web__fix-login";
    let jsonl = fs::read_to_string(events_dir.join(format!("{stem}.jsonl"))).unwrap();
    assert_eq!(jsonl.lines().count(), 1);

    fs::remove_dir_all(ajax_home).unwrap();
}

#[test]
fn socket_send_delivers_line_when_listener_present() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::set_test_notify_socket_override;

    let (root, dir) = temp_events_fixture("socket-notify");
    let socket_path = std::path::PathBuf::from(format!(
        "/tmp/ajax-notify-{}-{}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let listener = UnixListener::bind(&socket_path).unwrap();

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let _ = tx.send(line);
        }
    });

    set_test_notify_socket_override(Some(socket_path.clone()));

    write_test_runtime_snapshot(&dir, "web/fix-login", AgentRuntimeState::Running, 1);
    let identity = test_identity(&dir, "web/fix-login");
    run_agent_event(
        Some(&identity),
        "claude",
        "UserPromptSubmit",
        &serde_json::json!({}),
    )
    .unwrap();

    set_test_notify_socket_override(None);

    let received = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let envelope: serde_json::Value = serde_json::from_str(received.trim()).unwrap();
    assert_eq!(envelope["schema_version"], 1);
    assert_eq!(envelope["kind"], "turn_started");

    let stem = "web__fix-login";
    let jsonl = fs::read_to_string(dir.join(format!("{stem}.jsonl"))).unwrap();
    assert_eq!(jsonl.lines().count(), 1);

    let _ = fs::remove_file(&socket_path);
    fs::remove_dir_all(root).unwrap();
}

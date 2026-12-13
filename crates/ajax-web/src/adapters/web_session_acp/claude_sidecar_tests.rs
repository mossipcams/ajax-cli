pub mod sidecar_harness {
    use std::path::Path;
    use std::sync::mpsc::TryRecvError;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use serde_json::{json, Value};

    use super::super::jsonl_process::{JsonlProcess, JsonlRecord};

    pub const STEP_TIMEOUT: Duration = Duration::from_secs(10);
    pub const POLL_INTERVAL: Duration = Duration::from_millis(20);

    pub fn spawn_sidecar() -> JsonlProcess {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let args = [
            manifest
                .join("sidecar/claude_sdk_sidecar.mjs")
                .to_string_lossy()
                .into_owned(),
            "--sdk-module".to_owned(),
            manifest
                .join("tests/fixtures/fake_claude_sdk.mjs")
                .to_string_lossy()
                .into_owned(),
        ];
        JsonlProcess::spawn(Path::new("node"), &args, manifest)
            .expect("claude sdk sidecar must spawn (is node installed?)")
    }

    pub struct Sidecar {
        pub process: JsonlProcess,
        pub records: Vec<Value>,
    }

    impl Sidecar {
        pub fn spawn() -> Self {
            Self {
                process: spawn_sidecar(),
                records: Vec::new(),
            }
        }

        pub fn send(&mut self, command_type: &str, fields: Value) -> String {
            self.process
                .send(command_type, fields)
                .unwrap_or_else(|error| panic!("send {command_type}: {error}"))
        }

        pub fn wait(&mut self, label: &str, done: impl Fn(&[Value]) -> bool) {
            let deadline = Instant::now() + STEP_TIMEOUT;
            while !done(&self.records) {
                match self.process.try_recv() {
                    Ok(JsonlRecord::Record(value)) => self.records.push(value),
                    Ok(JsonlRecord::Error(text)) => {
                        panic!("sidecar protocol error while waiting for {label}: {text}");
                    }
                    Ok(JsonlRecord::Exited) => {
                        panic!(
                            "sidecar exited while waiting for {label}; stderr: {}",
                            self.process.stderr_tail()
                        );
                    }
                    Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => {}
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {label}; stderr: {}",
                    self.process.stderr_tail()
                );
                sleep(POLL_INTERVAL);
            }
        }

        pub fn response(&mut self, id: &str) -> Value {
            self.wait(&format!("response {id}"), |records| {
                records.iter().any(|record| is_response_for(record, id))
            });
            self.records
                .iter()
                .find(|record| is_response_for(record, id))
                .cloned()
                .expect("response collected")
        }

        pub fn init(&mut self) -> Value {
            let id = self.send("init", json!({ "cwd": env!("CARGO_MANIFEST_DIR") }));
            self.response(&id)
        }

        pub fn init_fields(&mut self, fields: Value) -> Value {
            let id = self.send("init", fields);
            self.response(&id)
        }

        pub fn ask(&mut self, command_type: &str, fields: Value) -> Value {
            let id = self.send(command_type, fields);
            self.response(&id)
        }

        pub fn wait_for_exit(&mut self, label: &str) {
            let deadline = Instant::now() + STEP_TIMEOUT;
            loop {
                match self.process.try_recv() {
                    Ok(JsonlRecord::Exited) => return,
                    Ok(JsonlRecord::Record(value)) => self.records.push(value),
                    Ok(JsonlRecord::Error(text)) => {
                        panic!("sidecar protocol error while waiting for {label}: {text}");
                    }
                    Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => {}
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {label}; stderr: {}",
                    self.process.stderr_tail()
                );
                sleep(POLL_INTERVAL);
            }
        }
    }

    fn is_response_for(record: &Value, id: &str) -> bool {
        record.get("type").and_then(Value::as_str) == Some("response")
            && record.get("id").and_then(Value::as_str) == Some(id)
    }

    pub fn events<'a>(records: &'a [Value], kind: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        records
            .iter()
            .filter(move |record| record.get("type").and_then(Value::as_str) == Some(kind))
    }

    pub fn event_kind(record: &Value) -> Option<&str> {
        record.get("type").and_then(Value::as_str)
    }

    pub fn subtype(record: &Value) -> &str {
        record
            .get("subtype")
            .and_then(Value::as_str)
            .expect("subtype")
    }

    pub fn fake_call<'a>(records: &'a [Value], method: &str) -> &'a Value {
        events(records, "fake_call")
            .find(|record| record.get("method").and_then(Value::as_str) == Some(method))
            .unwrap_or_else(|| panic!("fake_call {method} present"))
    }

    pub fn first_assistant_text(records: &[Value]) -> String {
        let assistant = events(records, "assistant")
            .next()
            .expect("assistant event");
        assistant
            .get("message")
            .and_then(|message| message.get("content"))
            .and_then(Value::as_array)
            .expect("assistant content array")
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect()
    }

    pub fn query_options(sidecar: &mut Sidecar) -> Value {
        sidecar.wait("queryOptions fake_call", |records| {
            events(records, "fake_call")
                .any(|record| record.get("method").and_then(Value::as_str) == Some("queryOptions"))
        });
        fake_call(&sidecar.records, "queryOptions")
            .get("args")
            .and_then(Value::as_array)
            .expect("queryOptions args")
            .first()
            .cloned()
            .expect("options object")
    }
}

use super::jsonl_process::JsonlRecord;
use serde_json::{json, Value};
use sidecar_harness::{
    event_kind, events, fake_call, first_assistant_text, subtype, Sidecar, POLL_INTERVAL,
    STEP_TIMEOUT,
};
use std::sync::mpsc::TryRecvError;
use std::thread::sleep;
use std::time::Instant;

#[test]
fn init_reports_session_catalog_and_post_init_commands() {
    let mut sidecar = Sidecar::spawn();
    let response = sidecar.init();
    assert_eq!(
        response.get("command").and_then(Value::as_str),
        Some("init")
    );
    assert_eq!(response.get("success"), Some(&Value::Bool(true)));
    let data = response.get("data").expect("init data");
    let session_id = data
        .get("sessionId")
        .and_then(Value::as_str)
        .expect("sessionId");
    let parts: Vec<&str> = session_id.split('-').collect();
    assert_eq!(
        parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
        vec![8, 4, 4, 4, 12]
    );
    assert!(session_id
        .chars()
        .all(|c| c.is_ascii_hexdigit() || c == '-'));
    let models = data
        .get("models")
        .and_then(Value::as_array)
        .expect("models");
    assert_eq!(models.len(), 2);
    assert_eq!(
        models[0].get("value").and_then(Value::as_str),
        Some("default")
    );
    assert_eq!(
        models[1].get("displayName").and_then(Value::as_str),
        Some("Haiku")
    );
    let commands = data
        .get("commands")
        .and_then(Value::as_array)
        .expect("commands");
    assert_eq!(commands.len(), 1);
    assert_eq!(
        commands[0].get("name").and_then(Value::as_str),
        Some("compact")
    );
    assert_eq!(
        data.get("initialization")
            .expect("initialization")
            .get("models")
            .and_then(Value::as_array),
        Some(models)
    );

    let usage = sidecar.ask("get_context_usage", json!({}));
    assert_eq!(usage.get("success"), Some(&Value::Bool(true)));
    let usage_data = usage.get("data").expect("usage data");
    assert_eq!(
        usage_data.get("totalTokens").and_then(Value::as_i64),
        Some(25730)
    );
    assert_eq!(
        usage_data.get("maxTokens").and_then(Value::as_i64),
        Some(200000)
    );
    assert_eq!(
        usage_data.get("percentage").and_then(Value::as_i64),
        Some(13)
    );

    let tool_id = sidecar.send("prompt", json!({ "message": "TOOL please" }));
    assert_eq!(
        sidecar.response(&tool_id).get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("tool turn", |records| {
        events(records, "result").any(|record| subtype(record) == "success")
    });
    let decision = fake_call(&sidecar.records, "canUseTool")
        .get("result")
        .expect("canUseTool decision");
    assert_eq!(
        decision.get("behavior").and_then(Value::as_str),
        Some("allow")
    );
    assert_eq!(
        sidecar
            .ask("set_model", json!({ "model": "haiku" }))
            .get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("setModel fake_call", |records| {
        events(records, "fake_call")
            .any(|record| record.get("method").and_then(Value::as_str) == Some("setModel"))
    });
    assert_eq!(
        fake_call(&sidecar.records, "setModel").get("args"),
        Some(&json!(["haiku"]))
    );
    assert_eq!(
        sidecar
            .ask("set_effort", json!({ "level": "high" }))
            .get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("applyFlagSettings fake_call", |records| {
        events(records, "fake_call")
            .any(|record| record.get("method").and_then(Value::as_str) == Some("applyFlagSettings"))
    });
    let settings = fake_call(&sidecar.records, "applyFlagSettings")
        .get("args")
        .and_then(Value::as_array)
        .and_then(|args| args.first())
        .expect("applyFlagSettings settings");
    assert_eq!(
        settings.get("effortLevel").and_then(Value::as_str),
        Some("high")
    );
}

#[test]
fn prompt_abort_and_image_cases() {
    let mut sidecar = Sidecar::spawn();
    sidecar.init();
    let hello = sidecar.ask("prompt", json!({ "message": "hello" }));
    assert_eq!(hello.get("success"), Some(&Value::Bool(true)));
    assert_eq!(
        hello
            .get("data")
            .and_then(|data| data.get("disposition"))
            .and_then(Value::as_str),
        Some("started")
    );
    sidecar.wait("result success", |records| {
        events(records, "result").any(|record| subtype(record) == "success")
    });
    let turn: Vec<&str> = sidecar
        .records
        .iter()
        .filter(|record| {
            matches!(
                event_kind(record),
                Some("system") | Some("stream_event") | Some("assistant") | Some("result")
            )
        })
        .filter_map(event_kind)
        .collect();
    assert_eq!(turn, vec!["system", "stream_event", "assistant", "result"]);
    assert_eq!(
        subtype(events(&sidecar.records, "system").next().expect("system")),
        "init"
    );
    assert_eq!(
        subtype(events(&sidecar.records, "result").next().expect("result")),
        "success"
    );

    let image_id = sidecar.send(
        "prompt",
        json!({
            "message": "look",
            "images": [{ "data": "AAAA", "mimeType": "image/png" }]
        }),
    );
    assert_eq!(
        sidecar.response(&image_id).get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("image result", |records| {
        events(records, "result")
            .filter(|record| subtype(record) == "success")
            .count()
            >= 2
    });
    let image_text = events(&sidecar.records, "assistant")
        .last()
        .map(|assistant| {
            assistant
                .get("message")
                .and_then(|message| message.get("content"))
                .and_then(Value::as_array)
                .expect("assistant content array")
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default();
    assert!(
        image_text.contains("images=1:image/png"),
        "text: {image_text}"
    );

    let bad = sidecar.ask(
        "prompt",
        json!({ "message": "look", "images": [{ "data": 1 }] }),
    );
    assert_eq!(bad.get("command").and_then(Value::as_str), Some("prompt"));
    assert_eq!(bad.get("success"), Some(&Value::Bool(false)));
    let error = bad.get("error").and_then(Value::as_str).unwrap_or_default();
    assert!(error.contains("prompt images must be"), "error: {error}");

    assert_eq!(
        sidecar
            .ask("prompt", json!({ "message": "SLOW please" }))
            .get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("stream_event", |records| {
        events(records, "stream_event").next().is_some()
    });
    let abort = sidecar.ask("abort", json!({}));
    assert_eq!(abort.get("command").and_then(Value::as_str), Some("abort"));
    assert_eq!(abort.get("success"), Some(&Value::Bool(true)));
    sidecar.wait("interrupted result", |records| {
        events(records, "result").any(|record| subtype(record) == "error_during_execution")
    });
    assert_eq!(
        fake_call(&sidecar.records, "interrupt")
            .get("args")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0)
    );
    let result = events(&sidecar.records, "result")
        .find(|record| subtype(record) == "error_during_execution")
        .expect("interrupted result");
    assert_eq!(
        result.get("terminal_reason").and_then(Value::as_str),
        Some("aborted_streaming")
    );
    assert_eq!(result.get("is_error"), Some(&Value::Bool(true)));
    assert_eq!(
        sidecar
            .ask("prompt", json!({ "message": "again" }))
            .get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("second result success", |records| {
        events(records, "result").any(|record| subtype(record) == "success")
    });
}

#[test]
fn claude_pump_failures_1274_1556() {
    for (label, message, wait_exit) in [
        ("pump failure result", "PUMP_FAIL now", false),
        ("exhausted stream result", "EXHAUST now", false),
        ("pump failure exit", "PUMP_FAIL now", true),
        ("exhausted stream exit", "EXHAUST now", true),
    ] {
        let mut sidecar = Sidecar::spawn();
        sidecar.init();
        assert_eq!(
            sidecar
                .ask("prompt", json!({ "message": message }))
                .get("success"),
            Some(&Value::Bool(true)),
            "prompt accepted: {label}"
        );
        sidecar.wait(label, |records| {
            events(records, "result")
                .any(|record| record.get("is_error").and_then(Value::as_bool) == Some(true))
        });
        let result = events(&sidecar.records, "result")
            .find(|record| record.get("is_error").and_then(Value::as_bool) == Some(true))
            .expect("error result");
        assert_eq!(subtype(result), "error_during_execution", "{label}");
        assert!(
            !result
                .get("result")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .is_empty(),
            "error result carries a message: {label}"
        );
        if wait_exit {
            sidecar.wait_for_exit(label);
        }
    }
}

#[test]
fn guard_shutdown_and_u2028_prompt_cases() {
    {
        let mut sidecar = Sidecar::spawn();
        let early = sidecar.ask("prompt", json!({ "message": "too early" }));
        assert_eq!(
            early.get("success"),
            Some(&Value::Bool(false)),
            "prompt before init fails"
        );
        assert!(early.get("error").and_then(Value::as_str).is_some());
        assert_eq!(sidecar.init().get("success"), Some(&Value::Bool(true)));
        let again = sidecar.ask("init", json!({ "cwd": env!("CARGO_MANIFEST_DIR") }));
        assert_eq!(
            again.get("success"),
            Some(&Value::Bool(false)),
            "second init fails"
        );
        assert!(again.get("error").and_then(Value::as_str).is_some());
    }

    {
        let mut sidecar = Sidecar::spawn();
        assert_eq!(sidecar.init().get("success"), Some(&Value::Bool(true)));
        let shutdown = sidecar.ask("shutdown", json!({}));
        assert_eq!(
            shutdown.get("command").and_then(Value::as_str),
            Some("shutdown")
        );
        assert_eq!(shutdown.get("success"), Some(&Value::Bool(true)));
        let deadline = Instant::now() + STEP_TIMEOUT;
        let mut exited = 0;
        loop {
            match sidecar.process.try_recv() {
                Ok(JsonlRecord::Record(_)) => {}
                Ok(JsonlRecord::Error(text)) => panic!("protocol error after shutdown: {text}"),
                Ok(JsonlRecord::Exited) => exited += 1,
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
            assert!(
                Instant::now() < deadline,
                "timed out; stderr: {}",
                sidecar.process.stderr_tail()
            );
            sleep(POLL_INTERVAL);
        }
        assert_eq!(exited, 1, "Exited arrives exactly once");
    }

    {
        let mut sidecar = Sidecar::spawn();
        sidecar.init();
        let message = format!("hello{}world", '\u{2028}');
        let response = sidecar.ask("prompt", json!({ "message": message }));
        assert_eq!(response.get("success"), Some(&Value::Bool(true)));
        assert_eq!(
            response
                .get("data")
                .and_then(|data| data.get("disposition"))
                .and_then(Value::as_str),
            Some("started")
        );
        sidecar.wait("turn result", |records| {
            events(records, "result").any(|record| subtype(record) == "success")
        });
        assert_eq!(events(&sidecar.records, "result").count(), 1);
        assert!(!sidecar
            .records
            .iter()
            .any(|record| { record.get("command").and_then(Value::as_str) == Some("parse") }));
    }
}

#[test]
fn form_elicitation_and_secret_cases() {
    let mut sidecar = Sidecar::spawn();
    sidecar.init();
    assert_eq!(
        sidecar
            .ask("prompt", json!({ "message": "ELICIT go" }))
            .get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("elicitation_request", |records| {
        events(records, "elicitation_request").next().is_some()
    });
    let request = events(&sidecar.records, "elicitation_request")
        .next()
        .expect("elicitation request record");
    assert_eq!(
        request.get("message").and_then(Value::as_str),
        Some("Pick a name")
    );
    let properties = request
        .get("schema")
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("schema properties object");
    assert!(properties.contains_key("name"), "schema: {properties:?}");
    let request_id = request
        .get("id")
        .and_then(Value::as_str)
        .expect("request id")
        .to_owned();
    sidecar
        .process
        .send_with_id(
            "elicitation_response",
            &request_id,
            json!({ "action": "accept", "content": { "name": "Ada" } }),
        )
        .expect("send elicitation response");
    assert_eq!(
        sidecar.response(&request_id).get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("elicit result", |records| {
        events(records, "result").any(|record| subtype(record) == "success")
    });
    assert_eq!(
        first_assistant_text(&sidecar.records),
        r#"elicit:accept:{"name":"Ada"}"#
    );

    for (message, want_contains) in [
        ("ELICIT go", "elicit:cancel"),
        ("ELICIT_SECRET go", "elicit:decline:null"),
    ] {
        let mut sidecar = Sidecar::spawn();
        sidecar.init();
        assert_eq!(
            sidecar
                .ask("prompt", json!({ "message": message }))
                .get("success"),
            Some(&Value::Bool(true))
        );
        if message == "ELICIT go" {
            sidecar.wait("elicitation_request", |records| {
                events(records, "elicitation_request").next().is_some()
            });
            assert_eq!(
                sidecar.ask("abort", json!({})).get("success"),
                Some(&Value::Bool(true))
            );
        }
        sidecar.wait("elicit result", |records| {
            events(records, "result").any(|record| subtype(record) == "success")
        });
        if message == "ELICIT_SECRET go" {
            assert!(!sidecar.records.iter().any(|record| {
                record.get("type").and_then(Value::as_str) == Some("elicitation_request")
            }));
        }
        let text = first_assistant_text(&sidecar.records);
        if want_contains == "elicit:decline:null" {
            assert_eq!(text, want_contains);
        } else {
            assert!(text.contains(want_contains), "assistant text: {text}");
        }
    }

    let mut sidecar = Sidecar::spawn();
    sidecar.init();
    let id = "not-a-real-elicitation-id";
    sidecar
        .process
        .send_with_id("elicitation_response", id, json!({ "action": "accept" }))
        .expect("send elicitation response with unknown id");
    let answer = sidecar.response(id);
    assert_eq!(answer.get("success"), Some(&Value::Bool(false)));
    let error = answer
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        error.contains("unknown or invalid elicitation answer"),
        "error: {error}"
    );
}

#[test]
fn ask_user_question_hook_forwards_elicitation_1358() {
    for (action, decision) in [("accept", "allow"), ("decline", "deny")] {
        let mut sidecar = Sidecar::spawn();
        sidecar.init();
        assert_eq!(
            sidecar
                .ask("prompt", json!({ "message": "ASK please" }))
                .get("success"),
            Some(&Value::Bool(true))
        );
        sidecar.wait("elicitation_request", |records| {
            events(records, "elicitation_request").next().is_some()
        });
        let request = events(&sidecar.records, "elicitation_request")
            .next()
            .expect("elicitation request");
        assert_eq!(
            request.get("message").and_then(Value::as_str),
            Some("Red or blue?")
        );
        let properties = request
            .get("schema")
            .and_then(|schema| schema.get("properties"))
            .and_then(Value::as_object)
            .expect("schema properties object");
        let question_0 = properties.get("question_0").expect("schema has question_0");
        assert_eq!(
            question_0.get("title").and_then(Value::as_str),
            Some("Color")
        );
        let one_of = question_0
            .get("oneOf")
            .and_then(Value::as_array)
            .expect("question_0 oneOf");
        assert_eq!(
            one_of
                .iter()
                .filter_map(|option| option.get("const").and_then(Value::as_str))
                .collect::<Vec<_>>(),
            vec!["Red", "Blue"]
        );
        assert!(properties.contains_key("question_0_other"));
        let request_id = request
            .get("id")
            .and_then(Value::as_str)
            .expect("request id")
            .to_owned();
        sidecar
            .process
            .send_with_id(
                "elicitation_response",
                &request_id,
                json!({ "action": action, "content": { "question_0": "Blue" } }),
            )
            .expect("send elicitation response");
        assert_eq!(
            sidecar.response(&request_id).get("success"),
            Some(&Value::Bool(true))
        );
        sidecar.wait("ask turn result", |records| {
            events(records, "result").any(|record| subtype(record) == "success")
        });
        let text = first_assistant_text(&sidecar.records);
        let parsed: Value = serde_json::from_str(text.trim_start_matches("ask:"))
            .unwrap_or_else(|error| panic!("parse hook decision from {text:?}: {error}"));
        let output = parsed
            .get("hookSpecificOutput")
            .expect("hookSpecificOutput");
        assert_eq!(
            output.get("permissionDecision").and_then(Value::as_str),
            Some(decision)
        );
        if action == "accept" {
            assert_eq!(
                output
                    .get("updatedInput")
                    .and_then(|input| input.get("answers")),
                Some(&json!({ "Red or blue?": "Blue" })),
                "hook injects the operator's answers into the tool input"
            );
        }
    }
}

#[test]
fn claude_init_forwards_effort_issue_1813() {
    use sidecar_harness::query_options;

    let mut sidecar = Sidecar::spawn();
    sidecar.init_fields(json!({ "cwd": env!("CARGO_MANIFEST_DIR"), "effort": "high" }));
    let options = query_options(&mut sidecar);
    assert_eq!(
        options.get("effort"),
        Some(&json!("high")),
        "init must forward effort to the SDK query options (issue #1813)"
    );
}

#[test]
fn claude_init_options_and_task_tools_issues_1333_1357() {
    use sidecar_harness::query_options;

    let mut sidecar = Sidecar::spawn();
    sidecar.init();
    let options = query_options(&mut sidecar);
    assert_eq!(
        options.get("systemPrompt"),
        Some(&json!({ "type": "preset", "preset": "claude_code" })),
        "init must pass the claude_code system prompt preset (issue #1333)"
    );
    assert_eq!(
        options
            .get("env")
            .and_then(|env| env.get("CLAUDE_CODE_ENABLE_TODO_TOOLS")),
        Some(&json!("1")),
        "init must pass CLAUDE_CODE_ENABLE_TODO_TOOLS=1 (issue #1357)"
    );
    assert_eq!(
        sidecar
            .ask("prompt", json!({ "message": "TASKS now" }))
            .get("success"),
        Some(&Value::Bool(true))
    );
    sidecar.wait("task turn result", |records| {
        events(records, "result").any(|record| subtype(record) == "success")
    });
    let plans: Vec<Value> = events(&sidecar.records, "ajax_plan").cloned().collect();
    assert_eq!(plans.len(), 4, "ajax_plan updates: {plans:?}");
    let expected = [
        json!([{ "content": "alpha", "status": "pending" }]),
        json!([
            { "content": "alpha", "status": "pending" },
            { "content": "beta", "status": "pending" }
        ]),
        json!([
            { "content": "alpha", "status": "in_progress" },
            { "content": "beta", "status": "pending" }
        ]),
        json!([
            { "content": "alpha", "status": "completed" },
            { "content": "beta", "status": "pending" }
        ]),
    ];
    for (index, entries) in expected.iter().enumerate() {
        assert_eq!(plans[index].get("entries"), Some(entries));
    }
    let plan_positions: Vec<usize> = sidecar
        .records
        .iter()
        .enumerate()
        .filter(|(_, record)| event_kind(record) == Some("ajax_plan"))
        .map(|(index, _)| index)
        .collect();
    let task_result_index = |needle: &str| {
        sidecar
            .records
            .iter()
            .position(|record| {
                event_kind(record) == Some("user") && record.to_string().contains(needle)
            })
            .unwrap_or_else(|| panic!("task result for {needle} forwarded"))
    };
    assert!(plan_positions[0] > task_result_index("Task #1"));
    assert!(plan_positions[1] > task_result_index("Task #2"));
    let result_index = sidecar
        .records
        .iter()
        .position(|record| event_kind(record) == Some("result"))
        .expect("turn result forwarded");
    assert!(plan_positions[3] < result_index);
}

#[test]
fn init_read_only_flag_controls_disallowed_tools() {
    use sidecar_harness::query_options;

    let mut sidecar = Sidecar::spawn();
    sidecar.init_fields(json!({ "cwd": env!("CARGO_MANIFEST_DIR"), "readOnly": true }));
    let options = query_options(&mut sidecar);
    let disallowed = options
        .get("disallowedTools")
        .and_then(Value::as_array)
        .expect("disallowedTools for read-only init");
    for tool in ["Edit", "Write", "Bash"] {
        assert!(
            disallowed.iter().any(|entry| entry.as_str() == Some(tool)),
            "read-only init must disallow {tool}"
        );
    }

    let mut sidecar = Sidecar::spawn();
    sidecar.init();
    let options = query_options(&mut sidecar);
    assert!(
        options.get("disallowedTools").is_none(),
        "normal init must not pass disallowedTools"
    );
}

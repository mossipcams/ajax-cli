use std::path::Path;

use serde_json::{json, Value};

use super::claude_sidecar_tests::sidecar_harness::{events, subtype, Sidecar};
use super::jsonl_process::JsonlProcess;

#[test]
fn prompt_with_pdf_attachment_records_document_block() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let scratch = manifest.join("../../target/ajax-sidecar-tests/pdf-document-block");
    std::fs::create_dir_all(&scratch).expect("create recorder scratch dir");
    let calls_file = scratch.join("prompt-messages.jsonl");
    let sdk_module = scratch.join("recorder_sdk.mjs");
    std::fs::write(&sdk_module, recorder_sdk_source(&calls_file))
        .expect("write recorder sdk module");
    std::fs::write(&calls_file, "").expect("create recorder calls file");

    let args: Vec<String> = vec![
        manifest
            .join("sidecar/claude_sdk_sidecar.mjs")
            .to_string_lossy()
            .into_owned(),
        "--sdk-module".to_owned(),
        sdk_module.to_string_lossy().into_owned(),
    ];
    let mut sidecar = Sidecar {
        process: JsonlProcess::spawn(Path::new("node"), &args, manifest)
            .expect("claude sdk sidecar must spawn (is node installed?)"),
        records: Vec::new(),
    };
    sidecar.init();
    let prompt_id = sidecar.send(
        "prompt",
        json!({
            "message": "read this",
            "images": [{ "data": "R0lGODlh", "mimeType": "application/pdf" }]
        }),
    );
    let response = sidecar.response(&prompt_id);
    assert_eq!(response.get("success"), Some(&Value::Bool(true)));
    sidecar.wait("result success", |records| {
        events(records, "result").any(|record| subtype(record) == "success")
    });

    let recorded = std::fs::read_to_string(&calls_file).expect("read recorded prompt messages");
    let user = recorded
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|message| message.get("type").and_then(Value::as_str) == Some("user"))
        .expect("user message recorded");
    let content = user
        .get("message")
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
        .expect("user content array");
    let document = content
        .iter()
        .find(|block| block.get("type").and_then(Value::as_str) == Some("document"))
        .expect("document block recorded for application/pdf attachment");
    assert_eq!(
        document
            .get("source")
            .and_then(|source| source.get("type"))
            .and_then(Value::as_str),
        Some("base64")
    );
    assert_eq!(
        document
            .get("source")
            .and_then(|source| source.get("media_type"))
            .and_then(Value::as_str),
        Some("application/pdf")
    );
    assert_eq!(
        document
            .get("source")
            .and_then(|source| source.get("data"))
            .and_then(Value::as_str),
        Some("R0lGODlh")
    );
}

fn recorder_sdk_source(calls_file: &Path) -> String {
    format!(
        r#"import {{ appendFileSync }} from "node:fs";

const CALLS_FILE = {};

export function query({{ prompt }}) {{
  const queued = [];
  let waiting = null;
  let closed = false;

  function emit(message) {{
    if (waiting) {{
      const resolve = waiting;
      waiting = null;
      resolve({{ value: message, done: false }});
    }} else {{
      queued.push(message);
    }}
  }}

  (async () => {{
    try {{
      for await (const message of prompt) {{
        appendFileSync(CALLS_FILE, JSON.stringify(message) + "\n");
        if (message?.type === "user") {{
          emit({{
            type: "assistant",
            session_id: "recorder",
            parent_tool_use_id: null,
            message: {{ role: "assistant", content: [{{ type: "text", text: "recorded" }}] }},
          }});
          emit({{
            type: "result",
            subtype: "success",
            is_error: false,
            result: "recorded",
            session_id: "recorder",
          }});
        }}
      }}
    }} catch (error) {{
      appendFileSync(
        CALLS_FILE,
        JSON.stringify({{ recorded: "loop_error", error: String(error?.message ?? error) }}) + "\n",
      );
    }}
  }})();

  return {{
    [Symbol.asyncIterator]() {{
      return {{
        next() {{
          if (queued.length > 0) return Promise.resolve({{ value: queued.shift(), done: false }});
          if (closed) return Promise.resolve({{ value: undefined, done: true }});
          return new Promise((resolve) => {{
            waiting = resolve;
          }});
        }},
      }};
    }},
    close() {{
      closed = true;
      if (waiting) {{
        const resolve = waiting;
        waiting = null;
        resolve({{ value: undefined, done: true }});
      }}
    }},
  }};
}}
"#,
        serde_json::to_string(&calls_file.to_string_lossy()).expect("calls path as JS string")
    )
}

use super::claude_sidecar_tests::sidecar_harness::{
    events, fake_call, query_options, subtype, Sidecar,
};
use super::launch_policy::{CLAUDE_ALLOWED_TOOLS, CLAUDE_DISALLOWED_TOOLS};
use serde_json::{json, Value};

#[test]
fn init_read_only_flag_controls_disallowed_tools() {
    let mut sidecar = Sidecar::spawn();
    sidecar.init_fields(json!({
        "cwd": env!("CARGO_MANIFEST_DIR"),
        "readOnly": {
            "allowedTools": CLAUDE_ALLOWED_TOOLS,
            "disallowedTools": CLAUDE_DISALLOWED_TOOLS,
        },
    }));
    let options = query_options(&mut sidecar);
    assert_eq!(
        options.get("permissionMode").and_then(Value::as_str),
        Some("default"),
        "read-only init must use default permission mode"
    );
    assert!(
        options.get("allowDangerouslySkipPermissions").is_none(),
        "read-only init must not skip permissions"
    );
    let disallowed = options
        .get("disallowedTools")
        .and_then(Value::as_array)
        .expect("disallowedTools for read-only init");
    for tool in ["Edit", "Write", "Bash", "Task"] {
        assert!(
            disallowed.iter().any(|entry| entry.as_str() == Some(tool)),
            "read-only init must disallow {tool}"
        );
    }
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
        Some("deny"),
        "read-only canUseTool must deny non-read-only tools: {decision}"
    );

    let mut sidecar = Sidecar::spawn();
    sidecar.init();
    let options = query_options(&mut sidecar);
    assert_eq!(
        options.get("permissionMode").and_then(Value::as_str),
        Some("bypassPermissions"),
        "normal init must keep bypassPermissions"
    );
    assert!(
        options.get("disallowedTools").is_none(),
        "normal init must not pass disallowedTools"
    );
}

#[test]
fn init_read_only_rejects_malformed_tool_lists() {
    for spec in [
        json!({ "allowedTools": ["Read"] }),
        json!({ "allowedTools": ["Read"], "disallowedTools": "Bash" }),
        json!(["Read"]),
        json!(true),
    ] {
        let mut sidecar = Sidecar::spawn();
        let response = sidecar.init_fields(json!({
            "cwd": env!("CARGO_MANIFEST_DIR"),
            "readOnly": spec,
        }));
        assert_eq!(
            response.get("success"),
            Some(&Value::Bool(false)),
            "readOnly {spec} must fail init"
        );
    }
}

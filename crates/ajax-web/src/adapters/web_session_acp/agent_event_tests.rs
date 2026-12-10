use super::agent_event::{AgentEvent, NativeEvent};
use super::AcpClientEvent;

#[test]
fn native_event_variants_carry_expected_fields_and_wrappers() {
    if let NativeEvent::AgentText(value) = &NativeEvent::AgentText("hello".to_string()) {
        assert_eq!(value, "hello");
    } else {
        panic!("expected AgentText");
    }
    if let NativeEvent::AgentThought(value) = &NativeEvent::AgentThought("thinking...".to_string())
    {
        assert_eq!(value, "thinking...");
    } else {
        panic!("expected AgentThought");
    }

    let call = NativeEvent::ToolCall {
        id: "t1".to_string(),
        title: "ls -la".to_string(),
        kind: "execute".to_string(),
        status: "in_progress".to_string(),
        raw_input: Some(serde_json::json!({"command": "ls -la"})),
    };
    if let NativeEvent::ToolCall {
        id,
        title,
        kind,
        status,
        raw_input,
    } = &call
    {
        assert_eq!(id, "t1");
        assert_eq!(title, "ls -la");
        assert_eq!(kind, "execute");
        assert_eq!(status, "in_progress");
        assert_eq!(
            raw_input.as_ref(),
            Some(&serde_json::json!({"command": "ls -la"}))
        );
    } else {
        panic!("expected ToolCall");
    }

    let update = NativeEvent::ToolCallUpdate {
        id: "t1".to_string(),
        status: "completed".to_string(),
        content: Some("done".to_string()),
        images: Vec::new(),
        raw_input: None,
    };
    if let NativeEvent::ToolCallUpdate {
        id,
        status,
        content,
        ..
    } = &update
    {
        assert_eq!(id, "t1");
        assert_eq!(status, "completed");
        assert_eq!(content.as_deref(), Some("done"));
    } else {
        panic!("expected ToolCallUpdate");
    }

    if let NativeEvent::Plan(entries) = &NativeEvent::Plan(vec![
        ("step a".to_string(), "in_progress".to_string()),
        ("step b".to_string(), "pending".to_string()),
    ]) {
        assert_eq!(entries.len(), 2);
    } else {
        panic!("expected Plan");
    }

    let usage = NativeEvent::Usage {
        used: 1200,
        size: 4000,
    };
    if let NativeEvent::Usage { used, size } = &usage {
        assert_eq!(*used, 1200);
        assert_eq!(*size, 4000);
    } else {
        panic!("expected Usage");
    }

    let native = AgentEvent::Native(NativeEvent::AgentText("hello".to_string()));
    assert!(matches!(
        native,
        AgentEvent::Native(NativeEvent::AgentText(_))
    ));
    let acp = AgentEvent::Acp(AcpClientEvent::Error("boom".to_string()));
    assert!(matches!(acp, AgentEvent::Acp(AcpClientEvent::Error(_))));
}

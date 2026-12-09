use super::replay::{build_attach, pending_elicitation};
use super::transcript::TranscriptLog;
use super::SessionServerEvent;

fn request_event(request_id: &str) -> SessionServerEvent {
    SessionServerEvent::ElicitationRequest {
        request_id: request_id.to_string(),
        message: "Pick target".to_string(),
        schema: serde_json::json!({
            "type": "object",
            "properties": { "target": { "type": "string" } }
        }),
    }
}

#[test]
fn pending_elicitation_and_attach_report_open_request_and_clear_resolved_one() {
    let resolved = SessionServerEvent::ElicitationResolved {
        request_id: "e1".to_string(),
        action: "accept".to_string(),
    };
    let cases = [
        (vec![request_event("e1"), resolved], None),
        (
            vec![request_event("e1")],
            Some(("e1".to_string(), "Pick target".to_string())),
        ),
    ];
    for (events, expected) in cases {
        let mut log = TranscriptLog::default();
        log.append(events);
        let pending = pending_elicitation(&log).map(|item| (item.request_id, item.message));
        assert_eq!(pending, expected);
        let (snapshot, _) = build_attach(&log, "auto".into(), true, None, Default::default());
        let shown = snapshot.pending_elicitation.map(|item| item.request_id);
        assert_eq!(shown, expected.map(|(id, _)| id));
    }
}

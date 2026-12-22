use super::{app_with, context_with_task, json_of, TestBridge};
use crate::adapters::web_session_store;
use crate::slices::web_session::SessionServerEvent;
use axum::{body::Body, http::Request as AxumRequest};
use tower::ServiceExt;

const HANDLE: &str = "web/fix-login";
const TRANSCRIPT: &str = "/api/tasks/web/fix-login/session/transcript";

fn message(role: &str, text: &str) -> SessionServerEvent {
    SessionServerEvent::Message {
        role: role.to_string(),
        text: text.to_string(),
        content_blocks: Vec::new(),
        item_id: format!("{role}-{text}"),
        message_id: None,
        at_ms: None,
    }
}

fn events(count: usize) -> Vec<SessionServerEvent> {
    (0..count)
        .map(|i| {
            message(
                if i % 2 == 0 { "user" } else { "assistant" },
                &i.to_string(),
            )
        })
        .collect()
}

async fn transcript_get(app: &axum::Router, cookie: &str, path: &str) -> axum::response::Response {
    send_transcript_request(app, cookie, path, Some("localhost"), None).await
}

async fn transcript_body(app: &axum::Router, cookie: &str, path: &str) -> serde_json::Value {
    let response = transcript_get(app, cookie, path).await;
    assert_eq!(response.status(), 200);
    json_of(response).await
}

async fn send_transcript_request(
    app: &axum::Router,
    cookie: &str,
    path: &str,
    host: Option<&str>,
    origin: Option<&str>,
) -> axum::response::Response {
    let mut builder = AxumRequest::builder().uri(path).header("cookie", cookie);
    if let Some(host) = host {
        builder = builder.header("host", host);
    }
    if let Some(origin) = origin {
        builder = builder.header("origin", origin);
    }
    app.clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

fn seeded_state(tag: &str, events: &[SessionServerEvent]) -> (String, axum::Router) {
    let (state, cookie, app) = app_with(context_with_task(), TestBridge::default(), tag);
    web_session_store::append_events(&state.state_dir, HANDLE, events);
    (cookie, app)
}

fn cursors(body: &serde_json::Value) -> Vec<usize> {
    body["events"]
        .as_array()
        .expect("events array")
        .iter()
        .map(|event| event["cursor"].as_u64().expect("cursor") as usize)
        .collect()
}

#[tokio::test]
async fn session_transcript_enforces_origin_guard() {
    let (cookie, app) = seeded_state("session-transcript-origin", &events(2));

    let allowed = [
        (Some("localhost"), None),
        (Some("localhost"), Some("http://localhost")),
        (Some("localhost"), Some("http://LOCALHOST")),
    ];
    for (host, origin) in allowed {
        let response = send_transcript_request(&app, &cookie, TRANSCRIPT, host, origin).await;
        assert_eq!(response.status(), 200);
        let body = json_of(response).await;
        assert_eq!(cursors(&body), vec![0, 1]);
    }

    let forbidden = [
        (Some("localhost"), Some("http://evil.example")),
        (Some("localhost"), Some("null")),
        (Some("localhost"), Some("ftp://localhost")),
        (Some("localhost"), Some("localhost")),
        (Some("localhost"), Some("http://localhost@evil.example")),
        (None, Some("http://localhost")),
    ];
    for (host, origin) in forbidden {
        let response = send_transcript_request(&app, &cookie, TRANSCRIPT, host, origin).await;
        assert_eq!(response.status(), 403, "host {host:?} origin {origin:?}");
        let body = json_of(response).await;
        assert_eq!(body["ok"], false);
        assert_eq!(body["error"], "origin forbidden");
    }
}

#[tokio::test]
async fn session_transcript_returns_windowed_events_with_from_and_floor() {
    let (cookie, app) = seeded_state("session-transcript-window", &events(7));

    let cases = [
        ("", vec![0, 1, 2, 3, 4, 5, 6]),
        ("?before=3", vec![0, 1, 2]),
        ("?limit=2000", vec![0, 1, 2, 3, 4, 5, 6]),
    ];
    for (query, expected) in cases {
        let body = transcript_body(&app, &cookie, &format!("{TRANSCRIPT}{query}")).await;
        assert_eq!(body["protocolVersion"], 2);
        assert_eq!(cursors(&body), expected);
        assert_eq!(body["from"], 0);
        assert_eq!(body["floor"], 0);
    }
}

#[tokio::test]
async fn session_transcript_rejects_non_numeric_query_values() {
    let (cookie, app) = seeded_state("session-transcript-bad-query", &events(1));

    for path in [
        "/api/tasks/web/fix-login/session/transcript?limit=abc",
        "/api/tasks/web/fix-login/session/transcript?before=nope",
    ] {
        let response = transcript_get(&app, &cookie, path).await;
        assert_eq!(response.status(), 400, "expected 400 for {path}");
        let body = json_of(response).await;
        assert_eq!(body["ok"], false);
        assert!(body["error"].is_string());
    }
}

#[tokio::test]
async fn session_transcript_unknown_task_is_404() {
    let (cookie, app) = seeded_state("session-transcript-unknown", &events(1));

    let path = "/api/tasks/web/does-not-exist/session/transcript";
    let response = transcript_get(&app, &cookie, path).await;
    assert_eq!(response.status(), 404);
    let body = json_of(response).await;
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"], "task not found");
}

#[tokio::test]
async fn session_transcript_walk_back_with_from_reaches_floor() {
    let (cookie, app) = seeded_state("session-transcript-walk", &events(5));

    let first = transcript_body(&app, &cookie, &format!("{TRANSCRIPT}?limit=2")).await;
    assert_eq!(first["floor"], 0);
    let from = first["from"].as_u64().expect("from");

    let second = transcript_body(&app, &cookie, &format!("{TRANSCRIPT}?before={from}")).await;
    assert_eq!(cursors(&second), vec![0, 1]);
    assert_eq!(
        second["from"], second["floor"],
        "walk should stop at the floor"
    );

    let third = transcript_body(&app, &cookie, &format!("{TRANSCRIPT}?before=0")).await;
    assert_eq!(
        third["from"], third["floor"],
        "stopped walk stays at the floor"
    );
}

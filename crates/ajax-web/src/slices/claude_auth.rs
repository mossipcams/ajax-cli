use crate::adapters::claude_login_flow::{
    ClaudeLoginFlow, ClaudeLoginPhase, ClaudeLoginTarget, SubmitCodeError,
};
use axum::{body::Bytes, http::StatusCode, response::IntoResponse, Json};
use serde::{Deserialize, Serialize};

const WORKER_FAILED: &str = "claude login worker failed";
const MAX_BODY_BYTES: usize = 8192;

#[derive(Serialize)]
struct ClaudeLoginResponse {
    #[serde(flatten)]
    phase: ClaudeLoginPhase,
    targets: Vec<ClaudeLoginTarget>,
}

#[derive(Deserialize)]
struct ClaudeLoginStartRequest {
    target: ClaudeLoginTarget,
}

#[derive(Deserialize)]
struct ClaudeLoginCodeRequest {
    code: String,
}

fn invalid_request() -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "error": "invalid request" })),
    )
        .into_response()
}

fn worker_failed() -> axum::response::Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({ "error": WORKER_FAILED })),
    )
        .into_response()
}

fn login_response(
    phase: ClaudeLoginPhase,
    targets: Vec<ClaudeLoginTarget>,
) -> axum::response::Response {
    Json(ClaudeLoginResponse { phase, targets }).into_response()
}

pub async fn axum_claude_login_phase() -> axum::response::Response {
    match tokio::task::spawn_blocking(|| {
        let flow = ClaudeLoginFlow::global();
        (flow.phase(), ClaudeLoginFlow::targets())
    })
    .await
    {
        Ok((phase, targets)) => login_response(phase, targets),
        Err(_) => worker_failed(),
    }
}

pub async fn axum_claude_login_start(body: Bytes) -> axum::response::Response {
    if body.len() > MAX_BODY_BYTES {
        return invalid_request();
    }
    let Ok(request) = serde_json::from_slice::<ClaudeLoginStartRequest>(&body) else {
        return invalid_request();
    };
    match tokio::task::spawn_blocking(move || {
        let flow = ClaudeLoginFlow::global();
        (flow.start(request.target), ClaudeLoginFlow::targets())
    })
    .await
    {
        Ok((phase, targets)) => login_response(phase, targets),
        Err(_) => worker_failed(),
    }
}

pub async fn axum_claude_login_code(body: Bytes) -> axum::response::Response {
    if body.len() > MAX_BODY_BYTES {
        return invalid_request();
    }
    let Ok(request) = serde_json::from_slice::<ClaudeLoginCodeRequest>(&body) else {
        return invalid_request();
    };
    match tokio::task::spawn_blocking(move || {
        let flow = ClaudeLoginFlow::global();
        flow.submit_code(&request.code)
            .map(|phase| (phase, ClaudeLoginFlow::targets()))
    })
    .await
    {
        Ok(Ok((phase, targets))) => login_response(phase, targets),
        Ok(Err(SubmitCodeError::NotWaiting)) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "No Claude sign-in is waiting for a code. Start again."
            })),
        )
            .into_response(),
        Ok(Err(SubmitCodeError::Invalid)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "That does not look like a Claude sign-in code."
            })),
        )
            .into_response(),
        Err(_) => worker_failed(),
    }
}

pub async fn axum_claude_login_cancel() -> axum::response::Response {
    match tokio::task::spawn_blocking(|| {
        let flow = ClaudeLoginFlow::global();
        (flow.cancel(), ClaudeLoginFlow::targets())
    })
    .await
    {
        Ok((phase, targets)) => login_response(phase, targets),
        Err(_) => worker_failed(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        routing::{get, post},
        Router,
    };
    use serde_json::json;
    use tower::ServiceExt;

    async fn call(router: Router, method: &str, uri: &str, body: String) -> (StatusCode, Vec<u8>) {
        let request = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body))
            .unwrap();
        let response = router.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, bytes.to_vec())
    }

    fn login_router() -> Router {
        Router::new()
            .route(
                "/api/claude/auth/login",
                get(axum_claude_login_phase).post(axum_claude_login_start),
            )
            .route("/api/claude/auth/login/code", post(axum_claude_login_code))
            .route(
                "/api/claude/auth/login/cancel",
                post(axum_claude_login_cancel),
            )
    }

    #[test]
    fn flattened_response_shape() {
        assert_eq!(
            serde_json::to_value(ClaudeLoginResponse {
                phase: ClaudeLoginPhase::Waiting {
                    target: ClaudeLoginTarget::Host,
                    url: "https://example".into(),
                },
                targets: vec![ClaudeLoginTarget::Sandbox, ClaudeLoginTarget::Host],
            })
            .unwrap(),
            json!({
                "phase": "waiting",
                "target": "host",
                "url": "https://example",
                "targets": ["sandbox", "host"]
            })
        );
        assert_eq!(
            serde_json::to_value(ClaudeLoginResponse {
                phase: ClaudeLoginPhase::Idle,
                targets: vec![ClaudeLoginTarget::Host],
            })
            .unwrap(),
            json!({ "phase": "idle", "targets": ["host"] })
        );
    }

    #[tokio::test]
    async fn phase_route_returns_idle_with_targets() {
        let (status, bytes) = call(
            login_router(),
            "GET",
            "/api/claude/auth/login",
            String::new(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["phase"], json!("idle"));
        assert!(value["targets"].is_array());
        assert!(value["targets"]
            .as_array()
            .unwrap()
            .contains(&json!("host")));
    }

    #[tokio::test]
    async fn code_while_idle_is_conflict() {
        let (status, bytes) = call(
            login_router(),
            "POST",
            "/api/claude/auth/login/code",
            json!({ "code": "SECRET-CODE-123" }).to_string(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(!String::from_utf8_lossy(&bytes).contains("SECRET-CODE-123"));
    }

    #[tokio::test]
    async fn malformed_code_body_is_bad_request_without_echo() {
        let (status, bytes) = call(
            login_router(),
            "POST",
            "/api/claude/auth/login/code",
            "{\"code\":\"SECRET-MALFORMED".to_string(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!String::from_utf8_lossy(&bytes).contains("SECRET-MALFORMED"));
    }

    #[tokio::test]
    async fn oversized_code_body_is_bad_request_without_echo() {
        let mut body = "{\"code\":\"SECRET-OVERSIZED-".to_string();
        body.push_str(&"x".repeat(8192));
        body.push_str("\"}");
        let (status, bytes) =
            call(login_router(), "POST", "/api/claude/auth/login/code", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!String::from_utf8_lossy(&bytes).contains("SECRET-OVERSIZED"));
    }

    #[tokio::test]
    async fn unknown_target_is_bad_request() {
        let (status, bytes) = call(
            login_router(),
            "POST",
            "/api/claude/auth/login",
            json!({ "target": "bogus" }).to_string(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value, json!({ "error": "invalid request" }));
    }
}

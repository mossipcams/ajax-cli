use super::{
    MoonshineProvider, MoonshineSession, ProviderError, ProviderEvent, ProviderSessionConfig,
};
use crate::slices::stt::{
    decode_audio_frame, AudioFrameError, SttClientMessage, SttServerEvent, MAX_AUDIO_FRAME_BYTES,
    STT_PROTOCOL_VERSION,
};
use axum::extract::ws::{Message, WebSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_STT_CONTROL_BYTES: usize = 8_192;
const MAX_STT_BINARY_BYTES: usize = 4 + MAX_AUDIO_FRAME_BYTES;
const STT_EVENT_POLL_MS: u64 = 20;
const STT_READY_TIMEOUT_MS: u64 = 60_000;

#[derive(Default)]
struct SessionState {
    id: Option<String>,
    finalize_deadline: Option<Instant>,
    ready_deadline: Option<Instant>,
    ready: bool,
}

fn cancel_session(session: Option<MoonshineSession>) {
    if let Some(mut session) = session {
        session.cancel();
    }
}

fn stale_control<'a>(
    control: &'a SttClientMessage,
    active_id: Option<&str>,
) -> Option<(&'a str, &'static str)> {
    let (version, session_id, mismatch) = match control {
        SttClientMessage::Stop {
            version,
            session_id,
        } => (*version, session_id, "stt.stop session mismatch"),
        SttClientMessage::Cancel {
            version,
            session_id,
        } => (*version, session_id, "stt.cancel session mismatch"),
        SttClientMessage::Start { .. } => return None,
    };
    if version == STT_PROTOCOL_VERSION && active_id == Some(session_id) {
        return None;
    }
    Some((session_id, mismatch))
}

fn audio_pcm(bytes: &[u8]) -> Result<Vec<u8>, (&'static str, &'static str)> {
    match decode_audio_frame(bytes) {
        Ok((_sequence, pcm)) if pcm.len() <= MAX_AUDIO_FRAME_BYTES => Ok(pcm.to_vec()),
        Ok(_) => Err(("audio_too_large", "STT audio payload too large")),
        Err(AudioFrameError::Truncated) => Err(("audio_truncated", "STT audio frame truncated")),
        Err(AudioFrameError::TooLarge) => Err(("audio_too_large", "STT audio frame too large")),
    }
}

fn provider_event_to_server(
    session_id: &str,
    event: ProviderEvent,
    grace_ms: u64,
    finalize_timeout_ms: u64,
) -> Option<SttServerEvent> {
    match event {
        ProviderEvent::Ready => Some(SttServerEvent::Ready {
            version: STT_PROTOCOL_VERSION,
            session_id: session_id.to_string(),
            pause_grace_period_ms: grace_ms,
            finalization_timeout_ms: finalize_timeout_ms,
        }),
        ProviderEvent::Partial { sequence, text } => Some(SttServerEvent::Partial {
            version: STT_PROTOCOL_VERSION,
            session_id: session_id.to_string(),
            sequence,
            text,
        }),
        ProviderEvent::Final { sequence, text } => Some(SttServerEvent::Final {
            version: STT_PROTOCOL_VERSION,
            session_id: session_id.to_string(),
            sequence,
            text,
        }),
        ProviderEvent::SpeechStarted => Some(SttServerEvent::SpeechStarted {
            version: STT_PROTOCOL_VERSION,
            session_id: session_id.to_string(),
        }),
        ProviderEvent::SpeechEnded => Some(SttServerEvent::SpeechEnded {
            version: STT_PROTOCOL_VERSION,
            session_id: session_id.to_string(),
        }),
        ProviderEvent::Completed => None,
        ProviderEvent::Error { message } => Some(SttServerEvent::Error {
            version: STT_PROTOCOL_VERSION,
            session_id: session_id.to_string(),
            code: "provider_error".to_string(),
            message,
        }),
    }
}

async fn send_stt_event(socket: &mut WebSocket, event: &SttServerEvent) -> bool {
    let Ok(payload) = serde_json::to_string(event) else {
        return false;
    };
    socket.send(Message::Text(payload.into())).await.is_ok()
}

async fn send_stt_error(
    socket: &mut WebSocket,
    session_id: &str,
    code: &str,
    message: impl Into<String>,
) -> bool {
    let event = SttServerEvent::Error {
        version: STT_PROTOCOL_VERSION,
        session_id: session_id.to_string(),
        code: code.to_string(),
        message: message.into(),
    };
    send_stt_event(socket, &event).await
}

fn drain_provider_events(
    session: &mut MoonshineSession,
    session_id: &str,
    grace_ms: u64,
    finalize_timeout_ms: u64,
) -> (Vec<SttServerEvent>, bool) {
    let mut events = Vec::new();
    while let Some(event) = session.poll_event() {
        if let Some(server_event) =
            provider_event_to_server(session_id, event, grace_ms, finalize_timeout_ms)
        {
            events.push(server_event);
        }
    }
    (events, session.is_completed())
}

pub(crate) fn readiness_deadline_expired(
    session_ready: bool,
    ready_deadline: Option<Instant>,
    now: Instant,
) -> bool {
    !session_ready && ready_deadline.is_some_and(|deadline| now >= deadline)
}

pub async fn bridge_task_stt_socket(
    mut socket: WebSocket,
    provider: Arc<Mutex<MoonshineProvider>>,
    finalization_timeout_ms: u64,
    phrase_end_silence_ms: u64,
    pause_grace_period_ms: u64,
    language: String,
) {
    let mut provider_session: Option<MoonshineSession> = None;
    let mut state = SessionState::default();

    loop {
        if let (Some(session), Some(session_id)) = (provider_session.as_mut(), state.id.as_deref())
        {
            let (events, completed) = drain_provider_events(
                session,
                session_id,
                pause_grace_period_ms,
                finalization_timeout_ms,
            );
            for event in events {
                if matches!(event, SttServerEvent::Ready { .. }) {
                    state.ready = true;
                    state.ready_deadline = None;
                }
                if !send_stt_event(&mut socket, &event).await {
                    cancel_session(provider_session.take());
                    return;
                }
            }
            if readiness_deadline_expired(state.ready, state.ready_deadline, Instant::now()) {
                let sid = session_id.to_string();
                let _ = send_stt_error(
                    &mut socket,
                    &sid,
                    "provider_not_ready",
                    "STT worker did not become ready. Run ./scripts/setup-stt.sh and restart ajax web (worker must emit stt.ready).",
                )
                .await;
                cancel_session(provider_session.take());
                state = SessionState::default();
                continue;
            }
            if completed {
                let closed = SttServerEvent::Closed {
                    version: STT_PROTOCOL_VERSION,
                    session_id: session_id.to_string(),
                };
                if !send_stt_event(&mut socket, &closed).await {
                    cancel_session(provider_session.take());
                    return;
                }
                cancel_session(provider_session.take());
                state = SessionState::default();
            } else if state.finalize_deadline.is_some_and(|d| Instant::now() >= d) {
                let sid = session_id.to_string();
                let _ = send_stt_error(
                    &mut socket,
                    &sid,
                    "finalization_timeout",
                    "STT finalization timed out",
                )
                .await;
                cancel_session(provider_session.take());
                state = SessionState::default();
            }
        }

        let received =
            tokio::time::timeout(Duration::from_millis(STT_EVENT_POLL_MS), socket.recv()).await;

        let message = match received {
            Err(_) => continue,
            Ok(None) | Ok(Some(Err(_))) => {
                cancel_session(provider_session.take());
                return;
            }
            Ok(Some(Ok(Message::Close(_)))) => {
                cancel_session(provider_session.take());
                let _ = socket.send(Message::Close(None)).await;
                return;
            }
            Ok(Some(Ok(Message::Ping(payload)))) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    cancel_session(provider_session.take());
                    return;
                }
                continue;
            }
            Ok(Some(Ok(Message::Pong(_)))) => continue,
            Ok(Some(Ok(Message::Text(text)))) => {
                if text.len() > MAX_STT_CONTROL_BYTES {
                    let sid = state.id.as_deref().unwrap_or("");
                    let _ = send_stt_error(
                        &mut socket,
                        sid,
                        "control_too_large",
                        "STT control frame too large",
                    )
                    .await;
                    cancel_session(provider_session.take());
                    let _ = socket.send(Message::Close(None)).await;
                    return;
                }
                let Ok(control) = serde_json::from_str::<SttClientMessage>(&text) else {
                    let sid = state.id.as_deref().unwrap_or("");
                    let _ = send_stt_error(
                        &mut socket,
                        sid,
                        "invalid_control",
                        "Malformed STT control frame",
                    )
                    .await;
                    continue;
                };
                control
            }
            Ok(Some(Ok(Message::Binary(bytes)))) => {
                let Some(session_id) = state.id.clone() else {
                    let _ = send_stt_error(
                        &mut socket,
                        "",
                        "session_inactive",
                        "Audio received before stt.start",
                    )
                    .await;
                    continue;
                };
                if bytes.len() > MAX_STT_BINARY_BYTES {
                    let _ = send_stt_error(
                        &mut socket,
                        &session_id,
                        "audio_too_large",
                        "STT audio frame too large",
                    )
                    .await;
                    continue;
                }
                let pcm = match audio_pcm(&bytes) {
                    Ok(pcm) => pcm,
                    Err((code, message)) => {
                        let _ = send_stt_error(&mut socket, &session_id, code, message).await;
                        continue;
                    }
                };
                if let Some(session) = provider_session.as_mut() {
                    if let Err(error) = session.push_audio(pcm) {
                        let _ = send_stt_error(
                            &mut socket,
                            &session_id,
                            "audio_rejected",
                            error.to_string(),
                        )
                        .await;
                    }
                }
                continue;
            }
        };

        if let Some((session_id, mismatch)) = stale_control(&message, state.id.as_deref()) {
            let _ = send_stt_error(&mut socket, session_id, "stale_session", mismatch).await;
            continue;
        }

        match message {
            SttClientMessage::Start {
                version,
                session_id,
                encoding: _,
                sample_rate,
                channels,
            } => {
                if version != STT_PROTOCOL_VERSION {
                    let _ = send_stt_error(
                        &mut socket,
                        &session_id,
                        "version_mismatch",
                        format!("unsupported STT protocol version {version}"),
                    )
                    .await;
                    continue;
                }
                if state.id.is_some() {
                    let _ = send_stt_error(
                        &mut socket,
                        &session_id,
                        "duplicate_start",
                        "STT session already active on this socket",
                    )
                    .await;
                    continue;
                }
                let started = provider
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .start_session(ProviderSessionConfig {
                        session_id: session_id.clone(),
                        sample_rate,
                        channels,
                        language: language.clone(),
                        phrase_end_silence_ms,
                    });
                match started {
                    Ok(session) => {
                        provider_session = Some(session);
                        state = SessionState {
                            id: Some(session_id.clone()),
                            ready_deadline: Some(
                                Instant::now() + Duration::from_millis(STT_READY_TIMEOUT_MS.max(1)),
                            ),
                            ..SessionState::default()
                        };
                    }
                    Err(error) => {
                        let code = match error {
                            ProviderError::Unavailable(_) => "provider_unavailable",
                            ProviderError::StartupFailed(_) => "provider_startup_failed",
                            _ => "provider_error",
                        };
                        let _ =
                            send_stt_error(&mut socket, &session_id, code, error.to_string()).await;
                    }
                }
            }
            SttClientMessage::Stop { session_id, .. } => {
                let Some(session) = provider_session.as_mut() else {
                    continue;
                };
                if let Err(error) = session.finalize() {
                    let _ = send_stt_error(
                        &mut socket,
                        &session_id,
                        "finalize_failed",
                        error.to_string(),
                    )
                    .await;
                }
                state.finalize_deadline =
                    Some(Instant::now() + Duration::from_millis(finalization_timeout_ms.max(1)));
            }
            SttClientMessage::Cancel { .. } => {
                cancel_session(provider_session.take());
                state = SessionState::default();
            }
        }
    }
}

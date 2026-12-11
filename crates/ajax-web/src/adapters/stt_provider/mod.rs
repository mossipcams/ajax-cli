use serde::Deserialize;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender, TryRecvError, TrySendError},
        Arc, Mutex, PoisonError,
    },
    thread::{self, JoinHandle},
};

pub const MAX_SIDECAR_AUDIO_PCM_BYTES: usize = 640;

const SIDECAR_FRAME_KIND_START: u8 = 0;
const SIDECAR_FRAME_KIND_AUDIO: u8 = 1;
const SIDECAR_FRAME_KIND_FINALIZE: u8 = 2;
const SIDECAR_FRAME_KIND_CANCEL: u8 = 3;
const SIDECAR_EVENT_QUEUE_BOUND: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSessionConfig {
    pub session_id: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub language: String,
    pub phrase_end_silence_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderError {
    Unavailable(String),
    StartupFailed(String),
    AudioBufferOverflow,
    SessionClosed,
    Protocol(String),
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) => write!(formatter, "stt provider unavailable: {message}"),
            Self::StartupFailed(message) => {
                write!(formatter, "stt provider startup failed: {message}")
            }
            Self::AudioBufferOverflow => write!(formatter, "stt audio buffer overflow"),
            Self::SessionClosed => write!(formatter, "stt provider session already closed"),
            Self::Protocol(message) => write!(formatter, "stt provider protocol error: {message}"),
        }
    }
}

impl std::error::Error for ProviderError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderEvent {
    Ready,
    Partial { sequence: u32, text: String },
    Final { sequence: u32, text: String },
    SpeechStarted,
    SpeechEnded,
    Completed,
    Error { message: String },
}

pub fn encode_sidecar_audio_frame(sequence: u32, pcm: &[u8]) -> Result<Vec<u8>, ProviderError> {
    if pcm.len() > MAX_SIDECAR_AUDIO_PCM_BYTES {
        return Err(ProviderError::AudioBufferOverflow);
    }
    let len = u32::try_from(pcm.len())
        .map_err(|_| ProviderError::Protocol("audio frame payload too large".to_string()))?;
    let mut frame = Vec::with_capacity(1 + 4 + 4 + pcm.len());
    frame.push(SIDECAR_FRAME_KIND_AUDIO);
    frame.extend_from_slice(&sequence.to_be_bytes());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(pcm);
    Ok(frame)
}

fn encode_sidecar_start_frame(config: &ProviderSessionConfig) -> Result<Vec<u8>, ProviderError> {
    let payload = serde_json::json!({
        "sessionId": config.session_id,
        "sampleRate": config.sample_rate,
        "channels": config.channels,
        "language": config.language,
        "phraseEndSilenceMs": config.phrase_end_silence_ms,
    });
    let body = serde_json::to_vec(&payload).map_err(|error| {
        ProviderError::Protocol(format!("failed to encode start frame: {error}"))
    })?;
    let len = u32::try_from(body.len())
        .map_err(|_| ProviderError::Protocol("start frame payload too large".to_string()))?;
    let mut frame = Vec::with_capacity(1 + 4 + body.len());
    frame.push(SIDECAR_FRAME_KIND_START);
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

#[derive(Debug, Deserialize)]
struct SidecarEventLine {
    #[serde(rename = "type")]
    event_type: String,
    #[serde(default)]
    sequence: Option<u32>,
    #[serde(default)]
    text: Option<String>,
}

fn require_field<T>(value: Option<T>, message: &str) -> Result<T, ProviderError> {
    value.ok_or_else(|| ProviderError::Protocol(message.to_string()))
}

pub fn parse_sidecar_event_line(line: &[u8]) -> Result<ProviderEvent, ProviderError> {
    let parsed: SidecarEventLine = serde_json::from_slice(line)
        .map_err(|error| ProviderError::Protocol(format!("invalid sidecar event JSON: {error}")))?;
    match parsed.event_type.as_str() {
        "stt.ready" => Ok(ProviderEvent::Ready),
        "stt.partial" => Ok(ProviderEvent::Partial {
            sequence: require_field(parsed.sequence, "stt.partial missing sequence")?,
            text: require_field(parsed.text, "stt.partial missing text")?,
        }),
        "stt.final" => Ok(ProviderEvent::Final {
            sequence: require_field(parsed.sequence, "stt.final missing sequence")?,
            text: require_field(parsed.text, "stt.final missing text")?,
        }),
        "stt.speech_started" => Ok(ProviderEvent::SpeechStarted),
        "stt.speech_ended" => Ok(ProviderEvent::SpeechEnded),
        "stt.completed" => Ok(ProviderEvent::Completed),
        other => Err(ProviderError::Protocol(format!(
            "unknown sidecar event type `{other}`"
        ))),
    }
}

fn spawn_frame_writer(mut stdin: ChildStdin, rx: Receiver<Vec<u8>>) -> JoinHandle<()> {
    thread::spawn(move || {
        while let Ok(frame) = rx.recv() {
            if stdin.write_all(&frame).is_err() || stdin.flush().is_err() {
                break;
            }
        }
    })
}

fn spawn_event_reader(
    stdout: impl Read + Send + 'static,
    tx: SyncSender<ProviderEvent>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        for line in BufReader::new(stdout).split(b'\n') {
            let Ok(mut line) = line else { break };
            let Some(last_kept) = line.iter().rposition(|byte| *byte != b'\r') else {
                continue;
            };
            line.truncate(last_kept + 1);
            let event =
                parse_sidecar_event_line(&line).unwrap_or_else(|error| ProviderEvent::Error {
                    message: error.to_string(),
                });
            if tx.send(event).is_err() {
                break;
            }
        }
    })
}

fn spawn_provider_command(command: &str) -> Result<Child, ProviderError> {
    let mut parts = command.split_whitespace();
    let program = parts
        .next()
        .ok_or_else(|| ProviderError::StartupFailed("provider command is empty".to_string()))?;
    Command::new(program)
        .args(parts)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            ProviderError::StartupFailed(format!(
                "failed to start STT provider command `{program}`: {error}"
            ))
        })
}

struct PersistentWorker {
    child: Child,
    frame_tx: SyncSender<Vec<u8>>,
    events: Arc<Mutex<Receiver<ProviderEvent>>>,
}

pub struct MoonshineProvider {
    command: Option<String>,
    max_buffered_audio_ms: u64,
    phrase_end_silence_ms: u64,
    shut_down: bool,
    worker: Option<PersistentWorker>,
    worker_spawns: u32,
}

impl MoonshineProvider {
    pub fn new(
        command: Option<String>,
        max_buffered_audio_ms: u64,
        phrase_end_silence_ms: u64,
    ) -> Self {
        Self {
            command,
            max_buffered_audio_ms,
            phrase_end_silence_ms,
            shut_down: false,
            worker: None,
            worker_spawns: 0,
        }
    }

    pub fn worker_spawns(&self) -> u32 {
        self.worker_spawns
    }

    fn spawn_worker(&mut self) -> Result<(), ProviderError> {
        let command = self.command.as_ref().ok_or_else(|| {
            ProviderError::Unavailable("no STT provider command configured".to_string())
        })?;
        let mut child = spawn_provider_command(command)?;
        let stdin = child.stdin.take().ok_or_else(|| {
            ProviderError::StartupFailed("provider stdin pipe unavailable".to_string())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            ProviderError::StartupFailed("provider stdout pipe unavailable".to_string())
        })?;
        let (tx, rx) = sync_channel(SIDECAR_EVENT_QUEUE_BOUND);
        spawn_event_reader(stdout, tx);
        let (frame_tx, frame_rx) = sync_channel((self.max_buffered_audio_ms / 20).max(1) as usize);
        spawn_frame_writer(stdin, frame_rx);
        self.worker = Some(PersistentWorker {
            child,
            frame_tx,
            events: Arc::new(Mutex::new(rx)),
        });
        self.worker_spawns = self.worker_spawns.saturating_add(1);
        Ok(())
    }

    fn ensure_worker(&mut self) -> Result<(), ProviderError> {
        let alive = match self.worker.as_mut() {
            Some(worker) => matches!(worker.child.try_wait(), Ok(None)),
            None => false,
        };
        if alive {
            return Ok(());
        }
        drop(self.worker.take());
        self.spawn_worker()
    }

    pub fn start_session(
        &mut self,
        mut config: ProviderSessionConfig,
    ) -> Result<MoonshineSession, ProviderError> {
        if self.shut_down {
            return Err(ProviderError::Unavailable("provider shut down".to_string()));
        }
        config.phrase_end_silence_ms = self.phrase_end_silence_ms;
        self.ensure_worker()?;
        let worker = self
            .worker
            .as_ref()
            .ok_or_else(|| ProviderError::StartupFailed("worker missing".to_string()))?;
        let mut session = MoonshineSession {
            frame_tx: Some(worker.frame_tx.clone()),
            events: Arc::clone(&worker.events),
            next_sequence: 0,
            finalizing: false,
            closed: false,
            sidecar_ended: false,
            completed: false,
        };
        session.write_frame(&encode_sidecar_start_frame(&config)?)?;
        Ok(session)
    }

    pub fn shutdown(&mut self) {
        self.shut_down = true;
        drop(self.worker.take());
    }
}

pub struct MoonshineSession {
    frame_tx: Option<SyncSender<Vec<u8>>>,
    events: Arc<Mutex<Receiver<ProviderEvent>>>,
    next_sequence: u32,
    finalizing: bool,
    closed: bool,
    sidecar_ended: bool,
    completed: bool,
}

impl MoonshineSession {
    pub fn push_audio(&mut self, pcm: Vec<u8>) -> Result<(), ProviderError> {
        if self.closed || self.finalizing {
            return Err(ProviderError::SessionClosed);
        }
        self.write_frame(&encode_sidecar_audio_frame(self.next_sequence, &pcm)?)?;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        Ok(())
    }

    pub fn poll_event(&mut self) -> Option<ProviderEvent> {
        let events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        let received = events.try_recv();
        drop(events);
        match received {
            Ok(event) => {
                self.completed |= matches!(event, ProviderEvent::Completed);
                Some(event)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) if self.sidecar_ended => None,
            Err(TryRecvError::Disconnected) => {
                self.sidecar_ended = true;
                (!self.completed).then(|| ProviderEvent::Error {
                    message: "stt sidecar exited".to_string(),
                })
            }
        }
    }

    pub fn is_completed(&self) -> bool {
        self.completed
    }

    pub fn finalize(&mut self) -> Result<(), ProviderError> {
        if self.closed || self.finalizing {
            return Ok(());
        }
        self.write_frame(&[SIDECAR_FRAME_KIND_FINALIZE])?;
        self.finalizing = true;
        Ok(())
    }

    pub fn cancel(&mut self) {
        if self.closed {
            return;
        }
        let cancel_frame = vec![SIDECAR_FRAME_KIND_CANCEL];
        let _ = self.frame_tx.as_ref().map(|tx| tx.try_send(cancel_frame));
        if let Ok(events) = self.events.lock() {
            while events.try_recv().is_ok() {}
        }
        self.frame_tx.take();
        self.finalizing = false;
        self.closed = true;
    }

    fn write_frame(&mut self, frame: &[u8]) -> Result<(), ProviderError> {
        let tx = self.frame_tx.as_ref().ok_or(ProviderError::SessionClosed)?;
        tx.try_send(frame.to_vec()).map_err(|error| match error {
            TrySendError::Full(_) => ProviderError::AudioBufferOverflow,
            TrySendError::Disconnected(_) => ProviderError::SessionClosed,
        })
    }
}

impl Drop for MoonshineSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Drop for PersistentWorker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

mod bridge;
pub use bridge::bridge_task_stt_socket;
#[cfg(test)]
pub(crate) use bridge::readiness_deadline_expired;

#[cfg(test)]
mod tests;

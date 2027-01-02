use super::*;
use ajax_core::adapters::tmux_session_target;
use axum::extract::ws::{Message, WebSocket};
use portable_pty::{native_pty_system, PtySize};
use serde::Deserialize;
use std::{
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

#[derive(Debug, Deserialize)]
struct TerminalInputFrame {
    #[serde(rename = "type")]
    frame_type: String,
    data: Option<String>,
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
}

#[derive(Debug)]
pub enum TextFrameOutcome {
    InputWritten,
    Resize(PtySize),
    Ignored,
}

#[derive(Debug)]
pub enum FrameOutcome {
    Handled,
    Resize(PtySize),
    Abort,
}

pub fn handle_input_frame(
    text: &str,
    writer: &mut impl Write,
) -> std::io::Result<TextFrameOutcome> {
    let Ok(frame) = serde_json::from_str::<TerminalInputFrame>(text) else {
        return Ok(TextFrameOutcome::Ignored);
    };

    match frame.frame_type.as_str() {
        "input" => {
            let data = frame.data.ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "input frame missing data")
            })?;
            if data.len() > MAX_INPUT_FRAME_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "input frame too large",
                ));
            }
            writer.write_all(data.as_bytes())?;
            writer.flush()?;
            Ok(TextFrameOutcome::InputWritten)
        }
        "resize" if frame.cols > 0 && frame.rows > 0 => Ok(TextFrameOutcome::Resize(PtySize {
            rows: frame.rows,
            cols: frame.cols,
            pixel_width: 0,
            pixel_height: 0,
        })),
        _ => Ok(TextFrameOutcome::Ignored),
    }
}

pub fn process_client_frame(
    frame: &Message,
    writer: &mut impl Write,
    on_operator_input: &Arc<dyn Fn() + Send + Sync>,
) -> FrameOutcome {
    match frame {
        Message::Binary(bytes) => {
            if bytes.len() > MAX_INPUT_FRAME_BYTES || writer.write_all(bytes).is_err() {
                return FrameOutcome::Abort;
            }
            let _ = writer.flush();
            on_operator_input();
            FrameOutcome::Handled
        }
        Message::Text(text) => match handle_input_frame(text, writer) {
            Ok(TextFrameOutcome::InputWritten) => {
                on_operator_input();
                FrameOutcome::Handled
            }
            Ok(TextFrameOutcome::Resize(size)) => FrameOutcome::Resize(size),
            Ok(TextFrameOutcome::Ignored) => FrameOutcome::Handled,
            Err(_) => FrameOutcome::Abort,
        },
        _ => FrameOutcome::Handled,
    }
}

pub(crate) fn filter_scrollback_hostile_sequences(carry: &mut Vec<u8>, chunk: &[u8]) -> Vec<u8> {
    let mut buf = std::mem::take(carry);
    buf.extend_from_slice(chunk);

    let mut output = Vec::with_capacity(buf.len());
    let mut index = 0;
    while index < buf.len() {
        let rest = &buf[index..];
        if let Some(sequence) = SCROLLBACK_HOSTILE_SEQUENCES
            .iter()
            .find(|sequence| rest.starts_with(sequence))
        {
            index += sequence.len();
        } else if SCROLLBACK_HOSTILE_SEQUENCES
            .iter()
            .any(|sequence| sequence.len() > rest.len() && sequence.starts_with(rest))
        {
            carry.extend_from_slice(rest);
            return output;
        } else {
            output.push(buf[index]);
            index += 1;
        }
    }

    output
}

pub(crate) fn output_frame_bytes(bytes: Vec<u8>) -> Option<Vec<u8>> {
    (!bytes.is_empty()).then_some(bytes)
}

pub(crate) fn captured_history_frame_bytes(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let mut normalized = Vec::with_capacity(bytes.len());
    for &byte in &bytes {
        if byte == b'\n' && normalized.last().copied() != Some(b'\r') {
            normalized.push(b'\r');
        }
        normalized.push(byte);
    }
    (!normalized.is_empty()).then_some(normalized)
}

pub fn seed_history_from_query(query: Option<&str>) -> bool {
    query.is_none_or(|query| query.split('&').all(|pair| pair != "seed=0"))
}

pub fn client_id_from_query(query: Option<&str>) -> Option<String> {
    query?
        .split('&')
        .filter_map(|pair| pair.strip_prefix("client="))
        .find(|rest| {
            !rest.is_empty()
                && rest.len() <= 64
                && rest
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        })
        .map(str::to_string)
}

pub fn isolated_plan_for_bridge(
    plan: &TerminalAttachPlan,
    client_id: Option<&str>,
) -> IsolatedAttachPlan {
    match client_id {
        Some(id) => build_isolated_attach_plan_for_client(plan, id),
        None => build_isolated_attach_plan(plan),
    }
}

pub fn should_wait_reflow_before_seed(seed_history: bool, resize_applied: bool) -> bool {
    seed_history && resize_applied
}

pub(crate) fn remaining_resize_wait(started: Instant, now: Instant) -> Option<Duration> {
    RESIZE_WAIT_TIMEOUT
        .checked_sub(now.saturating_duration_since(started))
        .filter(|remaining| !remaining.is_zero())
}

pub(crate) fn resize_settle_deadline(last_resize_at: Instant, now: Instant) -> Option<Duration> {
    RESIZE_SETTLE_QUIET
        .checked_sub(now.saturating_duration_since(last_resize_at))
        .filter(|remaining| !remaining.is_zero())
}

async fn send_error_and_close(socket: &mut WebSocket, error: String) {
    let _ = socket
        .send(Message::Text(
            serde_json::json!({ "type": "error", "error": error })
                .to_string()
                .into(),
        ))
        .await;
    let _ = socket.send(Message::Close(None)).await;
}

async fn send_output_batch(socket: &mut WebSocket, batch: &mut Vec<u8>) -> bool {
    match output_frame_bytes(std::mem::take(batch)) {
        Some(payload) => socket.send(Message::Binary(payload.into())).await.is_ok(),
        None => true,
    }
}

async fn teardown_terminal_sessions(teardown: Vec<TmuxCommand>) {
    let _ = tokio::task::spawn_blocking(move || {
        for command in &teardown {
            let _ = run_tmux_command_blocking(command);
        }
    })
    .await;
}

pub(crate) fn base_session_probe_command(session: &str) -> TmuxCommand {
    let target = tmux_session_target(session);
    TmuxCommand::new(["has-session", "-t", &target])
}

pub(crate) fn probe_failure_detail(succeeded: bool, stdout: &str, stderr: &str) -> Option<String> {
    let detail = if succeeded { stdout } else { stderr }.trim();
    if succeeded && !detail.is_empty() {
        return None;
    }
    Some(match (succeeded, detail.is_empty()) {
        (true, true) => "window probe found no window".to_string(),
        (false, true) => "window probe failed".to_string(),
        _ => detail.to_string(),
    })
}

pub(crate) async fn run_tmux_command(
    command: &TmuxCommand,
) -> std::io::Result<std::process::Output> {
    let command = command.clone();
    tokio::task::spawn_blocking(move || run_tmux_command_blocking(&command))
        .await
        .map_err(std::io::Error::other)?
}

pub async fn bridge_task_terminal_socket(
    mut socket: WebSocket,
    plan: TerminalAttachPlan,
    seed_history: bool,
    client_id: Option<String>,
    on_operator_input: Arc<dyn Fn() + Send + Sync>,
) {
    let isolated = isolated_plan_for_bridge(&plan, client_id.as_deref());

    let keep = isolated.ephemeral_session.clone();
    let _ = tokio::task::spawn_blocking(move || {
        reap_detached_ephemeral_terminal_sessions_except(Some(&keep))
    })
    .await;

    if !plan.worktree_path.as_os_str().is_empty() && plan.worktree_path.exists() {
        let has_base = base_session_probe_command(&plan.tmux_session);
        if !matches!(run_tmux_command(&has_base).await, Ok(out) if out.status.success()) {
            let mut create_base = TmuxCommand::new([
                "new-session",
                "-d",
                "-s",
                &plan.tmux_session,
                "-n",
                &plan.task_window,
                "-c",
                &plan.worktree_path.display().to_string(),
            ]);
            let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
                send_error_and_close(&mut socket, "HOME is not set".to_string()).await;
                return;
            };
            match ajax_core::adapters::sbx::shell::terminal_shell_args(&home, &plan.worktree_path) {
                Ok(Some(words)) => create_base.args.extend(words),
                Ok(None) => {}
                Err(error) => {
                    send_error_and_close(&mut socket, error).await;
                    return;
                }
            }
            let _ = run_tmux_command(&create_base).await;
        }
    }

    for command in &isolated.setup {
        let failure = match run_tmux_command(command).await {
            Ok(output) if output.status.success() => continue,
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                if should_ignore_setup_failure(command, stderr.trim()) {
                    continue;
                }
                stderr.trim().to_string()
            }
            Err(error) => error.to_string(),
        };
        send_error_and_close(
            &mut socket,
            format!("failed to create terminal session: {failure}"),
        )
        .await;
        return;
    }

    let probe = task_window_probe_command(&isolated.ephemeral_session, &plan.task_window);
    let probe_failure = match run_tmux_command(&probe).await {
        Ok(output) => probe_failure_detail(
            output.status.success(),
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        ),
        Err(error) => Some(error.to_string()),
    };
    if let Some(failure) = probe_failure {
        send_error_and_close(
            &mut socket,
            format!("failed to find terminal task window: {failure}"),
        )
        .await;
        return;
    }

    let pty_pair = match native_pty_system().openpty(PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(pair) => pair,
        Err(error) => {
            send_error_and_close(&mut socket, format!("failed to open PTY: {error}")).await;
            return;
        }
    };

    let command = build_tmux_attach_command(&isolated.attach);

    let child = match pty_pair.slave.spawn_command(command) {
        Ok(child) => child,
        Err(error) => {
            send_error_and_close(&mut socket, format!("failed to spawn tmux attach: {error}"))
                .await;
            return;
        }
    };

    let mut reader = match pty_pair.master.try_clone_reader() {
        Ok(reader) => reader,
        Err(error) => {
            cleanup_spawned_child_async(child).await;
            send_error_and_close(&mut socket, format!("failed to clone PTY reader: {error}")).await;
            return;
        }
    };
    let mut writer = match pty_pair.master.take_writer() {
        Ok(writer) => writer,
        Err(error) => {
            cleanup_spawned_child_async(child).await;
            send_error_and_close(&mut socket, format!("failed to open PTY writer: {error}")).await;
            return;
        }
    };

    let resize_wait_started = Instant::now();
    let mut resize_applied = false;
    let mut last_resize_at: Option<Instant> = None;
    let mut pre_loop_abort = false;
    while let Some(overall_remaining) = remaining_resize_wait(resize_wait_started, Instant::now()) {
        let settle = last_resize_at.and_then(|last| resize_settle_deadline(last, Instant::now()));
        if last_resize_at.is_some() && settle.is_none() {
            break;
        }
        let wait = settle.map_or(overall_remaining, |settle| overall_remaining.min(settle));
        match tokio::time::timeout(wait, socket.recv()).await {
            Err(_) if last_resize_at.is_none() => break,
            Err(_) => {}
            Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => {
                pre_loop_abort = true;
                break;
            }
            Ok(Some(Ok(frame @ (Message::Text(_) | Message::Binary(_))))) => {
                match process_client_frame(&frame, &mut writer, &on_operator_input) {
                    FrameOutcome::Resize(size) => {
                        let _ = pty_pair.master.resize(size);
                        resize_applied = true;
                        last_resize_at = Some(Instant::now());
                    }
                    FrameOutcome::Abort => {
                        pre_loop_abort = true;
                        break;
                    }
                    FrameOutcome::Handled => {}
                }
            }
            Ok(Some(Ok(Message::Ping(payload)))) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    pre_loop_abort = true;
                    break;
                }
            }
            Ok(Some(Ok(Message::Pong(_)))) => {}
        }
    }

    if pre_loop_abort {
        cleanup_spawned_child_async(child).await;
        teardown_terminal_sessions(isolated.teardown).await;
        let _ = socket.send(Message::Close(None)).await;
        return;
    }

    if should_wait_reflow_before_seed(seed_history, resize_applied) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    if seed_history {
        if let Ok(output) = run_tmux_command(&isolated.history).await {
            if output.status.success() {
                if let Some(payload) = captured_history_frame_bytes(output.stdout) {
                    if socket.send(Message::Binary(payload.into())).await.is_err() {
                        cleanup_spawned_child_async(child).await;
                        for command in &isolated.teardown {
                            let _ = run_tmux_command(command).await;
                        }
                        return;
                    }
                }
            }
        }
    }

    let (output_tx, mut output_rx) = mpsc::channel::<Vec<u8>>(32);
    let running = Arc::new(AtomicBool::new(true));
    let reader_running = Arc::clone(&running);
    let _reader_task = tokio::task::spawn_blocking(move || {
        let mut buffer = [0_u8; PTY_READ_BUFFER_BYTES];
        while reader_running.load(Ordering::Relaxed) {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if output_tx.blocking_send(buffer[..count].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let mut scrollback_filter_carry = Vec::new();
    let mut output_batch: Vec<u8> = Vec::new();
    let mut flush_deadline: Option<tokio::time::Instant> = None;

    loop {
        let flush_wait = match flush_deadline {
            Some(deadline) => tokio::time::sleep_until(deadline),
            None => tokio::time::sleep(Duration::from_secs(86400 * 365)),
        };
        tokio::pin!(flush_wait);

        tokio::select! {
            _ = &mut flush_wait, if flush_deadline.is_some() => {
                flush_deadline = None;
                if !send_output_batch(&mut socket, &mut output_batch).await {
                    break;
                }
            }
            output = output_rx.recv() => {
                match output {
                    Some(bytes) => {
                        let filtered =
                            filter_scrollback_hostile_sequences(&mut scrollback_filter_carry, &bytes);
                        if filtered.is_empty() {
                            continue;
                        }
                        output_batch.extend_from_slice(&filtered);
                        if output_batch.len() >= TERMINAL_OUTPUT_MAX_BYTES {
                            flush_deadline = None;
                            if !send_output_batch(&mut socket, &mut output_batch).await {
                                break;
                            }
                        } else if flush_deadline.is_none() {
                            flush_deadline = Some(
                                tokio::time::Instant::now()
                                    + Duration::from_millis(TERMINAL_OUTPUT_FLUSH_MS),
                            );
                        }
                    }
                    None => {
                        let _ = send_output_batch(&mut socket, &mut output_batch).await;
                        break;
                    }
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(frame @ (Message::Text(_) | Message::Binary(_)))) => {
                        match process_client_frame(&frame, &mut writer, &on_operator_input) {
                            FrameOutcome::Resize(size) => {
                                let _ = pty_pair.master.resize(size);
                            }
                            FrameOutcome::Abort => break,
                            FrameOutcome::Handled => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Err(_)) => break,
                }
            }
        }
    }

    running.store(false, Ordering::Relaxed);
    cleanup_spawned_child_async(child).await;

    teardown_terminal_sessions(isolated.teardown).await;

    let _ = socket.send(Message::Close(None)).await;
}

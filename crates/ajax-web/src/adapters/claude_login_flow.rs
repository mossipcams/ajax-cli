use super::program::{harness_command, probe_command, sandbox_on};
use ajax_core::adapters::sandbox::ContainerReaper;
use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{mpsc, Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClaudeLoginTarget {
    Sandbox,
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum ClaudeLoginPhase {
    Idle,
    Starting {
        target: ClaudeLoginTarget,
    },
    Waiting {
        target: ClaudeLoginTarget,
        url: String,
    },
    Verifying {
        target: ClaudeLoginTarget,
    },
    Succeeded {
        target: ClaudeLoginTarget,
    },
    Failed {
        target: ClaudeLoginTarget,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitCodeError {
    NotWaiting,
    Invalid,
}

enum Control {
    Code(String),
    Cancel,
}

struct Inner {
    phase: ClaudeLoginPhase,
    next_id: u64,
    current_id: Option<u64>,
    control: Option<mpsc::Sender<Control>>,
}

struct Shared {
    inner: Mutex<Inner>,
    link_timeout: Duration,
    overall_timeout: Duration,
}

pub struct ClaudeLoginFlow {
    shared: Arc<Shared>,
}

static GLOBAL: OnceLock<ClaudeLoginFlow> = OnceLock::new();

impl ClaudeLoginFlow {
    pub fn global() -> &'static Self {
        GLOBAL.get_or_init(|| Self::new(Duration::from_secs(30), Duration::from_secs(600)))
    }

    fn new(link_timeout: Duration, overall_timeout: Duration) -> Self {
        Self {
            shared: Arc::new(Shared {
                inner: Mutex::new(Inner {
                    phase: ClaudeLoginPhase::Idle,
                    next_id: 0,
                    current_id: None,
                    control: None,
                }),
                link_timeout,
                overall_timeout,
            }),
        }
    }

    pub fn targets() -> Vec<ClaudeLoginTarget> {
        if sandbox_on() {
            vec![ClaudeLoginTarget::Sandbox, ClaudeLoginTarget::Host]
        } else {
            vec![ClaudeLoginTarget::Host]
        }
    }

    pub fn phase(&self) -> ClaudeLoginPhase {
        self.shared
            .inner
            .lock()
            .map(|g| g.phase.clone())
            .unwrap_or(ClaudeLoginPhase::Idle)
    }

    fn in_flight(p: &ClaudeLoginPhase) -> bool {
        matches!(
            p,
            ClaudeLoginPhase::Starting { .. }
                | ClaudeLoginPhase::Waiting { .. }
                | ClaudeLoginPhase::Verifying { .. }
        )
    }

    fn spawn_fail(&self, id: u64, target: ClaudeLoginTarget) -> ClaudeLoginPhase {
        set_current(
            &self.shared,
            id,
            ClaudeLoginPhase::Failed {
                target,
                message: "Could not start Claude sign-in.".to_string(),
            },
            false,
        );
        self.phase()
    }

    fn fail_if_idle(&self, target: ClaudeLoginTarget, message: &str) -> ClaudeLoginPhase {
        if let Ok(mut g) = self.shared.inner.lock() {
            if Self::in_flight(&g.phase) {
                return g.phase.clone();
            }
            g.phase = ClaudeLoginPhase::Failed {
                target,
                message: message.to_string(),
            };
            return g.phase.clone();
        }
        self.phase()
    }

    pub fn start(&self, target: ClaudeLoginTarget) -> ClaudeLoginPhase {
        match target {
            ClaudeLoginTarget::Sandbox => {
                if !sandbox_on() {
                    return self.fail_if_idle(
                        target,
                        "The Docker sandbox is off, so there is no sandbox login to renew.",
                    );
                }
                self.start_command(
                    target,
                    probe_command("claude", &["auth", "login", "--claudeai"]),
                )
            }
            ClaudeLoginTarget::Host => {
                let Some(mut command) = harness_command("claude") else {
                    return self.fail_if_idle(target, "claude is not installed on the host");
                };
                command.args(["auth", "login", "--claudeai"]);
                self.start_command(target, Ok(command))
            }
        }
    }

    fn start_command(
        &self,
        target: ClaudeLoginTarget,
        result: io::Result<Command>,
    ) -> ClaudeLoginPhase {
        let (control_tx, control_rx) = mpsc::channel();
        let id = {
            let Ok(mut g) = self.shared.inner.lock() else {
                return self.phase();
            };
            if Self::in_flight(&g.phase) {
                return g.phase.clone();
            }
            g.next_id += 1;
            g.current_id = Some(g.next_id);
            g.phase = ClaudeLoginPhase::Starting { target };
            g.control = Some(control_tx);
            g.next_id
        };
        let Ok(mut command) = result else {
            return self.spawn_fail(id, target);
        };
        let reaper = if target == ClaudeLoginTarget::Sandbox {
            let argv: Vec<String> = command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            ContainerReaper::for_launch(Path::new(command.get_program()), &argv)
        } else {
            None
        };
        let mut child = match command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(_) => return self.spawn_fail(id, target),
        };
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return self.spawn_fail(id, target);
        };
        let (output_tx, output_rx) = mpsc::channel();
        let stderr_tx = output_tx.clone();
        let shared = self.shared.clone();
        thread::spawn(move || reader(stdout, output_tx, Stream::Stdout));
        thread::spawn(move || reader(stderr, stderr_tx, Stream::Stderr));
        thread::spawn(move || {
            watcher(
                shared, id, target, child, stdin, reaper, control_rx, output_rx,
            )
        });
        self.phase()
    }

    pub fn submit_code(&self, code: &str) -> Result<ClaudeLoginPhase, SubmitCodeError> {
        let trimmed = code.trim();
        if trimmed.is_empty()
            || trimmed.len() > 2048
            || !trimmed.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return Err(SubmitCodeError::Invalid);
        }
        let sender = {
            let Ok(mut g) = self.shared.inner.lock() else {
                return Err(SubmitCodeError::NotWaiting);
            };
            let ClaudeLoginPhase::Waiting { target, .. } = g.phase else {
                return Err(SubmitCodeError::NotWaiting);
            };
            g.phase = ClaudeLoginPhase::Verifying { target };
            g.control.clone()
        };
        if let Some(sender) = sender {
            let _ = sender.send(Control::Code(trimmed.to_string()));
        }
        Ok(self.phase())
    }

    pub fn cancel(&self) -> ClaudeLoginPhase {
        let sender = {
            let Ok(mut g) = self.shared.inner.lock() else {
                return self.phase();
            };
            if !Self::in_flight(&g.phase) {
                return g.phase.clone();
            }
            g.phase = ClaudeLoginPhase::Idle;
            g.current_id = None;
            g.control.take()
        };
        if let Some(sender) = sender {
            let _ = sender.send(Control::Cancel);
        }
        ClaudeLoginPhase::Idle
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stream {
    Stdout,
    Stderr,
}

fn reader(mut input: impl Read, tx: mpsc::Sender<(Stream, Vec<u8>)>, stream: Stream) {
    let mut chunk = [0u8; 4096];
    while let Ok(n) = input.read(&mut chunk) {
        if n == 0 || tx.send((stream, chunk[..n].to_vec())).is_err() {
            break;
        }
    }
}

fn push_stderr(buffer: &mut Vec<u8>, chunk: &[u8]) {
    buffer.extend_from_slice(chunk);
    if buffer.len() > 16 * 1024 {
        buffer.drain(..buffer.len() - 16 * 1024);
    }
}

fn set_current(shared: &Arc<Shared>, id: u64, phase: ClaudeLoginPhase, require_starting: bool) {
    if let Ok(mut g) = shared.inner.lock() {
        if g.current_id == Some(id)
            && (!require_starting || matches!(g.phase, ClaudeLoginPhase::Starting { .. }))
        {
            g.phase = phase;
            if !require_starting {
                g.current_id = None;
                g.control = None;
            }
        }
    }
}

fn kill(child: &mut Child, stdin: Option<ChildStdin>) {
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
}

fn timeout_fail(
    shared: &Arc<Shared>,
    id: u64,
    target: ClaudeLoginTarget,
    child: &mut Child,
    stdin: Option<ChildStdin>,
    reaper: &mut Option<ContainerReaper>,
    message: &str,
) {
    kill(child, stdin);
    drop(reaper.take());
    set_current(
        shared,
        id,
        ClaudeLoginPhase::Failed {
            target,
            message: message.to_string(),
        },
        false,
    );
}

#[allow(clippy::too_many_arguments, reason = "watcher inputs")]
fn watcher(
    shared: Arc<Shared>,
    id: u64,
    target: ClaudeLoginTarget,
    mut child: Child,
    stdin: ChildStdin,
    mut reaper: Option<ContainerReaper>,
    control_rx: mpsc::Receiver<Control>,
    output_rx: mpsc::Receiver<(Stream, Vec<u8>)>,
) {
    let started = Instant::now();
    let link_deadline = started + shared.link_timeout;
    let overall_deadline = started + shared.overall_timeout;
    let mut stdin = Some(stdin);
    let mut buffer = Vec::new();
    let mut stderr_buffer = Vec::new();
    let mut scan = 0usize;
    let mut saw_link = false;
    loop {
        while let Ok((stream, chunk)) = output_rx.try_recv() {
            if stream == Stream::Stderr {
                push_stderr(&mut stderr_buffer, &chunk);
                continue;
            }
            buffer.extend_from_slice(&chunk);
            if buffer.len() > 16 * 1024 {
                buffer.truncate(16 * 1024);
                scan = scan.min(buffer.len());
            }
            while !saw_link {
                let Some(nl) = buffer[scan..].iter().position(|b| *b == b'\n') else {
                    break;
                };
                let end = scan + nl;
                let line = String::from_utf8_lossy(&buffer[scan..end])
                    .trim()
                    .to_string();
                scan = end + 1;
                if line.starts_with("https://claude.ai/") || line.starts_with("https://claude.com/")
                {
                    saw_link = true;
                    set_current(
                        &shared,
                        id,
                        ClaudeLoginPhase::Waiting { target, url: line },
                        true,
                    );
                }
            }
        }
        if let Ok(control) = control_rx.try_recv() {
            match control {
                Control::Code(code) => {
                    if let Some(w) = stdin.as_mut() {
                        let _ = w.write_all(code.as_bytes());
                        let _ = w.write_all(b"\n");
                        let _ = w.flush();
                    }
                }
                Control::Cancel => {
                    kill(&mut child, stdin.take());
                    drop(reaper.take());
                    return;
                }
            }
            continue;
        }
        if let Ok(Some(status)) = child.try_wait() {
            let drain = Instant::now() + Duration::from_millis(100);
            while Instant::now() < drain {
                match output_rx.recv_timeout(Duration::from_millis(10)) {
                    Ok((Stream::Stderr, chunk)) => push_stderr(&mut stderr_buffer, &chunk),
                    Ok((Stream::Stdout, chunk)) => {
                        buffer.extend_from_slice(&chunk);
                        if buffer.len() > 16 * 1024 {
                            buffer.truncate(16 * 1024);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
            drop(stdin.take());
            let _ = child.wait();
            drop(reaper.take());
            let phase = if status.success() {
                ClaudeLoginPhase::Succeeded { target }
            } else if String::from_utf8_lossy(&buffer).contains("code wasn't accepted")
                || String::from_utf8_lossy(&stderr_buffer).contains("code wasn't accepted")
            {
                ClaudeLoginPhase::Failed {
                    target,
                    message: "That code wasn't accepted. Start again to get a new code."
                        .to_string(),
                }
            } else {
                ClaudeLoginPhase::Failed {
                    target,
                    message: "Claude sign-in failed. Try again.".to_string(),
                }
            };
            set_current(&shared, id, phase, false);
            return;
        }
        if !saw_link && Instant::now() >= link_deadline {
            timeout_fail(
                &shared,
                id,
                target,
                &mut child,
                stdin.take(),
                &mut reaper,
                "Claude did not return a sign-in link.",
            );
            return;
        }
        if Instant::now() >= overall_deadline {
            timeout_fail(
                &shared,
                id,
                target,
                &mut child,
                stdin.take(),
                &mut reaper,
                "Claude sign-in timed out. Try again.",
            );
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
#[path = "claude_login_flow_tests.rs"]
mod tests;

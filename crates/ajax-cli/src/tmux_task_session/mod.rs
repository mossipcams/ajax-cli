use ajax_core::adapters::{CommandMode, CommandOutput, CommandRunner, CommandSpec};
use ajax_core::commands;
use nix::{
    poll::PollFlags,
    pty::Winsize,
    sys::{
        termios::{tcgetattr, Termios},
        wait::WaitStatus,
    },
};
use std::{
    env,
    fs::{File, OpenOptions},
    io::{self, Write},
    os::fd::{AsFd, AsRawFd},
    path::PathBuf,
    time::{Duration, Instant},
};

use crate::{command_error, CliError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TaskInputAction {
    Forward,
    ReturnToCockpit,
    OpenNewTask,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TaskSessionContext {
    pub new_task_repo: Option<String>,
}

impl TaskSessionContext {
    pub(crate) fn from_task_handle(handle: &str) -> Self {
        Self {
            new_task_repo: repo_from_task_handle(handle),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TaskSessionEnd {
    Normal,
    OpenNewTask,
}

fn repo_from_task_handle(handle: &str) -> Option<String> {
    let repo = handle.split_once('/').map_or(handle, |(repo, _)| repo);
    (!handle.is_empty()).then(|| repo.to_string())
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FilteredTaskInput {
    pub action: TaskInputAction,
    pub bytes: Vec<u8>,
}

const STARTUP_INPUT_SUPPRESSION: Duration = Duration::from_millis(50);
const TERM_ATTACH_AFTER: Duration = Duration::from_millis(100);
const KILL_ATTACH_AFTER: Duration = Duration::from_millis(300);
const GIVE_UP_ATTACH_AFTER: Duration = Duration::from_millis(600);
const ATTACH_SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAX_INTERRUPTED_ATTACH_RETRIES: usize = 3;
const ATTACH_RETRY_STABLE_AFTER: Duration = Duration::from_secs(2);
const ATTACH_OUTPUT_BUFFER_LIMIT: usize = 8192;
const TASK_SESSION_TRACE_ENV: &str = "AJAX_TASK_SESSION_TRACE";
const TASK_SCREEN_ENTRY_SEQUENCE: &[u8] =
    b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[2J\x1b[H";
const TASK_SCREEN_EXIT_SEQUENCE: &[u8] = b"\x1b[?25h";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskChildShutdownAction {
    Wait,
    Terminate,
    Kill,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskPollAction {
    Pump { tty_ready: bool, master_ready: bool },
    Detach,
    Close,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskPollErrorAction {
    Retry,
    Fatal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskPollAttempt {
    Retry,
    Ready(TaskPollAction),
    Fatal(nix::errno::Errno),
}

pub(super) struct TaskSessionTrace {
    started: Instant,
    file: Option<File>,
}

impl TaskSessionTrace {
    fn from_env() -> Result<Self, CliError> {
        Self::from_path(trace_path_from_env(env::var_os(TASK_SESSION_TRACE_ENV)))
    }

    fn from_path(path: Option<PathBuf>) -> Result<Self, CliError> {
        let file = path
            .map(|path| {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map_err(|error| {
                        CliError::CommandFailed(format!(
                            "failed to open task session trace {}: {error}",
                            path.display()
                        ))
                    })
            })
            .transpose()?;
        Ok(Self {
            started: Instant::now(),
            file,
        })
    }

    fn log(&mut self, event: &str, detail: impl AsRef<str>) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        let line = format_task_session_trace_line(self.started.elapsed(), event, detail.as_ref());
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }

    #[cfg(test)]
    fn is_enabled(&self) -> bool {
        self.file.is_some()
    }
}

#[derive(Debug)]
pub(super) struct TaskAttachExit {
    output: Vec<u8>,
    status: Option<WaitStatus>,
    attached_for: Duration,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TerminalOwnedSequence {
    FocusReport { len: usize },
    CsiReport { len: usize },
    SgrMouse { len: usize },
    X10Mouse { len: usize },
}

impl TerminalOwnedSequence {
    fn len(self) -> usize {
        match self {
            TerminalOwnedSequence::FocusReport { len }
            | TerminalOwnedSequence::CsiReport { len }
            | TerminalOwnedSequence::SgrMouse { len }
            | TerminalOwnedSequence::X10Mouse { len } => len,
        }
    }
}

pub(super) struct TaskPtyForkConfig {
    child_termios: Termios,
    raw_termios: Termios,
    winsize: Winsize,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskDetachStep {
    CloseAttachPty,
    SignalAttachChild,
    WaitForAttachChild,
}

pub(crate) trait TaskSessionRunner {
    fn run_task_session(
        &mut self,
        command: &CommandSpec,
        context: &TaskSessionContext,
    ) -> Result<TaskSessionEnd, CliError>;
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum TaskEntryPlanOutcome {
    Completed(Vec<CommandOutput>),
    OpenNewTask,
}

pub(crate) fn execute_task_entry_plan<R: CommandRunner, S: TaskSessionRunner>(
    plan: &commands::CommandPlan,
    runner: &mut R,
    task_session: &mut S,
    session_context: &TaskSessionContext,
) -> Result<TaskEntryPlanOutcome, CliError> {
    let mut setup_plan = commands::CommandPlan::new(plan.title.clone());
    setup_plan.requires_confirmation = plan.requires_confirmation;
    setup_plan.blocked_reasons = plan.blocked_reasons.clone();
    let mut task_command = None;

    for command in &plan.commands {
        match command.mode {
            CommandMode::Capture => setup_plan.commands.push(command.clone()),
            CommandMode::InheritStdio => {
                if task_command.replace(command.clone()).is_some() {
                    return Err(CliError::CommandFailed(
                        "task entry plan contains multiple interactive commands".to_string(),
                    ));
                }
            }
        }
    }

    let outputs = commands::execute_plan(&setup_plan, true, runner).map_err(command_error)?;
    let task_command = task_command.ok_or_else(|| {
        CliError::CommandFailed(
            "task entry plan did not include an interactive command".to_string(),
        )
    })?;
    match task_session.run_task_session(&task_command, session_context)? {
        TaskSessionEnd::Normal => Ok(TaskEntryPlanOutcome::Completed(outputs)),
        TaskSessionEnd::OpenNewTask => Ok(TaskEntryPlanOutcome::OpenNewTask),
    }
}

fn filtered_task_input(action: TaskInputAction, bytes: Vec<u8>) -> FilteredTaskInput {
    FilteredTaskInput { action, bytes }
}

fn filter_task_input(input: &[u8]) -> FilteredTaskInput {
    let mut bytes = Vec::with_capacity(input.len());
    let mut index = 0;
    while let Some(&byte) = input.get(index) {
        if let Some(sequence) = terminal_owned_sequence(&input[index..]) {
            index += sequence.len();
            continue;
        }
        match byte {
            0x11 => return filtered_task_input(TaskInputAction::ReturnToCockpit, bytes),
            0x14 => return filtered_task_input(TaskInputAction::OpenNewTask, bytes),
            0x13 => {}
            byte => bytes.push(byte),
        }
        index += 1;
    }

    filtered_task_input(TaskInputAction::Forward, bytes)
}

fn filter_task_input_after_startup_grace_period(
    input: &[u8],
    elapsed_since_attach: Duration,
) -> FilteredTaskInput {
    if elapsed_since_attach < STARTUP_INPUT_SUPPRESSION
        && terminal_owned_sequence(input).map(TerminalOwnedSequence::len) == Some(input.len())
    {
        return filtered_task_input(TaskInputAction::Forward, Vec::new());
    }
    filter_task_input(input)
}

fn terminal_owned_sequence(input: &[u8]) -> Option<TerminalOwnedSequence> {
    match *input {
        [0x1b, b'[', b'I' | b'O', ..] => Some(TerminalOwnedSequence::FocusReport { len: 3 }),
        [0x1b, b'[', b'?', ..] => {
            report_len(input, 3, b"cn").map(|len| TerminalOwnedSequence::CsiReport { len })
        }
        [0x1b, b'[', b'<', ..] => {
            let (button_code, len) = sgr_mouse_sequence(input)?;
            (button_code & 64 == 0).then_some(TerminalOwnedSequence::SgrMouse { len })
        }
        [0x1b, b'[', b'M', button, _, _, ..] => {
            let button_code = (button as usize).saturating_sub(32);
            (button_code & 64 == 0).then_some(TerminalOwnedSequence::X10Mouse { len: 6 })
        }
        _ => None,
    }
}

fn report_len(input: &[u8], start: usize, terminators: &[u8]) -> Option<usize> {
    let (offset, byte) = input
        .iter()
        .enumerate()
        .skip(start)
        .find(|(_, byte)| !byte.is_ascii_digit() && **byte != b';')?;
    terminators.contains(byte).then_some(offset + 1)
}

fn sgr_mouse_sequence(input: &[u8]) -> Option<(usize, usize)> {
    let mut digits_end = 3;
    while input.get(digits_end).is_some_and(u8::is_ascii_digit) {
        digits_end += 1;
    }
    if digits_end == 3 || input.get(digits_end) != Some(&b';') {
        return None;
    }
    let button_code = input[3..digits_end].iter().try_fold(0usize, |code, byte| {
        code.checked_mul(10)?.checked_add((byte - b'0') as usize)
    })?;
    report_len(input, digits_end + 1, b"Mm").map(|len| (button_code, len))
}

fn task_child_shutdown_action(
    elapsed: Duration,
    sent_terminate: bool,
    sent_kill: bool,
) -> TaskChildShutdownAction {
    if elapsed >= KILL_ATTACH_AFTER && !sent_kill {
        TaskChildShutdownAction::Kill
    } else if elapsed >= TERM_ATTACH_AFTER && !sent_terminate {
        TaskChildShutdownAction::Terminate
    } else {
        TaskChildShutdownAction::Wait
    }
}

fn classify_task_poll_events(tty_flags: PollFlags, master_flags: PollFlags) -> TaskPollAction {
    if tty_flags.contains(PollFlags::POLLNVAL) {
        return TaskPollAction::Detach;
    }
    let master_ready = master_flags.contains(PollFlags::POLLIN);
    let master_closed = master_flags.contains(PollFlags::POLLNVAL)
        || (master_flags.intersects(PollFlags::POLLERR | PollFlags::POLLHUP) && !master_ready);
    if master_closed {
        return TaskPollAction::Close;
    }

    let transient_tty_event = tty_flags.intersects(PollFlags::POLLERR | PollFlags::POLLHUP);
    TaskPollAction::Pump {
        tty_ready: tty_flags.contains(PollFlags::POLLIN) && !transient_tty_event,
        master_ready,
    }
}

fn attach_exit_allows_retry(exit: &TaskAttachExit) -> bool {
    let output = String::from_utf8_lossy(&exit.output).to_ascii_lowercase();
    !matches!(exit.status.as_ref(), Some(WaitStatus::Exited(_, 0)))
        && (output.contains("eintr") || output.contains("interrupted system call"))
}

fn classify_task_poll_error(error: nix::errno::Errno) -> TaskPollErrorAction {
    match error {
        nix::errno::Errno::EINTR => TaskPollErrorAction::Retry,
        _ => TaskPollErrorAction::Fatal,
    }
}

fn classify_task_poll_attempt(
    result: Result<i32, nix::errno::Errno>,
    tty_flags: PollFlags,
    master_flags: PollFlags,
) -> TaskPollAttempt {
    match result {
        Ok(_) => TaskPollAttempt::Ready(classify_task_poll_events(tty_flags, master_flags)),
        Err(error) => match classify_task_poll_error(error) {
            TaskPollErrorAction::Retry => TaskPollAttempt::Retry,
            TaskPollErrorAction::Fatal => TaskPollAttempt::Fatal(error),
        },
    }
}

fn trace_path_from_env(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.filter(|path| !path.is_empty()).map(PathBuf::from)
}

fn format_task_session_trace_line(elapsed: Duration, event: &str, detail: &str) -> String {
    let elapsed_ms = elapsed.as_millis();
    let event = trace_field(event);
    let detail = detail.replace(['\r', '\n'], "\\n");
    format!("elapsed_ms={elapsed_ms} event={event} {detail}\n")
}

fn trace_field(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' | '.' | ':' => character,
            _ => '_',
        })
        .collect()
}

fn command_for_trace(command: &CommandSpec) -> String {
    std::iter::once(command.program.as_str())
        .chain(command.args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
fn task_detach_sequence() -> &'static [TaskDetachStep] {
    &[
        TaskDetachStep::CloseAttachPty,
        TaskDetachStep::SignalAttachChild,
        TaskDetachStep::WaitForAttachChild,
    ]
}

#[derive(Default)]
pub(crate) struct PtyTaskSessionRunner;

impl TaskSessionRunner for PtyTaskSessionRunner {
    fn run_task_session(
        &mut self,
        command: &CommandSpec,
        context: &TaskSessionContext,
    ) -> Result<TaskSessionEnd, CliError> {
        let prepared = PreparedTaskCommand::new(command)?;
        debug_assert_eq!(prepared.argv.len(), prepared.args.len() + 1);
        let stdin = io::stdin();
        let original_termios =
            tcgetattr(stdin.as_fd()).map_err(tty_error("failed to read terminal mode"))?;
        let child_winsize = read_task_terminal_winsize(stdin.as_raw_fd())?;
        let fork_config = task_pty_fork_config(
            &original_termios,
            child_winsize.ws_row,
            child_winsize.ws_col,
        );
        let mut terminal = TaskOperatorTerminal::open()?;
        let _guard = terminal.enter_raw_mode(original_termios, &fork_config.raw_termios)?;
        let _winch_guard = TaskWinchGuard::install()?;
        let _screen_guard = TaskScreenGuard::enter(&mut terminal.output)?;
        let mut trace = TaskSessionTrace::from_env()?;
        trace.log(
            "session_start",
            format!("command={}", command_for_trace(command)),
        );
        let mut consecutive_interrupted_retries = 0;

        loop {
            match run_pty_task_attach(
                &prepared,
                &fork_config,
                &mut terminal.input,
                &mut terminal.output,
                &mut trace,
                context,
            )? {
                PtyAttachResult::Detached { open_new_task } => {
                    let (detail, end) = if open_new_task {
                        (
                            "outcome=detached reason=ctrl_t",
                            TaskSessionEnd::OpenNewTask,
                        )
                    } else {
                        ("outcome=detached", TaskSessionEnd::Normal)
                    };
                    trace.log("session_end", detail);
                    return Ok(end);
                }
                PtyAttachResult::ClientExit(exit) => {
                    if !attach_exit_allows_retry(&exit) {
                        trace.log(
                            "session_end",
                            format!(
                                "outcome=attach_client_exited retry=false attached_ms={}",
                                exit.attached_for.as_millis()
                            ),
                        );
                        return Ok(TaskSessionEnd::Normal);
                    }
                    if exit.attached_for >= ATTACH_RETRY_STABLE_AFTER {
                        consecutive_interrupted_retries = 0;
                    }
                    if consecutive_interrupted_retries >= MAX_INTERRUPTED_ATTACH_RETRIES {
                        trace.log(
                            "session_end",
                            format!(
                                "outcome=retry_limit retries={consecutive_interrupted_retries}"
                            ),
                        );
                        return Err(CliError::CommandFailed(
                            "task attach client repeatedly exited after interrupted system call"
                                .to_string(),
                        ));
                    }
                    trace.log(
                        "reattach",
                        format!(
                            "reason=interrupted_attach retries={} attached_ms={}",
                            consecutive_interrupted_retries + 1,
                            exit.attached_for.as_millis()
                        ),
                    );
                    consecutive_interrupted_retries += 1;
                }
            }
        }
    }
}

mod attach;
use attach::*;

#[cfg(test)]
mod tests;

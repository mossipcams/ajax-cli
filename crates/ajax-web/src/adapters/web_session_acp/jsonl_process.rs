#[cfg(test)]
use std::cell::Cell;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use ajax_core::adapters::sandbox::ContainerReaper;
use serde_json::Value;

use crate::adapters::session_shim::shim_spawn;

const STDERR_TAIL_BYTES: usize = 4 * 1024;

const DROP_GRACE: Duration = Duration::from_secs(2);

pub(super) const SHIM_EXIT_GRACE: Duration = Duration::from_secs(5);

const MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;

#[cfg(test)]
thread_local! {
    pub(super) static FAIL_READER_SPAWN: Cell<bool> = const { Cell::new(false) };
}

#[derive(Debug)]
pub enum JsonlRecord {
    Record(Value),
    Error(String),
    Exited,
}

pub struct JsonlProcess {
    stdin: Option<Box<dyn Write + Send>>,
    records: mpsc::Receiver<JsonlRecord>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    child: Option<Child>,
    pid: u32,
    next_id: u64,
    shimmed: bool,
    reaper: Option<ContainerReaper>,
}

impl JsonlProcess {
    pub fn spawn(program: &Path, args: &[String], cwd: &Path) -> io::Result<Self> {
        let (program, args) = crate::adapters::program::sandboxed_program(program, args, cwd, &[])?;
        let reaper = ContainerReaper::for_launch(&program, &args);
        let command = piped_command(&program, &args, cwd);
        if let Some(shim) = shim_spawn(&command)? {
            return Self::from_shim(shim.child, shim.stream, reaper);
        }
        Self::spawn_command(command, reaper)
    }

    fn from_shim(
        child: Child,
        stream: UnixStream,
        reaper: Option<ContainerReaper>,
    ) -> io::Result<Self> {
        let writer = stream.try_clone()?;
        let mut process =
            Self::from_parts_with_reaper(child, Box::new(writer), Box::new(stream), None, reaper)?;
        process.shimmed = true;
        Ok(process)
    }

    pub fn spawn_unsandboxed(program: &Path, args: &[String], cwd: &Path) -> io::Result<Self> {
        Self::spawn_command(piped_command(program, args, cwd), None)
    }

    fn spawn_command(mut command: Command, reaper: Option<ContainerReaper>) -> io::Result<Self> {
        super::process_group::own_group(&mut command);
        let mut child = command.spawn()?;

        let stdin = child.stdin.take().expect("stdin was piped");
        let stdout = child.stdout.take().expect("stdout was piped");
        let stderr = child.stderr.take().expect("stderr was piped");

        Self::from_parts_with_reaper(
            child,
            Box::new(stdin),
            Box::new(stdout),
            Some(Box::new(stderr)),
            reaper,
        )
    }

    #[cfg(test)]
    pub(crate) fn from_parts(
        child: Child,
        stdin: Box<dyn Write + Send>,
        stdout: Box<dyn Read + Send>,
        stderr: Option<Box<dyn Read + Send>>,
    ) -> io::Result<Self> {
        Self::from_parts_with_reaper(child, stdin, stdout, stderr, None)
    }

    fn from_parts_with_reaper(
        child: Child,
        stdin: Box<dyn Write + Send>,
        stdout: Box<dyn Read + Send>,
        stderr: Option<Box<dyn Read + Send>>,
        reaper: Option<ContainerReaper>,
    ) -> io::Result<Self> {
        let pid = child.id();
        Self::start(Some(child), pid, stdin, stdout, stderr, reaper)
    }

    pub(crate) fn attach(
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
        shim_pid: u32,
    ) -> io::Result<Self> {
        Self::start(None, shim_pid, writer, reader, None, None)
    }

    fn start(
        child: Option<Child>,
        pid: u32,
        stdin: Box<dyn Write + Send>,
        stdout: Box<dyn Read + Send>,
        stderr: Option<Box<dyn Read + Send>>,
        reaper: Option<ContainerReaper>,
    ) -> io::Result<Self> {
        let (sender, records) = mpsc::channel::<JsonlRecord>();
        let stderr_tail: Arc<Mutex<Vec<u8>>> = Arc::default();
        if let Err(error) = spawn_reader_threads(stdout, stderr, sender, Arc::clone(&stderr_tail)) {
            if let Some(mut child) = child {
                super::process_group::kill_tree(&mut child);
                let _ = child.wait();
            }
            return Err(error);
        }

        Ok(Self {
            stdin: Some(stdin),
            records,
            stderr_tail,
            child,
            pid,
            next_id: 0,
            shimmed: false,
            reaper,
        })
    }

    #[cfg(test)]
    pub fn child_id(&self) -> u32 {
        self.pid
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    #[cfg(test)]
    pub fn recv(&self) -> Result<JsonlRecord, mpsc::RecvError> {
        self.records.recv()
    }

    pub fn try_recv(&self) -> Result<JsonlRecord, mpsc::TryRecvError> {
        self.records.try_recv()
    }

    pub fn stderr_tail(&self) -> String {
        let tail = self.stderr_tail.lock().expect("stderr tail lock poisoned");
        String::from_utf8_lossy(&tail).into_owned()
    }

    pub fn send(&mut self, command_type: &str, fields: Value) -> Result<String, String> {
        let mut object = Self::command_fields(fields)?;

        self.next_id += 1;
        let id = format!("ajax-rpc-{}", self.next_id);
        object.insert("type".to_owned(), Value::String(command_type.to_owned()));
        object.insert("id".to_owned(), Value::String(id.clone()));

        self.write_record(object)?;
        Ok(id)
    }

    pub fn send_with_id(
        &mut self,
        command_type: &str,
        id: &str,
        fields: Value,
    ) -> Result<(), String> {
        let mut object = Self::command_fields(fields)?;

        object.insert("type".to_owned(), Value::String(command_type.to_owned()));
        object.insert("id".to_owned(), Value::String(id.to_owned()));

        self.write_record(object)
    }

    fn command_fields(fields: Value) -> Result<serde_json::Map<String, Value>, String> {
        match fields {
            Value::Object(extra) => Ok(extra),
            Value::Null => Ok(serde_json::Map::new()),
            other => Err(format!(
                "fields must be a JSON object, got {}",
                value_kind(&other)
            )),
        }
    }

    fn write_record(&mut self, object: serde_json::Map<String, Value>) -> Result<(), String> {
        let mut line = serde_json::to_string(&Value::Object(object))
            .map_err(|error| format!("serialize command: {error}"))?;
        line.push('\n');

        let stdin = match self.stdin.as_mut() {
            Some(stdin) => stdin,
            None => return Err("child stdin is already closed".to_owned()),
        };
        stdin
            .write_all(line.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|error| format!("write to child stdin: {error}"))?;

        Ok(())
    }

    pub fn close_stdin(&mut self) {
        if self.shimmed {
            if let Some(stdin) = self.stdin.as_mut() {
                let _ = request_shim_shutdown(stdin);
            }
        }
        self.stdin.take();
    }
}

impl Drop for JsonlProcess {
    fn drop(&mut self) {
        if self.child.is_none() {
            if let Some(stdin) = self.stdin.as_mut() {
                let _ = request_shim_shutdown(stdin);
            }
            return;
        }
        let pid = self.pid;
        let grace = if self.shimmed {
            SHIM_EXIT_GRACE
        } else {
            DROP_GRACE
        };
        self.close_stdin();
        let Some(child) = self.child.as_mut() else {
            return;
        };
        let exited = wait_for_exit(child, grace);
        super::process_group::kill_group(pid);
        if !exited {
            let _ = child.kill();
        }
        let _ = child.wait();
        self.reaper.take();
    }
}

fn spawn_reader_threads(
    stdout: Box<dyn Read + Send>,
    stderr: Option<Box<dyn Read + Send>>,
    sender: mpsc::Sender<JsonlRecord>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
) -> io::Result<()> {
    #[cfg(test)]
    if FAIL_READER_SPAWN.with(|fail| fail.replace(false)) {
        return Err(io::Error::other("injected reader thread spawn failure"));
    }
    std::thread::Builder::new()
        .name("jsonl-stdout".to_owned())
        .spawn(move || {
            read_stdout_lines(stdout, &sender);
        })?;

    if let Some(stderr) = stderr {
        std::thread::Builder::new()
            .name("jsonl-stderr".to_owned())
            .spawn(move || {
                drain_stderr(stderr, &stderr_tail);
            })?;
    }
    Ok(())
}

pub(super) fn request_shim_shutdown(stdin: &mut impl Write) -> io::Result<()> {
    stdin.write_all(b"SHUTDOWN\n").and_then(|()| stdin.flush())
}

pub(super) fn wait_for_exit(child: &mut Child, grace: Duration) -> bool {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => return false,
        }
    }
}

fn read_stdout_lines(stdout: impl Read + Send, sender: &mpsc::Sender<JsonlRecord>) {
    read_stdout_lines_bounded(stdout, sender, MAX_RECORD_BYTES);
}

pub(super) fn read_stdout_lines_bounded(
    stdout: impl Read + Send,
    sender: &mpsc::Sender<JsonlRecord>,
    max_bytes: usize,
) {
    let mut reader = BufReader::new(stdout);
    let mut bytes: Vec<u8> = Vec::new();

    loop {
        bytes.clear();
        match (&mut reader)
            .take(max_bytes as u64 + 1)
            .read_until(b'\n', &mut bytes)
        {
            Ok(0) => break,
            Ok(_) if bytes.last() == Some(&b'\n') || bytes.len() <= max_bytes => {
                let mut line: &[u8] = bytes.as_slice();
                if line.last() == Some(&b'\n') {
                    line = &line[..line.len() - 1];
                }
                if line.last() == Some(&b'\r') {
                    line = &line[..line.len() - 1];
                }
                let text = String::from_utf8_lossy(line);

                let record = match serde_json::from_str::<Value>(&text) {
                    Ok(value) => JsonlRecord::Record(value),
                    Err(_) => JsonlRecord::Error(text.into_owned()),
                };
                if sender.send(record).is_err() {
                    break;
                }
            }
            Ok(_) => {
                let oversized = format!("jsonl line exceeds {max_bytes} bytes; discarded");
                if sender.send(JsonlRecord::Error(oversized)).is_err() {
                    break;
                }
                let drained_to_eof = loop {
                    match reader.fill_buf() {
                        Ok(buf) => {
                            if buf.is_empty() {
                                break true;
                            }
                            if let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                                reader.consume(pos + 1);
                                break false;
                            }
                            let len = buf.len();
                            reader.consume(len);
                        }
                        Err(_) => break true,
                    }
                };
                if drained_to_eof {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    ajax_core::adapters::docker_sandbox::forget_docker_ready();
    let _ = sender.send(JsonlRecord::Exited);
}

fn drain_stderr(stderr: impl Read + Send, tail: &Mutex<Vec<u8>>) {
    let mut reader = BufReader::new(stderr);
    let mut chunk = [0_u8; 1024];

    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(len) => {
                let mut kept = tail.lock().expect("stderr tail lock poisoned");
                kept.extend_from_slice(&chunk[..len]);
                let excess = kept.len().saturating_sub(STDERR_TAIL_BYTES);
                if excess > 0 {
                    kept.drain(..excess);
                }
            }
            Err(_) => break,
        }
    }
}

fn piped_command(program: &Path, args: &[String], cwd: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::JsonlProcess;
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::thread;

    #[test]
    fn shimmed_client_drop_sends_shutdown_so_harness_sees_stdin_eof() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/jsonl-shim-drop");
        fs::create_dir_all(&dir).expect("scratch dir");
        let marker = dir.join("eof");
        let _ = fs::remove_file(&marker);
        let script = format!(
            "while read l; do :; done; echo eof > '{}'",
            marker.display()
        );
        let mut harness = Command::new("sh")
            .args(["-c", &script])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn harness");
        let harness_stdin = harness.stdin.take().expect("piped stdin");
        let (client, shim) = UnixStream::pair().expect("socket pair");
        thread::spawn(move || {
            let mut lines = BufReader::new(shim);
            let mut line = String::new();
            while lines.read_line(&mut line).is_ok_and(|read| read > 0) {
                if line == "SHUTDOWN\n" {
                    return;
                }
                line.clear();
            }
            drop(harness_stdin);
        });

        let process = JsonlProcess::from_shim(harness, client, None).expect("shimmed process");
        drop(process);

        assert!(
            marker.exists(),
            "harness must see stdin EOF before the kill"
        );
    }
}

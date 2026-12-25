use std::collections::{HashMap, VecDeque};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::agent_event::{is_limit_error_text, AgentEvent, NativeEvent, NativeImage};
use super::jsonl_process::{JsonlProcess, JsonlRecord};
use super::pi_rpc_map::{run_error, PiRunError};
use super::rpc_handshake::RpcHandshake;

const POLL_INTERVAL: Duration = Duration::from_millis(5);
const TURN_STARTING_COMMANDS: &[&str] = &["prompt", "compact", "set_session_name"];

fn unprompted_marks_busy(event: &AgentEvent) -> bool {
    match event {
        AgentEvent::Native(NativeEvent::AgentText(text) | NativeEvent::AgentThought(text)) => {
            !text.trim().is_empty()
        }
        AgentEvent::Native(
            NativeEvent::ToolCall { .. }
            | NativeEvent::ToolCallUpdate { .. }
            | NativeEvent::ElicitationRequest { .. }
            | NativeEvent::Plan(_),
        ) => true,
        AgentEvent::Native(NativeEvent::OperatorNote(_))
        | AgentEvent::Native(
            NativeEvent::Usage { .. }
            | NativeEvent::UsageUnknown
            | NativeEvent::TurnFinished { .. }
            | NativeEvent::TurnRateLimited { .. }
            | NativeEvent::Error(_)
            | NativeEvent::RateLimited { .. }
            | NativeEvent::Exited,
        )
        | AgentEvent::Acp(_) => false,
    }
}

pub type RecordMapper = fn(&Value, &str) -> RpcMapping;

pub struct RpcMapping {
    pub events: Vec<AgentEvent>,
    pub finished: bool,
    pub ended_aborted: bool,
}

#[derive(Debug)]
pub enum RpcStep {
    Events(Vec<AgentEvent>),
    RunFinished { aborted: bool },
    PromptRejected(String),
    Error(String),
    Exited,
    Idle,
}

pub struct RpcSession {
    mapper: RecordMapper,
    process: JsonlProcess,
    session_id: String,
    queued: VecDeque<Value>,
    pub(super) prompt_id: Option<String>,
    run_active: bool,
    unprompted_turn: bool,
    ended_aborted: bool,
    pending_error: Option<String>,
    exited: bool,
    deferred_finish: Option<bool>,
    image_type_tag: bool,
    tool_inputs: HashMap<String, Value>,
}

impl RpcSession {
    pub fn new(process: JsonlProcess, handshake: RpcHandshake, mapper: RecordMapper) -> Self {
        Self::with_queue(
            process,
            handshake.session_id,
            VecDeque::from(handshake.pending),
            mapper,
            false,
        )
    }

    pub(crate) fn adopt(mapper: RecordMapper, process: JsonlProcess, session_id: String) -> Self {
        Self::with_queue(process, session_id, VecDeque::new(), mapper, true)
    }

    fn with_queue(
        process: JsonlProcess,
        session_id: String,
        queued: VecDeque<Value>,
        mapper: RecordMapper,
        run_active: bool,
    ) -> Self {
        Self {
            mapper,
            session_id,
            queued,
            process,
            prompt_id: None,
            run_active,
            unprompted_turn: false,
            ended_aborted: false,
            pending_error: None,
            exited: false,
            deferred_finish: None,
            image_type_tag: false,
            tool_inputs: HashMap::new(),
        }
    }

    pub fn with_image_type_tag(mut self) -> Self {
        self.image_type_tag = true;
        self
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn child_pid(&self) -> u32 {
        self.process.pid()
    }

    pub fn run_active(&self) -> bool {
        self.run_active
    }

    pub fn abortable(&self) -> bool {
        self.run_active || self.unprompted_turn
    }

    #[cfg(test)]
    pub fn begin_prompt(&mut self, text: &str) -> Result<(), String> {
        self.begin_prompt_with_images(text, &[])
    }

    pub fn begin_prompt_with_images(
        &mut self,
        text: &str,
        images: &[NativeImage],
    ) -> Result<(), String> {
        let mut fields = json!({ "message": text });
        if !images.is_empty() {
            let images: Vec<Value> = images
                .iter()
                .map(|image| {
                    if self.image_type_tag {
                        json!({ "type": "image", "data": image.data, "mimeType": image.mime_type })
                    } else {
                        json!({ "data": image.data, "mimeType": image.mime_type })
                    }
                })
                .collect();
            fields["images"] = Value::Array(images);
        }
        self.begin_run("prompt", fields)
    }

    pub fn begin_command(&mut self, command: &str, fields: Value) -> Result<(), String> {
        self.begin_run(command, fields)
    }

    fn begin_run(&mut self, record_type: &str, fields: Value) -> Result<(), String> {
        if self.run_active {
            return Err("a prompt run is already active".to_owned());
        }
        let id = self.process.send(record_type, fields)?;
        self.prompt_id = Some(id);
        self.run_active = true;
        self.ended_aborted = false;
        self.pending_error = None;
        Ok(())
    }

    fn finish_run(&mut self) {
        self.run_active = false;
        self.prompt_id = None;
        self.ended_aborted = false;
        self.pending_error = None;
        self.tool_inputs.clear();
    }

    pub fn abort(&mut self) -> Result<(), String> {
        if !self.abortable() {
            return Err("no active prompt run to abort".to_owned());
        }
        self.process.send("abort", json!({}))?;
        Ok(())
    }

    pub fn respond(&mut self, command_type: &str, id: &str, fields: Value) -> Result<(), String> {
        self.process.send_with_id(command_type, id, fields)
    }

    pub fn request(
        &mut self,
        command_type: &str,
        fields: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.process.send(command_type, fields)?;
        let deadline = Instant::now() + timeout;

        loop {
            match self.process.try_recv() {
                Ok(JsonlRecord::Record(value))
                    if value.get("type").and_then(Value::as_str) == Some("response")
                        && value.get("id").and_then(Value::as_str) == Some(id.as_str()) =>
                {
                    return match value.get("success").and_then(Value::as_bool) {
                        Some(false) => Err(value
                            .get("error")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                format!("request {command_type} failed with no error field")
                            })),
                        _ => Ok(value.get("data").cloned().unwrap_or(Value::Null)),
                    };
                }
                Ok(JsonlRecord::Record(value)) => self.queued.push_back(value),
                Ok(JsonlRecord::Error(text)) => {
                    return Err(format!(
                        "request {command_type} hit a transport error: {text}"
                    ));
                }
                Ok(JsonlRecord::Exited) => {
                    self.exited = true;
                    return Err(format!(
                        "child exited during request {command_type}; stderr tail: {}",
                        self.process.stderr_tail()
                    ));
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => break,
            }

            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(POLL_INTERVAL);
        }

        Err(format!(
            "request {command_type} timed out with no response; stderr tail: {}",
            self.process.stderr_tail()
        ))
    }

    pub fn next_step(&mut self, timeout: Duration) -> RpcStep {
        if std::mem::take(&mut self.exited) {
            self.unprompted_turn = false;
            self.finish_run();
            return RpcStep::Exited;
        }

        if let Some(aborted) = self.deferred_finish.take() {
            self.finish_run();
            return RpcStep::RunFinished { aborted };
        }

        let deadline = Instant::now() + timeout;

        loop {
            let Some(record) = self.next_record(deadline) else {
                return RpcStep::Idle;
            };

            match record {
                JsonlRecord::Error(text) => return RpcStep::Error(text),
                JsonlRecord::Exited => {
                    self.unprompted_turn = false;
                    self.finish_run();
                    return RpcStep::Exited;
                }
                JsonlRecord::Record(value) => {
                    if let Some(step) = self.step_for_record(&value) {
                        return step;
                    }
                }
            }

            if Instant::now() >= deadline {
                return RpcStep::Idle;
            }
        }
    }

    fn step_for_record(&mut self, value: &Value) -> Option<RpcStep> {
        if let Some(step) = self.prompt_response_step(value) {
            return Some(step);
        }

        let mut mapping: RpcMapping = (self.mapper)(value, self.session_id());
        carry_tool_inputs(&mut self.tool_inputs, &mut mapping.events);
        self.ended_aborted |= mapping.ended_aborted;
        fold_pending_error(&mut self.pending_error, value, &mut mapping);
        if mapping.finished {
            if !self.run_active && !self.unprompted_turn {
                self.unprompted_turn = false;
                return (!mapping.events.is_empty()).then(|| RpcStep::Events(mapping.events));
            }
            self.unprompted_turn = false;
            let aborted = self.ended_aborted;
            if mapping.events.is_empty() {
                self.finish_run();
                return Some(RpcStep::RunFinished { aborted });
            }
            self.deferred_finish = Some(aborted);
            return Some(RpcStep::Events(mapping.events));
        }
        if !mapping.events.is_empty() {
            let marks_busy = mapping.events.iter().any(unprompted_marks_busy);
            self.unprompted_turn |= !self.run_active && marks_busy;
            return Some(RpcStep::Events(mapping.events));
        }
        None
    }

    #[cfg(test)]
    pub(super) fn apply_record_for_test(&mut self, value: &Value) -> Option<RpcStep> {
        self.step_for_record(value)
    }

    pub(super) fn prompt_response_step(&mut self, value: &Value) -> Option<RpcStep> {
        if value.get("type").and_then(Value::as_str) != Some("response") {
            return None;
        }
        let id = value.get("id").and_then(Value::as_str)?;
        match self.prompt_id.as_deref() {
            Some(prompt_id) if id != prompt_id => return None,
            Some(_) => {}
            None if self.run_active
                && value
                    .get("command")
                    .and_then(Value::as_str)
                    .is_none_or(|command| TURN_STARTING_COMMANDS.contains(&command)) => {}
            None => return None,
        }

        match value.get("success").and_then(Value::as_bool) {
            Some(false) => {
                let detail = value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("prompt failed with no error field")
                    .to_owned();
                self.finish_run();
                Some(RpcStep::PromptRejected(detail))
            }
            _ => {
                let handled =
                    value.pointer("/data/disposition").and_then(Value::as_str) == Some("handled");
                let command_run = value
                    .get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|command| command != "prompt");
                (handled || command_run).then(|| {
                    self.finish_run();
                    RpcStep::RunFinished { aborted: false }
                })
            }
        }
    }

    fn next_record(&mut self, deadline: Instant) -> Option<JsonlRecord> {
        if let Some(value) = self.queued.pop_front() {
            return Some(JsonlRecord::Record(value));
        }

        loop {
            match self.process.try_recv() {
                Ok(record) => return Some(record),
                Err(mpsc::TryRecvError::Disconnected) => return None,
                Err(mpsc::TryRecvError::Empty) if Instant::now() >= deadline => return None,
                Err(mpsc::TryRecvError::Empty) => std::thread::sleep(POLL_INTERVAL),
            }
        }
    }
}

pub(super) fn fold_pending_error(
    pending: &mut Option<String>,
    record: &Value,
    mapping: &mut RpcMapping,
) {
    match run_error(record) {
        Some(PiRunError::Pending(text)) => *pending = Some(text),
        Some(PiRunError::Clear | PiRunError::Failed(_)) => *pending = None,
        Some(PiRunError::Notice(_)) | None => {}
    }
    if let Some(text) = mapping.finished.then(|| pending.take()).flatten() {
        let event = if is_limit_error_text(&text) {
            NativeEvent::RateLimited { message: text }
        } else {
            NativeEvent::Error(text)
        };
        mapping.events.push(AgentEvent::Native(event));
    }
}

pub(super) fn carry_tool_inputs(memo: &mut HashMap<String, Value>, events: &mut [AgentEvent]) {
    for event in events.iter_mut() {
        let AgentEvent::Native(native) = event else {
            continue;
        };
        match native {
            NativeEvent::ToolCall { id, raw_input, .. } => {
                if let Some(input) = raw_input.as_ref().filter(|input| input.is_object()) {
                    memo.insert(id.clone(), input.clone());
                }
            }
            NativeEvent::ToolCallUpdate {
                id,
                status,
                raw_input,
                ..
            } => {
                if let Some(input) = raw_input.as_ref().filter(|input| input.is_object()) {
                    memo.insert(id.clone(), input.clone());
                } else if raw_input.is_none() {
                    if let Some(input) = memo.get(id).cloned().filter(|v| v.is_object()) {
                        *raw_input = Some(input);
                        if status == "completed" || status == "failed" {
                            memo.remove(id);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

use ajax_core::{
    models::AgentClient,
    registry::{DelegateRun, DelegateRunState},
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use super::{
    headless_dispatch::wait_idle, SessionEventEnvelope, SessionServerEvent, TaskSessionDirectory,
};
use crate::adapters::delegate_channel::CHILD_SEPARATOR;

static QUEUE: Mutex<()> = Mutex::new(());

#[derive(Clone)]
pub(crate) struct ParentTask {
    pub handle: String,
    pub worktree_path: PathBuf,
}

pub(crate) struct SpawnRequest {
    pub harness: AgentClient,
    pub model: String,
    pub prompt: String,
    pub scope: Vec<String>,
    pub routing: serde_json::Value,
    pub report_path: Option<String>,
}

pub(crate) async fn spawn(
    directory: &Arc<TaskSessionDirectory>,
    parent: &ParentTask,
    request: SpawnRequest,
) -> Result<DelegateRun, String> {
    if request.prompt.trim().is_empty() {
        return Err("delegate run prompt is empty".to_string());
    }
    if parent.handle.contains(CHILD_SEPARATOR) {
        return Err(format!(
            "parent handle contains child separator: {}",
            parent.handle
        ));
    }
    let harness = harness_name(request.harness)?;
    let run_id = new_run_id()?;
    let session_handle = format!("{}{}{}", parent.handle, CHILD_SEPARATOR, run_id);
    let _guard = QUEUE
        .lock()
        .map_err(|_| "delegate queue lock poisoned".to_string())?;
    let runs = directory
        .storage
        .registry_store()
        .delegate_runs_for_task(&parent.handle)
        .map_err(store_error)?;
    let state = if runs.iter().any(|run| !run.state.is_terminal()) {
        DelegateRunState::Queued
    } else {
        DelegateRunState::Running
    };
    let now = unix_ms();
    let run = DelegateRun {
        run_id: run_id.clone(),
        task_handle: parent.handle.clone(),
        parent_run_id: None,
        session_handle: session_handle.clone(),
        harness: harness.to_string(),
        model: request.model.clone(),
        scope_json: serde_json::to_string(&request.scope).map_err(|error| error.to_string())?,
        routing_json: request.routing.to_string(),
        isolation: "shared".to_string(),
        state,
        report_path: request.report_path.clone(),
        artifacts_json: serde_json::json!({ "prompt": request.prompt }).to_string(),
        created_unix_ms: now,
        updated_unix_ms: now,
    };
    directory
        .storage
        .registry_store()
        .create_delegate_run(&run)
        .map_err(store_error)?;
    drop(_guard);
    if state == DelegateRunState::Running {
        tokio::spawn(drive(Arc::clone(directory), parent.clone(), run.clone()));
    }
    Ok(run)
}

pub(crate) fn status(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    run_id: &str,
) -> Result<Option<DelegateRun>, String> {
    let run = directory
        .storage
        .registry_store()
        .delegate_run(run_id)
        .map_err(store_error)?;
    Ok(run.filter(|run| run.task_handle == task_handle))
}

pub(crate) fn list(
    directory: &TaskSessionDirectory,
    task_handle: &str,
) -> Result<Vec<DelegateRun>, String> {
    directory
        .storage
        .registry_store()
        .delegate_runs_for_task(task_handle)
        .map_err(store_error)
}

pub(crate) async fn wait(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    run_id: &str,
    max_wait: Duration,
) -> Result<Option<DelegateRun>, String> {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let latest = status(directory, task_handle, run_id)?;
        match &latest {
            Some(run) if run.state.is_terminal() => return Ok(latest),
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(latest);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

pub(crate) async fn cancel(
    directory: &Arc<TaskSessionDirectory>,
    task_handle: &str,
    run_id: &str,
) -> Result<Option<DelegateRun>, String> {
    let current = status(directory, task_handle, run_id)?;
    match current {
        None => Ok(None),
        Some(run) if run.state == DelegateRunState::Queued => {
            directory
                .storage
                .registry_store()
                .update_delegate_run_state(run_id, DelegateRunState::Cancelled, None, unix_ms())
                .map_err(store_error)?;
            status(directory, task_handle, run_id)
        }
        Some(run) if run.state == DelegateRunState::Running => {
            let _ = directory.cancel(&run.session_handle, false).await;
            directory
                .storage
                .registry_store()
                .update_delegate_run_state(run_id, DelegateRunState::Cancelled, None, unix_ms())
                .map_err(store_error)?;
            status(directory, task_handle, run_id)
        }
        Some(run) => Ok(Some(run)),
    }
}

pub(crate) async fn send(
    directory: &TaskSessionDirectory,
    task_handle: &str,
    run_id: &str,
    text: String,
) -> Result<(), String> {
    match status(directory, task_handle, run_id)? {
        Some(run) if run.state == DelegateRunState::Running => {
            directory
                .submit_prompt_with_id(&run.session_handle, String::new(), text, Vec::new())
                .await
        }
        _ => Err("run is not running".to_string()),
    }
}

pub(crate) fn resume(directory: &Arc<TaskSessionDirectory>, parents: Vec<ParentTask>) {
    for parent in parents {
        let runs = match directory
            .storage
            .registry_store()
            .delegate_runs_for_task(&parent.handle)
        {
            Ok(runs) => runs,
            Err(error) => {
                tracing::warn!(
                    target: "ajax_web",
                    task = %parent.handle,
                    error = %error,
                    "failed to read delegate runs for resume"
                );
                continue;
            }
        };
        let has_running = runs
            .iter()
            .any(|run| run.state == DelegateRunState::Running);
        for run in runs {
            if run.state == DelegateRunState::Running {
                tokio::spawn(drive(Arc::clone(directory), parent.clone(), run));
            }
        }
        if !has_running {
            start_next(directory, &parent);
        }
    }
}

#[cfg(test)]
pub(super) fn insert_for_test(directory: &TaskSessionDirectory, run: &DelegateRun) {
    let _ = directory.storage.registry_store().create_delegate_run(run);
}

async fn drive(directory: Arc<TaskSessionDirectory>, parent: ParentTask, run: DelegateRun) {
    let prompt = run
        .artifacts_json
        .parse::<serde_json::Value>()
        .ok()
        .and_then(|value| {
            value
                .get("prompt")
                .and_then(|prompt| prompt.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    if let Err(error) = directory
        .acquire(
            &run.session_handle,
            &parent.worktree_path,
            &run.model,
            harness_client(&run.harness),
        )
        .await
    {
        fail(&directory, &run, &prompt, &error);
        start_next(&directory, &parent);
        return;
    }
    if !prompt_already_delivered(&directory, &run.session_handle) {
        if let Err(error) = directory
            .submit_prompt_with_id(
                &run.session_handle,
                String::new(),
                prompt.clone(),
                Vec::new(),
            )
            .await
        {
            fail(&directory, &run, &prompt, &error);
            directory.release(&run.session_handle).await;
            start_next(&directory, &parent);
            return;
        }
    }
    let outcome = wait_idle(
        &directory,
        &run.session_handle,
        &run.model,
        Duration::from_secs(3 * 3600),
    )
    .await;
    if let Err(error) = outcome {
        let _ = directory.cancel(&run.session_handle, false).await;
        fail(&directory, &run, &prompt, &error);
        directory.release(&run.session_handle).await;
        start_next(&directory, &parent);
        return;
    }
    let page = directory.retained_transcript_page(&run.session_handle, None, Some(400));
    let (text, last_error) = last_turn_text(&page.events);
    let updated = match (text.is_empty(), &last_error) {
        (false, _) | (true, None) => directory
            .storage
            .registry_store()
            .update_delegate_run_state(
                &run.run_id,
                DelegateRunState::Completed,
                Some(&serde_json::json!({ "prompt": prompt, "message": text }).to_string()),
                unix_ms(),
            ),
        (true, Some(message)) => directory
            .storage
            .registry_store()
            .update_delegate_run_state(
                &run.run_id,
                DelegateRunState::Failed,
                Some(&serde_json::json!({ "prompt": prompt, "error": message }).to_string()),
                unix_ms(),
            ),
    };
    let _ = updated.map_err(store_error);
    directory.release(&run.session_handle).await;
    start_next(&directory, &parent);
}

fn start_next(directory: &Arc<TaskSessionDirectory>, parent: &ParentTask) {
    let Ok(_guard) = QUEUE.lock() else {
        return;
    };
    let Ok(runs) = directory
        .storage
        .registry_store()
        .delegate_runs_for_task(&parent.handle)
    else {
        return;
    };
    if runs
        .iter()
        .any(|run| run.state == DelegateRunState::Running)
    {
        return;
    }
    let Some(next) = runs
        .iter()
        .find(|run| run.state == DelegateRunState::Queued)
        .cloned()
    else {
        return;
    };
    if directory
        .storage
        .registry_store()
        .update_delegate_run_state(&next.run_id, DelegateRunState::Running, None, unix_ms())
        .is_ok_and(|changed| changed)
    {
        tokio::spawn(drive(Arc::clone(directory), parent.clone(), next));
    }
}

fn fail(directory: &TaskSessionDirectory, run: &DelegateRun, prompt: &str, error: &str) {
    let _ = directory
        .storage
        .registry_store()
        .update_delegate_run_state(
            &run.run_id,
            DelegateRunState::Failed,
            Some(&serde_json::json!({ "prompt": prompt, "error": error }).to_string()),
            unix_ms(),
        );
}

fn prompt_already_delivered(directory: &TaskSessionDirectory, session_handle: &str) -> bool {
    if directory.unfinished_prompt_count(session_handle) > 0 {
        return true;
    }
    let page = directory.retained_transcript_page(session_handle, None, Some(400));
    page.events.iter().any(|envelope| {
        matches!(
            &envelope.payload,
            SessionServerEvent::Message { role, .. } if role == "user"
        )
    })
}

fn last_turn_text(events: &[SessionEventEnvelope]) -> (String, Option<String>) {
    let mut messages: Vec<String> = Vec::new();
    let mut last_error = None;
    for envelope in events.iter().rev() {
        match &envelope.payload {
            SessionServerEvent::Message { role, text, .. } if role == "user" => break,
            SessionServerEvent::Message { role, text, .. }
                if !text.is_empty() && (role == "assistant" || role == "agent") =>
            {
                messages.push(text.clone());
            }
            SessionServerEvent::Error { message } if last_error.is_none() => {
                last_error = Some(message.clone());
            }
            _ => {}
        }
    }
    messages.reverse();
    (messages.join("\n\n"), last_error)
}

fn harness_name(client: AgentClient) -> Result<&'static str, String> {
    match client {
        AgentClient::Claude => Ok("claude"),
        AgentClient::Codex => Ok("codex"),
        AgentClient::Cursor => Ok("cursor"),
        AgentClient::Pi => Ok("pi"),
        AgentClient::Other => Err("unsupported delegate harness".to_string()),
    }
}

fn harness_client(name: &str) -> AgentClient {
    match name {
        "claude" => AgentClient::Claude,
        "codex" => AgentClient::Codex,
        "cursor" => AgentClient::Cursor,
        "pi" => AgentClient::Pi,
        _ => AgentClient::Other,
    }
}

fn new_run_id() -> Result<String, String> {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).map_err(|_| "could not generate delegate run id".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn store_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn activity_target(
    handle: &str,
    activity: super::SessionActivity,
) -> Option<(String, super::SessionActivity)> {
    let Some(parent) = crate::adapters::delegate_channel::parent_handle(handle) else {
        return Some((handle.to_string(), activity));
    };
    match activity {
        super::SessionActivity::AwaitingOperator | super::SessionActivity::AwaitingInput => {
            Some((parent.to_string(), activity))
        }
        super::SessionActivity::TurnStarted
        | super::SessionActivity::CommandRunning
        | super::SessionActivity::TestsRunning
        | super::SessionActivity::BackgroundRunning => {
            Some((parent.to_string(), super::SessionActivity::CommandRunning))
        }
        super::SessionActivity::TurnEnded
        | super::SessionActivity::TurnFailed
        | super::SessionActivity::RateLimited => None,
    }
}

#[cfg(test)]
mod activity_target_tests {
    use super::super::SessionActivity;
    use super::activity_target;

    #[test]
    fn non_child_handle_is_unchanged() {
        assert_eq!(
            activity_target("web/fix-login", SessionActivity::TurnStarted),
            Some(("web/fix-login".to_string(), SessionActivity::TurnStarted))
        );
    }

    #[test]
    fn child_awaiting_operator_bubbles_to_parent() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::AwaitingOperator),
            Some((
                "web/fix-login".to_string(),
                SessionActivity::AwaitingOperator
            ))
        );
    }

    #[test]
    fn child_awaiting_input_bubbles_to_parent() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::AwaitingInput),
            Some(("web/fix-login".to_string(), SessionActivity::AwaitingInput))
        );
    }

    #[test]
    fn child_turn_started_maps_parent_command_running() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::TurnStarted),
            Some(("web/fix-login".to_string(), SessionActivity::CommandRunning))
        );
    }

    #[test]
    fn child_command_running_maps_parent_command_running() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::CommandRunning),
            Some(("web/fix-login".to_string(), SessionActivity::CommandRunning))
        );
    }

    #[test]
    fn child_tests_running_maps_parent_command_running() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::TestsRunning),
            Some(("web/fix-login".to_string(), SessionActivity::CommandRunning))
        );
    }

    #[test]
    fn child_background_running_maps_parent_command_running() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::BackgroundRunning),
            Some(("web/fix-login".to_string(), SessionActivity::CommandRunning))
        );
    }

    #[test]
    fn child_turn_ended_is_dropped() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::TurnEnded),
            None
        );
    }

    #[test]
    fn child_turn_failed_is_dropped() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::TurnFailed),
            None
        );
    }

    #[test]
    fn child_rate_limited_is_dropped() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::RateLimited),
            None
        );
    }
}

#[cfg(test)]
#[path = "delegate_runs/tests.rs"]
mod tests;

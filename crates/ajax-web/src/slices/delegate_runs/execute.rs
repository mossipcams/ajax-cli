use super::super::headless_dispatch::wait_idle;
use super::fan_in;
use super::plan;
use super::verify;
use super::{
    store_error, unix_ms, ParentTask, SessionEventEnvelope, SessionServerEvent,
    TaskSessionDirectory, QUEUE,
};
use ajax_core::registry::{DelegateRun, DelegateRunState};
use std::{sync::Arc, time::Duration};

pub(super) async fn drive(
    directory: Arc<TaskSessionDirectory>,
    parent: ParentTask,
    run: DelegateRun,
) {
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
    let verify_command = run
        .artifacts_json
        .parse::<serde_json::Value>()
        .ok()
        .and_then(|value| {
            value
                .get("verify_command")
                .and_then(|command| command.as_str())
                .map(str::to_string)
        });
    let child_worktree = match super::isolation::prepare(&directory, &parent.worktree_path, &run)
        .await
    {
        Ok(path) => path,
        Err(error) => {
            fail(&directory, &run, &prompt, &error);
            start_next(&directory, &parent);
            fan_in::notify_group_done(&directory, &parent.handle, run.group_id.as_deref()).await;
            return;
        }
    };
    if let Err(error) = directory
        .acquire(
            &run.session_handle,
            &child_worktree,
            &run.model,
            super::model_change::agent_client_from_name(&run.harness),
        )
        .await
    {
        fail(&directory, &run, &prompt, &error);
        directory.close_session(&run.session_handle).await;
        start_next(&directory, &parent);
        fan_in::notify_group_done(&directory, &parent.handle, run.group_id.as_deref()).await;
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
            directory.close_session(&run.session_handle).await;
            start_next(&directory, &parent);
            fan_in::notify_group_done(&directory, &parent.handle, run.group_id.as_deref()).await;
            return;
        }
    }
    let outcome = match run.deadline_unix_ms {
        Some(deadline) => {
            let remaining_ms = deadline.saturating_sub(unix_ms()).max(0) as u64;
            match tokio::time::timeout(
                Duration::from_millis(remaining_ms),
                wait_idle(
                    &directory,
                    &run.session_handle,
                    &run.model,
                    Duration::from_secs(3 * 3600),
                ),
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => {
                    stop_child(&directory, &run).await;
                    fail(&directory, &run, &prompt, "budget exceeded");
                    directory.close_session(&run.session_handle).await;
                    start_next(&directory, &parent);
                    fan_in::notify_group_done(&directory, &parent.handle, run.group_id.as_deref())
                        .await;
                    return;
                }
            }
        }
        None => {
            wait_idle(
                &directory,
                &run.session_handle,
                &run.model,
                Duration::from_secs(3 * 3600),
            )
            .await
        }
    };
    if let Err(error) = outcome {
        stop_child(&directory, &run).await;
        fail(&directory, &run, &prompt, &error);
        directory.close_session(&run.session_handle).await;
        start_next(&directory, &parent);
        fan_in::notify_group_done(&directory, &parent.handle, run.group_id.as_deref()).await;
        return;
    }
    let page = directory.retained_transcript_page(&run.session_handle, None, Some(400));
    let (text, last_error) = last_turn_text(&page.events);
    let (state, mut artifacts) = match (text.is_empty(), &last_error) {
        (false, _) | (true, None) => (
            DelegateRunState::Completed,
            serde_json::json!({ "prompt": prompt, "message": text }),
        ),
        (true, Some(message)) => (
            DelegateRunState::Failed,
            serde_json::json!({ "prompt": prompt, "error": message }),
        ),
    };
    if state == DelegateRunState::Completed {
        if let Some(command) = verify_command.as_deref() {
            let result = verify::run(command, &child_worktree, verify::TIMEOUT, run.access).await;
            if let Some(object) = artifacts.as_object_mut() {
                object.insert("verify_command".to_string(), serde_json::json!(command));
                object.insert("verify".to_string(), result);
            }
        }
    }
    let updated = directory
        .storage
        .registry_store()
        .update_delegate_run_state(
            &run.run_id,
            state,
            Some(&artifacts.to_string()),
            unix_ms(),
            None,
        );
    let _ = updated.map_err(store_error);
    directory.close_session(&run.session_handle).await;
    start_next(&directory, &parent);
    fan_in::notify_group_done(&directory, &parent.handle, run.group_id.as_deref()).await;
}

pub(super) fn start_next(directory: &Arc<TaskSessionDirectory>, parent: &ParentTask) {
    let _guard = QUEUE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Ok(runs) = directory
        .storage
        .registry_store()
        .delegate_runs_for_task(&parent.handle)
    else {
        return;
    };
    for next_id in plan::plan_starts(&runs) {
        let Some(next) = runs.iter().find(|run| run.run_id == next_id).cloned() else {
            continue;
        };
        let start_ms = unix_ms();
        let deadline_unix_ms = running_deadline_unix_ms(next.budget_seconds, start_ms);
        if directory
            .storage
            .registry_store()
            .update_delegate_run_state(
                &next.run_id,
                DelegateRunState::Running,
                None,
                start_ms,
                deadline_unix_ms,
            )
            .is_ok_and(|changed| changed)
        {
            super::groups::mark_running(directory, next.group_id.as_deref());
            tokio::spawn(drive(Arc::clone(directory), parent.clone(), next));
        }
    }
}

pub(super) async fn stop_child(directory: &Arc<TaskSessionDirectory>, run: &DelegateRun) {
    let _ = directory.cancel(&run.session_handle, false).await;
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
            None,
        );
}

pub(super) fn running_deadline_unix_ms(
    budget_seconds: Option<u32>,
    start_unix_ms: i64,
) -> Option<i64> {
    const MAX_BUDGET_SECONDS: u32 = 86_400;
    let budget_seconds = u64::from(budget_seconds?.min(MAX_BUDGET_SECONDS));
    Some(start_unix_ms.saturating_add(budget_seconds.saturating_mul(1_000) as i64))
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

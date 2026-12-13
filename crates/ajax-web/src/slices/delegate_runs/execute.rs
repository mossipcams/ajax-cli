use super::super::headless_dispatch::wait_idle;
use super::plan;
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
    if let Err(error) = directory
        .acquire(
            &run.session_handle,
            &parent.worktree_path,
            &run.model,
            super::model_change::agent_client_from_name(&run.harness),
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
                    directory.release(&run.session_handle).await;
                    start_next(&directory, &parent);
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
                None,
            ),
        (true, Some(message)) => directory
            .storage
            .registry_store()
            .update_delegate_run_state(
                &run.run_id,
                DelegateRunState::Failed,
                Some(&serde_json::json!({ "prompt": prompt, "error": message }).to_string()),
                unix_ms(),
                None,
            ),
    };
    let _ = updated.map_err(store_error);
    directory.release(&run.session_handle).await;
    start_next(&directory, &parent);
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
        let deadline_unix_ms = running_deadline_unix_ms(&next.routing_json, start_ms);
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

pub(super) fn running_deadline_unix_ms(routing_json: &str, start_unix_ms: i64) -> Option<i64> {
    const MAX_BUDGET_SECONDS: u64 = 86_400;
    let value = serde_json::from_str::<serde_json::Value>(routing_json).ok()?;
    let budget_seconds = value
        .get("budget_seconds")?
        .as_u64()?
        .min(MAX_BUDGET_SECONDS);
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

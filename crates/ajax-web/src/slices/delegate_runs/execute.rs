use super::super::headless_dispatch::wait_idle;
use super::deliver;
use super::fan_in;
use super::plan;
use super::{store_error, unix_ms, ParentTask, SessionEventEnvelope, TaskSessionDirectory, QUEUE};
use ajax_core::registry::{DelegateAccess, DelegateRun, DelegateRunState};
use std::{sync::Arc, time::Duration};

pub(super) async fn drive(
    directory: Arc<TaskSessionDirectory>,
    parent: ParentTask,
    mut run: DelegateRun,
) {
    let prompt = deliver::prompt_text(&run);
    let mut native = super::native::Native::from_routing(&run.routing_json);
    let managed = native.auto || native.kind().is_some();
    if managed {
        if super::routes::is_local(&run.model) {
            if let Err(error) = super::route_health::local_server_settled().await {
                super::settle::handle_failure(
                    &directory,
                    &parent,
                    &run,
                    &native,
                    super::routes::RouteFailure::ServerDown,
                    &error,
                    false,
                )
                .await;
                return;
            }
        }
        if native.auto {
            let route_id = super::routes::route_id(&run.harness, &run.model);
            if let Some(reason) = super::route_health::down_reason(&route_id) {
                super::settle::handle_failure(
                    &directory,
                    &parent,
                    &run,
                    &native,
                    super::routes::RouteFailure::Unavailable,
                    &reason,
                    false,
                )
                .await;
                return;
            }
        }
    }
    let child_worktree =
        match super::isolation::prepare(&directory, &parent.worktree_path, &run).await {
            Ok(path) => path,
            Err(error) => {
                fail(&directory, &run, &prompt, &error);
                finish(&directory, &parent, &run).await;
                return;
            }
        };
    if let Ok(Some(updated)) = directory.storage.registry_store().delegate_run(&run.run_id) {
        run = updated;
        native = super::native::Native::from_routing(&run.routing_json);
    }
    if native.kind().is_some()
        && run.access == DelegateAccess::Write
        && run.isolation == super::isolation::SHARED
        && run.base_commit.is_none()
    {
        if let Some((commit, skipped)) = seeded_base(&parent.worktree_path).await {
            native.not_seeded = skipped;
            let routing = native.store(&run.routing_json);
            let _ = directory.storage.registry_store().set_delegate_run_base(
                &run.run_id,
                &commit,
                &routing,
                unix_ms(),
            );
            if let Ok(Some(updated)) = directory.storage.registry_store().delegate_run(&run.run_id)
            {
                run = updated;
                native = super::native::Native::from_routing(&run.routing_json);
            }
        }
    }
    if !still_running(&directory, &run.run_id) {
        finish(&directory, &parent, &run).await;
        return;
    }
    let review_diff = if native.kind() == Some(super::work_order::Kind::Review) {
        Some(deliver::review_diff(&directory, &parent, &native).await)
    } else {
        None
    };
    if let Some(Err(error)) = review_diff {
        fail(&directory, &run, &prompt, &error);
        finish(&directory, &parent, &run).await;
        return;
    }
    let review_diff_ok = review_diff.and_then(Result::ok);
    if let Err(error) = directory
        .acquire(
            &run.session_handle,
            &child_worktree,
            &run.model,
            super::model_change::agent_client_from_name(&run.harness),
        )
        .await
    {
        if managed && native.auto {
            super::settle::handle_failure(
                &directory,
                &parent,
                &run,
                &native,
                super::routes::RouteFailure::Unavailable,
                &error,
                false,
            )
            .await;
        } else {
            fail(&directory, &run, &prompt, &error);
            finish(&directory, &parent, &run).await;
        }
        return;
    }
    if !still_running(&directory, &run.run_id) {
        finish(&directory, &parent, &run).await;
        return;
    }
    let before_state = if native.kind().is_some() {
        Some(super::settle::capture_git_state(&parent.worktree_path).await)
    } else {
        None
    };
    let (text, prompt_id, already) = deliver::build_prompt(
        &directory,
        &run,
        &native,
        &prompt,
        review_diff_ok.as_deref(),
    );
    if !already {
        if let Err(error) = directory
            .submit_prompt_with_id(&run.session_handle, prompt_id.clone(), text, Vec::new())
            .await
        {
            fail(&directory, &run, &prompt, &error);
            finish(&directory, &parent, &run).await;
            return;
        }
        if !still_running(&directory, &run.run_id) {
            stop_child(&directory, &run).await;
            finish(&directory, &parent, &run).await;
            return;
        }
    }
    let outcome = wait_turn(&directory, &run, managed).await;
    match outcome {
        WaitOutcome::Budget => {
            stop_child(&directory, &run).await;
            fail(&directory, &run, &prompt, "budget exceeded");
            finish(&directory, &parent, &run).await;
            return;
        }
        WaitOutcome::ServerDown(error) => {
            stop_child(&directory, &run).await;
            if managed {
                super::settle::handle_failure(
                    &directory,
                    &parent,
                    &run,
                    &native,
                    super::routes::RouteFailure::ServerDown,
                    &error,
                    true,
                )
                .await;
            } else {
                fail(&directory, &run, &prompt, &error);
                finish(&directory, &parent, &run).await;
            }
            return;
        }
        WaitOutcome::Idle(Err(error)) => {
            stop_child(&directory, &run).await;
            if managed {
                if let Some(failure) = classify_failure(&run, &error).await {
                    super::settle::handle_failure(
                        &directory, &parent, &run, &native, failure, &error, true,
                    )
                    .await;
                } else {
                    fail(&directory, &run, &prompt, &error);
                    finish(&directory, &parent, &run).await;
                }
            } else {
                fail(&directory, &run, &prompt, &error);
                finish(&directory, &parent, &run).await;
            }
            return;
        }
        WaitOutcome::Idle(Ok(())) => {}
    }
    let page = directory.retained_transcript_page(&run.session_handle, None, Some(400));
    let interrupted = directory.last_prompt_interrupted(&run.session_handle);
    let (state, artifacts) = turn_outcome(&page.events, interrupted, &prompt);
    if state == DelegateRunState::Failed && managed {
        let error_text = artifacts
            .get("error")
            .and_then(|value| value.as_str())
            .unwrap_or("the child's turn ended before it finished")
            .to_string();
        if let Some(failure) = classify_failure(&run, &error_text).await {
            super::settle::handle_failure(
                &directory,
                &parent,
                &run,
                &native,
                failure,
                &error_text,
                true,
            )
            .await;
            return;
        }
    } else if state != DelegateRunState::Failed {
        super::route_health::mark_up(&super::routes::route_id(&run.harness, &run.model));
    }
    let artifacts = match before_state {
        Some(before) => {
            let after = super::settle::capture_git_state(&parent.worktree_path).await;
            super::settle::enrich_artifacts(
                &parent,
                &run,
                &native,
                &child_worktree,
                before,
                after,
                artifacts,
                state,
            )
            .await
        }
        None => artifacts,
    };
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
    finish(&directory, &parent, &run).await;
}

enum WaitOutcome {
    Idle(Result<(), String>),
    ServerDown(String),
    Budget,
}

async fn wait_turn(
    directory: &Arc<TaskSessionDirectory>,
    run: &DelegateRun,
    managed: bool,
) -> WaitOutcome {
    let local = managed && super::routes::is_local(&run.model);
    let wait = async {
        if local {
            tokio::select! {
                outcome = wait_idle(directory, &run.session_handle, &run.model, Duration::from_secs(3 * 3600)) => {
                    WaitOutcome::Idle(outcome)
                }
                error = server_watchdog() => WaitOutcome::ServerDown(error),
            }
        } else {
            WaitOutcome::Idle(
                wait_idle(
                    directory,
                    &run.session_handle,
                    &run.model,
                    Duration::from_secs(3 * 3600),
                )
                .await,
            )
        }
    };
    match run.deadline_unix_ms {
        Some(deadline) => {
            let remaining_ms = deadline.saturating_sub(unix_ms()).max(0) as u64;
            match tokio::time::timeout(Duration::from_millis(remaining_ms), wait).await {
                Ok(outcome) => outcome,
                Err(_) => WaitOutcome::Budget,
            }
        }
        None => wait.await,
    }
}

async fn server_watchdog() -> String {
    let interval = watchdog_interval();
    let mut consecutive = 0;
    loop {
        tokio::time::sleep(interval).await;
        match super::route_health::local_server().await {
            Ok(()) => consecutive = 0,
            Err(error) => {
                consecutive += 1;
                if consecutive >= 2 {
                    return error;
                }
            }
        }
    }
}

fn watchdog_interval() -> Duration {
    #[cfg(test)]
    {
        Duration::from_millis(50)
    }
    #[cfg(not(test))]
    {
        Duration::from_secs(60)
    }
}

async fn classify_failure(run: &DelegateRun, error: &str) -> Option<super::routes::RouteFailure> {
    if super::routes::is_local(&run.model) && super::route_health::local_server().await.is_err() {
        return Some(super::routes::RouteFailure::ServerDown);
    }
    super::routes::classify(error)
}

async fn seeded_base(path: &std::path::Path) -> Option<(String, Vec<String>)> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        ajax_core::commands::child_worktree::seeded_base_commit(&path)
            .ok()
            .map(|seeded| (seeded.commit, seeded.skipped))
    })
    .await
    .unwrap_or_default()
}

pub(super) async fn finish(
    directory: &Arc<TaskSessionDirectory>,
    parent: &ParentTask,
    run: &DelegateRun,
) {
    directory.close_session(&run.session_handle).await;
    let shared = !super::super::delegate_run_store::is_worktree(run);
    if shared {
        super::isolation::save_ended(directory, &parent.worktree_path, &run.run_id).await;
    }
    start_next(directory, parent);
    let saved = if shared {
        None
    } else {
        super::isolation::save_ended(directory, &parent.worktree_path, &run.run_id).await
    };
    fan_in::notify_group_done(directory, &parent.handle, run.group_id.as_deref()).await;
    if let Some(child_path) = saved {
        super::isolation::teardown(&parent.handle, child_path);
    }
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
    for next_id in plan::plan_starts(&runs, plan::cap_for(&parent.worktree_path)) {
        let Some(mut next) = runs.iter().find(|run| run.run_id == next_id).cloned() else {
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
            next.state = DelegateRunState::Running;
            next.deadline_unix_ms = deadline_unix_ms;
            super::groups::mark_running(directory, next.group_id.as_deref());
            tokio::spawn(drive(Arc::clone(directory), parent.clone(), next));
        }
    }
}

pub(super) async fn stop_child(directory: &Arc<TaskSessionDirectory>, run: &DelegateRun) {
    let _ = directory.cancel(&run.session_handle, false).await;
}
pub(super) fn fail(directory: &TaskSessionDirectory, run: &DelegateRun, prompt: &str, error: &str) {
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

pub(super) fn still_running(directory: &TaskSessionDirectory, run_id: &str) -> bool {
    match directory.storage.registry_store().delegate_run(run_id) {
        Ok(Some(row)) => row.state == DelegateRunState::Running,
        Ok(None) => false,
        Err(_) => true,
    }
}

fn turn_outcome(
    events: &[SessionEventEnvelope],
    interrupted: bool,
    prompt: &str,
) -> (DelegateRunState, serde_json::Value) {
    let (text, last_error, last_note) = last_turn_text(events);
    let mut artifacts = serde_json::json!({ "prompt": prompt });
    let failed = interrupted || (text.is_empty() && last_error.is_some());
    if failed {
        let error = last_error
            .or(last_note)
            .unwrap_or_else(|| "the child's turn ended before it finished".to_string());
        artifacts["error"] = error.into();
    }
    if !failed || !text.is_empty() {
        artifacts["message"] = text.into();
    }
    let state = if failed {
        DelegateRunState::Failed
    } else {
        DelegateRunState::Completed
    };
    (state, artifacts)
}

fn last_turn_text(events: &[SessionEventEnvelope]) -> (String, Option<String>, Option<String>) {
    let mut messages: Vec<String> = Vec::new();
    let mut last_error = None;
    let mut last_note = None;
    for envelope in events.iter().rev() {
        match &envelope.payload {
            super::SessionServerEvent::Message { role, text, .. } if role == "user" => break,
            super::SessionServerEvent::Message { role, text, .. }
                if !text.is_empty() && (role == "assistant" || role == "agent") =>
            {
                messages.push(text.clone());
            }
            super::SessionServerEvent::Message { role, text, .. }
                if !text.is_empty() && role == "note" && last_note.is_none() =>
            {
                last_note = Some(text.clone());
            }
            super::SessionServerEvent::Error { message } if last_error.is_none() => {
                last_error = Some(message.clone());
            }
            _ => {}
        }
    }
    messages.reverse();
    (messages.join("\n\n"), last_error, last_note)
}

#[cfg(test)]
#[path = "execute_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "fallback_tests.rs"]
mod fallback_tests;

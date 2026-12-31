use super::{
    native::Native,
    routes,
    work_order::{self, Kind},
    ParentTask, SessionServerEvent, TaskSessionDirectory,
};
use ajax_core::{commands::child_worktree, registry::DelegateRun};
use std::sync::Arc;

pub(super) fn prompt_text(run: &DelegateRun) -> String {
    run.artifacts_json
        .parse::<serde_json::Value>()
        .ok()
        .and_then(|value| {
            value
                .get("prompt")
                .and_then(|prompt| prompt.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

pub(super) async fn review_diff(
    directory: &Arc<TaskSessionDirectory>,
    parent: &ParentTask,
    native: &Native,
) -> Result<String, String> {
    let parent_worktree = parent.worktree_path.clone();
    let Some(review_id) = native.review.clone() else {
        let diff = tokio::task::spawn_blocking(move || {
            let base = child_worktree::branch_base(&parent_worktree);
            child_worktree::shared_diff(&parent_worktree, &base, &[])
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| format!("delegate review diff task failed: {error}"))??;
        return finish_review_diff(diff);
    };
    let review_run = directory
        .storage
        .registry_store()
        .delegate_run(&review_id)
        .map_err(|error| error.to_string())?;
    let Some(review_run) = review_run else {
        return Err(format!("delegate run not found: {review_id}"));
    };
    if review_run.task_handle != parent.handle {
        return Err(format!("delegate run not found: {review_id}"));
    }
    let Some(base) = review_run.base_commit.clone() else {
        return Err(format!("the earlier result of {review_id} is gone"));
    };
    let parent_worktree = parent.worktree_path.clone();
    if !tokio::task::spawn_blocking({
        let parent_worktree = parent_worktree.clone();
        let review_id = review_id.clone();
        move || child_worktree::has_result(&parent_worktree, &review_id)
    })
    .await
    .map_err(|error| format!("delegate review result task failed: {error}"))?
    .map_err(|error| error.to_string())?
    {
        return Err(format!("the earlier result of {review_id} is gone"));
    }
    let diff = tokio::task::spawn_blocking(move || {
        child_worktree::diff_result(&parent_worktree, &base, &review_id)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("delegate review diff task failed: {error}"))??;
    finish_review_diff(diff)
}

fn finish_review_diff(diff: String) -> Result<String, String> {
    if diff.is_empty() {
        return Err("there is no change to review".to_string());
    }
    Ok(diff)
}

pub(super) fn build_prompt(
    directory: &Arc<TaskSessionDirectory>,
    run: &DelegateRun,
    native: &Native,
    prompt: &str,
    review_diff: Option<&str>,
) -> (String, String, bool) {
    let body = if let Some(kind) = native.kind() {
        let scope = serde_json::from_str::<Vec<String>>(&run.scope_json).unwrap_or_default();
        work_order::compose(&work_order::WorkOrder {
            kind,
            task: prompt,
            scope: &scope,
            local: routes::is_local(&run.model),
            not_seeded: &native.not_seeded,
            review_diff: if kind == Kind::Review {
                review_diff
            } else {
                None
            },
        })
    } else {
        prompt.to_string()
    };
    if native.attempts.is_empty() {
        (
            body,
            run.run_id.clone(),
            prompt_already_delivered(directory, &run.session_handle),
        )
    } else {
        let attempt = native.attempts.len() + 1;
        let reason = native
            .attempts
            .last()
            .map(|attempt| attempt.reason.clone())
            .unwrap_or_default();
        let text = format!("{}\n\n{body}", work_order::resume_note(attempt, &reason));
        (
            text,
            format!("{}-{attempt}", run.run_id),
            prompt_already_delivered_resumed(directory, &run.session_handle, &run.run_id, attempt),
        )
    }
}

fn prompt_already_delivered_resumed(
    directory: &TaskSessionDirectory,
    session_handle: &str,
    run_id: &str,
    attempt: usize,
) -> bool {
    let client_message_id = format!("{run_id}-{attempt}");
    match directory.prompt_pending_for_client_message_id(session_handle, &client_message_id) {
        None | Some(true) => return true,
        Some(false) => {}
    }
    let marker = work_order::attempt_marker(attempt);
    let page = directory.retained_transcript_page(session_handle, None, Some(400));
    page.events.iter().any(|envelope| {
        matches!(&envelope.payload, SessionServerEvent::Message { role, text, .. } if role == "user" && text.contains(&marker))
    })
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

#[cfg(test)]
#[path = "deliver_tests.rs"]
mod tests;

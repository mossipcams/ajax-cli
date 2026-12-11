use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ajax_core::models::AgentClient;

use super::TaskSessionDirectory;

pub(crate) struct HeadlessTarget {
    pub handle: String,
    pub worktree_path: PathBuf,
    pub model: String,
    pub agent: AgentClient,
}

async fn run_queued_prompts(
    directory: &Arc<TaskSessionDirectory>,
    target: &HeadlessTarget,
    max_wait: Duration,
) -> Result<(), String> {
    if let Err(error) = directory
        .acquire(
            &target.handle,
            &target.worktree_path,
            &target.model,
            target.agent,
        )
        .await
    {
        tracing::warn!(
            target: "ajax_web",
            handle = %target.handle,
            %error,
            "headless dispatch: could not acquire session"
        );
        return Err(error);
    }

    let outcome = wait_idle(directory, &target.handle, &target.model, max_wait).await;

    directory.release(&target.handle).await;
    outcome
}

pub(super) async fn wait_idle(
    directory: &Arc<TaskSessionDirectory>,
    handle: &str,
    model: &str,
    max_wait: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + max_wait;
    let mut idle_polls = 0usize;
    loop {
        let done = directory.unfinished_prompt_count(handle) == 0
            && directory
                .attach_snapshot(handle, model.to_string(), None)
                .await
                .snapshot
                .turn_state
                != "busy";
        idle_polls = if done { idle_polls + 1 } else { 0 };
        if idle_polls >= 2 {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("headless dispatch timed out for {handle}"));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub(crate) async fn run_all(
    directory: &Arc<TaskSessionDirectory>,
    targets: Vec<HeadlessTarget>,
    max_wait: Duration,
) -> Vec<(String, Result<(), String>)> {
    let mut results = Vec::with_capacity(targets.len());
    for target in &targets {
        let result = run_queued_prompts(directory, target, max_wait).await;
        if let Err(error) = &result {
            tracing::warn!(
                target: "ajax_web",
                handle = %target.handle,
                %error,
                "headless dispatch failed"
            );
        }
        results.push((target.handle.clone(), result));
    }
    results
}

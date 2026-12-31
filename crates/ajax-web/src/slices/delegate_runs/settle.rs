use super::{
    attempts, isolation, native::Native, report, routes, store_error, unix_ms, ParentTask,
    TaskSessionDirectory,
};
use ajax_core::{
    commands::child_worktree,
    registry::{DelegateAccess, DelegateRun, DelegateRunState},
};
use std::{
    path::Path,
    process::{Command, Output},
    sync::Arc,
};

pub(super) async fn handle_failure(
    directory: &Arc<TaskSessionDirectory>,
    parent: &ParentTask,
    run: &DelegateRun,
    native: &Native,
    failure: routes::RouteFailure,
    detail: &str,
    prompted: bool,
) {
    if !super::execute::still_running(directory, &run.run_id) {
        super::execute::finish(directory, parent, run).await;
        return;
    }
    let tree_changed = if prompted {
        tree_changed(parent, run, native).await
    } else {
        false
    };
    let prompt = super::deliver::prompt_text(run);
    match attempts::next(run, native, failure, detail, tree_changed) {
        attempts::Next::Requeue {
            route,
            native: next_native,
        } => {
            tracing::info!(
                target: "ajax_web::delegate",
                run_id = %run.run_id,
                route = %routes::route_id(&run.harness, &run.model),
                kind = native.kind().map(|kind| kind.as_str()).unwrap_or(""),
                attempts = next_native.attempts.len(),
                state = "queued",
                problems = 0,
                "delegate run rerouted"
            );
            directory.close_session(&run.session_handle).await;
            let routing = next_native.store(&run.routing_json);
            let requeued = directory
                .storage
                .registry_store()
                .requeue_delegate_run(&run.run_id, route.harness, route.model, &routing, unix_ms())
                .map_err(store_error)
                .unwrap_or(false);
            if requeued {
                super::execute::start_next(directory, parent);
            } else {
                super::execute::finish(directory, parent, run).await;
            }
        }
        attempts::Next::Fail(message) => {
            tracing::info!(
                target: "ajax_web::delegate",
                run_id = %run.run_id,
                route = %routes::route_id(&run.harness, &run.model),
                kind = native.kind().map(|kind| kind.as_str()).unwrap_or(""),
                attempts = native.attempts.len(),
                state = "failed",
                problems = 0,
                "delegate run settled"
            );
            super::execute::fail(directory, run, &prompt, &message);
            super::execute::finish(directory, parent, run).await;
        }
    }
}

async fn tree_changed(parent: &ParentTask, run: &DelegateRun, native: &Native) -> bool {
    if run.access != DelegateAccess::Write || run.isolation != isolation::SHARED {
        return false;
    }
    let Some(base) = run.base_commit.clone() else {
        return true;
    };
    let parent_worktree = parent.worktree_path.clone();
    let skipped = native.not_seeded.clone();
    let result = tokio::task::spawn_blocking(move || {
        child_worktree::shared_changed_files(&parent_worktree, &base, &skipped)
    })
    .await;
    match result {
        Ok(Ok(files)) => !files.is_empty(),
        _ => true,
    }
}

pub(super) async fn capture_git_state(path: &Path) -> report::GitState {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let branch = git_output(&path, &["symbolic-ref", "--short", "-q", "HEAD"])
            .filter(|value| !value.is_empty());
        let stash = git_output(&path, &["stash", "list", "--format=%H"]).unwrap_or_default();
        let head = git_output(&path, &["rev-parse", "HEAD"]).filter(|value| !value.is_empty());
        report::GitState {
            branch,
            stash,
            head,
        }
    })
    .await
    .unwrap_or_default()
}

async fn history_kept(path: &Path, before: &report::GitState, after: &report::GitState) -> bool {
    let (Some(before_head), Some(after_head)) = (before.head.clone(), after.head.clone()) else {
        return true;
    };
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut command = Command::new("git");
        ajax_core::adapters::clear_ambient_git_env(&mut command);
        let status = command
            .args(["merge-base", "--is-ancestor", &before_head, &after_head])
            .current_dir(&path)
            .output()
            .map(|output: Output| output.status.success())
            .unwrap_or(false);
        status
    })
    .await
    .unwrap_or(false)
}

fn git_output(path: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    ajax_core::adapters::clear_ambient_git_env(&mut command);
    let output = command.args(args).current_dir(path).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn enrich_artifacts(
    parent: &ParentTask,
    run: &DelegateRun,
    native: &Native,
    child_worktree_path: &Path,
    before: report::GitState,
    after: report::GitState,
    mut artifacts: serde_json::Value,
    state: DelegateRunState,
) -> serde_json::Value {
    let Some(kind) = native.kind() else {
        return artifacts;
    };
    let shared_writer = run.access == DelegateAccess::Write && run.isolation == isolation::SHARED;
    let files = changed_files(run, child_worktree_path, parent, native).await;
    let mut after = after;
    let kept = if shared_writer {
        history_kept(&parent.worktree_path, &before, &after).await
    } else {
        after.branch = before.branch.clone();
        true
    };
    let scope = parse_scope(&run.scope_json);
    let text = artifacts
        .get("message")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    let parsed = report::parse(&text);
    let problems = report::problems(&report::Outcome {
        kind,
        report: parsed.as_ref(),
        files: &files,
        scope: &scope,
        before: &before,
        after: &after,
        history_kept: kept,
    });
    artifacts["files"] = serde_json::json!(files);
    if let Some(report_value) = parsed
        .as_ref()
        .and_then(|report| serde_json::to_value(report).ok())
    {
        artifacts["report"] = report_value;
    }
    if !problems.is_empty() {
        artifacts["problems"] = serde_json::json!(problems);
    }
    if !native.not_seeded.is_empty() {
        artifacts["not_seeded"] = serde_json::json!(native.not_seeded);
    }
    tracing::info!(
        target: "ajax_web::delegate",
        run_id = %run.run_id,
        route = %routes::route_id(&run.harness, &run.model),
        kind = kind.as_str(),
        attempts = native.attempts.len(),
        state = ?state,
        problems = problems.len(),
        "delegate run settled"
    );
    artifacts
}

async fn changed_files(
    run: &DelegateRun,
    child_worktree_path: &Path,
    parent: &ParentTask,
    native: &Native,
) -> Vec<String> {
    let Some(base) = run.base_commit.clone() else {
        return Vec::new();
    };
    let result = if run.isolation == isolation::WORKTREE {
        let child = child_worktree_path.to_path_buf();
        tokio::task::spawn_blocking(move || child_worktree::changed_files(&child, &base)).await
    } else if run.isolation == isolation::SHARED {
        let parent_worktree = parent.worktree_path.clone();
        let skipped = native.not_seeded.clone();
        tokio::task::spawn_blocking(move || {
            child_worktree::shared_changed_files(&parent_worktree, &base, &skipped)
        })
        .await
    } else {
        return Vec::new();
    };
    result.ok().and_then(Result::ok).unwrap_or_default()
}

fn parse_scope(scope_json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(scope_json).unwrap_or_default()
}

#[cfg(test)]
#[path = "settle_tests.rs"]
mod tests;

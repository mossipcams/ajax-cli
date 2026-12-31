use super::{
    apply_work, deliver, isolation, native::Native, plan, report, route_health, routes, spawn,
    status, store_error, unix_ms, ParentTask, SpawnRequest, TaskSessionDirectory,
};
use crate::slices::web_session::model_change;
use ajax_core::{
    commands::child_worktree::{self},
    models::AgentClient,
    registry::{DelegateRun, DelegateRunState},
};
use std::sync::Arc;

pub(crate) async fn retry(
    directory: &Arc<TaskSessionDirectory>,
    parent: &ParentTask,
    run_id: &str,
    findings: &str,
    model: Option<&str>,
) -> Result<DelegateRun, String> {
    let queue = apply_work::queue_for(&parent.handle);
    let _guard = queue.lock().await;
    let run = load_run(directory, parent, run_id)?;
    validate_retry(&run, findings)?;
    if run.isolation == isolation::WORKTREE
        && run.base_commit.is_some()
        && !ensure_saved_result(directory, &parent.worktree_path, run_id).await?
    {
        return Err(format!("delegate run {run_id} has no saved result"));
    }
    let request = retry_request(&run, findings, model)?;
    let spawned = spawn(directory, parent, request).await?;
    let closed = directory
        .storage
        .registry_store()
        .close_delegate_run_result(run_id, "superseded", unix_ms())
        .map_err(store_error)?;
    if !closed {
        return Err(format!(
            "delegate run {run_id} could not record its superseded outcome"
        ));
    }
    Ok(spawned)
}

pub(crate) async fn discard(
    directory: &Arc<TaskSessionDirectory>,
    parent: &ParentTask,
    run_id: &str,
) -> Result<DelegateRun, String> {
    let queue = apply_work::queue_for(&parent.handle);
    let _guard = queue.lock().await;
    let run = load_run(directory, parent, run_id)?;
    validate_discard(&run)?;
    if run.isolation == isolation::WORKTREE {
        if run.base_commit.is_some() {
            let _ = ensure_saved_result(directory, &parent.worktree_path, run_id).await?;
        }
        let parent_worktree = parent.worktree_path.clone();
        let run_id_owned = run_id.to_string();
        tokio::task::spawn_blocking(move || {
            if child_worktree::has_result(&parent_worktree, &run_id_owned)
                .map_err(|error| error.to_string())?
            {
                child_worktree::delete_result(&parent_worktree, &run_id_owned)
                    .map_err(|error| error.to_string())?;
            }
            Ok::<(), String>(())
        })
        .await
        .map_err(|error| format!("delegate run {run_id} discard task failed: {error}"))??;
    } else if run.base_commit.is_some() {
        if !ensure_saved_result(directory, &parent.worktree_path, run_id).await? {
            return Err(format!("delegate run {run_id} has no saved result"));
        }
        let scope: Vec<String> = serde_json::from_str(&run.scope_json).unwrap_or_default();
        let parent_worktree = parent.worktree_path.clone();
        let base = run.base_commit.clone().unwrap_or_default();
        let run_id_owned = run_id.to_string();
        tokio::task::spawn_blocking(move || {
            discard_shared(&parent_worktree, &base, &run_id_owned, &scope)
        })
        .await
        .map_err(|error| format!("delegate run {run_id} discard task failed: {error}"))??;
    } else {
        return Err(format!("delegate run {run_id} has no recorded base"));
    }
    let recorded = directory
        .storage
        .registry_store()
        .close_delegate_run_result(run_id, "discarded", unix_ms())
        .map_err(store_error)?;
    if !recorded {
        return Err(format!(
            "delegate run {run_id} could not record its discarded outcome"
        ));
    }
    load_run(directory, parent, run_id)
}

pub(crate) async fn routes(
    directory: &TaskSessionDirectory,
    parent: &ParentTask,
) -> serde_json::Value {
    let runs = directory
        .storage
        .registry_store()
        .delegate_runs_for_task(&parent.handle)
        .unwrap_or_default();
    let mut local_running = 0usize;
    let mut local_queued = 0usize;
    for run in &runs {
        let local = routes::is_local(&run.model);
        match run.state {
            DelegateRunState::Running if local => local_running += 1,
            DelegateRunState::Queued if local => local_queued += 1,
            _ => {}
        }
    }
    let mut route_rows = Vec::new();
    for route in routes::ROUTES {
        let automatic = routes::AUTO.contains(&route.key);
        let route_id = routes::route_id(route.harness, route.model);
        let (available, detail) = if route.key == "local" {
            match route_health::local_server().await {
                Ok(()) => (true, String::new()),
                Err(error) => (false, error),
            }
        } else if let Some(reason) = route_health::down_reason(&route_id) {
            (false, reason)
        } else {
            (true, String::new())
        };
        route_rows.push(serde_json::json!({
            "name": route.key,
            "harness": route.harness,
            "model": route.model,
            "automatic": automatic,
            "available": available,
            "detail": detail,
        }));
    }
    serde_json::json!({
        "routes": route_rows,
        "local": {
            "running": local_running,
            "queued": local_queued,
            "limit": plan::LOCAL_CAP,
        },
    })
}

async fn ensure_saved_result(
    directory: &Arc<TaskSessionDirectory>,
    parent_worktree: &std::path::Path,
    run_id: &str,
) -> Result<bool, String> {
    let parent_worktree = parent_worktree.to_path_buf();
    let run_id_owned = run_id.to_string();
    let saved = tokio::task::spawn_blocking({
        let parent_worktree = parent_worktree.clone();
        let run_id_owned = run_id_owned.clone();
        move || child_worktree::has_result(&parent_worktree, &run_id_owned)
    })
    .await
    .map_err(|error| format!("delegate run {run_id} result check failed: {error}"))?
    .map_err(|error| error.to_string())?;
    if saved {
        return Ok(true);
    }
    isolation::save_ended(directory, parent_worktree.as_path(), run_id).await;
    tokio::task::spawn_blocking(move || child_worktree::has_result(&parent_worktree, &run_id_owned))
        .await
        .map_err(|error| format!("delegate run {run_id} result check failed: {error}"))?
        .map_err(|error| error.to_string())
}

fn load_run(
    directory: &TaskSessionDirectory,
    parent: &ParentTask,
    run_id: &str,
) -> Result<DelegateRun, String> {
    status(directory, &parent.handle, run_id)?
        .ok_or_else(|| format!("delegate run not found: {run_id}"))
}

fn validate_retry(run: &DelegateRun, findings: &str) -> Result<(), String> {
    if !run.state.is_terminal() {
        return Err(format!(
            "delegate run {} is still {}",
            run.run_id,
            run.state.as_str()
        ));
    }
    if findings.trim().is_empty() {
        return Err("retry needs findings".to_string());
    }
    if run.parent_run_id.is_some() {
        return Err(format!(
            "delegate run {} was already a retry; two rounds failed, so stop and report",
            run.run_id
        ));
    }
    if let Some(state) = closed_apply_state(run) {
        return Err(format!("delegate run {} was already {state}", run.run_id));
    }
    Ok(())
}

fn validate_discard(run: &DelegateRun) -> Result<(), String> {
    if !run.state.is_terminal() {
        return Err(format!(
            "delegate run {} is still {}",
            run.run_id,
            run.state.as_str()
        ));
    }
    if let Some(state) = closed_apply_state(run) {
        return Err(format!("delegate run {} was already {state}", run.run_id));
    }
    Ok(())
}

fn closed_apply_state(run: &DelegateRun) -> Option<&'static str> {
    match run.apply_state.as_deref() {
        Some("applied") => Some("applied"),
        Some("superseded") => Some("superseded"),
        Some("discarded") => Some("discarded"),
        _ => None,
    }
}

fn discard_shared(
    parent_worktree: &std::path::Path,
    base: &str,
    run_id: &str,
    scope: &[String],
) -> Result<(), String> {
    if !child_worktree::has_result(parent_worktree, run_id).map_err(|error| error.to_string())? {
        return Err(format!("delegate run {run_id} has no saved result"));
    }
    let patch = child_worktree::diff_result(parent_worktree, base, run_id)
        .map_err(|error| error.to_string())?;
    let files = child_worktree::result_files(parent_worktree, base, run_id)
        .map_err(|error| error.to_string())?;
    let outside = report::out_of_scope(&files, scope);
    if !outside.is_empty() {
        return Err(format!(
            "other files changed during the run: {}; nothing was restored",
            outside.join(", ")
        ));
    }
    if !child_worktree::revert(parent_worktree, &patch).map_err(|error| error.to_string())? {
        return Err("files changed since the run ended; nothing was restored".to_string());
    }
    child_worktree::delete_result(parent_worktree, run_id).map_err(|error| error.to_string())?;
    Ok(())
}

fn retry_request(
    run: &DelegateRun,
    findings: &str,
    model: Option<&str>,
) -> Result<SpawnRequest, String> {
    let original = Native::from_routing(&run.routing_json);
    let harness_client = model_change::agent_client_from_name(&run.harness);
    if harness_client == AgentClient::Other {
        return Err("unsupported delegate harness".to_string());
    }
    let (harness, model_name, auto, reason) = retry_route(run, &original, harness_client, model)?;
    let prompt = format!(
        "{}\n\nThe previous round was rejected. Fix every finding:\n{}",
        deliver::prompt_text(run),
        findings
    );
    let scope: Vec<String> = serde_json::from_str(&run.scope_json).unwrap_or_default();
    let mut routing = routing_without_ajax(&run.routing_json);
    let native = Native {
        kind: original.kind.clone(),
        auto,
        reason,
        attempts: Vec::new(),
        review: original.review.clone(),
        retry_of: Some(run.run_id.clone()),
        not_seeded: Vec::new(),
    };
    routing = serde_json::from_str(&native.store(&routing.to_string())).unwrap_or(routing);
    Ok(SpawnRequest {
        harness,
        model: model_name,
        prompt,
        scope,
        routing,
        report_path: run.report_path.clone(),
        access: run.access,
        isolation: if run.isolation == isolation::WORKTREE {
            isolation::WORKTREE
        } else {
            isolation::SHARED
        },
        budget_seconds: run.budget_seconds.map(u64::from),
        group_id: run.group_id.clone(),
    })
}

fn retry_route(
    run: &DelegateRun,
    original: &Native,
    default_harness: AgentClient,
    model: Option<&str>,
) -> Result<(AgentClient, String, bool, String), String> {
    if let Some(name) = model {
        if let Some(route) = routes::named(name) {
            return Ok((
                routes::client(route),
                route.model.to_string(),
                false,
                "named by the caller".to_string(),
            ));
        }
        return Ok((
            default_harness,
            name.to_string(),
            false,
            "named by the caller".to_string(),
        ));
    }
    if !original.auto {
        return Ok((
            default_harness,
            run.model.clone(),
            false,
            original.reason.clone(),
        ));
    }
    let route = routes::escalate(&run.model);
    Ok((
        routes::client(route),
        route.model.to_string(),
        true,
        format!("retry moves to {}", route.key),
    ))
}

fn routing_without_ajax(routing_json: &str) -> serde_json::Value {
    let mut routing = serde_json::from_str::<serde_json::Value>(routing_json)
        .unwrap_or_else(|_| serde_json::json!({}));
    if let Some(object) = routing.as_object_mut() {
        object.remove("ajax");
    }
    routing
}

#[cfg(test)]
#[path = "followup_tests.rs"]
mod tests;

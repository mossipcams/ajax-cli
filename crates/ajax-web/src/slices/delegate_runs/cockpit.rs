use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use ajax_core::registry::{DelegateRun, DelegateRunState};

use super::super::SessionStorage;

const FINISH_WINDOW_MS: i64 = 10 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct CockpitDelegate {
    pub run_id: String,
    pub session_handle: String,
    pub label: String,
    pub group_id: Option<String>,
    pub state: &'static str,
    pub updated_unix_ms: i64,
}

fn cockpit_now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn cockpit_delegates_from_runs(runs: &[DelegateRun], now_unix_ms: i64) -> Vec<CockpitDelegate> {
    let visible = runs
        .iter()
        .filter(|run| run_visible(run, now_unix_ms))
        .collect::<Vec<_>>();
    let mut selected: Vec<&DelegateRun> = Vec::new();
    for run in visible {
        if let (Some(group_id), Some(node_key)) = (run.group_id.as_deref(), run.node_key.as_deref())
        {
            if let Some(existing) = selected.iter_mut().find(|kept| {
                kept.group_id.as_deref() == Some(group_id)
                    && kept.node_key.as_deref() == Some(node_key)
            }) {
                if attempt_order(run) > attempt_order(existing) {
                    *existing = run;
                }
                continue;
            }
        }
        selected.push(run);
    }
    let mut entries = selected
        .into_iter()
        .map(cockpit_delegate)
        .collect::<Vec<_>>();
    entries.sort_by(compare_delegates);
    entries
}

fn run_visible(run: &DelegateRun, now_unix_ms: i64) -> bool {
    matches!(
        run.state,
        DelegateRunState::Queued | DelegateRunState::Running
    ) || now_unix_ms.saturating_sub(run.updated_unix_ms) <= FINISH_WINDOW_MS
}

fn attempt_order(run: &DelegateRun) -> (i64, &str) {
    (run.updated_unix_ms, run.run_id.as_str())
}

fn cockpit_delegate(run: &DelegateRun) -> CockpitDelegate {
    CockpitDelegate {
        run_id: run.run_id.clone(),
        session_handle: run.session_handle.clone(),
        label: delegate_label(run),
        group_id: run.group_id.clone(),
        state: run.state.as_str(),
        updated_unix_ms: run.updated_unix_ms,
    }
}

fn delegate_label(run: &DelegateRun) -> String {
    if let Some(node_key) = run
        .node_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        return node_key.to_string();
    }
    let prompt = serde_json::from_str::<serde_json::Value>(&run.artifacts_json)
        .ok()
        .and_then(|value| {
            value
                .get("prompt")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        });
    let Some(prompt) = prompt else {
        return String::new();
    };
    prompt
        .lines()
        .find_map(|line| {
            let trimmed = line.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .unwrap_or_default()
}

fn compare_delegates(left: &CockpitDelegate, right: &CockpitDelegate) -> std::cmp::Ordering {
    sort_rank(left.state)
        .cmp(&sort_rank(right.state))
        .then_with(|| right.updated_unix_ms.cmp(&left.updated_unix_ms))
        .then_with(|| left.run_id.cmp(&right.run_id))
}

fn sort_rank(state: &str) -> u8 {
    match state {
        "running" => 0,
        "queued" => 1,
        _ => 2,
    }
}

fn cockpit_runs_by_task(
    storage: &SessionStorage,
    now_unix_ms: i64,
) -> HashMap<String, Vec<DelegateRun>> {
    let cutoff = now_unix_ms.saturating_sub(FINISH_WINDOW_MS);
    let runs = match storage.registry_store().delegate_runs_for_cockpit(cutoff) {
        Ok(runs) => runs,
        Err(_) => return HashMap::new(),
    };
    let mut by_task = HashMap::new();
    for run in runs {
        by_task
            .entry(run.task_handle.clone())
            .or_insert_with(Vec::new)
            .push(run);
    }
    by_task
}

pub(crate) fn attach_delegates_to_cockpit(
    storage: &SessionStorage,
    cockpit: &mut serde_json::Value,
) {
    let now_unix_ms = cockpit_now_unix_ms();
    let by_task = cockpit_runs_by_task(storage, now_unix_ms);
    let Some(cards) = cockpit
        .get_mut("cards")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for card in cards {
        let Some(handle) = card
            .get("qualified_handle")
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        let delegates = by_task
            .get(handle)
            .map(|runs| cockpit_delegates_from_runs(runs, now_unix_ms))
            .unwrap_or_default();
        let encoded = serde_json::to_value(delegates).unwrap_or_else(|_| serde_json::json!([]));
        if let Some(map) = card.as_object_mut() {
            map.insert("delegates".to_string(), encoded);
        }
    }
}

#[cfg(test)]
#[path = "cockpit_tests.rs"]
mod tests;

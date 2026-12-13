use super::isolation::WORKTREE as ISOLATION_WORKTREE;
use ajax_core::registry::{DelegateAccess, DelegateRun, DelegateRunState};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const PER_PARENT_CAP: usize = 3;

struct Lanes {
    running: usize,
    write_running: bool,
    occupied_resources: BTreeSet<String>,
    queued: Vec<Queued>,
    isolated_writes: Vec<Vec<String>>,
}

struct Queued {
    created_unix_ms: i64,
    run_id: String,
    access: DelegateAccess,
    resources: Vec<String>,
    isolated: bool,
    scope: Vec<String>,
}

impl Lanes {
    fn new() -> Self {
        Self {
            running: 0,
            write_running: false,
            occupied_resources: BTreeSet::new(),
            queued: Vec::new(),
            isolated_writes: Vec::new(),
        }
    }
}

impl Queued {
    fn new(run: &DelegateRun) -> Self {
        Self {
            created_unix_ms: run.created_unix_ms,
            run_id: run.run_id.clone(),
            access: run.access,
            resources: run.resources.clone(),
            isolated: run.isolation == ISOLATION_WORKTREE,
            scope: run_scope(run),
        }
    }
}

fn run_scope(run: &DelegateRun) -> Vec<String> {
    serde_json::from_str(&run.scope_json).unwrap_or_default()
}

fn scopes_overlap(left: &[String], right: &[String]) -> bool {
    if left.is_empty() || right.is_empty() {
        return true;
    }
    left.iter().any(|a| {
        right
            .iter()
            .any(|b| a.starts_with(b.as_str()) || b.starts_with(a.as_str()))
    })
}

pub(crate) fn plan_starts(runs: &[DelegateRun]) -> Vec<String> {
    let completed: BTreeSet<(&str, Option<&str>, &str)> = runs
        .iter()
        .filter(|run| run.state == DelegateRunState::Completed)
        .filter_map(|run| {
            let node_key = run.node_key.as_deref()?;
            Some((run.task_handle.as_str(), run.group_id.as_deref(), node_key))
        })
        .collect();
    let mut by_task: BTreeMap<&str, Lanes> = BTreeMap::new();
    for run in runs {
        match run.state {
            DelegateRunState::Running => {
                let lanes = by_task
                    .entry(run.task_handle.as_str())
                    .or_insert_with(Lanes::new);
                lanes.running += 1;
                if run.access == DelegateAccess::Write {
                    if run.isolation == ISOLATION_WORKTREE {
                        lanes.isolated_writes.push(run_scope(run));
                    } else {
                        lanes.write_running = true;
                    }
                }
                for tag in &run.resources {
                    lanes.occupied_resources.insert(tag.clone());
                }
            }
            DelegateRunState::Queued => {
                if !dependencies_met(run, &completed) {
                    continue;
                }
                by_task
                    .entry(run.task_handle.as_str())
                    .or_insert_with(Lanes::new)
                    .queued
                    .push(Queued::new(run));
            }
            DelegateRunState::Completed
            | DelegateRunState::Failed
            | DelegateRunState::Cancelled => {}
        }
    }
    let mut starts = Vec::new();
    for (_, mut lanes) in by_task {
        lanes.queued.sort_by(|a, b| {
            a.created_unix_ms
                .cmp(&b.created_unix_ms)
                .then_with(|| a.run_id.cmp(&b.run_id))
        });
        for queued in lanes.queued {
            if lanes.running >= PER_PARENT_CAP {
                break;
            }
            if queued
                .resources
                .iter()
                .any(|tag| lanes.occupied_resources.contains(tag))
            {
                continue;
            }
            if queued.access == DelegateAccess::Write {
                if queued.isolated {
                    if lanes
                        .isolated_writes
                        .iter()
                        .any(|scope| scopes_overlap(scope, &queued.scope))
                    {
                        continue;
                    }
                    lanes.isolated_writes.push(queued.scope.clone());
                } else {
                    if lanes.write_running {
                        continue;
                    }
                    lanes.write_running = true;
                }
            }
            for tag in &queued.resources {
                lanes.occupied_resources.insert(tag.clone());
            }
            lanes.running += 1;
            starts.push(queued.run_id);
        }
    }
    starts
}

fn dependencies_met(run: &DelegateRun, completed: &BTreeSet<(&str, Option<&str>, &str)>) -> bool {
    run.depends_on.iter().all(|node_key| {
        completed.contains(&(
            run.task_handle.as_str(),
            run.group_id.as_deref(),
            node_key.as_str(),
        ))
    })
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn plan_cancels(
    runs: &[DelegateRun],
    failed_nodes: &[(String, String, String)],
) -> Vec<String> {
    let failed: BTreeSet<(&str, &str, &str)> = failed_nodes
        .iter()
        .map(|(task_handle, group_id, node_key)| {
            (task_handle.as_str(), group_id.as_str(), node_key.as_str())
        })
        .collect();
    let mut graph: BTreeMap<(&str, &str), BTreeMap<&str, Vec<&str>>> = BTreeMap::new();
    for run in runs {
        let (Some(group_id), Some(node_key)) = (run.group_id.as_deref(), run.node_key.as_deref())
        else {
            continue;
        };
        graph
            .entry((run.task_handle.as_str(), group_id))
            .or_default()
            .entry(node_key)
            .or_default()
            .extend(run.depends_on.iter().map(String::as_str));
    }

    let mut cancels = Vec::new();
    for run in runs {
        if run.state != DelegateRunState::Queued {
            continue;
        }
        let (Some(group_id), Some(node_key)) = (run.group_id.as_deref(), run.node_key.as_deref())
        else {
            continue;
        };
        let task_handle = run.task_handle.as_str();
        let Some(nodes) = graph.get(&(task_handle, group_id)) else {
            continue;
        };
        let mut visited: BTreeSet<&str> = BTreeSet::new();
        let mut pending: Vec<&str> = nodes.get(node_key).cloned().unwrap_or_default();
        let mut hit_failure = false;
        while let Some(dependency) = pending.pop() {
            if !visited.insert(dependency) {
                continue;
            }
            if failed.contains(&(task_handle, group_id, dependency)) {
                hit_failure = true;
                break;
            }
            if let Some(upstream) = nodes.get(dependency) {
                pending.extend(upstream.iter().copied());
            }
        }
        if hit_failure {
            cancels.push(run.run_id.clone());
        }
    }
    cancels
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "plan_group_tests.rs"]
mod group_tests;

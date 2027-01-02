use crate::slices::web_session::delegate_run_store::has_own_worktree;
use ajax_core::registry::{DelegateAccess, DelegateRun, DelegateRunState};
use std::{collections::BTreeMap, path::Path};

const SANDBOX_SUBAGENT_CAP: usize = 3;
pub(crate) const DEFAULT_SUBAGENT_CAP: usize = 5;

pub(crate) fn cap_for(worktree: &Path) -> usize {
    if crate::adapters::sbx_program::sbx_task_for(worktree).is_some() {
        SANDBOX_SUBAGENT_CAP
    } else {
        DEFAULT_SUBAGENT_CAP
    }
}

pub(super) const LOCAL_CAP: usize = 3;

struct Lanes {
    running: usize,
    local_running: usize,
    write_running: bool,
    queued: Vec<Queued>,
    isolated_writes: Vec<Vec<String>>,
}

struct Queued {
    created_unix_ms: i64,
    run_id: String,
    access: DelegateAccess,
    isolated: bool,
    scope: Vec<String>,
    local: bool,
}

impl Lanes {
    fn new() -> Self {
        Self {
            running: 0,
            local_running: 0,
            write_running: false,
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
            isolated: has_own_worktree(&run.isolation),
            scope: run_scope(run),
            local: run.model.starts_with("local/"),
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

pub(crate) fn plan_starts(runs: &[DelegateRun], per_parent_cap: usize) -> Vec<String> {
    let mut by_task: BTreeMap<&str, Lanes> = BTreeMap::new();
    for run in runs {
        match run.state {
            DelegateRunState::Running => {
                let lanes = by_task
                    .entry(run.task_handle.as_str())
                    .or_insert_with(Lanes::new);
                lanes.running += 1;
                if run.model.starts_with("local/") {
                    lanes.local_running += 1;
                }
                if run.access == DelegateAccess::Write {
                    if has_own_worktree(&run.isolation) {
                        lanes.isolated_writes.push(run_scope(run));
                    } else {
                        lanes.write_running = true;
                    }
                }
            }
            DelegateRunState::Queued => {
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
            if lanes.running >= per_parent_cap {
                break;
            }
            if queued.local && lanes.local_running >= LOCAL_CAP {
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
                } else if lanes.write_running {
                    continue;
                } else {
                    lanes.write_running = true;
                }
            }
            if queued.local {
                lanes.local_running += 1;
            }
            lanes.running += 1;
            starts.push(queued.run_id);
        }
    }
    starts
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;

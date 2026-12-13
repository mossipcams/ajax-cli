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
mod tests {
    use super::super::fixtures::delegate_run;
    use super::{plan_cancels, plan_starts};
    use ajax_core::registry::{DelegateAccess, DelegateRun, DelegateRunState};

    fn run(
        task_handle: &str,
        run_id: &str,
        state: DelegateRunState,
        created_unix_ms: i64,
    ) -> DelegateRun {
        DelegateRun {
            created_unix_ms,
            updated_unix_ms: created_unix_ms,
            ..delegate_run(task_handle, run_id, state)
        }
    }
    fn run_with_access(
        task_handle: &str,
        run_id: &str,
        state: DelegateRunState,
        created_unix_ms: i64,
        access: DelegateAccess,
    ) -> DelegateRun {
        let mut run = run(task_handle, run_id, state, created_unix_ms);
        run.access = access;
        run
    }

    fn node_run(
        task_handle: &str,
        run_id: &str,
        group_id: &str,
        node_key: &str,
        depends_on: &[&str],
        state: DelegateRunState,
        created_unix_ms: i64,
    ) -> DelegateRun {
        let mut run = run_with_access(
            task_handle,
            run_id,
            state,
            created_unix_ms,
            DelegateAccess::ReadOnly,
        );
        run.group_id = Some(group_id.to_string());
        run.node_key = Some(node_key.to_string());
        run.depends_on = depends_on.iter().map(|key| key.to_string()).collect();
        run
    }

    fn run_with_resources(
        task_handle: &str,
        run_id: &str,
        state: DelegateRunState,
        created_unix_ms: i64,
        access: DelegateAccess,
        resources: Vec<String>,
    ) -> DelegateRun {
        let mut run = run_with_access(task_handle, run_id, state, created_unix_ms, access);
        run.resources = resources;
        run
    }

    #[test]
    fn empty_input_starts_nothing() {
        assert!(plan_starts(&[]).is_empty());
    }

    #[test]
    fn one_queued_run_is_started() {
        let runs = vec![run("web/swarm", "r1", DelegateRunState::Queued, 100)];
        assert_eq!(plan_starts(&runs), vec!["r1".to_string()]);
    }

    #[test]
    fn queued_run_behind_running_is_not_started() {
        let runs = vec![
            run("web/swarm", "r1", DelegateRunState::Running, 100),
            run("web/swarm", "r2", DelegateRunState::Queued, 200),
        ];
        assert!(plan_starts(&runs).is_empty());
    }

    #[test]
    fn two_tasks_each_start_their_queued_run() {
        let runs = vec![
            run("web/swarm", "r1", DelegateRunState::Queued, 100),
            run("web/other", "r2", DelegateRunState::Queued, 200),
        ];
        let mut starts = plan_starts(&runs);
        starts.sort();
        assert_eq!(starts, vec!["r1".to_string(), "r2".to_string()]);
    }

    #[test]
    fn fifo_picks_the_oldest_queued() {
        let runs = vec![
            run("web/swarm", "r-b", DelegateRunState::Queued, 200),
            run("web/swarm", "r-a", DelegateRunState::Queued, 100),
        ];
        assert_eq!(plan_starts(&runs), vec!["r-a".to_string()]);
    }

    #[test]
    fn tie_on_created_breaks_by_run_id() {
        let runs = vec![
            run("web/swarm", "r2", DelegateRunState::Queued, 100),
            run("web/swarm", "r1", DelegateRunState::Queued, 100),
        ];
        assert_eq!(plan_starts(&runs), vec!["r1".to_string()]);
    }

    #[test]
    fn terminal_rows_are_ignored() {
        let runs = vec![
            run("web/swarm", "done", DelegateRunState::Completed, 100),
            run("web/swarm", "failed", DelegateRunState::Failed, 200),
            run("web/swarm", "cancelled", DelegateRunState::Cancelled, 300),
            run("web/swarm", "r1", DelegateRunState::Queued, 400),
        ];
        assert_eq!(plan_starts(&runs), vec!["r1".to_string()]);
    }
    #[test]
    fn three_queued_read_only_runs_all_start() {
        let runs = vec![
            run_with_access(
                "web/swarm",
                "r1",
                DelegateRunState::Queued,
                100,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r2",
                DelegateRunState::Queued,
                200,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r3",
                DelegateRunState::Queued,
                300,
                DelegateAccess::ReadOnly,
            ),
        ];
        let mut starts = plan_starts(&runs);
        starts.sort();
        assert_eq!(
            starts,
            vec!["r1".to_string(), "r2".to_string(), "r3".to_string()]
        );
    }

    #[test]
    fn four_queued_read_only_runs_start_three() {
        let runs = vec![
            run_with_access(
                "web/swarm",
                "r1",
                DelegateRunState::Queued,
                100,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r2",
                DelegateRunState::Queued,
                200,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r3",
                DelegateRunState::Queued,
                300,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r4",
                DelegateRunState::Queued,
                400,
                DelegateAccess::ReadOnly,
            ),
        ];
        let mut starts = plan_starts(&runs);
        starts.sort();
        assert_eq!(
            starts,
            vec!["r1".to_string(), "r2".to_string(), "r3".to_string()]
        );
    }

    #[test]
    fn running_write_with_queued_read_only_starts_read_only() {
        let runs = vec![
            run_with_access(
                "web/swarm",
                "r1",
                DelegateRunState::Running,
                100,
                DelegateAccess::Write,
            ),
            run_with_access(
                "web/swarm",
                "r2",
                DelegateRunState::Queued,
                200,
                DelegateAccess::ReadOnly,
            ),
        ];
        assert_eq!(plan_starts(&runs), vec!["r2".to_string()]);
    }

    #[test]
    fn running_write_with_queued_write_starts_nothing() {
        let runs = vec![
            run_with_access(
                "web/swarm",
                "r1",
                DelegateRunState::Running,
                100,
                DelegateAccess::Write,
            ),
            run_with_access(
                "web/swarm",
                "r2",
                DelegateRunState::Queued,
                200,
                DelegateAccess::Write,
            ),
        ];
        assert!(plan_starts(&runs).is_empty());
    }

    #[test]
    fn queued_write_write_read_only_starts_first_write_and_read_only() {
        let runs = vec![
            run_with_access(
                "web/swarm",
                "w1",
                DelegateRunState::Queued,
                100,
                DelegateAccess::Write,
            ),
            run_with_access(
                "web/swarm",
                "w2",
                DelegateRunState::Queued,
                200,
                DelegateAccess::Write,
            ),
            run_with_access(
                "web/swarm",
                "r1",
                DelegateRunState::Queued,
                300,
                DelegateAccess::ReadOnly,
            ),
        ];
        let mut starts = plan_starts(&runs);
        starts.sort();
        assert_eq!(starts, vec!["r1".to_string(), "w1".to_string()]);
    }

    fn worktree_run(run_id: &str, scope: &[&str], created_unix_ms: i64) -> DelegateRun {
        let mut run = run_with_access(
            "web/swarm",
            run_id,
            DelegateRunState::Queued,
            created_unix_ms,
            DelegateAccess::Write,
        );
        run.isolation = super::super::isolation::WORKTREE.to_string();
        run.scope_json = serde_json::to_string(scope).unwrap();
        run
    }

    #[test]
    fn two_worktree_writers_with_disjoint_scopes_both_start() {
        let runs = vec![
            worktree_run("w1", &["crates/ajax-web"], 100),
            worktree_run("w2", &["crates/ajax-core"], 200),
        ];
        let mut starts = plan_starts(&runs);
        starts.sort();
        assert_eq!(starts, vec!["w1".to_string(), "w2".to_string()]);
    }

    #[test]
    fn overlapping_worktree_scopes_start_only_the_older() {
        let runs = vec![
            worktree_run("w-old", &["crates/ajax-web/src/slices"], 100),
            worktree_run("w-new", &["crates/ajax-web"], 200),
        ];
        assert_eq!(plan_starts(&runs), vec!["w-old".to_string()]);
    }

    #[test]
    fn worktree_writer_and_shared_writer_both_start() {
        let runs = vec![
            worktree_run("w1", &["crates/ajax-web"], 100),
            run_with_access(
                "web/swarm",
                "s1",
                DelegateRunState::Queued,
                200,
                DelegateAccess::Write,
            ),
        ];
        let mut starts = plan_starts(&runs);
        starts.sort();
        assert_eq!(starts, vec!["s1".to_string(), "w1".to_string()]);
    }

    #[test]
    fn cap_counts_existing_running_runs() {
        let runs = vec![
            run_with_access(
                "web/swarm",
                "r0",
                DelegateRunState::Running,
                50,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r1",
                DelegateRunState::Running,
                60,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r2",
                DelegateRunState::Queued,
                100,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r3",
                DelegateRunState::Queued,
                200,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r4",
                DelegateRunState::Queued,
                300,
                DelegateAccess::ReadOnly,
            ),
        ];
        assert_eq!(plan_starts(&runs), vec!["r2".to_string()]);
    }

    #[test]
    fn full_cap_starts_nothing() {
        let runs = vec![
            run_with_access(
                "web/swarm",
                "r0",
                DelegateRunState::Running,
                50,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r1",
                DelegateRunState::Running,
                60,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r2",
                DelegateRunState::Running,
                70,
                DelegateAccess::ReadOnly,
            ),
            run_with_access(
                "web/swarm",
                "r3",
                DelegateRunState::Queued,
                100,
                DelegateAccess::ReadOnly,
            ),
        ];
        assert!(plan_starts(&runs).is_empty());
    }

    #[test]
    fn two_queued_gpu_read_only_runs_start_only_the_oldest() {
        let runs = vec![
            run_with_resources(
                "web/swarm",
                "r-old",
                DelegateRunState::Queued,
                100,
                DelegateAccess::ReadOnly,
                vec!["gpu".to_string()],
            ),
            run_with_resources(
                "web/swarm",
                "r-new",
                DelegateRunState::Queued,
                200,
                DelegateAccess::ReadOnly,
                vec!["gpu".to_string()],
            ),
        ];
        assert_eq!(plan_starts(&runs), vec!["r-old".to_string()]);
    }

    #[test]
    fn running_gpu_blocks_queued_gpu() {
        let runs = vec![
            run_with_resources(
                "web/swarm",
                "r1",
                DelegateRunState::Running,
                100,
                DelegateAccess::ReadOnly,
                vec!["gpu".to_string()],
            ),
            run_with_resources(
                "web/swarm",
                "r2",
                DelegateRunState::Queued,
                200,
                DelegateAccess::ReadOnly,
                vec!["gpu".to_string()],
            ),
        ];
        assert!(plan_starts(&runs).is_empty());
    }

    #[test]
    fn running_gpu_does_not_block_queued_untagged_read_only() {
        let runs = vec![
            run_with_resources(
                "web/swarm",
                "r1",
                DelegateRunState::Running,
                100,
                DelegateAccess::ReadOnly,
                vec!["gpu".to_string()],
            ),
            run_with_access(
                "web/swarm",
                "r2",
                DelegateRunState::Queued,
                200,
                DelegateAccess::ReadOnly,
            ),
        ];
        assert_eq!(plan_starts(&runs), vec!["r2".to_string()]);
    }

    #[test]
    fn different_resource_tags_do_not_block_each_other() {
        let runs = vec![
            run_with_resources(
                "web/swarm",
                "r1",
                DelegateRunState::Running,
                100,
                DelegateAccess::ReadOnly,
                vec!["gpu".to_string()],
            ),
            run_with_resources(
                "web/swarm",
                "r2",
                DelegateRunState::Queued,
                200,
                DelegateAccess::ReadOnly,
                vec!["local-model".to_string()],
            ),
        ];
        assert_eq!(plan_starts(&runs), vec!["r2".to_string()]);
    }

    #[test]
    fn queued_run_starts_when_dependency_completed() {
        let runs = vec![
            node_run(
                "web/swarm",
                "r-a",
                "plan",
                "a",
                &[],
                DelegateRunState::Completed,
                100,
            ),
            node_run(
                "web/swarm",
                "r-b",
                "plan",
                "b",
                &["a"],
                DelegateRunState::Queued,
                200,
            ),
        ];
        assert_eq!(plan_starts(&runs), vec!["r-b".to_string()]);
    }

    #[test]
    fn queued_run_waits_for_running_dependency_and_skips_to_next() {
        let runs = vec![
            node_run(
                "web/swarm",
                "r-a",
                "plan",
                "a",
                &[],
                DelegateRunState::Running,
                100,
            ),
            node_run(
                "web/swarm",
                "r-b",
                "plan",
                "b",
                &["a"],
                DelegateRunState::Queued,
                200,
            ),
            node_run(
                "web/swarm",
                "r-c",
                "plan",
                "c",
                &[],
                DelegateRunState::Queued,
                300,
            ),
        ];
        assert_eq!(plan_starts(&runs), vec!["r-c".to_string()]);
    }

    #[test]
    fn failed_dependency_never_unblocks_queued_run() {
        let runs = vec![
            node_run(
                "web/swarm",
                "r-a",
                "plan",
                "a",
                &[],
                DelegateRunState::Failed,
                100,
            ),
            node_run(
                "web/swarm",
                "r-b",
                "plan",
                "b",
                &["a"],
                DelegateRunState::Queued,
                200,
            ),
        ];
        assert!(plan_starts(&runs).is_empty());
    }

    #[test]
    fn completed_retry_attempt_satisfies_dependency() {
        let runs = vec![
            node_run(
                "web/swarm",
                "r-a-1",
                "plan",
                "a",
                &[],
                DelegateRunState::Failed,
                100,
            ),
            node_run(
                "web/swarm",
                "r-a-2",
                "plan",
                "a",
                &[],
                DelegateRunState::Completed,
                200,
            ),
            node_run(
                "web/swarm",
                "r-b",
                "plan",
                "b",
                &["a"],
                DelegateRunState::Queued,
                300,
            ),
        ];
        assert_eq!(plan_starts(&runs), vec!["r-b".to_string()]);
    }

    #[test]
    fn same_node_key_in_another_group_does_not_satisfy_dependency() {
        let runs = vec![
            node_run(
                "web/swarm",
                "r-a",
                "other",
                "a",
                &[],
                DelegateRunState::Completed,
                100,
            ),
            node_run(
                "web/swarm",
                "r-b",
                "plan",
                "b",
                &["a"],
                DelegateRunState::Queued,
                200,
            ),
        ];
        assert!(plan_starts(&runs).is_empty());
    }

    fn failed_node(
        task_handle: &str,
        group_id: &str,
        node_key: &str,
    ) -> Vec<(String, String, String)> {
        vec![(
            task_handle.to_string(),
            group_id.to_string(),
            node_key.to_string(),
        )]
    }

    fn node(
        run_id: &str,
        node_key: &str,
        depends_on: &[&str],
        state: DelegateRunState,
    ) -> DelegateRun {
        node_run(
            "web/swarm",
            run_id,
            "plan",
            node_key,
            depends_on,
            state,
            100,
        )
    }

    #[test]
    fn queued_direct_dependent_is_cancelled() {
        let runs = vec![
            node("ra", "a", &[], DelegateRunState::Failed),
            node("rb", "b", &["a"], DelegateRunState::Queued),
        ];
        assert_eq!(
            plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
            vec!["rb".to_string()]
        );
        assert!(plan_cancels(&runs, &[]).is_empty());
    }

    #[test]
    fn queued_transitive_dependents_are_cancelled() {
        let runs = vec![
            node("ra", "a", &[], DelegateRunState::Failed),
            node("rb", "b", &["a"], DelegateRunState::Queued),
            node("rc", "c", &["b"], DelegateRunState::Queued),
            node("rd", "d", &[], DelegateRunState::Queued),
        ];
        assert_eq!(
            plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
            vec!["rb".to_string(), "rc".to_string()]
        );
    }

    #[test]
    fn only_queued_dependents_are_cancelled() {
        let runs = vec![
            node("rd", "d", &["a"], DelegateRunState::Completed),
            node("rr", "r", &["a"], DelegateRunState::Running),
            node("rq", "q", &["a"], DelegateRunState::Queued),
        ];
        assert_eq!(
            plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
            vec!["rq".to_string()]
        );
    }

    #[test]
    fn other_groups_and_tasks_are_untouched() {
        let mut other_group = node("ro", "b", &["a"], DelegateRunState::Queued);
        other_group.group_id = Some("other".to_string());
        let mut other_task = node("rt", "b", &["a"], DelegateRunState::Queued);
        other_task.task_handle = "web/other".to_string();
        let runs = vec![
            node("rb", "b", &["a"], DelegateRunState::Queued),
            other_group,
            other_task,
        ];
        assert_eq!(
            plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
            vec!["rb".to_string()]
        );
        assert_eq!(
            plan_cancels(&runs, &failed_node("web/swarm", "other", "a")),
            vec!["ro".to_string()]
        );
        assert_eq!(
            plan_cancels(&runs, &failed_node("web/other", "plan", "a")),
            vec!["rt".to_string()]
        );
        assert!(plan_cancels(&runs, &failed_node("web/other", "other", "a")).is_empty());
    }

    #[test]
    fn cycles_terminate() {
        let runs = vec![
            node("ra", "a", &["b"], DelegateRunState::Queued),
            node("rb", "b", &["a"], DelegateRunState::Queued),
        ];
        assert!(plan_cancels(&runs, &[]).is_empty());
        assert_eq!(
            plan_cancels(&runs, &failed_node("web/swarm", "plan", "a")),
            vec!["ra".to_string(), "rb".to_string()]
        );
    }
}

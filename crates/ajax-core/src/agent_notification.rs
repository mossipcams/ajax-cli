use crate::models::TaskId;
use serde::{Deserialize, Serialize};

pub const CI_MONITOR_STATE_KEY: &str = "ajax_ci_monitor";

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct CiFailedCheck {
    pub name: String,
    pub link: Option<String>,
    pub identity: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GroupNodeSummary {
    pub node_key: Option<String>,
    pub run_id: String,
    pub state: String,
    pub verify_exit: Option<i32>,
    pub report_path: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentNotification {
    CiFailed {
        episode_id: String,
        task_id: TaskId,
        pr_number: u64,
        head_sha: String,
        failed_checks: Vec<CiFailedCheck>,
    },
    MergeConflict {
        episode_id: String,
        task_id: TaskId,
        pr_number: u64,
        head_sha: String,
    },
    FollowUp {
        episode_id: String,
        attempt: u32,
        original: Box<AgentNotification>,
    },
    GroupDone {
        episode_id: String,
        task_id: TaskId,
        group_id: String,
        title: Option<String>,
        nodes: Vec<GroupNodeSummary>,
    },
}

impl AgentNotification {
    pub fn id(&self) -> &str {
        match self {
            Self::CiFailed { episode_id, .. }
            | Self::MergeConflict { episode_id, .. }
            | Self::FollowUp { episode_id, .. }
            | Self::GroupDone { episode_id, .. } => episode_id,
        }
    }

    pub fn task_id(&self) -> &TaskId {
        match self {
            Self::CiFailed { task_id, .. }
            | Self::MergeConflict { task_id, .. }
            | Self::GroupDone { task_id, .. } => task_id,
            Self::FollowUp { original, .. } => original.task_id(),
        }
    }

    pub fn prompt(&self) -> String {
        match self {
            Self::CiFailed {
                pr_number,
                head_sha,
                failed_checks,
                ..
            } => {
                let mut checks = failed_checks.clone();
                checks.sort();
                let rows = checks
                    .iter()
                    .map(|check| match (&check.link, &check.identity) {
                        (Some(link), Some(identity)) => {
                            format!("- {} — {link} ({identity})", check.name)
                        }
                        (Some(link), None) => format!("- {} — {link}", check.name),
                        (None, Some(identity)) => format!("- {} ({identity})", check.name),
                        (None, None) => format!("- {}", check.name),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                format!(
                    "CI failed for PR #{pr_number} at head {head_sha}.\n\nFailed checks:\n{rows}\n\nYour goal is a green, mergeable pull request. Read the log of every failed check (for GitHub Actions: `gh run view <run-id> --log-failed`). Fix every failure this branch caused. If a failure is flaky, rerun the failed jobs once with `gh run rerun <run-id> --failed`. If a failure comes from outside this branch (for example a dependency advisory or a broken base branch), make the smallest change on this branch that turns it green. Only when no reasonable fix exists, explain the evidence and stop. Run the repository's local verification, commit, and push. Do not end your turn until the fix is pushed or the rerun has started; if you hand work to a delegate group, Ajax sends you one follow-up when the whole group finishes, so you may end your turn while it runs; a lone delegate you must wait for before you stop."
                )
            }
            Self::MergeConflict {
                pr_number,
                head_sha,
                ..
            } => format!(
                "PR #{pr_number} at head {head_sha} has merge conflicts with its base branch.\n\nUpdate this branch from its base branch, resolve every conflict, run the repository's local verification, commit the resolution, and push the branch. Do not end your turn until the resolution is pushed; if you hand work to a delegate group, Ajax sends you one follow-up when the whole group finishes, so you may end your turn while it runs; a lone delegate you must wait for before you stop."
            ),
            Self::FollowUp { attempt, original, .. } => format!(
                "Follow-up {attempt}: Ajax sent you the request below at least 15 minutes ago, and the pull request still has the same problem at the same head. Finish it now. If you already pushed a fix, confirm CI is running on the new head and say so. Do not end your turn with a plan or a promise.\n\n{}",
                original.prompt()
            ),
            Self::GroupDone {
                group_id,
                title,
                nodes,
                ..
            } => {
                let rows = nodes
                    .iter()
                    .map(|node| {
                        let label = node.node_key.as_deref().unwrap_or(node.run_id.as_str());
                        let mut parts = vec![label.to_string(), node.state.clone()];
                        if let Some(exit) = node.verify_exit {
                            parts.push(format!("verify exit {exit}"));
                        }
                        if let Some(path) = &node.report_path {
                            parts.push(format!("report {path}"));
                        }
                        format!("- {}", parts.join(" — "))
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let lead = match title.as_deref().filter(|title| !title.is_empty()) {
                    Some(title) => format!(
                        "Delegate group \"{title}\" (`{group_id}`) has finished: no run in it is still queued or running."
                    ),
                    None => format!(
                        "Delegate group `{group_id}` has finished: no run in it is still queued or running."
                    ),
                };
                format!(
                    "{lead}\n\nNodes:\n{rows}\n\nDecide what to do next: retry failed nodes, apply the results, or Create PR."
                )
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentNotificationDeliveryStatus {
    Queued,
    Accepted,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentNotificationDelivery {
    pub notification_id: String,
    pub status: AgentNotificationDeliveryStatus,
    pub detail: Option<String>,
}

pub fn record_delivery(
    task: &mut crate::models::Task,
    delivery: AgentNotificationDelivery,
) -> bool {
    let mut state = crate::runtime_refresh::ci_monitor::load_state(task);
    if state.delivery.as_ref() == Some(&delivery) {
        return false;
    }
    if matches!(
        delivery.status,
        AgentNotificationDeliveryStatus::Queued | AgentNotificationDeliveryStatus::Accepted
    ) {
        if state.last_notified_failure.as_deref() != Some(delivery.notification_id.as_str()) {
            state.prompt_streak = state.prompt_streak.saturating_add(1);
        }
        state.last_notified_failure = Some(delivery.notification_id.clone());
        state.prompted_at = Some(unix_now_secs());
    }
    state.delivery = Some(delivery);
    crate::runtime_refresh::ci_monitor::store_state(task, &state)
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

pub fn pending_for_task(task: &crate::models::Task) -> Option<AgentNotification> {
    crate::runtime_refresh::ci_monitor::pending_notification(task)
}

pub fn delivery_for_task(task: &crate::models::Task) -> Option<AgentNotificationDelivery> {
    crate::runtime_refresh::ci_monitor::load_state(task).delivery
}

#[cfg(test)]
mod tests {
    use super::{AgentNotification, CiFailedCheck, GroupNodeSummary};
    use crate::models::TaskId;

    fn assert_delegate_group_clause(prompt: &str) {
        assert!(prompt.contains(
            "if you hand work to a delegate group, Ajax sends you one follow-up when the whole group finishes, so you may end your turn while it runs; a lone delegate you must wait for before you stop."
        ));
        assert!(!prompt.contains("if you hand work to a delegate, wait for it to finish"));
    }

    #[test]
    fn merge_conflict_prompt_names_pr_head_and_resolution_steps() {
        let notification = AgentNotification::MergeConflict {
            episode_id: "merge-conflict:task-1:42:aaa".to_string(),
            task_id: TaskId::new("task-1"),
            pr_number: 42,
            head_sha: "aaa".to_string(),
        };

        let prompt = notification.prompt();

        assert_eq!(notification.id(), "merge-conflict:task-1:42:aaa");
        assert_eq!(notification.task_id(), &TaskId::new("task-1"));
        assert!(prompt.contains("PR #42"));
        assert!(prompt.contains("head aaa"));
        assert!(prompt.contains("base branch"));
        assert!(prompt.contains("resolve every conflict"));
        assert!(prompt.contains("local verification"));
        assert!(prompt.contains("commit"));
        assert!(prompt.contains("push"));
        assert_delegate_group_clause(&prompt);
    }

    #[test]
    fn ci_failed_prompt_targets_a_green_pr_and_reruns_flaky_jobs() {
        let notification = AgentNotification::CiFailed {
            episode_id: "ci-failed:task-1:7:abc:run-1".to_string(),
            task_id: TaskId::new("task-1"),
            pr_number: 7,
            head_sha: "abc".to_string(),
            failed_checks: vec![CiFailedCheck {
                name: "check-0".to_string(),
                link: Some("https://github.test/run-1".to_string()),
                identity: Some("run-1".to_string()),
            }],
        };

        let prompt = notification.prompt();

        assert!(prompt.contains("green, mergeable pull request"));
        assert!(prompt.contains("gh run rerun <run-id> --failed"));
        assert!(prompt.contains("Do not end your turn"));
        assert!(!prompt.contains("instead of changing unrelated code"));
        assert_delegate_group_clause(&prompt);
    }

    #[test]
    fn follow_up_wraps_original_prompt_id_and_task() {
        let original = AgentNotification::MergeConflict {
            episode_id: "merge-conflict:task-1:42:aaa".to_string(),
            task_id: TaskId::new("task-1"),
            pr_number: 42,
            head_sha: "aaa".to_string(),
        };
        let follow_up = AgentNotification::FollowUp {
            episode_id: "merge-conflict:task-1:42:aaa:follow-up-2".to_string(),
            attempt: 2,
            original: Box::new(original.clone()),
        };

        assert_eq!(follow_up.id(), "merge-conflict:task-1:42:aaa:follow-up-2");
        assert_eq!(follow_up.task_id(), &TaskId::new("task-1"));
        let prompt = follow_up.prompt();
        assert!(prompt.starts_with("Follow-up 2:"));
        assert!(prompt.contains(&original.prompt()));
    }

    #[test]
    fn group_done_prompt_lists_every_node_and_the_next_decision() {
        let notification = AgentNotification::GroupDone {
            episode_id: "group:task-1:swarm:3".to_string(),
            task_id: TaskId::new("task-1"),
            group_id: "swarm".to_string(),
            title: None,
            nodes: vec![
                GroupNodeSummary {
                    node_key: Some("api".to_string()),
                    run_id: "run-1".to_string(),
                    state: "completed".to_string(),
                    verify_exit: Some(0),
                    report_path: Some("reports/api.md".to_string()),
                },
                GroupNodeSummary {
                    node_key: None,
                    run_id: "run-2".to_string(),
                    state: "failed".to_string(),
                    verify_exit: None,
                    report_path: None,
                },
            ],
        };

        let prompt = notification.prompt();

        assert_eq!(notification.id(), "group:task-1:swarm:3");
        assert_eq!(notification.task_id(), &TaskId::new("task-1"));
        assert!(prompt.contains("group `swarm`"));
        assert!(prompt.contains("- api — completed — verify exit 0 — report reports/api.md"));
        assert!(prompt.contains("- run-2 — failed"));
        assert!(!prompt.contains("run-2 — failed —"));
        assert!(prompt.ends_with(
            "Decide what to do next: retry failed nodes, apply the results, or Create PR."
        ));
    }

    #[test]
    fn group_done_prompt_names_title_and_id_when_title_is_present() {
        let notification = AgentNotification::GroupDone {
            episode_id: "group:task-1:review:2".to_string(),
            task_id: TaskId::new("task-1"),
            group_id: "review".to_string(),
            title: Some("Review swarm".to_string()),
            nodes: vec![GroupNodeSummary {
                node_key: Some("api".to_string()),
                run_id: "run-1".to_string(),
                state: "completed".to_string(),
                verify_exit: None,
                report_path: None,
            }],
        };

        let prompt = notification.prompt();

        assert!(prompt.starts_with(
            "Delegate group \"Review swarm\" (`review`) has finished: no run in it is still queued or running."
        ));
    }

    #[test]
    fn group_node_summary_round_trips_through_serde() {
        let node = GroupNodeSummary {
            node_key: Some("web".to_string()),
            run_id: "run-7".to_string(),
            state: "completed".to_string(),
            verify_exit: Some(1),
            report_path: None,
        };

        let encoded = serde_json::to_string(&node).unwrap();
        let decoded: GroupNodeSummary = serde_json::from_str(&encoded).unwrap();

        assert_eq!(decoded, node);
        assert!(encoded.contains("\"verify_exit\":1"));
        assert!(encoded.contains("\"report_path\":null"));
    }
}

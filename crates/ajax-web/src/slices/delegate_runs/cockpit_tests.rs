use ajax_core::registry::{DelegateRun, DelegateRunState};

use super::super::fixtures::delegate_run;
use super::{cockpit_delegates_from_runs, listed_in_details, runs_for_details};

const NOW: i64 = 1_700_000_000_000;

fn run_with(
    run_id: &str,
    state: DelegateRunState,
    updated_unix_ms: i64,
    group_id: Option<&str>,
    prompt: &str,
) -> DelegateRun {
    DelegateRun {
        updated_unix_ms,
        created_unix_ms: updated_unix_ms.saturating_sub(1),
        group_id: group_id.map(str::to_string),
        artifacts_json: serde_json::json!({ "prompt": prompt }).to_string(),
        ..delegate_run("web/fix-login", run_id, state)
    }
}

#[test]
fn cockpit_delegates_include_active_and_recent_terminal_only() {
    let runs = vec![
        run_with(
            "active",
            DelegateRunState::Running,
            NOW,
            None,
            "active work",
        ),
        run_with(
            "recent",
            DelegateRunState::Completed,
            NOW - 60_000,
            None,
            "recent done",
        ),
        run_with(
            "stale",
            DelegateRunState::Completed,
            NOW - FINISH_WINDOW_MS - 1,
            None,
            "old done",
        ),
    ];
    let delegates = cockpit_delegates_from_runs(&runs, NOW);
    assert_eq!(
        delegates
            .iter()
            .map(|row| row.run_id.as_str())
            .collect::<Vec<_>>(),
        vec!["active", "recent"]
    );
}

#[test]
fn cockpit_delegates_list_every_group_run() {
    let runs = vec![
        run_with(
            "old",
            DelegateRunState::Failed,
            NOW - 120_000,
            Some("plan"),
            "first",
        ),
        run_with("new", DelegateRunState::Running, NOW, Some("plan"), "retry"),
    ];
    let delegates = cockpit_delegates_from_runs(&runs, NOW);
    assert_eq!(delegates.len(), 2);
    assert_eq!(delegates[0].run_id, "new");
    assert_eq!(delegates[0].label, "retry");
    assert_eq!(delegates[1].run_id, "old");
    assert_eq!(delegates[1].label, "first");
}

#[test]
fn cockpit_delegates_sort_active_before_terminal_by_updated() {
    let runs = vec![
        run_with(
            "done",
            DelegateRunState::Completed,
            NOW - 10_000,
            None,
            "done",
        ),
        run_with(
            "queued",
            DelegateRunState::Queued,
            NOW - 5_000,
            None,
            "wait",
        ),
        run_with("live", DelegateRunState::Running, NOW, None, "live"),
    ];
    let delegates = cockpit_delegates_from_runs(&runs, NOW);
    assert_eq!(
        delegates
            .iter()
            .map(|row| row.run_id.as_str())
            .collect::<Vec<_>>(),
        vec!["live", "queued", "done"]
    );
}

#[test]
fn cockpit_delegates_label_ungrouped_from_prompt_line() {
    let runs = vec![run_with(
        "solo",
        DelegateRunState::Queued,
        NOW,
        None,
        "  \n  polish dashboard\nmore",
    )];
    let delegates = cockpit_delegates_from_runs(&runs, NOW);
    assert_eq!(delegates[0].label, "polish dashboard");
}

#[test]
fn listed_in_details_keeps_unapplied_and_recent_runs() {
    let old = NOW - FINISH_WINDOW_MS - 1;
    let mut conflict = run_with(
        "conflict",
        DelegateRunState::Completed,
        old,
        None,
        "conflict",
    );
    conflict.apply_state = Some("conflict".to_string());
    let mut unapplied = run_with(
        "unapplied",
        DelegateRunState::Completed,
        old,
        None,
        "unapplied",
    );
    unapplied.isolation = "worktree".to_string();
    unapplied.base_commit = Some("abc".to_string());
    let mut applied = unapplied.clone();
    applied.run_id = "applied".to_string();
    applied.apply_state = Some("applied".to_string());
    assert!(!listed_in_details(
        &run_with(
            "completed",
            DelegateRunState::Completed,
            old,
            None,
            "completed"
        ),
        NOW
    ));
    assert!(!listed_in_details(
        &run_with("failed", DelegateRunState::Failed, old, None, "failed"),
        NOW
    ));
    assert!(!listed_in_details(
        &run_with(
            "cancelled",
            DelegateRunState::Cancelled,
            old,
            None,
            "cancelled"
        ),
        NOW
    ));
    assert!(listed_in_details(
        &run_with(
            "recent",
            DelegateRunState::Completed,
            NOW - 60_000,
            None,
            "recent"
        ),
        NOW
    ));
    assert!(listed_in_details(
        &run_with("queued", DelegateRunState::Queued, old, None, "queued"),
        NOW
    ));
    assert!(listed_in_details(&conflict, NOW));
    assert!(listed_in_details(&unapplied, NOW));
    assert!(!listed_in_details(&applied, NOW));
}

#[test]
fn runs_for_details_finished_returns_complement() {
    let runs = || {
        vec![
            run_with("running", DelegateRunState::Running, NOW, None, "running"),
            run_with(
                "old",
                DelegateRunState::Completed,
                NOW - FINISH_WINDOW_MS - 1,
                None,
                "old done",
            ),
        ]
    };
    let ids = |runs: Vec<DelegateRun>| {
        runs.iter()
            .map(|run| run.run_id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(runs_for_details(runs(), None)),
        vec!["running".to_string()]
    );
    assert_eq!(
        ids(runs_for_details(runs(), Some("finished=1"))),
        vec!["old".to_string()]
    );
    assert_eq!(
        ids(runs_for_details(runs(), Some("finished=0"))),
        vec!["running".to_string()]
    );
}

const FINISH_WINDOW_MS: i64 = 10 * 60 * 1000;

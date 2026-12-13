use ajax_core::registry::{DelegateAccess, DelegateRun, DelegateRunState};

pub(crate) fn delegate_run(
    task_handle: &str,
    run_id: &str,
    state: DelegateRunState,
) -> DelegateRun {
    DelegateRun {
        run_id: run_id.to_string(),
        task_handle: task_handle.to_string(),
        parent_run_id: None,
        session_handle: format!("{task_handle}~{run_id}"),
        harness: "cursor".to_string(),
        model: "auto".to_string(),
        scope_json: "[]".to_string(),
        routing_json: "{}".to_string(),
        isolation: "shared".to_string(),
        base_commit: None,
        worktree_path: None,
        apply_state: None,
        access: DelegateAccess::Write,
        resources: Vec::new(),
        group_id: None,
        node_key: None,
        depends_on: Vec::new(),
        state,
        report_path: None,
        artifacts_json: "{}".to_string(),
        deadline_unix_ms: None,
        budget_seconds: None,
        created_unix_ms: 0,
        updated_unix_ms: 0,
    }
}

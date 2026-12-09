use super::*;
use crate::adapters::web_session_store::prompt_ledger::{
    PromptLedger, PromptLedgerEntry, PromptPhase,
};
use ajax_core::registry::ExecutionCommit;

fn p(key: &str, state: ExecutionState, content_json: Option<&str>) -> RunPrompt {
    RunPrompt {
        idempotency_key: key.to_string(),
        task_exec_id: format!("run-1:prompt:{key}"),
        content_json: content_json.map(str::to_string).unwrap_or_else(|| {
            entry_content_json(&entry(key, PromptPhase::Queued, "t", "p", Vec::new()))
        }),
        state,
    }
}

fn entry(
    key: &str,
    phase: PromptPhase,
    transcript_text: &str,
    prompt_text: &str,
    content_blocks: Vec<serde_json::Value>,
) -> PromptLedgerEntry {
    PromptLedgerEntry {
        client_message_id: key.to_string(),
        phase,
        transcript_text: transcript_text.to_string(),
        prompt_text: prompt_text.to_string(),
        content_blocks,
        shim_offset: None,
        transcript_cursor: None,
    }
}

fn ledger(entries: Vec<PromptLedgerEntry>) -> PromptLedger {
    PromptLedger { entries }
}

fn commit(current: &[RunPrompt], desired: &PromptLedger) -> ExecutionCommit {
    plan_commit("run-1", current, desired)
        .unwrap()
        .expect("commit")
}

fn want(phase: PromptPhase, t: &str, pt: &str) -> PromptLedger {
    ledger(vec![entry("m1", phase, t, pt, Vec::new())])
}

fn rt(
    key: &str,
    state: ExecutionState,
    phase: PromptPhase,
    t: &str,
    pt: &str,
    blocks: Vec<serde_json::Value>,
) -> RunPrompt {
    p(
        key,
        state,
        Some(&entry_content_json(&entry(key, phase, t, pt, blocks))),
    )
}

#[test]
fn plan_commit_queued_desired_with_empty_current_admits_new_prompt() {
    let c = commit(&[], &want(PromptPhase::Queued, "t", "p"));
    assert_eq!(c.run_id, "run-1");
    assert_eq!(c.new_tasks.len(), 1);
    assert_eq!(c.new_tasks[0].task_exec_id, "run-1:prompt:m1");
    assert_eq!(c.new_tasks[0].kind, "prompt");
    assert!(c.new_tasks[0].parent_id.is_none());
    assert_eq!(c.prompts.len(), 1);
    assert_eq!(c.prompts[0].idempotency_key, "m1");
    assert_eq!(c.prompts[0].task_exec_id, "run-1:prompt:m1");
    assert!(c.transitions.is_empty());
    assert!(c.checkpoint_intents.is_empty());
}

#[test]
fn plan_commit_dispatching_desired_with_empty_current_dispatches_prompt() {
    let c = commit(&[], &want(PromptPhase::Dispatching, "t", "p"));
    assert_eq!(c.new_tasks.len(), 1);
    assert_eq!(c.prompts.len(), 1);
    assert_eq!(c.transitions.len(), 1);
    assert_eq!(c.transitions[0].to, ExecutionState::Running);
    assert_eq!(c.transitions[0].task_exec_id, "run-1:prompt:m1");
    assert_eq!(c.checkpoint_intents.len(), 1);
    assert_eq!(c.checkpoint_intents[0].operation, Operation::PromptDispatch);
    assert_eq!(c.checkpoint_intents[0].replay_policy, ReplayPolicy::Unsafe);
}

#[test]
fn plan_commit_completed_desired_with_empty_current_strips_prompt_content() {
    let c = commit(&[], &want(PromptPhase::Completed, "t", "p"));
    assert_eq!(c.prompts.len(), 1);
    assert_eq!(c.prompts[0].content_json, "{}");
    assert!(c.prompt_content_clears.is_empty());
}

#[test]
fn plan_commit_dispatching_desired_for_pending_prompt_creates_no_new_task() {
    let c = commit(
        &[p("m1", ExecutionState::Pending, None)],
        &want(PromptPhase::Dispatching, "t", "p"),
    );
    assert!(c.new_tasks.is_empty());
    assert_eq!(c.transitions.len(), 1);
    assert_eq!(c.transitions[0].to, ExecutionState::Running);
    assert_eq!(c.checkpoint_intents.len(), 1);
}

#[test]
fn plan_commit_completed_desired_for_running_prompt_completes_and_clears_content() {
    let c = commit(
        &[p("m1", ExecutionState::Running, None)],
        &want(PromptPhase::Completed, "t", "p"),
    );
    assert_eq!(c.transitions.len(), 2);
    assert_eq!(c.transitions[0].to, ExecutionState::Completing);
    assert_eq!(c.transitions[1].to, ExecutionState::Completed);
    assert_eq!(c.checkpoint_results.len(), 1);
    assert_eq!(c.checkpoint_results[0].task_exec_id, "run-1:prompt:m1");
    assert_eq!(c.checkpoint_results[0].result_json, "{}");
    assert!(c.checkpoint_intents.is_empty());
    assert_eq!(c.prompt_content_clears, vec!["m1".to_string()]);
}

#[test]
fn plan_commit_interrupted_desired_for_running_prompt_interrupts_task() {
    let c = commit(
        &[p("m1", ExecutionState::Running, None)],
        &want(PromptPhase::Interrupted, "t", "p"),
    );
    assert_eq!(c.transitions.len(), 1);
    assert_eq!(c.transitions[0].to, ExecutionState::Interrupted);
    assert!(c.checkpoint_intents.is_empty());
    assert!(c.checkpoint_results.is_empty());
}

#[test]
fn plan_commit_queued_desired_for_interrupted_prompt_requeues_as_pending() {
    let c = commit(
        &[p("m1", ExecutionState::Interrupted, None)],
        &want(PromptPhase::Queued, "t2", "p2"),
    );
    assert_eq!(c.transitions.len(), 1);
    assert_eq!(c.transitions[0].to, ExecutionState::Pending);
    assert_eq!(c.prompt_content_updates.len(), 1);
    assert_eq!(c.prompt_content_updates[0].idempotency_key, "m1");
}

#[test]
fn plan_commit_queued_desired_for_running_prompt_interrupts_then_pends() {
    let c = commit(
        &[p("m1", ExecutionState::Running, Some("{}"))],
        &want(PromptPhase::Queued, "t2", "p2"),
    );
    assert_eq!(c.transitions.len(), 2);
    assert_eq!(c.transitions[0].to, ExecutionState::Interrupted);
    assert_eq!(c.transitions[1].to, ExecutionState::Pending);
    assert_eq!(c.prompt_content_updates.len(), 1);
}

#[test]
fn plan_commit_queued_desired_for_pending_prompt_updates_content_without_transition() {
    let c = commit(
        &[p("m1", ExecutionState::Pending, Some("{}"))],
        &want(PromptPhase::Queued, "t2", "p2"),
    );
    assert!(c.transitions.is_empty());
    assert_eq!(c.prompt_content_updates.len(), 1);
    assert!(c.checkpoint_intents.is_empty());
}

#[test]
fn plan_commit_empty_desired_cancels_pending_prompt_and_clears_content() {
    let empty = ledger(Vec::new());
    let cur = vec![
        p("m1", ExecutionState::Pending, None),
        p("m2", ExecutionState::Completed, Some("{}")),
    ];
    let c = commit(&cur, &empty);
    assert_eq!(c.transitions.len(), 1);
    assert_eq!(c.transitions[0].task_exec_id, "run-1:prompt:m1");
    assert_eq!(c.transitions[0].to, ExecutionState::Cancelled);
    assert_eq!(c.prompt_content_clears, vec!["m1".to_string()]);
}

#[test]
fn plan_commit_empty_desired_with_completed_prompt_only_makes_no_commit() {
    let empty = ledger(Vec::new());
    assert!(plan_commit(
        "run-1",
        &[p("m2", ExecutionState::Completed, Some("{}"))],
        &empty
    )
    .unwrap()
    .is_none());
}

#[test]
fn plan_commit_empty_desired_cancel_only_pending_from_mixed_states() {
    let empty = ledger(Vec::new());
    let mixed = vec![
        p("m1", ExecutionState::Pending, None),
        p("m2", ExecutionState::Completed, None),
        p("m3", ExecutionState::Cancelled, None),
    ];
    let c = commit(&mixed, &empty);
    assert_eq!(c.transitions.len(), 1);
    assert_eq!(c.transitions[0].task_exec_id, "run-1:prompt:m1");
    assert_eq!(c.transitions[0].to, ExecutionState::Cancelled);
    let mut clears = c.prompt_content_clears.clone();
    clears.sort();
    assert_eq!(clears, vec!["m1", "m2", "m3"]);
    clears.dedup();
    assert_eq!(clears.len(), 3);
}

#[test]
fn plan_commit_empty_desired_clears_content_for_terminal_states() {
    let empty = ledger(Vec::new());
    for state in [
        ExecutionState::Completed,
        ExecutionState::Cancelled,
        ExecutionState::Failed,
    ] {
        let c = commit(&[p("m1", state, None)], &empty);
        assert!(c.transitions.is_empty() && c.prompts.is_empty());
        assert_eq!(c.prompt_content_clears, vec!["m1".to_string()]);
    }
}

#[test]
fn plan_commit_empty_desired_with_prompt_content_only_makes_no_commit() {
    let empty = ledger(Vec::new());
    for state in [ExecutionState::Completed, ExecutionState::Cancelled] {
        assert!(plan_commit("run-1", &[p("m1", state, Some("{}"))], &empty)
            .unwrap()
            .is_none());
    }
}

#[test]
fn plan_commit_queued_desired_matching_pending_content_makes_no_commit() {
    let want_q = ledger(vec![entry("m1", PromptPhase::Queued, "t", "p", Vec::new())]);
    let same = vec![p(
        "m1",
        ExecutionState::Pending,
        Some(&entry_content_json(&entry(
            "m1",
            PromptPhase::Queued,
            "t",
            "p",
            Vec::new(),
        ))),
    )];
    assert!(plan_commit("run-1", &same, &want_q).unwrap().is_none());
}

#[test]
fn plan_commit_queued_desired_rejects_cancelled_or_failed_prompt() {
    let want_q = ledger(vec![entry("m1", PromptPhase::Queued, "t", "p", Vec::new())]);
    for state in [ExecutionState::Cancelled, ExecutionState::Failed] {
        assert!(plan_commit("run-1", &[p("m1", state, None)], &want_q).is_err());
    }
}

#[test]
fn plan_commit_queued_desired_rejects_completed_prompt() {
    let want_q = ledger(vec![entry("m1", PromptPhase::Queued, "t", "p", Vec::new())]);
    assert!(plan_commit(
        "run-1",
        &[p("m1", ExecutionState::Completed, None)],
        &want_q
    )
    .is_err());
}

#[test]
fn ledger_from_prompts_round_trip() {
    let prompts = vec![
        rt(
            "m1",
            ExecutionState::Pending,
            PromptPhase::Queued,
            "t1",
            "p1",
            Vec::new(),
        ),
        rt(
            "m2",
            ExecutionState::Running,
            PromptPhase::Dispatching,
            "t2",
            "p2",
            vec![serde_json::json!({"a": 1})],
        ),
        rt(
            "m3",
            ExecutionState::Interrupted,
            PromptPhase::Interrupted,
            "t3",
            "p3",
            Vec::new(),
        ),
        rt(
            "m4",
            ExecutionState::Completed,
            PromptPhase::Completed,
            "hidden-t",
            "hidden-p",
            Vec::new(),
        ),
        p("m5", ExecutionState::Cancelled, None),
        p("m6", ExecutionState::Failed, None),
    ];
    let got = ledger_from_prompts(&prompts);
    assert_eq!(got.entries.len(), 4);
    assert_eq!(got.entries[0].client_message_id, "m1");
    assert_eq!(got.entries[0].phase, PromptPhase::Queued);
    assert_eq!(got.entries[0].transcript_text, "t1");
    assert_eq!(got.entries[0].prompt_text, "p1");
    assert_eq!(got.entries[1].client_message_id, "m2");
    assert_eq!(got.entries[1].phase, PromptPhase::Dispatching);
    assert_eq!(
        got.entries[1].content_blocks,
        vec![serde_json::json!({"a": 1})]
    );
    assert_eq!(got.entries[2].phase, PromptPhase::Interrupted);
    assert_eq!(got.entries[3].client_message_id, "m4");
    assert_eq!(got.entries[3].phase, PromptPhase::Completed);
    assert_eq!(got.entries[3].transcript_text, "");
    assert_eq!(got.entries[3].prompt_text, "");
    assert!(got.entries[3].content_blocks.is_empty());
    let bad = ledger_from_prompts(&[p("m7", ExecutionState::Pending, Some("not json"))]);
    assert_eq!(bad.entries[0].transcript_text, "");
    assert_eq!(bad.entries[0].prompt_text, "");
    assert!(bad.entries[0].content_blocks.is_empty());
}

use ajax_core::execution::{ExecutionState, Operation, ReplayPolicy};
use ajax_core::registry::{
    CheckpointIntent, CheckpointResult, ExecutionCommit, NewExecutionTask, NewPrompt,
    PromptContentUpdate, RunPrompt, TaskTransition,
};

use super::{PromptLedger, PromptLedgerEntry, PromptPhase};

fn task_exec_id(run_id: &str, key: &str) -> String {
    format!("{run_id}:prompt:{key}")
}

fn is_withdrawn(state: ExecutionState) -> bool {
    matches!(state, ExecutionState::Failed | ExecutionState::Cancelled)
}

fn entry_content_json(entry: &PromptLedgerEntry) -> String {
    serde_json::json!({
        "transcript_text": entry.transcript_text,
        "prompt_text": entry.prompt_text,
        "content_blocks": entry.content_blocks,
        "shim_offset": entry.shim_offset,
        "transcript_cursor": entry.transcript_cursor,
    })
    .to_string()
}

type ContentFields = (
    String,
    String,
    Vec<serde_json::Value>,
    Option<u64>,
    Option<u64>,
);

fn content_fields(content_json: &str) -> ContentFields {
    let value = serde_json::from_str::<serde_json::Value>(content_json).unwrap_or_default();
    let text = |key: &str| value.get(key).and_then(serde_json::Value::as_str);
    let number = |key: &str| value.get(key).and_then(serde_json::Value::as_u64);
    (
        text("transcript_text").unwrap_or_default().to_string(),
        text("prompt_text").unwrap_or_default().to_string(),
        value
            .get("content_blocks")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default(),
        number("shim_offset"),
        number("transcript_cursor"),
    )
}

pub(super) fn ledger_from_prompts(prompts: &[RunPrompt]) -> PromptLedger {
    let mut entries = Vec::with_capacity(prompts.len());
    for prompt in prompts {
        if is_withdrawn(prompt.state) {
            continue;
        }
        let (transcript_text, prompt_text, content_blocks, shim_offset, transcript_cursor) =
            match prompt.state {
                ExecutionState::Completed => Default::default(),
                _ => content_fields(&prompt.content_json),
            };
        let phase = match prompt.state {
            ExecutionState::Pending => PromptPhase::Queued,
            ExecutionState::Running | ExecutionState::Waiting | ExecutionState::Completing => {
                PromptPhase::Dispatching
            }
            ExecutionState::Interrupted => PromptPhase::Interrupted,
            ExecutionState::Completed => PromptPhase::Completed,
            _ => unreachable!("failed/cancelled prompts are omitted"),
        };
        entries.push(PromptLedgerEntry {
            client_message_id: prompt.idempotency_key.clone(),
            phase,
            transcript_text,
            prompt_text,
            content_blocks,
            shim_offset,
            transcript_cursor,
        });
    }
    PromptLedger { entries }
}

fn target_state(phase: PromptPhase) -> ExecutionState {
    match phase {
        PromptPhase::Queued => ExecutionState::Pending,
        PromptPhase::Dispatching => ExecutionState::Running,
        PromptPhase::Interrupted => ExecutionState::Interrupted,
        PromptPhase::Completed => ExecutionState::Completed,
    }
}

fn transition_path(
    from: ExecutionState,
    to: ExecutionState,
) -> Result<Vec<ExecutionState>, (ExecutionState, ExecutionState)> {
    use ExecutionState::*;
    let steps: &[ExecutionState] = match (from, to) {
        (from, to) if from == to => &[],
        (Pending, Running) => &[Running],
        (Pending, Interrupted) => &[Running, Interrupted],
        (Pending, Completed) => &[Running, Completing, Completed],
        (Running, Pending) => &[Interrupted, Pending],
        (Running, Interrupted) => &[Interrupted],
        (Running, Completed) => &[Completing, Completed],
        (Interrupted, Pending) => &[Pending],
        (Interrupted, Running) => &[Pending, Running],
        (Interrupted, Completed) => &[Pending, Running, Completing, Completed],
        _ => return Err((from, to)),
    };
    Ok(steps.to_vec())
}

pub(super) fn plan_commit(
    run_id: &str,
    current: &[RunPrompt],
    desired: &PromptLedger,
) -> Result<Option<ExecutionCommit>, String> {
    let mut commit = ExecutionCommit::default();
    let mut to_clear: Vec<&str> = Vec::new();

    for entry in &desired.entries {
        let key = entry.client_message_id.as_str();
        let exec_id = task_exec_id(run_id, key);
        let existing = current.iter().find(|prompt| prompt.idempotency_key == key);
        if existing.is_some_and(|prompt| is_withdrawn(prompt.state)) {
            return Err(format!("prompt {key} was already withdrawn"));
        }
        if existing.is_none() {
            commit.new_tasks.push(NewExecutionTask {
                task_exec_id: exec_id.clone(),
                parent_id: None,
                kind: "prompt".into(),
            });
            commit.prompts.push(NewPrompt {
                idempotency_key: key.to_string(),
                task_exec_id: exec_id.clone(),
                content_json: if entry.phase == PromptPhase::Completed {
                    "{}".to_string()
                } else {
                    entry_content_json(entry)
                },
            });
        }
        let start = existing.map_or(ExecutionState::Pending, |prompt| prompt.state);
        let target = target_state(entry.phase);
        let steps = transition_path(start, target).map_err(|(from, to)| {
            format!("unsupported prompt state change {from:?} -> {to:?} for {key}")
        })?;
        if steps.last() == Some(&ExecutionState::Running) {
            commit.checkpoint_intents.push(CheckpointIntent {
                task_exec_id: exec_id.clone(),
                operation: Operation::PromptDispatch,
                replay_policy: ReplayPolicy::Unsafe,
                external_operation_id: None,
                intent_json: "{}".into(),
            });
        }
        if start == ExecutionState::Running && target == ExecutionState::Completed {
            commit.checkpoint_results.push(CheckpointResult {
                task_exec_id: exec_id.clone(),
                result_json: "{}".into(),
            });
        }
        let transitions = steps.into_iter().map(|to| TaskTransition {
            task_exec_id: exec_id.clone(),
            to,
            outcome_json: None,
        });
        commit.transitions.extend(transitions);
        if let Some(prompt) = existing {
            let content_json = entry_content_json(entry);
            let rewritable = target == ExecutionState::Pending
                || (start == ExecutionState::Pending && target == ExecutionState::Running);
            if rewritable && content_json != prompt.content_json {
                commit.prompt_content_updates.push(PromptContentUpdate {
                    idempotency_key: key.to_string(),
                    content_json,
                });
            }
            if target == ExecutionState::Completed && prompt.content_json != "{}" {
                to_clear.push(key);
            }
        }
    }

    let desired_keys = desired
        .entries
        .iter()
        .map(|entry| entry.client_message_id.as_str())
        .collect::<std::collections::HashSet<_>>();
    for prompt in current {
        if desired_keys.contains(prompt.idempotency_key.as_str()) {
            continue;
        }
        if !prompt.state.is_terminal() {
            commit.transitions.push(TaskTransition {
                task_exec_id: task_exec_id(run_id, &prompt.idempotency_key),
                to: ExecutionState::Cancelled,
                outcome_json: None,
            });
        }
        if prompt.content_json != "{}" {
            to_clear.push(prompt.idempotency_key.as_str());
        }
    }
    commit.prompt_content_clears = to_clear.into_iter().map(str::to_string).collect();

    let empty = commit.new_tasks.is_empty()
        && commit.prompts.is_empty()
        && commit.transitions.is_empty()
        && commit.checkpoint_intents.is_empty()
        && commit.checkpoint_results.is_empty()
        && commit.prompt_content_updates.is_empty()
        && commit.prompt_content_clears.is_empty();
    if empty {
        Ok(None)
    } else {
        commit.run_id = run_id.to_string();
        Ok(Some(commit))
    }
}

#[cfg(test)]
#[path = "kernel_tests.rs"]
mod tests;

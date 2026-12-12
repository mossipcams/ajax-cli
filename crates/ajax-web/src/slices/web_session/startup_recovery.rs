use std::path::Path;

use ajax_core::adapters::acp_launch_for_agent;
use ajax_core::models::LiveStatusKind::{AgentRunning, CommandRunning, TestsRunning};
use ajax_core::models::Task;
use ajax_core::registry::{Registry, SqliteRegistryStore};

use super::shim_adoption::adoptable;
use super::SessionServerEvent;
use crate::adapters::web_session_store::prompt_ledger::{self as ledger_module, PromptLedger};

pub(crate) struct RecoveryResult {
    pub(crate) recovered_handles: Vec<String>,
    pub(crate) complete: bool,
}

pub(super) fn interrupted_by_restart_events(prompt_id: &str) -> Vec<SessionServerEvent> {
    let note = format!("Prompt {prompt_id} was interrupted by host restart and was not retried.");
    let accepted = SessionServerEvent::PromptAccepted {
        client_message_id: prompt_id.to_string(),
    };
    vec![accepted, SessionServerEvent::Error { message: note }]
}

struct BootScan<'a> {
    store: &'a SqliteRegistryStore,
    dir: &'a Path,
    current_boot_id: &'a str,
    complete: bool,
}

impl<'a> BootScan<'a> {
    fn new(store: &'a SqliteRegistryStore, state_dir: &'a Path, current_boot_id: &'a str) -> Self {
        Self {
            store,
            dir: state_dir,
            current_boot_id,
            complete: true,
        }
    }

    fn run_task_ids(&mut self, message: &'static str) -> Option<Vec<String>> {
        self.store
            .list_run_task_ids()
            .inspect_err(|error| {
                tracing::warn!(target: "ajax_web", %error, "{}", message);
                self.complete = false;
            })
            .ok()
    }

    fn owned_here(&mut self, handle: &str, message: &'static str) -> bool {
        let boot = self.current_boot_id;
        match self.store.latest_run_for_task(handle) {
            Ok(latest) => latest.is_some_and(|run| run.owner_boot_id.as_deref() == Some(boot)),
            Err(error) => {
                tracing::warn!(target: "ajax_web", handle = %handle, %error, "{}", message);
                self.complete = false;
                true
            }
        }
    }

    fn ledger(&mut self, handle: &str, message: &'static str) -> Option<PromptLedger> {
        ledger_module::try_load(self.store, self.dir, handle)
            .inspect_err(|error| {
                tracing::warn!(target: "ajax_web", handle = %handle, %error, "{}", message);
                self.complete = false;
            })
            .ok()
    }
}

pub(crate) fn recover_interrupted_prompts(
    store: &SqliteRegistryStore,
    state_dir: &Path,
    current_boot_id: &str,
) -> RecoveryResult {
    const LIST: &str = "startup recovery: cannot list run task ids";
    const RUN: &str = "startup recovery: cannot read run row";
    const LEDGER: &str = "startup recovery: cannot load prompt ledger";
    let mut scan = BootScan::new(store, state_dir, current_boot_id);
    let mut result = RecoveryResult {
        recovered_handles: Vec::new(),
        complete: true,
    };
    let Some(handles) = scan.run_task_ids(LIST) else {
        result.complete = false;
        return result;
    };
    for handle in handles {
        if scan.owned_here(&handle, RUN) || adoptable(store, state_dir, &handle).is_some() {
            continue;
        }
        let Some(mut ledger) = scan.ledger(&handle, LEDGER) else {
            continue;
        };
        let (_, interrupted) = ledger.recover_after_restart();
        if interrupted.is_empty() {
            continue;
        }
        let events: Vec<SessionServerEvent> = interrupted
            .iter()
            .flat_map(|id| interrupted_by_restart_events(id))
            .collect();
        match ledger_module::try_persist_with_events(store, state_dir, &handle, &ledger, &events) {
            Ok(()) => result.recovered_handles.push(handle),
            Err(error) => {
                tracing::warn!(
                    target: "ajax_web",
                    handle = %handle,
                    %error,
                    "startup recovery: cannot persist recovered prompt ledger"
                );
                result.complete = false;
            }
        }
    }
    settle_running_chats(&mut scan, &mut result);
    result
}

fn settle_running_chats(scan: &mut BootScan<'_>, result: &mut RecoveryResult) {
    const RUN: &str = "startup recovery: cannot read run row for running chat";
    let Ok(registry) = scan.store.load_tasks_only().inspect_err(|error| {
        tracing::warn!(target: "ajax_web", %error, "startup recovery: cannot load tasks");
        result.complete = false;
    }) else {
        return;
    };
    for task in registry.list_tasks() {
        let handle = task.qualified_handle();
        if !persisted_chat_running(task) || result.recovered_handles.contains(&handle) {
            continue;
        }
        if scan.owned_here(&handle, RUN) || adoptable(scan.store, scan.dir, &handle).is_some() {
            continue;
        }
        result.recovered_handles.push(handle);
    }
    result.complete &= scan.complete;
}

fn persisted_chat_running(task: &Task) -> bool {
    task.live_status
        .as_ref()
        .is_some_and(|live| matches!(live.kind, AgentRunning | CommandRunning | TestsRunning))
        && task.skip_interactive_agent()
        && acp_launch_for_agent(task.selected_agent).is_some()
}

pub(super) fn persisted_chat_running_for(store: &SqliteRegistryStore, handle: &str) -> bool {
    store.load_tasks_only().is_ok_and(|registry| {
        registry
            .list_tasks()
            .into_iter()
            .any(|task| task.qualified_handle() == handle && persisted_chat_running(task))
    })
}

pub(crate) struct QueuedScan {
    pub(crate) handles: Vec<String>,
    pub(crate) complete: bool,
}

pub(crate) fn queued_prompt_handles(
    store: &SqliteRegistryStore,
    state_dir: &Path,
    current_boot_id: &str,
) -> QueuedScan {
    const LIST: &str = "startup dispatch scan: cannot list run task ids";
    const RUN: &str = "startup dispatch scan: cannot read run row";
    const LEDGER: &str = "startup dispatch scan: cannot load prompt ledger";
    let mut scan = BootScan::new(store, state_dir, current_boot_id);
    let mut handles = Vec::new();
    for handle in scan.run_task_ids(LIST).into_iter().flatten() {
        if scan.owned_here(&handle, RUN) {
            continue;
        }
        let Some(ledger) = scan.ledger(&handle, LEDGER) else {
            continue;
        };
        handles.extend((ledger.queued_count() > 0).then_some(handle));
    }
    handles.sort();
    QueuedScan {
        handles,
        complete: scan.complete,
    }
}

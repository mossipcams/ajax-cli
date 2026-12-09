use std::path::PathBuf;

use super::startup_recovery::{queued_prompt_handles, recover_interrupted_prompts};
use super::SessionServerEvent;
use crate::adapters::web_session_store::prompt_ledger::{self, PromptLedger, PromptPhase};
use crate::adapters::web_session_store::{record_child_identity, try_load};
use ajax_core::models::{LiveObservation, LiveStatusKind};
use ajax_core::registry::SqliteRegistryStore;

const NOTE: &str = "Prompt p1 was interrupted by host restart and was not retried.";

struct Fixture {
    dir: PathBuf,
    store: SqliteRegistryStore,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let name = format!("ajax-startup-recovery-{}-{label}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        let store = SqliteRegistryStore::new(dir.join("registry.db"));
        Self { dir, store }
    }

    fn seed(&self, handle: &str, owner_boot_id: &str, dispatching: &[&str], queued: &[&str]) {
        record_child_identity(&self.store, &self.dir, handle, "acp", None, owner_boot_id)
            .expect("record child identity");
        let mut ledger = PromptLedger::default();
        for id in dispatching.iter().chain(queued) {
            ledger.upsert_queued(
                (*id).to_owned(),
                format!("transcript {id}"),
                format!("prompt {id}"),
                Vec::new(),
            );
            if dispatching.contains(id) {
                assert!(ledger.mark_dispatching(id));
            }
        }
        prompt_ledger::try_persist(&self.store, &self.dir, handle, &ledger)
            .expect("persist ledger");
    }

    fn ledger(&self, handle: &str) -> PromptLedger {
        prompt_ledger::try_load(&self.store, &self.dir, handle).expect("load ledger")
    }

    fn notes(&self, handle: &str) -> Vec<String> {
        try_load::<SessionServerEvent>(&self.store, &self.dir, handle, "acp")
            .expect("load transcript")
            .events
            .into_iter()
            .filter_map(|event| match event {
                SessionServerEvent::Error { message } => Some(message),
                _ => None,
            })
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn foreign_boot_dispatching_prompt_is_interrupted_once_with_note() {
    let fixture = Fixture::new("recover-foreign");
    assert_recovery_case(&fixture, "other-boot", true, PromptPhase::Interrupted);
}

#[test]
fn current_boot_run_is_untouched() {
    let fixture = Fixture::new("recover-current");
    assert_recovery_case(&fixture, "this-boot", false, PromptPhase::Dispatching);
}

fn assert_recovery_case(
    fixture: &Fixture,
    owner_boot: &str,
    interrupted: bool,
    phase: PromptPhase,
) {
    let handle = owner_boot.to_owned();
    fixture.seed(&handle, owner_boot, &["p1"], &["p2"]);
    let recovered = recover_interrupted_prompts(&fixture.store, &fixture.dir, "this-boot");
    assert!(recovered.complete);
    let expected: Vec<String> = vec![handle.clone(); usize::from(interrupted)];
    assert_eq!(recovered.recovered_handles, expected);
    let again = recover_interrupted_prompts(&fixture.store, &fixture.dir, "this-boot");
    assert_eq!(again.recovered_handles, Vec::<String>::new());
    let ledger = fixture.ledger(&handle);
    assert_eq!(ledger.entry("p1").unwrap().phase, phase);
    assert_eq!(ledger.entry("p2").unwrap().phase, PromptPhase::Queued);
    let notes: Vec<String> = if interrupted {
        vec![NOTE.to_owned()]
    } else {
        Vec::new()
    };
    assert_eq!(fixture.notes(&handle), notes);
}

#[test]
fn foreign_boot_queued_prompt_is_listed() {
    let fixture = Fixture::new("queued-foreign");
    fixture.seed("chat-foreign", "other-boot", &[], &["p1"]);
    let scan = queued_prompt_handles(&fixture.store, &fixture.dir, "this-boot");
    assert!(scan.complete);
    assert_eq!(scan.handles, vec!["chat-foreign".to_string()]);
}

#[test]
fn foreign_boot_completed_only_is_not_listed() {
    let fixture = Fixture::new("queued-completed");
    fixture.seed("chat-completed", "other-boot", &[], &["p1"]);
    let mut ledger = fixture.ledger("chat-completed");
    assert!(ledger.mark_dispatching("p1"));
    assert!(ledger.mark_completed("p1"));
    prompt_ledger::try_persist(&fixture.store, &fixture.dir, "chat-completed", &ledger)
        .expect("persist ledger");
    let scan = queued_prompt_handles(&fixture.store, &fixture.dir, "this-boot");
    assert!(scan.complete);
    assert!(scan.handles.is_empty());
}

#[test]
fn own_boot_queued_prompt_is_not_listed() {
    let fixture = Fixture::new("queued-own");
    fixture.seed("chat-own", "this-boot", &[], &["p1"]);
    let scan = queued_prompt_handles(&fixture.store, &fixture.dir, "this-boot");
    assert!(scan.complete);
    assert!(scan.handles.is_empty());
}

#[test]
fn queued_prompt_handles_are_sorted() {
    let fixture = Fixture::new("queued-sorted");
    fixture.seed("chat-z", "other-boot", &[], &["p1"]);
    fixture.seed("chat-a", "other-boot", &[], &["p1"]);
    let scan = queued_prompt_handles(&fixture.store, &fixture.dir, "this-boot");
    assert!(scan.complete);
    assert_eq!(
        scan.handles,
        vec!["chat-a".to_string(), "chat-z".to_string()]
    );
}

#[test]
fn queued_scan_reports_incomplete_on_ledger_load_failure_issue_1326() {
    let fixture = Fixture::new("queued-broken");
    for handle in ["chat-a", "chat-b"] {
        fixture.seed(handle, "other-boot", &[], &["p1"]);
    }
    let path = prompt_ledger::ledger_path(&fixture.dir, "chat-b");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "malformed ledger").unwrap();
    let scan = queued_prompt_handles(&fixture.store, &fixture.dir, "this-boot");
    assert!(!scan.complete);
    assert_eq!(scan.handles, vec!["chat-a".to_string()]);
}

#[test]
fn sweep_once_retries_ledger_load_failure_issue_1326() {
    recovery_retries_failure(false);
}

#[test]
fn sweep_once_retries_ledger_persist_failure_issue_1326() {
    recovery_retries_failure(true);
}

fn recovery_retries_failure(persist_failure: bool) {
    let fixture = Fixture::new(if persist_failure { "persist" } else { "load" });
    for handle in ["chat-a", "chat-b"] {
        fixture.seed(handle, "other-boot", &["p1"], &["p2"]);
    }
    let broken_ledger = prompt_ledger::ledger_path(&fixture.dir, "chat-b");
    let failure = persist_failure.then(prompt_ledger::ForcePersistFailGuard::enable);
    if !persist_failure {
        std::fs::create_dir_all(broken_ledger.parent().unwrap()).unwrap();
        std::fs::write(&broken_ledger, "malformed ledger").unwrap();
        assert!(prompt_ledger::try_load(&fixture.store, &fixture.dir, "chat-b").is_err());
    }
    let first = super::orphan_sweep::sweep_once(&fixture.store, &fixture.dir, "this-boot");
    drop(failure);
    assert!(!first.complete);
    if persist_failure {
        assert!(first.recovered_handles.is_empty());
    } else {
        std::fs::remove_file(&broken_ledger).unwrap();
        assert_eq!(first.recovered_handles, vec!["chat-a".to_string()]);
    }
    let pending = fixture.ledger("chat-b");
    assert_eq!(pending.entry("p1").unwrap().phase, PromptPhase::Dispatching);
    assert_eq!(fixture.notes("chat-b"), Vec::<String>::new());
    let second = super::orphan_sweep::sweep_once(&fixture.store, &fixture.dir, "this-boot");
    assert!(second.complete);
    let recovered = [first.recovered_handles, second.recovered_handles].concat();
    assert_eq!(recovered, vec!["chat-a".to_string(), "chat-b".to_string()]);
    for handle in ["chat-a", "chat-b"] {
        let ledger = fixture.ledger(handle);
        assert_eq!(ledger.entry("p1").unwrap().phase, PromptPhase::Interrupted);
        assert_eq!(ledger.entry("p2").unwrap().phase, PromptPhase::Queued);
        assert_eq!(fixture.notes(handle), vec![NOTE.to_owned()]);
    }
    let third = super::orphan_sweep::sweep_once(&fixture.store, &fixture.dir, "this-boot");
    assert!(third.complete);
    assert!(third.recovered_handles.is_empty());
}

#[test]
fn running_chat_without_dispatching_prompt_is_recovered_issue_1439() {
    let fixture = Fixture::new("stale-running");
    let mut task = crate::test_support::fix_login_task();
    task.set_skip_interactive_agent(true);
    task.live_status = Some(LiveObservation::new(
        LiveStatusKind::AgentRunning,
        "Agent working",
    ));
    task.live_status_observed_at = Some(std::time::SystemTime::now());
    let handle = task.qualified_handle();
    let registry = crate::test_support::context_with_tasks(&["web"], vec![task]).registry;
    fixture.store.save(&registry).expect("seed registry");

    let recovered = recover_interrupted_prompts(&fixture.store, &fixture.dir, "this-boot");
    assert!(recovered.complete);
    assert_eq!(recovered.recovered_handles, vec![handle]);
}

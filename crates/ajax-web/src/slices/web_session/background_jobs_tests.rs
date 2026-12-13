use super::background_jobs::{
    hold_with_active_runs, probe, read_background, BackgroundLevel, Step, END_DEBOUNCE,
    IDLE_POLL_EVERY, POLL_EVERY, POLL_MAX_AGE, SCAN_TTL,
};
use super::delegate_runs::has_active_runs;
use super::session_activity::{SessionActivity, SessionActivityReporter};
use super::task_session_directory::TaskSessionDirectory;
use super::test_support::scratch_dir;
use super::{SessionServerEvent, SessionStorage};
use ajax_core::models::{LiveObservation, LiveStatusKind};
use ajax_core::registry::{DelegateAccess, DelegateRun, DelegateRunState};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

fn prompt() -> SessionServerEvent {
    SessionServerEvent::PromptAccepted {
        client_message_id: "c1".to_string(),
    }
}

fn turn_end() -> SessionServerEvent {
    turn_end_with("end_turn")
}

fn turn_end_with(stop_reason: &str) -> SessionServerEvent {
    SessionServerEvent::TurnEnd {
        stop_reason: Some(stop_reason.to_string()),
    }
}

fn no_read() -> Option<bool> {
    panic!("the background level must not be read here")
}

fn apply(
    reporter: &mut SessionActivityReporter,
    event: &SessionServerEvent,
    probe: &mut dyn FnMut() -> Option<bool>,
) -> Option<SessionActivity> {
    let activity = reporter.activity_for_event_with_probe(event, probe)?;
    reporter.commit(activity);
    Some(activity)
}

fn read_at_turn_end(level: &mut BackgroundLevel, read: Option<bool>, now: Instant) -> Option<bool> {
    level.record_turn_end(read, now);
    read
}

fn tick(
    level: &mut BackgroundLevel,
    reporter: &mut SessionActivityReporter,
    root: Option<u32>,
    read: impl FnOnce() -> Option<bool>,
    now: Instant,
) -> Option<SessionActivity> {
    let turn_finished = reporter.turn_finished();
    let held = reporter.background_held();
    let activity = match level.step(root, turn_finished, held, now) {
        Step::Skip => return None,
        Step::Clear => reporter.set_background(false, SystemTime::now()),
        Step::Poll(_) => {
            let next = level.record_poll(read(), held, now);
            if next == held {
                return None;
            }
            reporter.set_background(next, SystemTime::now())
        }
    }?;
    reporter.commit(activity);
    Some(activity)
}

fn turn_ended_with_shell(
    level: &mut BackgroundLevel,
    reporter: &mut SessionActivityReporter,
    at: Instant,
) {
    apply(reporter, &prompt(), &mut || Some(false));
    let activity = apply(reporter, &turn_end(), &mut || {
        read_at_turn_end(level, Some(true), at)
    });
    assert_eq!(activity, Some(SessionActivity::BackgroundRunning));
}

#[test]
fn a_session_that_never_ran_a_turn_never_reports_background_or_polls() {
    let start = Instant::now();
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();

    for step in 0..10 {
        let at = start + POLL_EVERY * step;
        assert_eq!(
            tick(&mut level, &mut reporter, Some(1), no_read, at),
            None,
            "an idle root has no turn to hold"
        );
    }
    assert_eq!(
        reporter.set_background(true, SystemTime::now()),
        None,
        "an idle root never carries the level"
    );
    assert!(!reporter.background_held());
}

#[test]
fn turn_end_with_a_live_shell_reports_background_as_the_first_activity() {
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    apply(&mut reporter, &prompt(), &mut || Some(false));

    let mut reported = Vec::new();
    let mut probes = 0;
    let at = Instant::now();
    reported.extend(apply(&mut reporter, &turn_end(), &mut || {
        probes += 1;
        read_at_turn_end(&mut level, Some(true), at)
    }));

    assert_eq!(reported.first(), Some(&SessionActivity::BackgroundRunning));
    assert_eq!(probes, 1);
    assert_eq!(
        SessionActivity::BackgroundRunning.observation(),
        LiveObservation::new(LiveStatusKind::AgentRunning, "Background work running")
    );
    assert!(reporter.background_held());
}

#[test]
fn a_cancelled_or_failed_turn_reads_the_level() {
    let mut reporter = SessionActivityReporter::default();
    apply(&mut reporter, &prompt(), &mut || Some(false));
    let probes = Cell::new(0);
    let cancelled = apply(&mut reporter, &turn_end_with("cancelled"), &mut || {
        probes.set(probes.get() + 1);
        Some(false)
    });
    assert_eq!(cancelled, Some(SessionActivity::TurnEnded));
    assert_eq!(probes.get(), 1, "a cancelled turn is a finished turn");

    let mut reporter = SessionActivityReporter::default();
    apply(&mut reporter, &prompt(), &mut || Some(false));
    let failed_probes = Cell::new(0);
    let failed = apply(&mut reporter, &turn_end_with("error"), &mut || {
        failed_probes.set(failed_probes.get() + 1);
        Some(false)
    });
    assert_eq!(failed, Some(SessionActivity::TurnFailed));
    assert_eq!(failed_probes.get(), 1, "a failed turn is a finished turn");
}

#[test]
fn prompt_and_turn_end_applied_back_to_back_read_the_level_once() {
    let mut reporter = SessionActivityReporter::default();
    let probes = Cell::new(0);
    let mut probe = || {
        probes.set(probes.get() + 1);
        Some(true)
    };

    assert_eq!(
        apply(&mut reporter, &prompt(), &mut probe),
        Some(SessionActivity::TurnStarted)
    );
    assert_eq!(
        apply(&mut reporter, &turn_end(), &mut probe),
        Some(SessionActivity::BackgroundRunning)
    );
    assert_eq!(probes.get(), 1);
}

#[test]
fn a_failed_turn_keeps_a_held_level_running() {
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    let at = Instant::now();
    turn_ended_with_shell(&mut level, &mut reporter, at);

    assert_eq!(
        apply(&mut reporter, &turn_end_with("error"), &mut || Some(true)),
        None,
        "the live background work keeps reporting running"
    );
    assert_eq!(
        reporter.set_background(false, SystemTime::now()),
        Some(SessionActivity::TurnFailed)
    );
}

#[test]
fn a_settled_root_polls_an_unheld_level_and_reports_a_shell_started_after_the_turn() {
    let start = Instant::now();
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    apply(&mut reporter, &prompt(), &mut || Some(false));
    let ended = apply(&mut reporter, &turn_end(), &mut || {
        read_at_turn_end(&mut level, Some(false), start)
    });
    assert_eq!(ended, Some(SessionActivity::TurnEnded));

    assert_eq!(
        tick(
            &mut level,
            &mut reporter,
            Some(1),
            || Some(false),
            start + Duration::from_millis(1)
        ),
        None
    );
    assert_eq!(
        tick(
            &mut level,
            &mut reporter,
            Some(1),
            || Some(true),
            start + Duration::from_millis(1) + IDLE_POLL_EVERY
        ),
        Some(SessionActivity::BackgroundRunning)
    );
    assert!(reporter.background_held());
}

#[test]
fn polls_are_spaced_by_the_idle_cadence_when_unheld_and_the_poll_cadence_when_held() {
    let start = Instant::now();
    let step = Duration::from_millis(100);

    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    apply(&mut reporter, &prompt(), &mut || Some(false));
    apply(&mut reporter, &turn_end(), &mut || {
        read_at_turn_end(&mut level, Some(false), start)
    });
    let unheld = RefCell::new(Vec::new());
    for ticks in 1..=120u32 {
        let at = start + step * ticks;
        tick(
            &mut level,
            &mut reporter,
            Some(1),
            || {
                unheld.borrow_mut().push(at);
                Some(false)
            },
            at,
        );
    }
    let unheld = unheld.into_inner();
    assert!(
        unheld.len() >= 2,
        "an unheld settled root polls: {unheld:?}"
    );
    assert!(
        unheld
            .windows(2)
            .all(|pair| pair[1] - pair[0] == IDLE_POLL_EVERY),
        "unheld polls are IDLE_POLL_EVERY apart: {unheld:?}"
    );

    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    turn_ended_with_shell(&mut level, &mut reporter, start);
    let held = RefCell::new(Vec::new());
    for ticks in 1..=120u32 {
        let at = start + step * ticks;
        tick(
            &mut level,
            &mut reporter,
            Some(1),
            || {
                held.borrow_mut().push(at);
                Some(true)
            },
            at,
        );
    }
    let held = held.into_inner();
    assert!(held.len() >= 2, "a held level polls: {held:?}");
    assert!(
        held.windows(2).all(|pair| pair[1] - pair[0] == POLL_EVERY),
        "held polls are POLL_EVERY apart: {held:?}"
    );
}

#[test]
fn an_unavailable_turn_end_read_keeps_a_held_level_held() {
    let start = Instant::now();
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    turn_ended_with_shell(&mut level, &mut reporter, start);

    let probes = Cell::new(0);
    let repeated = apply(&mut reporter, &turn_end(), &mut || {
        probes.set(probes.get() + 1);
        read_at_turn_end(&mut level, None, start + POLL_EVERY)
    });
    assert_eq!(probes.get(), 1);
    assert_eq!(
        repeated, None,
        "no evidence: the held level is not re-reported"
    );
    assert!(
        reporter.background_held(),
        "None must not clear a held level"
    );
}

#[test]
fn an_unavailable_turn_end_read_keeps_an_unheld_level_unheld() {
    let start = Instant::now();
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    apply(&mut reporter, &prompt(), &mut || Some(false));

    let ended = apply(&mut reporter, &turn_end(), &mut || {
        read_at_turn_end(&mut level, None, start)
    });
    assert_eq!(ended, Some(SessionActivity::TurnEnded));
    assert!(!reporter.background_held());
}

#[test]
fn held_level_ends_when_scans_fail_for_the_scan_ttl() {
    let start = Instant::now();
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    turn_ended_with_shell(&mut level, &mut reporter, start);

    let mut reported = Vec::new();
    for step in 1..=SCAN_TTL.as_secs() / POLL_EVERY.as_secs() {
        let at = start + POLL_EVERY * u32::try_from(step).unwrap();
        reported.push(tick(&mut level, &mut reporter, Some(1), || None, at));
    }

    let last = reported.pop().expect("polls ran");
    assert!(reported.iter().all(Option::is_none), "{reported:?}");
    assert_eq!(last, Some(SessionActivity::TurnEnded));
    assert!(!reporter.background_held());
}

#[test]
fn losing_the_client_ends_the_held_level_at_once() {
    let start = Instant::now();
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    turn_ended_with_shell(&mut level, &mut reporter, start);

    assert_eq!(
        tick(
            &mut level,
            &mut reporter,
            None,
            no_read,
            start + Duration::from_millis(1)
        ),
        Some(SessionActivity::TurnEnded),
        "no debounce: the work reads as ready at once"
    );
}

#[test]
fn a_shell_missing_for_less_than_the_debounce_keeps_the_level() {
    let start = Instant::now();
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    turn_ended_with_shell(&mut level, &mut reporter, start);

    for secs in [2, 4] {
        assert_eq!(
            tick(
                &mut level,
                &mut reporter,
                Some(1),
                || Some(false),
                start + Duration::from_secs(secs)
            ),
            None,
            "{secs}s unseen is inside the debounce"
        );
    }
    assert_eq!(
        tick(
            &mut level,
            &mut reporter,
            Some(1),
            || Some(false),
            start + END_DEBOUNCE + Duration::from_secs(1)
        ),
        Some(SessionActivity::TurnEnded),
        "past the debounce the level clears"
    );
}

#[test]
fn a_new_turn_clears_the_level_before_the_next_turn_ends() {
    let start = Instant::now();
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    turn_ended_with_shell(&mut level, &mut reporter, start);

    let started = apply(&mut reporter, &prompt(), &mut no_read);
    assert_eq!(started, Some(SessionActivity::TurnStarted));
    assert!(!reporter.background_held());

    let ended = apply(&mut reporter, &turn_end(), &mut || {
        read_at_turn_end(&mut level, Some(false), start + POLL_EVERY)
    });
    assert_eq!(
        ended,
        Some(SessionActivity::TurnEnded),
        "the follow-up turn ends Response ready, never Background work running in between"
    );
}

#[test]
fn a_turn_end_without_a_prompt_read_reads_the_level_and_reports_background() {
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    let at = Instant::now();
    let probes = Cell::new(0);

    let mut reported = Vec::new();
    reported.extend(apply(&mut reporter, &turn_end(), &mut || {
        probes.set(probes.get() + 1);
        read_at_turn_end(&mut level, Some(true), at)
    }));

    assert_eq!(
        probes.get(),
        1,
        "the turn end is the read, with no turn start seen"
    );
    assert_eq!(reported.first(), Some(&SessionActivity::BackgroundRunning));
    assert!(reporter.background_held());
}

#[test]
fn a_second_turn_end_without_a_prompt_clears_the_stale_level() {
    let start = Instant::now();
    let mut reporter = SessionActivityReporter::default();
    let mut level = BackgroundLevel::default();
    turn_ended_with_shell(&mut level, &mut reporter, start);

    let probes = Cell::new(0);
    let ended = apply(&mut reporter, &turn_end(), &mut || {
        probes.set(probes.get() + 1);
        read_at_turn_end(&mut level, Some(false), start + POLL_EVERY)
    });

    assert_eq!(probes.get(), 1, "a repeated turn end reads the level again");
    assert_eq!(ended, Some(SessionActivity::TurnEnded));
    assert!(!reporter.background_held());
}

#[test]
fn a_failed_level_read_never_reports_a_background_level_for_a_missing_root() {
    assert_eq!(probe(None, POLL_MAX_AGE), Some(false));
}

#[test]
fn a_missing_agent_pid_reads_as_no_background_work_in_docker_mode_too() {
    assert_eq!(
        crate::adapters::program::with_test_sandbox(true, || {
            read_background(None, Some(Path::new("/w")), Duration::ZERO)
        }),
        Some(false)
    );
}

fn run_row(task_handle: &str, run_id: &str, state: DelegateRunState) -> DelegateRun {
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
        access: DelegateAccess::Write,
        resources: vec![],
        group_id: None,
        node_key: None,
        depends_on: vec![],
        state,
        report_path: None,
        artifacts_json: "{}".to_string(),
        deadline_unix_ms: None,
        budget_seconds: None,
        created_unix_ms: 0,
        updated_unix_ms: 0,
    }
}

#[test]
fn queued_or_running_delegate_runs_hold_the_parent_background() {
    let dir = scratch_dir("background-jobs-runs");
    let directory = TaskSessionDirectory::new(SessionStorage::under(dir.clone()));
    let parent = "task-one";
    let store = directory.storage.registry_store();

    assert!(!has_active_runs(&directory.storage, parent));
    assert_eq!(hold_with_active_runs(Some(false), true), Some(true));
    assert_eq!(hold_with_active_runs(Some(true), false), Some(true));
    assert_eq!(hold_with_active_runs(Some(false), false), Some(false));
    assert_eq!(hold_with_active_runs(None, false), None);

    store
        .create_delegate_run(&run_row(parent, "run-a", DelegateRunState::Queued))
        .expect("insert a queued run");
    assert!(has_active_runs(&directory.storage, parent));

    store
        .update_delegate_run_state("run-a", DelegateRunState::Completed, None, 0, None)
        .expect("complete the queued run");
    assert!(!has_active_runs(&directory.storage, parent));

    store
        .create_delegate_run(&run_row(parent, "run-b", DelegateRunState::Running))
        .expect("insert a running run");
    assert!(has_active_runs(&directory.storage, parent));

    store
        .update_delegate_run_state("run-b", DelegateRunState::Failed, None, 0, None)
        .expect("fail the running run");
    store
        .create_delegate_run(&run_row(parent, "run-c", DelegateRunState::Cancelled))
        .expect("insert a cancelled run");
    assert!(!has_active_runs(&directory.storage, parent));

    store
        .create_delegate_run(&run_row("task-two", "run-d", DelegateRunState::Queued))
        .expect("insert another parent's queued run");
    assert!(!has_active_runs(&directory.storage, parent));

    let _ = std::fs::remove_dir_all(&dir);
}

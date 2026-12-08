use super::test_support::{fake_acp_fixture, scratch_dir, BlockingSessionDirectory};
use super::SessionActivity::{BackgroundRunning, TurnEnded};
use super::{record_session_activity, SessionActivity};
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use ajax_core::commands::CommandContext;
use ajax_core::models::AgentClient;
use ajax_core::registry::{InMemoryRegistry, Registry};
use ajax_core::ui_state::{derive_operator_status, TaskStatus};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime},
};

type SharedContext = Arc<Mutex<CommandContext<InMemoryRegistry>>>;

const POLL: Duration = Duration::from_millis(50);
const AFTER_TURN_ARGS: &[&str] = &["--background-shell-after-turn"];
type FixtureMode<'a> = (&'a str, &'a [&'a str], &'a str, u64, Option<bool>);

fn wait_for_within(
    reported: &Mutex<Vec<SessionActivity>>,
    within: Duration,
    found: impl Fn(&[SessionActivity]) -> bool,
) -> Vec<SessionActivity> {
    let deadline = Instant::now() + within;
    loop {
        let snapshot = reported.lock().expect("reported lock").clone();
        if found(&snapshot) {
            return snapshot;
        }
        assert!(Instant::now() < deadline, "timed out with {snapshot:?}");
        thread::sleep(POLL);
    }
}

fn turn_ended_after_background(activity: &[SessionActivity]) -> bool {
    let background = activity
        .iter()
        .position(|reported| *reported == BackgroundRunning);
    background.is_some_and(|at| activity[at..].contains(&TurnEnded))
}

fn task_status(context: &SharedContext, handle: &str) -> TaskStatus {
    let context = context.lock().expect("context lock");
    let task = context
        .registry
        .list_tasks()
        .into_iter()
        .find(|task| task.qualified_handle() == handle)
        .expect("task");
    derive_operator_status(task).status
}

#[test]
fn background_jobs_live_reports_the_activity_timeline_for_each_fixture_mode() {
    let cases: [FixtureMode; 3] = [
        (
            "held",
            &["--background-shell"],
            "start background work",
            15,
            Some(false),
        ),
        ("plain", &[], "plain turn", 15, None),
        (
            "after-turn",
            AFTER_TURN_ARGS,
            "start background work after the turn",
            30,
            Some(true),
        ),
    ];
    for (label, extra_args, prompt, within_secs, turn_ended_first) in cases {
        let within = Duration::from_secs(within_secs);
        let mut task = crate::test_support::fix_login_task();
        task.set_skip_interactive_agent(true);
        let handle = task.qualified_handle();
        let context = crate::test_support::context_with_tasks(&["web"], vec![task]);
        let context = Arc::new(Mutex::new(context));
        let dir = scratch_dir(label);
        let directory = BlockingSessionDirectory::new(dir.clone());
        let reported = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&reported);
        let ctx = Arc::clone(&context);
        directory.inner().set_report_session_activity(Arc::new(
            move |qualified_handle, activity| {
                let recorded = record_session_activity(
                    &mut ctx.lock().expect("context lock"),
                    qualified_handle,
                    activity,
                    SystemTime::now(),
                )
                .is_ok();
                sink.lock().expect("reported lock").push(activity);
                recorded
            },
        ));
        with_test_acp_program(&fake_acp_fixture(), || {
            with_test_acp_extra_args(extra_args, || {
                directory
                    .acquire(&handle, &dir, "auto", AgentClient::Cursor)
                    .expect("acquire");
                directory
                    .submit_prompt(&handle, prompt.to_string())
                    .expect("submit prompt");
            });
            let Some(turn_ended_first) = turn_ended_first else {
                let seen = wait_for_within(&reported, within, |seen| seen.contains(&TurnEnded));
                assert!(!seen.contains(&BackgroundRunning));
                assert_ne!(task_status(&context, &handle), TaskStatus::Running);
                return;
            };
            let seen = wait_for_within(&reported, within, |seen| seen.contains(&BackgroundRunning));
            let position = seen
                .iter()
                .position(|activity| *activity == BackgroundRunning);
            let at = position.expect("background position");
            assert_eq!(seen[..at].contains(&TurnEnded), turn_ended_first);
            assert_eq!(task_status(&context, &handle), TaskStatus::Running);
            let seen = wait_for_within(&reported, within, turn_ended_after_background);
            assert!(turn_ended_after_background(&seen));
            assert_ne!(task_status(&context, &handle), TaskStatus::Running);
        });
        drop(directory);
        let _ = std::fs::remove_dir_all(dir);
    }
}

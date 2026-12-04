use super::{acp_execution_map, ReportSessionActivity, SessionError};
use ajax_core::{
    acp_execution_state::{AcpExecutionEvent, FailureKind, RootTurnState},
    adapters::acp_launch_for_agent,
    agent_status::{reduce_agent_status, ParentPhase, ReduceInput},
    commands::CommandContext,
    live,
    models::{LiveObservation, LiveStatusKind, TaskId},
    registry::Registry,
};
use std::time::SystemTime;

const ROOT_RUN_ID: &str = "acp-session";
const BACKGROUND_RUN_ID: &str = "background";
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionActivity {
    TurnStarted,
    AwaitingOperator,
    TurnEnded,
    TurnFailed,
    RateLimited,
    CommandRunning,
    TestsRunning,
    AwaitingInput,
    BackgroundRunning,
}

impl SessionActivity {
    pub(super) fn observation(self) -> LiveObservation {
        match self {
            Self::TurnStarted => {
                LiveObservation::new(LiveStatusKind::AgentRunning, "Agent working")
            }
            Self::AwaitingOperator => {
                LiveObservation::new(LiveStatusKind::WaitingForApproval, "Waiting for approval")
            }
            Self::TurnEnded => LiveObservation::new(LiveStatusKind::Done, "Response ready"),
            Self::TurnFailed => LiveObservation::new(LiveStatusKind::Blocked, "Agent stopped"),
            Self::RateLimited => LiveObservation::new(LiveStatusKind::RateLimited, "Rate limited"),
            Self::CommandRunning => {
                LiveObservation::new(LiveStatusKind::CommandRunning, "Running command")
            }
            Self::TestsRunning => {
                LiveObservation::new(LiveStatusKind::TestsRunning, "Running tests")
            }
            Self::AwaitingInput => {
                LiveObservation::new(LiveStatusKind::WaitingForInput, "Waiting for input")
            }
            Self::BackgroundRunning => LiveObservation::new(
                LiveStatusKind::AgentRunning,
                ajax_core::ui_state::SUMMARY_BACKGROUND_WORK_RUNNING,
            ),
        }
    }
}

pub fn record_session_activity<R: Registry>(
    context: &mut CommandContext<R>,
    qualified_handle: &str,
    activity: SessionActivity,
    now: SystemTime,
) -> Result<(), SessionError> {
    let task_id: TaskId = context
        .registry
        .list_tasks()
        .into_iter()
        .find(|task| task.qualified_handle() == qualified_handle)
        .filter(|task| {
            task.skip_interactive_agent() && acp_launch_for_agent(task.selected_agent).is_some()
        })
        .map(|task| task.id.clone())
        .ok_or_else(|| {
            SessionError::protocol(format!("no ACP-capable task for {qualified_handle}"))
        })?;

    let task = context
        .registry
        .get_task_mut(&task_id)
        .ok_or_else(|| SessionError::protocol(format!("task disappeared: {qualified_handle}")))?;

    live::apply_authoritative_observation_at(task, activity.observation(), now);
    Ok(())
}

pub(crate) const ACTIVITY_REPORT_MAX_ATTEMPTS: usize = 3;

pub(crate) fn try_report_session_activity(
    report: &Option<ReportSessionActivity>,
    qualified_handle: &str,
    activity: SessionActivity,
) -> Result<(), SessionError> {
    let Some(report) = report else {
        return Ok(());
    };
    if super::session_cleanup::is_browser_chat_handle(qualified_handle) {
        return Ok(());
    }
    for _ in 0..ACTIVITY_REPORT_MAX_ATTEMPTS {
        if report(qualified_handle, activity) {
            return Ok(());
        }
    }
    Err(SessionError::persist(format!(
        "task activity report failed after {ACTIVITY_REPORT_MAX_ATTEMPTS} attempts ({activity:?})"
    )))
}

pub(crate) fn first_attach_activity(
    persisted_running: bool,
    deferred_pending: bool,
    shim_adoptable: bool,
) -> Option<SessionActivity> {
    (persisted_running && !deferred_pending && !shim_adoptable)
        .then_some(SessionActivity::TurnFailed)
}

pub(crate) fn activity_report_transcript_error(error: &SessionError) -> String {
    format!("task activity report failed: {error}")
}

#[derive(Debug, Default)]
pub(crate) struct SessionActivityReporter {
    state: ajax_core::acp_execution_state::AcpExecutionState,
    background: bool,
    last: Option<SessionActivity>,
}

impl SessionActivityReporter {
    #[cfg(test)]
    pub(crate) fn activity_for_event(
        &mut self,
        event: &super::SessionServerEvent,
    ) -> Option<SessionActivity> {
        self.activity_for_event_with_probe(event, &mut || Some(false))
    }

    pub(crate) fn activity_for_event_with_probe(
        &mut self,
        event: &super::SessionServerEvent,
        probe: &mut dyn FnMut() -> Option<bool>,
    ) -> Option<SessionActivity> {
        let in_flight = self.turn_running();
        let now = SystemTime::now();
        self.state
            .apply(acp_execution_map::execution_event(event, in_flight), now);
        if self.turn_running() {
            self.set_background_child(false, now);
        }
        if (matches!(event, super::SessionServerEvent::TurnEnd { .. }) || in_flight)
            && self.turn_finished()
        {
            if let Some(held) = probe() {
                self.set_background_child(held, now);
            }
        }
        self.reduce_activity(now)
    }

    fn turn_running(&self) -> bool {
        self.state.turn() == RootTurnState::Running
    }

    pub(crate) fn turn_finished(&self) -> bool {
        matches!(
            self.state.turn(),
            RootTurnState::Settled | RootTurnState::Cancelled | RootTurnState::Failed(_)
        )
    }

    pub(crate) fn activity_for_rate_limit(&mut self) -> Option<SessionActivity> {
        let now = SystemTime::now();
        self.state.apply(AcpExecutionEvent::TurnRateLimited, now);
        self.reduce_activity(now)
    }

    pub(crate) fn background_held(&self) -> bool {
        self.background
    }

    pub(crate) fn last_reported(&self) -> Option<SessionActivity> {
        self.last
    }

    pub(crate) fn last_reported_running(&self) -> bool {
        matches!(
            self.last,
            Some(
                SessionActivity::TurnStarted
                    | SessionActivity::CommandRunning
                    | SessionActivity::TestsRunning
                    | SessionActivity::BackgroundRunning
            )
        )
    }

    pub(crate) fn set_background(
        &mut self,
        held: bool,
        now: SystemTime,
    ) -> Option<SessionActivity> {
        self.set_background_child(held && self.turn_finished(), now);
        self.reduce_activity(now)
    }

    fn set_background_child(&mut self, held: bool, now: SystemTime) {
        if held == self.background {
            return;
        }
        let run_id = BACKGROUND_RUN_ID.to_string();
        let event = if held {
            AcpExecutionEvent::ChildStarted {
                run_id,
                completion_holding: true,
            }
        } else {
            AcpExecutionEvent::ChildEnded {
                run_id,
                completion_holding: true,
            }
        };
        self.state.apply(event, now);
        self.background = held;
    }

    fn reduce_activity(&self, now: SystemTime) -> Option<SessionActivity> {
        let projection = reduce_agent_status(ReduceInput {
            now,
            primary_run_id: ROOT_RUN_ID.to_string(),
            process_liveness: None,
            observations: &self.state.observations(ROOT_RUN_ID, now),
        });

        if projection.phase == ParentPhase::Unknown {
            return None;
        }

        let held = matches!(
            projection.phase,
            ParentPhase::CompletedLocallyChildrenActive | ParentPhase::WaitingOnDelegated
        );
        let activity = match (held, self.state.turn()) {
            (_, RootTurnState::Failed(FailureKind::RateLimited)) => SessionActivity::RateLimited,
            (
                true,
                RootTurnState::Settled | RootTurnState::Cancelled | RootTurnState::Failed(_),
            ) => SessionActivity::BackgroundRunning,
            _ => match projection.live.kind {
                LiveStatusKind::AgentRunning => SessionActivity::TurnStarted,
                LiveStatusKind::CommandRunning => SessionActivity::CommandRunning,
                LiveStatusKind::TestsRunning => SessionActivity::TestsRunning,
                LiveStatusKind::WaitingForApproval => SessionActivity::AwaitingOperator,
                LiveStatusKind::WaitingForInput => SessionActivity::AwaitingInput,
                LiveStatusKind::Done => SessionActivity::TurnEnded,
                LiveStatusKind::Blocked | LiveStatusKind::CommandFailed => {
                    SessionActivity::TurnFailed
                }
                _ => return None,
            },
        };
        if self.last == Some(activity) {
            return None;
        }
        Some(activity)
    }

    pub(crate) fn reset_turn(&mut self) {
        self.state = Default::default();
        self.background = false;
    }

    pub(crate) fn commit(&mut self, activity: SessionActivity) {
        if activity == SessionActivity::TurnStarted && self.state.turn() != RootTurnState::Running {
            let now = SystemTime::now();
            self.state.apply(AcpExecutionEvent::PromptAccepted, now);
            self.set_background_child(false, now);
        }
        self.last = Some(activity);
    }

    #[cfg(test)]
    fn observe(&mut self, event: &super::SessionServerEvent) -> Option<SessionActivity> {
        let activity = self.activity_for_event(event)?;
        self.commit(activity);
        Some(activity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slices::web_session::SessionServerEvent;
    use crate::test_support;
    use ajax_core::ui_state::{derive_operator_status, TaskStatus};

    fn provisioned_context(
    ) -> ajax_core::commands::CommandContext<ajax_core::registry::InMemoryRegistry> {
        let mut task = test_support::fix_login_task();
        task.set_skip_interactive_agent(true);
        test_support::context_with_tasks(&["web"], vec![task])
    }

    fn status_of(
        context: &ajax_core::commands::CommandContext<ajax_core::registry::InMemoryRegistry>,
    ) -> TaskStatus {
        let task = context
            .registry
            .list_tasks()
            .into_iter()
            .find(|task| task.qualified_handle() == "web/fix-login")
            .expect("task");
        derive_operator_status(task).status
    }

    #[test]
    fn a_turn_in_flight_makes_the_task_read_as_running() {
        let mut context = provisioned_context();

        record_session_activity(
            &mut context,
            "web/fix-login",
            SessionActivity::TurnStarted,
            SystemTime::now(),
        )
        .expect("recorded");

        assert_eq!(status_of(&context), TaskStatus::Running);
    }

    #[test]
    fn an_ask_makes_the_task_read_as_waiting() {
        let mut context = provisioned_context();

        record_session_activity(
            &mut context,
            "web/fix-login",
            SessionActivity::AwaitingOperator,
            SystemTime::now(),
        )
        .expect("recorded");

        assert_eq!(status_of(&context), TaskStatus::Waiting);
    }

    #[test]
    fn the_turn_ending_clears_the_running_state() {
        let mut context = provisioned_context();
        record_session_activity(
            &mut context,
            "web/fix-login",
            SessionActivity::TurnStarted,
            SystemTime::now(),
        )
        .expect("started");

        record_session_activity(
            &mut context,
            "web/fix-login",
            SessionActivity::TurnEnded,
            SystemTime::now(),
        )
        .expect("ended");

        assert_ne!(status_of(&context), TaskStatus::Running);
    }

    #[test]
    fn an_error_outside_a_turn_is_not_a_stopped_agent() {
        assert_eq!(
            reporter().observe(&SessionServerEvent::Error {
                message: "model not advertised".to_string(),
            }),
            None
        );
    }

    #[test]
    fn an_error_during_a_turn_stops_the_agent() {
        let mut reporter = reporter();
        reporter.observe(&SessionServerEvent::PromptAccepted {
            client_message_id: "c1".to_string(),
        });

        assert_eq!(
            reporter.observe(&SessionServerEvent::Error {
                message: "ACP process exited".to_string(),
            }),
            Some(SessionActivity::TurnFailed)
        );
    }

    #[test]
    fn an_unchanged_state_reports_once() {
        let mut reporter = reporter();
        let accepted = SessionServerEvent::PromptAccepted {
            client_message_id: "c1".to_string(),
        };

        assert_eq!(
            reporter.observe(&accepted),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(reporter.observe(&accepted), None);
    }

    #[test]
    fn an_interactive_task_refuses_acp_evidence() {
        let mut context =
            test_support::context_with_tasks(&["web"], vec![test_support::fix_login_task()]);

        let error = record_session_activity(
            &mut context,
            "web/fix-login",
            SessionActivity::TurnStarted,
            SystemTime::now(),
        )
        .unwrap_err();

        assert!(error.to_string().contains("no ACP-capable task"), "{error}");
    }

    fn reporter() -> SessionActivityReporter {
        SessionActivityReporter::default()
    }

    #[test]
    fn prompt_acceptance_is_the_turn_starting() {
        assert_eq!(
            reporter().observe(&SessionServerEvent::PromptAccepted {
                client_message_id: "c1".to_string(),
            }),
            Some(SessionActivity::TurnStarted)
        );
    }

    #[test]
    fn an_ask_is_an_actionable_wait_and_its_answer_resumes_work() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&SessionServerEvent::PermissionRequest {
                request_id: "p1".to_string(),
                title: None,
                detail: None,
            }),
            Some(SessionActivity::AwaitingOperator)
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::PermissionResolved {
                request_id: "p1".to_string(),
                approved: true,
            }),
            Some(SessionActivity::TurnStarted)
        );
    }

    #[test]
    fn a_turn_ends_done_and_an_errored_turn_ends_blocked() {
        assert_eq!(
            reporter().observe(&SessionServerEvent::TurnEnd {
                stop_reason: Some("end_turn".to_string()),
            }),
            Some(SessionActivity::TurnEnded)
        );
        assert_eq!(
            reporter().observe(&SessionServerEvent::TurnEnd {
                stop_reason: Some("Error".to_string()),
            }),
            Some(SessionActivity::TurnFailed)
        );
    }

    #[test]
    fn detail_inside_a_turn_reports_nothing() {
        assert_eq!(
            reporter().observe(&SessionServerEvent::ToolCall {
                call_id: "c1".to_string(),
                title: "Read".to_string(),
                kind: "read".to_string(),
                status: "in_progress".to_string(),
                locations: Vec::new(),
                content: Vec::new(),
            }),
            None
        );
    }

    fn observe_with_probe(
        reporter: &mut SessionActivityReporter,
        event: &SessionServerEvent,
        probe: &mut dyn FnMut() -> Option<bool>,
    ) -> Option<SessionActivity> {
        let activity = reporter.activity_for_event_with_probe(event, probe)?;
        reporter.commit(activity);
        Some(activity)
    }

    fn failed_turn_end() -> SessionServerEvent {
        SessionServerEvent::TurnEnd {
            stop_reason: Some("Error".to_string()),
        }
    }

    #[test]
    fn a_failed_turn_with_live_background_work_keeps_running() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );

        let event = failed_turn_end();
        assert_eq!(
            observe_with_probe(&mut reporter, &event, &mut || Some(true)),
            Some(SessionActivity::BackgroundRunning)
        );

        assert_eq!(
            reporter.set_background(false, SystemTime::now()),
            Some(SessionActivity::TurnFailed)
        );
    }

    #[test]
    fn an_error_mid_turn_with_live_background_work_keeps_running() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );

        let event = SessionServerEvent::Error {
            message: "ACP process exited".to_string(),
        };
        assert_eq!(
            observe_with_probe(&mut reporter, &event, &mut || Some(true)),
            Some(SessionActivity::BackgroundRunning)
        );

        assert_eq!(
            reporter.set_background(false, SystemTime::now()),
            Some(SessionActivity::TurnFailed)
        );
    }

    #[test]
    fn a_failed_turn_without_background_work_fails() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );

        let event = failed_turn_end();
        assert_eq!(
            observe_with_probe(&mut reporter, &event, &mut || Some(false)),
            Some(SessionActivity::TurnFailed)
        );
    }

    fn prompt() -> SessionServerEvent {
        SessionServerEvent::PromptAccepted {
            client_message_id: "c1".to_string(),
        }
    }

    fn tool(call_id: &str, title: &str, kind: &str) -> SessionServerEvent {
        SessionServerEvent::ToolCall {
            call_id: call_id.to_string(),
            title: title.to_string(),
            kind: kind.to_string(),
            status: "in_progress".to_string(),
            locations: Vec::new(),
            content: Vec::new(),
        }
    }

    #[test]
    fn a_running_execute_tool_is_command_running() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(
            reporter.observe(&tool("c1", "ls -la", "execute")),
            Some(SessionActivity::CommandRunning)
        );
    }

    #[test]
    fn a_running_test_tool_is_tests_running() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(
            reporter.observe(&tool("c1", "cargo test", "execute")),
            Some(SessionActivity::TestsRunning)
        );
    }

    #[test]
    fn an_elicitation_is_a_wait_for_input() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::ElicitationRequest {
                request_id: "e1".to_string(),
                message: "Which option?".to_string(),
                schema: serde_json::Value::Null,
            }),
            Some(SessionActivity::AwaitingInput)
        );
    }

    #[test]
    fn a_permission_over_a_command_waits_and_the_answer_resumes_it() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(
            reporter.observe(&tool("c1", "ls -la", "execute")),
            Some(SessionActivity::CommandRunning)
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::PermissionRequest {
                request_id: "p1".to_string(),
                title: None,
                detail: None,
            }),
            Some(SessionActivity::AwaitingOperator)
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::PermissionResolved {
                request_id: "p1".to_string(),
                approved: true,
            }),
            Some(SessionActivity::CommandRunning)
        );
    }

    #[test]
    fn a_cancelled_turn_ends_not_fails() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::TurnEnd {
                stop_reason: Some("cancelled".to_string()),
            }),
            Some(SessionActivity::TurnEnded)
        );
    }

    #[test]
    fn off_turn_events_report_nothing() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&SessionServerEvent::Message {
                role: "assistant".to_string(),
                text: "hi".to_string(),
                content_blocks: Vec::new(),
                item_id: String::new(),
                message_id: None,
            }),
            None
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::Error {
                message: "spawn failed".to_string(),
            }),
            None
        );
    }

    #[test]
    fn a_repeated_prompt_acceptance_reports_once() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(reporter.observe(&prompt()), None);
    }

    #[test]
    fn an_error_after_a_recovered_turn_fails_it() {
        let mut reporter = reporter();
        reporter.commit(SessionActivity::TurnStarted);
        assert_eq!(
            reporter.observe(&SessionServerEvent::Error {
                message: "boom".to_string(),
            }),
            Some(SessionActivity::TurnFailed)
        );
    }

    #[test]
    fn command_test_and_input_evidence_read_as_running_or_waiting() {
        let mut context = provisioned_context();
        record_session_activity(
            &mut context,
            "web/fix-login",
            SessionActivity::CommandRunning,
            SystemTime::now(),
        )
        .expect("recorded");

        assert_eq!(status_of(&context), TaskStatus::Running);

        let mut context = provisioned_context();
        record_session_activity(
            &mut context,
            "web/fix-login",
            SessionActivity::TestsRunning,
            SystemTime::now(),
        )
        .expect("recorded");

        assert_eq!(status_of(&context), TaskStatus::Running);

        let mut context = provisioned_context();
        record_session_activity(
            &mut context,
            "web/fix-login",
            SessionActivity::AwaitingInput,
            SystemTime::now(),
        )
        .expect("recorded");

        assert_eq!(status_of(&context), TaskStatus::Waiting);
    }

    #[test]
    fn a_running_status_starts_the_turn() {
        assert_eq!(
            reporter().observe(&SessionServerEvent::Status {
                state: "running".to_string(),
                detail: None,
            }),
            Some(SessionActivity::TurnStarted)
        );
    }

    #[test]
    fn an_uncorrelated_requires_action_never_invents_a_wait() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::Status {
                state: "requires_action".to_string(),
                detail: None,
            }),
            None
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::PermissionRequest {
                request_id: "p1".to_string(),
                title: None,
                detail: None,
            }),
            Some(SessionActivity::AwaitingOperator)
        );
    }

    #[test]
    fn an_idle_status_never_marks_the_turn_done() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::Status {
                state: "idle".to_string(),
                detail: None,
            }),
            None
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::TurnEnd {
                stop_reason: Some("end_turn".to_string()),
            }),
            Some(SessionActivity::TurnEnded)
        );
    }

    #[test]
    fn an_off_turn_idle_status_reports_nothing() {
        assert_eq!(
            reporter().observe(&SessionServerEvent::Status {
                state: "idle".to_string(),
                detail: None,
            }),
            None
        );
    }

    #[test]
    fn a_restart_settled_turn_does_not_resurrect_a_failure() {
        let mut reporter = reporter();
        assert_eq!(
            reporter.observe(&prompt()),
            Some(SessionActivity::TurnStarted)
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::Error {
                message: "ACP process exited".to_string(),
            }),
            Some(SessionActivity::TurnFailed)
        );

        reporter.reset_turn();
        reporter.commit(SessionActivity::TurnEnded);

        assert_eq!(
            reporter.observe(&SessionServerEvent::Error {
                message: "model not advertised".to_string(),
            }),
            None
        );
        assert_eq!(
            reporter.observe(&SessionServerEvent::Message {
                role: "agent".to_string(),
                text: "hi".to_string(),
                content_blocks: Vec::new(),
                item_id: String::new(),
                message_id: None,
            }),
            None
        );
    }

    #[test]
    fn a_still_running_status_reports_failed_only_when_the_shim_is_not_adoptable() {
        assert_eq!(
            first_attach_activity(true, false, false),
            Some(SessionActivity::TurnFailed)
        );
        assert_eq!(first_attach_activity(true, false, true), None);
        assert_eq!(first_attach_activity(true, true, false), None);
        assert_eq!(first_attach_activity(false, false, false), None);
    }

    #[test]
    fn browser_chat_handles_skip_the_activity_report() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        let report: ReportSessionActivity = std::sync::Arc::new(move |_handle, _activity| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            false
        });

        assert!(try_report_session_activity(
            &Some(report.clone()),
            "@browser:pi",
            SessionActivity::TurnEnded,
        )
        .is_ok());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        let error =
            try_report_session_activity(&Some(report), "web/fix-login", SessionActivity::TurnEnded)
                .unwrap_err();
        assert!(error.to_string().contains("task activity report failed"));
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            ACTIVITY_REPORT_MAX_ATTEMPTS
        );
    }
}

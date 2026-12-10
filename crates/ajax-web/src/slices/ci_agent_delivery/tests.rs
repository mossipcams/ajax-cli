use super::super::{
    test_support::{fake_acp_fixture, pump_until, scratch_dir, BlockingSessionDirectory},
    SessionServerEvent,
};
use crate::adapters::web_session_acp::{with_test_acp_extra_args, with_test_acp_program};
use ajax_core::{
    agent_notification::{AgentNotification, AgentNotificationDeliveryStatus, CiFailedCheck},
    commands::CommandContext,
    config::Config,
    models::{AgentClient, Task, TaskId},
    registry::{InMemoryRegistry, Registry},
    remediation::{CREATE_PR, FIX_CI},
};
use std::time::Duration;

#[test]
fn fresh_acp_session_delivers_without_prior_chat_attach() {
    let dir = scratch_dir("ci-delivery-fresh");
    let handle = "web/ci-delivery-fresh";
    let mut task = Task::new(
        TaskId::new("task-fresh"),
        "web",
        "ci-delivery-fresh",
        "CI",
        "ajax/ci",
        "main",
        &dir,
        "web-ci",
        "task",
        AgentClient::Cursor,
    );
    task.set_skip_interactive_agent(true);
    let notification = AgentNotification::CiFailed {
        episode_id: "ci-failed:task-fresh:99:abc:1".to_string(),
        task_id: task.id.clone(),
        pr_number: 99,
        head_sha: "abc".to_string(),
        failed_checks: vec![CiFailedCheck {
            name: "CI".to_string(),
            link: Some("https://github.test/actions/runs/1".to_string()),
            identity: Some("run:1".to_string()),
        }],
    };
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let status = directory
            .runtime_handle()
            .block_on(super::deliver(directory.inner(), &task, &notification))
            .unwrap();
        assert_eq!(status, AgentNotificationDeliveryStatus::Accepted);
        pump_until(&directory, handle, Duration::from_secs(5), |events| {
            events.iter().any(|event| {
                matches!(event, SessionServerEvent::Message { role, text, .. }
                    if role == "user" && text.contains("PR #99"))
            })
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn persisted_acp_resume_queues_once_behind_busy_turn() {
    let dir = scratch_dir("ci-delivery");
    let handle = "web/ci-delivery";
    let task = Task::new(
        TaskId::new("task-1"),
        "web",
        "ci-delivery",
        "CI",
        "ajax/ci",
        "main",
        &dir,
        "web-ci",
        "task",
        AgentClient::Cursor,
    );
    let notify = |pr| AgentNotification::CiFailed {
        episode_id: format!("ci-failed:task-1:{pr}:abc:1"),
        task_id: task.id.clone(),
        pr_number: pr,
        head_sha: "abc".to_string(),
        failed_checks: vec![CiFailedCheck {
            name: "CI".to_string(),
            link: Some("https://github.test/actions/runs/1".to_string()),
            identity: Some("run:1".to_string()),
        }],
    };
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            let first = BlockingSessionDirectory::new(dir.clone());
            first
                .acquire(handle, &dir, "auto", AgentClient::Cursor)
                .unwrap();
            first.release(handle);
            first.drop_session(handle);

            let resumed = BlockingSessionDirectory::new(dir.clone());
            let deliver = |notification| {
                resumed.runtime_handle().block_on(super::deliver(
                    resumed.inner(),
                    &task,
                    notification,
                ))
            };
            let first_notification = notify(41);
            let queued_notification = notify(42);
            assert_eq!(
                deliver(&first_notification).unwrap(),
                AgentNotificationDeliveryStatus::Accepted
            );
            assert_eq!(
                deliver(&queued_notification).unwrap(),
                AgentNotificationDeliveryStatus::Queued
            );
            resumed.cancel(handle, true).unwrap();
            pump_until(&resumed, handle, Duration::from_secs(5), |events| {
                events.iter().any(|event| {
                    matches!(event, SessionServerEvent::Message { role, text, .. }
                    if role == "user" && text.contains("PR #42"))
                })
            });
        })
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn chat_task_remediation_submits_brief_on_chat_queue_without_tmux() {
    let dir = scratch_dir("ci-remediation");
    let handle = "web/ci-remediation";
    let mut task = Task::new(
        TaskId::new("task-remediation"),
        "web",
        "ci-remediation",
        "CI",
        "ajax/ci",
        "main",
        &dir,
        "web-ci",
        "task",
        AgentClient::Cursor,
    );
    task.set_skip_interactive_agent(true);
    let mut registry = InMemoryRegistry::default();
    registry.create_task(task).unwrap();
    let context = CommandContext::new(Config::default(), registry);
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let outcome = directory
            .runtime_handle()
            .block_on(super::deliver_remediation(
                directory.inner(),
                &context,
                handle,
                FIX_CI,
                |_| Some("/skills/gh-fix-ci/SKILL.md".to_string()),
            ))
            .unwrap();
        assert_eq!(outcome.output, "fix-ci: skill brief sent to chat task");
        pump_until(&directory, handle, Duration::from_secs(5), |events| {
            events.iter().any(|event| {
                matches!(event, SessionServerEvent::Message { role, text, .. }
                    if role == "user" && text.contains("/skills/gh-fix-ci/SKILL.md"))
            })
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn chat_task_create_pr_submits_one_brief_on_chat_queue() {
    let dir = scratch_dir("ci-create-pr");
    let handle = "web/ci-create-pr";
    let mut task = Task::new(
        TaskId::new("task-create-pr"),
        "web",
        "ci-create-pr",
        "Create PR",
        "ajax/create-pr",
        "main",
        &dir,
        "web-create-pr",
        "task",
        AgentClient::Cursor,
    );
    task.set_skip_interactive_agent(true);
    let mut registry = InMemoryRegistry::default();
    registry.create_task(task).unwrap();
    let context = CommandContext::new(Config::default(), registry);
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        let directory = BlockingSessionDirectory::new(dir.clone());
        let outcome = directory
            .runtime_handle()
            .block_on(super::deliver_remediation(
                directory.inner(),
                &context,
                handle,
                CREATE_PR,
                |_| None,
            ))
            .unwrap();
        assert_eq!(outcome.output, "create-pr: skill brief sent to chat task");
        pump_until(&directory, handle, Duration::from_secs(5), |events| {
            events.iter().any(|event| {
                matches!(event, SessionServerEvent::Message { role, text, .. }
                    if role == "user" && text.contains("gh pr create"))
            })
        });
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn follow_up_is_retained_while_the_turn_is_busy() {
    let dir = scratch_dir("ci-delivery-follow-up");
    let handle = "web/ci-delivery-follow-up";
    let task = Task::new(
        TaskId::new("task-1"),
        "web",
        "ci-delivery-follow-up",
        "CI",
        "ajax/ci",
        "main",
        &dir,
        "web-ci",
        "task",
        AgentClient::Cursor,
    );
    let notify = |pr| AgentNotification::CiFailed {
        episode_id: format!("ci-failed:task-1:{pr}:abc:1"),
        task_id: task.id.clone(),
        pr_number: pr,
        head_sha: "abc".to_string(),
        failed_checks: vec![CiFailedCheck {
            name: "CI".to_string(),
            link: Some("https://github.test/actions/runs/1".to_string()),
            identity: Some("run:1".to_string()),
        }],
    };
    let script = fake_acp_fixture();

    with_test_acp_program(&script, || {
        with_test_acp_extra_args(&["--hold-prompt"], || {
            let directory = BlockingSessionDirectory::new(dir.clone());
            let deliver = |notification| {
                directory.runtime_handle().block_on(super::deliver(
                    directory.inner(),
                    &task,
                    notification,
                ))
            };
            let first_notification = notify(41);
            assert_eq!(
                deliver(&first_notification).unwrap(),
                AgentNotificationDeliveryStatus::Accepted
            );
            let follow_up = AgentNotification::FollowUp {
                episode_id: "ci-failed:task-1:42:abc:1:follow-up-1".to_string(),
                attempt: 1,
                original: Box::new(notify(42)),
            };
            let error = deliver(&follow_up).unwrap_err();
            assert!(
                error.contains("follow-up retained"),
                "unexpected error: {error}"
            );
            directory.cancel(handle, true).unwrap();
        })
    });
    let _ = std::fs::remove_dir_all(dir);
}

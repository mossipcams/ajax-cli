use super::*;

#[test]
fn selection_layout_navigation_and_actions() {
    let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
    assert_eq!(app.selected, 0);
    app.select_next();
    app.select_next();
    assert_eq!(app.selected, 2);
    assert_eq!(app.selected_action().unwrap().action, "resume");
    app.select_next();
    assert_eq!(app.selected, 2);
    for (row, selected) in [(2, 0), (4, 1), (6, 2), (3, 2)] {
        app.select_at_feed_row(row);
        assert_eq!(app.selected, selected);
    }
    let inbox_item = App::new(sample_repos(), sample_tasks(), sample_inbox())
        .selected_action()
        .unwrap();
    assert_eq!(
        (inbox_item.task_handle.as_str(), inbox_item.action.as_str()),
        ("web/fix-login", "resume")
    );
    let mut drilled = app_in_project_view();
    drilled.select_next();
    drilled.activate_selected();
    let (_, feed_rows) = crate::rendering::build_feed(&drilled, 0);
    let expected = feed_rows
        .into_iter()
        .map(|row| row..row + 1)
        .collect::<Vec<_>>();
    assert_eq!(selectable_row_layout(&drilled), expected);
    let mut task_app = App::new(sample_repos(), sample_tasks(), empty_inbox());
    task_app.activate_selected();
    task_app.select_next();
    let task_item = task_app.selected_action().unwrap();
    assert_eq!(
        (task_item.task_handle.as_str(), task_item.action.as_str()),
        ("web/fix-login", "resume")
    );
    for (start_steps, expected) in [(0, 0), (1, 0), (2, 1)] {
        let mut prev = App::new(sample_repos(), sample_tasks(), sample_inbox());
        for _ in 0..start_steps {
            prev.select_next();
        }
        prev.select_prev();
        assert_eq!(prev.selected, expected);
    }
    let mut scrolled = app_in_project_view_with_task_count(8);
    scrolled.selected = 5;
    scrolled.viewport_scroll = 2;
    let row = 1 + selectable_row_layout(&scrolled)[5].start - scrolled.viewport_scroll;
    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
    terminal.draw(|frame| render_ui(frame, &scrolled)).unwrap();
    let buffer = terminal.backend().buffer();
    assert!(
        (0..buffer.area.width).any(|x| buffer[(x, row as u16)].modifier.contains(Modifier::BOLD))
    );
}

#[rstest]
#[case::second_press(0, 1, 1)]
#[case::refresh_same(1, 1, 1)]
#[case::leaves_inbox(2, 1, 1)]
#[case::reorder_actions(3, 1, 1)]
#[case::removed_action(4, 2, 0)]
fn task_action_confirmation_flow(#[case] mode: u8, #[case] asked: usize, #[case] confirmed: usize) {
    let mut handler = ConfirmHandler::default();
    let mut app = match mode {
        2 => {
            let mut tasks = sample_tasks();
            tasks[0].primary_action = OperatorAction::Drop;
            tasks[0].available_actions = vec![OperatorAction::Drop];
            let inbox = InboxResponse {
                items: vec![AnnotationItem {
                    task_id: tasks[0].id.clone(),
                    task_handle: tasks[0].qualified_handle.clone(),
                    reason: "cleanable".to_string(),
                    severity: 40,
                    action: OperatorAction::Drop,
                }],
            };
            let mut a = App::new(sample_repos(), tasks.clone(), inbox);
            a.activate_selected();
            a
        }
        3 => {
            let mut tasks = sample_tasks();
            tasks[0].primary_action = OperatorAction::Drop;
            tasks[0].available_actions = vec![OperatorAction::Resume, OperatorAction::Drop];
            let mut a = App::new(sample_repos(), tasks, empty_inbox());
            a.select_next();
            a.activate_selected();
            a
        }
        _ => app_with_drawer_action_ready(),
    };
    press_enter(&mut app, &mut handler);
    if mode == 0 {
        assert_eq!(handler.asked, 1);
        assert_eq!(handler.confirmed, 0);
        assert_eq!(
            app.current_notice().map(|n| n.msg.as_str()),
            Some("press enter again to confirm")
        );
        press_enter(&mut app, &mut handler);
        assert_eq!(handler.asked, 1);
        assert_eq!(handler.confirmed, 1);
        return;
    }
    let refresh_cards = match mode {
        1 => sample_tasks(),
        2 => app.cards.clone(),
        3 => {
            let mut reordered = sample_tasks();
            reordered[0].primary_action = OperatorAction::Drop;
            reordered[0].available_actions = vec![OperatorAction::Drop, OperatorAction::Resume];
            reordered
        }
        _ => {
            let mut tasks = sample_tasks();
            tasks[0].primary_action = OperatorAction::Review;
            tasks[0].available_actions = vec![OperatorAction::Review];
            tasks
        }
    };
    app.apply_refresh(snap(
        refresh_cards,
        if mode == 2 {
            empty_inbox()
        } else {
            sample_inbox()
        },
    ));
    press_enter(&mut app, &mut handler);
    assert_eq!(handler.asked, asked);
    assert_eq!(handler.confirmed, confirmed);
}

#[rstest]
#[case::higher_replaces_lower(0)]
#[case::lower_dropped(1)]
#[case::identical_resets_ticks(2)]
#[case::origin_user_wins(3)]
#[case::origin_user_wins_reverse(4)]
fn notify_task_severity_and_repeat(#[case] mode: u8) {
    let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
    let task_id = TaskId::new("task-1");
    match mode {
        0 => {
            app.notify_task(
                task_id.clone(),
                "saved".into(),
                super::Severity::Success,
                super::cockpit_state::Origin::UserAction,
            );
            app.notify_task(
                task_id.clone(),
                "boom".into(),
                super::Severity::Error,
                super::cockpit_state::Origin::UserAction,
            );
            let notice = app.notices.get(&task_id).expect("notice");
            assert_eq!(notice.msg, "boom");
            assert_eq!(notice.severity, super::Severity::Error);
        }
        1 => {
            app.notify_task(
                task_id.clone(),
                "confirm me".into(),
                super::Severity::Confirm,
                super::cockpit_state::Origin::UserAction,
            );
            app.notify_task(
                task_id.clone(),
                "later success".into(),
                super::Severity::Success,
                super::cockpit_state::Origin::UserAction,
            );
            let notice = app.notices.get(&task_id).expect("notice");
            assert_eq!(notice.msg, "confirm me");
            assert_eq!(notice.severity, super::Severity::Confirm);
        }
        2 => {
            app.notify_task(
                task_id.clone(),
                "saved".into(),
                super::Severity::Success,
                super::cockpit_state::Origin::UserAction,
            );
            let full = super::cockpit_state::NOTICE_TICKS_SUCCESS;
            for _ in 0..3 {
                app.tick_notices();
            }
            assert_eq!(app.notices.get(&task_id).unwrap().ticks_remaining, full - 3);
            app.notify_task(
                task_id.clone(),
                "saved".into(),
                super::Severity::Success,
                super::cockpit_state::Origin::UserAction,
            );
            assert_eq!(app.notices.get(&task_id).unwrap().ticks_remaining, full);
        }
        _ => {
            if mode == 3 {
                app.notify_task(
                    task_id.clone(),
                    "background failed".into(),
                    super::Severity::Error,
                    super::cockpit_state::Origin::BackgroundEvent,
                );
                app.notify_task(
                    task_id.clone(),
                    "user failed".into(),
                    super::Severity::Error,
                    super::cockpit_state::Origin::UserAction,
                );
            } else {
                app.notify_task(
                    task_id.clone(),
                    "user failed".into(),
                    super::Severity::Error,
                    super::cockpit_state::Origin::UserAction,
                );
                app.notify_task(
                    task_id.clone(),
                    "background failed".into(),
                    super::Severity::Error,
                    super::cockpit_state::Origin::BackgroundEvent,
                );
            }
            let notice = app.notices.get(&task_id).expect("notice");
            assert_eq!(notice.msg, "user failed");
            assert_eq!(notice.origin, super::cockpit_state::Origin::UserAction);
        }
    }
}

#[rstest]
#[case::task_over_system(0)]
#[case::system_without_task(1)]
#[case::confirm_over_task(2)]
#[case::error_decay(3)]
#[case::confirm_persists(4)]
fn current_notice_selection_precedence(#[case] mode: u8) {
    if mode >= 3 {
        let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
        let task_id = TaskId::new("task-1");
        app.notify_task(
            task_id.clone(),
            if mode == 3 {
                "boom".into()
            } else {
                "press enter again to confirm".into()
            },
            if mode == 3 {
                super::Severity::Error
            } else {
                super::Severity::Confirm
            },
            super::cockpit_state::Origin::UserAction,
        );
        if mode == 3 {
            for _ in 0..super::cockpit_state::NOTICE_TICKS_ERROR {
                app.tick_notices();
            }
            assert_eq!(
                app.notices.get(&task_id).map(|n| n.ticks_remaining),
                Some(0)
            );
            app.tick_notices();
            assert!(!app.notices.contains_key(&task_id));
        } else {
            let initial = app.notices.get(&task_id).unwrap().ticks_remaining;
            assert_eq!(initial, super::cockpit_state::NOTICE_TICKS_CONFIRM);
            for _ in 0..super::cockpit_state::NOTICE_TICKS_ERROR + 2 {
                app.tick_notices();
            }
            let notice = app.notices.get(&task_id).expect("confirm");
            assert_eq!(notice.severity, super::Severity::Confirm);
            assert_eq!(notice.ticks_remaining, initial);
        }
        return;
    }
    let (expected_msg, expected_sev) = match mode {
        1 => ("system message", super::Severity::Success),
        2 => ("press enter again to confirm", super::Severity::Confirm),
        _ => ("task message", super::Severity::Hint),
    };
    let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
    let selected_task_id = app.selected_task_id().cloned().expect("task id");
    if mode == 1 {
        app.select_next();
        assert!(app.selected_task_id().is_none());
        app.notify_system(
            expected_msg.to_string(),
            expected_sev,
            super::cockpit_state::Origin::UserAction,
        );
    } else if mode == 2 {
        let confirm_item = confirm_resume_item();
        app.notify_task(
            confirm_item.task_id.clone(),
            expected_msg.to_string(),
            expected_sev,
            super::cockpit_state::Origin::UserAction,
        );
        app.pending_confirmation = Some(confirm_item);
        app.notify_task(
            selected_task_id,
            "selected message".to_string(),
            super::Severity::Error,
            super::cockpit_state::Origin::UserAction,
        );
    } else {
        app.notify_system(
            "system message".to_string(),
            super::Severity::Error,
            super::cockpit_state::Origin::BackgroundEvent,
        );
        app.notify_task(
            selected_task_id,
            expected_msg.to_string(),
            expected_sev,
            super::cockpit_state::Origin::UserAction,
        );
    }
    let notice = app.current_notice().expect("notice present");
    assert_eq!(notice.msg, expected_msg);
    assert_eq!(notice.severity, expected_sev);
    if mode == 0 {
        let mut ok = App::new(sample_repos(), sample_tasks(), sample_inbox());
        ok.notify_system(
            "done".into(),
            super::Severity::Success,
            super::cockpit_state::Origin::UserAction,
        );
        assert!(ok.current_notice().is_some());
        let mut err = App::new(sample_repos(), sample_tasks(), sample_inbox());
        let err_item = err.selected_action().expect("inbox");
        assert!(super::handle_action_result(
            &mut err,
            &err_item,
            Err(std::io::Error::other("git exited with status 42"))
        )
        .unwrap()
        .is_none());
        assert_eq!(
            err.current_notice().map(|n| n.msg.as_str()),
            Some("git exited with status 42")
        );
    }
}

#[rstest]
#[case(0)]
#[case(1)]
#[case(2)]
#[case(3)]
#[case(4)]
fn reload_refresh_notice_behavior(#[case] mode: u8) {
    match mode {
        0 => {
            let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
            let task_id = TaskId::new("task-1");
            app.notify_task(
                task_id.clone(),
                "saved".into(),
                super::Severity::Success,
                super::cockpit_state::Origin::UserAction,
            );
            app.apply_refresh(snap(vec![], empty_inbox()));
            assert!(!app.notices.contains_key(&task_id));
        }
        1 => {
            let cards = vec![
                sample_card(
                    "task-1",
                    "web/fix-login",
                    "Fix login",
                    TaskStatus::Waiting,
                    LifecycleStatus::Active,
                ),
                sample_card(
                    "task-2",
                    "web/add-search",
                    "Add search",
                    TaskStatus::Idle,
                    LifecycleStatus::Active,
                ),
            ];
            let mut app = App::new(sample_repos(), cards.clone(), empty_inbox());
            let (bg, user) = (TaskId::new("task-1"), TaskId::new("task-2"));
            app.notify_task(
                bg.clone(),
                "poll failed".into(),
                super::Severity::Error,
                super::cockpit_state::Origin::BackgroundEvent,
            );
            app.notify_task(
                user.clone(),
                "merge failed".into(),
                super::Severity::Error,
                super::cockpit_state::Origin::UserAction,
            );
            app.apply_refresh(snap(cards, empty_inbox()));
            assert!(!app.notices.contains_key(&bg));
            assert!(app.notices.contains_key(&user));
        }
        2 => {
            let labels = ["a", "b", "c", "d"];
            let mk = |lc: LifecycleStatus| {
                labels
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        sample_card(
                            &format!("task-{}", i + 1),
                            &format!("web/{n}"),
                            &n.to_uppercase(),
                            TaskStatus::Idle,
                            lc,
                        )
                    })
                    .collect::<Vec<_>>()
            };
            let mut app = App::new(sample_repos(), mk(LifecycleStatus::Active), empty_inbox());
            for (i, (msg, sev)) in [
                ("success", super::Severity::Success),
                ("hint", super::Severity::Hint),
                ("error", super::Severity::Error),
                ("confirm", super::Severity::Confirm),
            ]
            .into_iter()
            .enumerate()
            {
                app.notify_task(
                    TaskId::new(format!("task-{}", i + 1).as_str()),
                    msg.into(),
                    sev,
                    super::cockpit_state::Origin::UserAction,
                );
            }
            app.apply_refresh(CockpitSnapshot {
                repos: sample_repos(),
                cards: mk(LifecycleStatus::Reviewable),
                inbox: empty_inbox(),
            });
            assert!(
                !app.notices.contains_key(&TaskId::new("task-1"))
                    && !app.notices.contains_key(&TaskId::new("task-2"))
            );
            assert!(
                app.notices.contains_key(&TaskId::new("task-3"))
                    && app.notices.contains_key(&TaskId::new("task-4"))
            );
        }
        3 => {
            let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
            app.notify_system(
                "poll failed".into(),
                super::Severity::Error,
                super::cockpit_state::Origin::BackgroundEvent,
            );
            app.apply_refresh(CockpitSnapshot {
                repos: sample_repos(),
                cards: sample_tasks(),
                inbox: sample_inbox(),
            });
            assert!(app.system_notice.is_none());
        }
        _ => {
            let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
            app.notify_system(
                "task name required".into(),
                super::Severity::Hint,
                super::cockpit_state::Origin::UserAction,
            );
            app.apply_refresh(CockpitSnapshot {
                repos: sample_repos(),
                cards: sample_tasks(),
                inbox: sample_inbox(),
            });
            assert!(app.system_notice.is_some());
        }
    }
}

#[rstest]
#[case(true)]
#[case(false)]
fn view_change_via_go_home_pending_confirm_hint(#[case] with_pending: bool) {
    let mut app = app_in_project_view();
    if with_pending {
        let confirm_item = confirm_resume_item();
        app.notify_task(
            confirm_item.task_id.clone(),
            "press enter again to confirm".into(),
            super::Severity::Confirm,
            super::cockpit_state::Origin::UserAction,
        );
        app.pending_confirmation = Some(confirm_item.clone());
        assert!(app.go_home());
        assert!(app.pending_confirmation.is_none());
        assert!(!app.notices.contains_key(&confirm_item.task_id));
        let hint = app.system_notice.as_ref().expect("hint on view change");
        assert_eq!(hint.msg, "confirm again — context changed");
        assert_eq!(hint.severity, super::Severity::Hint);
    } else {
        assert!(app.system_notice.is_none());
        assert!(app.go_home());
        assert!(app.system_notice.is_none());
    }
}

#[test]
fn drawer_actions_render_layout_and_status_dedup() {
    let mut tasks = sample_tasks();
    tasks[0].available_actions = vec![OperatorAction::Resume, OperatorAction::Review];
    let annotation = Annotation::new(
        AnnotationKind::NeedsMe,
        Evidence::SideFlag(ajax_core::models::SideFlag::NeedsInput),
    );
    let row_label = annotation.row_label();
    tasks[0].status_explanation = Some(row_label.clone());
    tasks[0].annotations = vec![annotation];
    let mut rich = App::new(sample_repos(), tasks, sample_inbox());
    select_task_in_projects(&mut rich);
    let task_idx = rich.selected;
    rich.activate_selected();
    assert!(matches!(
        rich.selectables.get(task_idx + 1),
        Some(SelectableKind::TaskAction { .. })
    ));
    let rows = buffer_rows(&render_buffer(100, 30, &rich));
    let task_row = rows
        .iter()
        .position(|r| r.contains("web/fix-login"))
        .expect("task");
    let resume_row = rows
        .iter()
        .position(|r| r.contains("resume"))
        .expect("resume");
    let review_row = rows
        .iter()
        .position(|r| r.contains(" R review"))
        .expect("review");
    assert_eq!(resume_row, task_row + 1);
    assert_eq!(review_row, task_row + 2);
    assert_eq!(
        render_to_string(100, 30, &rich).matches(&row_label).count(),
        1
    );
}

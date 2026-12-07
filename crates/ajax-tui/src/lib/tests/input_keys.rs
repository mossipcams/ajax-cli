use super::*;

#[rstest]
#[case(0)]
#[case(1)]
#[case(2)]
#[case(3)]
#[case(4)]
#[case(5)]
#[case(6)]
#[case(7)]
fn new_task_view_collection_and_flash(#[case] mode: u8) {
    if mode < 4 {
        let view = match mode {
            0 => AppView::Projects,
            1 => AppView::Project {
                repo: String::new(),
            },
            2 => AppView::NewTaskInput {
                repo: String::new(),
                title: String::new(),
            },
            _ => AppView::Help {
                previous: Box::new(AppView::Projects),
            },
        };
        let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
        app.view = view;
        assert_eq!(app.is_collecting_input(), mode == 2);
        return;
    }
    let mut app = app_in_empty_new_task_input();
    assert!(app.submit_input().is_none());
    let ticks = match mode {
        4 => 0,
        5 => 1,
        6 => crate::cockpit_state::NOTICE_TICKS_HINT,
        _ => crate::cockpit_state::NOTICE_TICKS_HINT + 1,
    };
    for _ in 0..ticks {
        app.tick_notices();
    }
    let expected = match mode {
        4 => Some(crate::cockpit_state::NOTICE_TICKS_HINT),
        5 => Some(crate::cockpit_state::NOTICE_TICKS_HINT - 1),
        6 => Some(0),
        _ => None,
    };
    assert_eq!(app.current_notice().map(|n| n.ticks_remaining), expected);
}

#[rstest]
#[case::bottom_boundary(0)]
#[case::scroll_up_down(1)]
#[case::viewport_bottom(2)]
#[case::zero_height(3)]
fn ensure_visible_scroll_behavior(#[case] mode: u8) {
    match mode {
        0 => {
            let mut app = app_in_project_view_with_task_count(3);
            app.selected = 2;
            app.viewport_scroll = selectable_row_layout(&app)[0].start;
            let selected_range = selectable_row_layout(&app)[app.selected].clone();
            let viewport_height = selected_range.end - app.viewport_scroll;
            app.ensure_visible(viewport_height);
            assert_eq!(app.viewport_scroll, selectable_row_layout(&app)[0].start);
            assert_eq!(selected_range.end, app.viewport_scroll + viewport_height);
        }
        1 => {
            let mut app = app_in_project_view_with_task_count(3);
            app.selected = 0;
            app.viewport_scroll = selectable_row_layout(&app)[2].start;
            app.ensure_visible(1);
            assert_eq!(app.viewport_scroll, selectable_row_layout(&app)[0].start);
            app.selected = 2;
            app.ensure_visible(1);
            let selected_range = selectable_row_layout(&app)[app.selected].clone();
            assert_eq!(app.viewport_scroll, selected_range.end - 1);
        }
        2 => {
            let mut app = app_in_project_view_with_task_count(6);
            app.viewport_scroll = 3;
            let layout = selectable_row_layout(&app);
            let (selected, selected_range) = layout
                .iter()
                .cloned()
                .enumerate()
                .find(|(_, r)| r.end == 6)
                .expect("row 6");
            app.selected = selected;
            app.ensure_visible(2);
            assert_eq!(app.viewport_scroll, selected_range.end - 2);
        }
        _ => {
            let mut app = app_in_project_view_with_task_count(6);
            app.viewport_scroll = 3;
            app.selected = app.selectables.len() - 1;
            app.ensure_visible(0);
            assert_eq!(app.viewport_scroll, 3);
        }
    }
}

#[rstest]
#[case(KeyCode::Enter, None, true)]
#[case(KeyCode::Char('x'), None, false)]
#[case(KeyCode::Backspace, Some("a"), false)]
#[case(KeyCode::Delete, Some("a"), false)]
fn input_mode_keys_use_input_branches(
    #[case] code: KeyCode,
    #[case] initial_title: Option<&str>,
    #[case] flashes_for_empty_submit: bool,
) {
    let mut app = app_in_empty_new_task_input();
    if let Some(title) = initial_title {
        for character in title.chars() {
            app.push_input_char(character);
        }
    }

    let mut handler = NoopHandler;
    let action = handle_cockpit_event(
        &mut app,
        key_press(code, KeyModifiers::NONE),
        10,
        &mut handler,
    )
    .unwrap();

    assert!(matches!(action, EventLoopAction::Continue));
    assert_eq!(app.current_notice().is_some(), flashes_for_empty_submit);
    match code {
        KeyCode::Char('x') => {
            let mut release_only = app_in_empty_new_task_input();
            let release = Event::Key(KeyEvent {
                code: KeyCode::Char('x'),
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Release,
                state: KeyEventState::NONE,
            });
            assert!(matches!(
                handle_cockpit_event(&mut release_only, release, 10, &mut NoopHandler).unwrap(),
                EventLoopAction::Continue
            ));
            assert!(
                matches!(&release_only.view, AppView::NewTaskInput { title, .. } if title.is_empty())
            );
            assert!(matches!(&app.view, AppView::NewTaskInput { title, .. } if title == "x"));
        }
        KeyCode::Backspace | KeyCode::Delete => {
            assert!(matches!(&app.view, AppView::NewTaskInput { title, .. } if title.is_empty()))
        }
        KeyCode::Enter => {}
        _ => unreachable!(),
    }
}

#[rstest]
#[case(true, "Fix keyboard gaps", Some("Fix keyboard gaps"), None)]
#[case(false, "ignored", None, Some(0usize))]
fn paste_respects_input_mode(
    #[case] in_input: bool,
    #[case] text: &str,
    #[case] expected_title: Option<&str>,
    #[case] expected_selected: Option<usize>,
) {
    let mut app = if in_input {
        app_in_empty_new_task_input()
    } else {
        app_in_project_view_with_task_count(3)
    };
    let selected_before = app.selected;
    let action = handle_with_noop(&mut app, Event::Paste(text.to_string()), 10);
    assert!(matches!(action, EventLoopAction::Continue));
    if let Some(title) = expected_title {
        assert!(matches!(&app.view, AppView::NewTaskInput { title: t, .. } if t == title));
    } else {
        assert_eq!(app.selected, expected_selected.unwrap_or(selected_before));
    }
}

#[rstest]
#[case(0, KeyCode::Char('?'), KeyModifiers::NONE, false)]
#[case(1, KeyCode::Char('/'), KeyModifiers::SHIFT, false)]
#[case(2, KeyCode::Esc, KeyModifiers::NONE, true)]
#[case(3, KeyCode::Char('?'), KeyModifiers::NONE, true)]
fn help_view_paths(
    #[case] _mode: u8,
    #[case] code: KeyCode,
    #[case] modifiers: KeyModifiers,
    #[case] from_project: bool,
) {
    let mut app = if from_project {
        app_in_project_view()
    } else {
        App::new(sample_repos(), sample_tasks(), empty_inbox())
    };
    if !from_project {
        assert!(matches!(
            handle_with_noop(&mut app, key_press(code, modifiers), 10),
            EventLoopAction::Continue
        ));
        assert!(matches!(app.view, AppView::Help { .. }));
        if code == KeyCode::Char('?') {
            assert!(crate::navigation::is_help_key_event(
                KeyCode::Char('?'),
                KeyModifiers::NONE
            ));
            assert!(crate::navigation::is_help_key_event(
                KeyCode::Char('/'),
                KeyModifiers::SHIFT
            ));
            assert!(!crate::navigation::is_help_key_event(
                KeyCode::Char('/'),
                KeyModifiers::NONE
            ));
        }
        return;
    }
    app.open_help();
    if code == KeyCode::Esc {
        assert!(matches!(
            handle_with_noop(&mut app, key_press(code, modifiers), 10),
            EventLoopAction::Continue
        ));
    } else {
        let rows: Vec<String> = buffer_rows(&render_buffer(80, 30, &app))
            .iter()
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
            .collect();
        assert_eq!(
            rows.iter().find(|r| r.ends_with("Keyboard shortcuts")),
            Some(&"? Keyboard shortcuts".to_string())
        );
        for (key, label) in [
            ("up/down", "select the previous or next row"),
            ("j/k", "select the next or previous row"),
            ("enter", "open or run the selected row"),
            ("?", "show this help page"),
            ("esc/h/backspace", "go back to the previous view"),
            ("q", "quit the cockpit"),
            ("mouse scroll", "move the selection"),
            ("mouse click", "select a visible row"),
            (
                "start input",
                "type a title; backspace erases before going back",
            ),
        ] {
            assert_eq!(
                rows.iter()
                    .filter(|r| **r == format!(". {key:<18}{label}"))
                    .count(),
                1
            );
        }
        assert_eq!(
            breadcrumb_words(&render_buffer(80, 30, &app)),
            vec!["Ajax", ">", "help"]
        );
        assert!(app.go_back());
    }
    assert!(matches!(&app.view, AppView::Project { repo } if repo == "web"));
    assert!(buffer_rows(&render_buffer(80, 30, &app))
        .iter()
        .all(|r| !r.trim().ends_with("Keyboard shortcuts")));
}

#[rstest]
#[case(KeyCode::Esc, KeyModifiers::NONE, 9, 0, false)]
#[case(KeyCode::Char('q'), KeyModifiers::NONE, 8, 0, true)]
#[case(KeyCode::Char('q'), KeyModifiers::CONTROL, 0, 0, false)]
#[case(KeyCode::Char('q'), KeyModifiers::CONTROL, 1, 1, true)]
#[case(KeyCode::Char('t'), KeyModifiers::CONTROL, 0, 0, false)]
#[case(KeyCode::Char('t'), KeyModifiers::CONTROL, 1, 2, false)]
#[case(KeyCode::Char('t'), KeyModifiers::CONTROL, 2, 2, false)]
fn control_and_escape_key_shortcuts(
    #[case] key: KeyCode,
    #[case] modifiers: KeyModifiers,
    #[case] setup: u8,
    #[case] expected_view: u8,
    #[case] clear_expanded_or_quit: bool,
) {
    if setup == 8 {
        let mut app = App::new(sample_repos(), sample_tasks(), empty_inbox());
        assert!(matches!(
            handle_with_noop(&mut app, key_press(key, modifiers), 10),
            EventLoopAction::Quit
        ));
        return;
    }
    if setup == 9 {
        let mut app = app_in_project_view();
        assert!(matches!(
            handle_with_noop(&mut app, key_press(key, modifiers), 10),
            EventLoopAction::Continue
        ));
        assert!(matches!(app.view, AppView::Projects));
        return;
    }
    let mut app = match setup {
        1 => app_in_project_view(),
        2 => App::new(sample_repos(), sample_tasks(), sample_inbox()),
        _ => App::new(sample_repos(), sample_tasks(), empty_inbox()),
    };
    if setup == 2 {
        select_task_in_projects(&mut app);
    }
    let action = handle_with_noop(&mut app, key_press(key, modifiers), 10);
    assert!(matches!(action, EventLoopAction::Continue));
    if clear_expanded_or_quit {
        assert!(app.expanded_task.is_none());
    }
    match expected_view {
        1 => assert!(matches!(app.view, AppView::Projects)),
        2 => assert!(
            matches!(&app.view, AppView::NewTaskInput { repo, title } if repo == "web" && title.is_empty())
        ),
        _ => {}
    }
}

#[rstest]
#[case(KeyCode::Down, false, 0, 1, 10)]
#[case(KeyCode::Char('j'), false, 0, 1, 10)]
#[case(KeyCode::Up, false, 1, 0, 10)]
#[case(KeyCode::Char('k'), false, 1, 0, 10)]
#[case(KeyCode::PageDown, true, 0, 4, 6)]
#[case(KeyCode::PageUp, true, 8, 4, 6)]
#[case(KeyCode::Home, true, 8, 0, 6)]
#[case(KeyCode::End, true, 0, 10, 6)]
fn keyboard_navigation_updates_selection(
    #[case] code: KeyCode,
    #[case] many_tasks: bool,
    #[case] start: usize,
    #[case] expected: usize,
    #[case] height: usize,
) {
    let mut app = if many_tasks {
        app_in_project_view_with_task_count(10)
    } else {
        App::new(sample_repos(), sample_tasks(), empty_inbox())
    };
    app.selected = start;
    let action = handle_with_noop(&mut app, key_press(code, KeyModifiers::NONE), height);
    assert!(matches!(action, EventLoopAction::Continue));
    assert_eq!(app.selected, expected);
    if code == KeyCode::Down && !many_tasks && start == 0 && expected == 1 {
        let mut state_app =
            crate::cockpit_state::App::new(sample_repos(), sample_tasks(), sample_inbox());
        state_app.select_next();
        assert!(state_app.activate_selected().is_none());
        assert!(
            matches!(&state_app.view, crate::cockpit_state::AppView::Project { repo } if repo == "web")
        );
        state_app.open_help();
        assert!(matches!(
            state_app.view,
            crate::cockpit_state::AppView::Help { .. }
        ));
        let mut ui = App::new(sample_repos(), sample_tasks(), empty_inbox());
        assert!(matches!(
            crate::input::handle_cockpit_event(
                &mut ui,
                key_press(KeyCode::Down, KeyModifiers::NONE),
                10,
                &mut NoopHandler
            )
            .unwrap(),
            EventLoopAction::Continue
        ));
        assert_eq!(ui.selected, 1);
    }
}

#[rstest]
#[case(0, 2)]
#[case(1, 0)]
fn mouse_scroll_updates_selection(#[case] mode: u8, #[case] expected: usize) {
    let mut app = app_in_project_view_with_task_count(3);
    app.selected = 1;
    let kind = if mode == 0 {
        MouseEventKind::ScrollDown
    } else {
        MouseEventKind::ScrollUp
    };
    assert!(matches!(
        handle_with_noop(&mut app, mouse_scroll(kind), 10),
        EventLoopAction::Continue
    ));
    assert_eq!(app.selected, expected);
}

#[rstest]
#[case(0, 2, 0, 2)]
#[case(1, 5, 2, 5)]
#[case(2, 0, 1, 1)]
#[case(3, 9, 1, 1)]
#[case(4, 9, 1, 1)]
#[case(5, 8, 1, 1)]
fn mouse_click_feed_behavior(
    #[case] mode: u8,
    #[case] target: usize,
    #[case] scroll: usize,
    #[case] expected: usize,
) {
    let mut app = match mode {
        0 => app_in_project_view_with_task_count(3),
        1 => {
            let mut scrolled = app_in_project_view_with_task_count(8);
            scrolled.viewport_scroll = scroll;
            scrolled
        }
        _ => {
            let mut chrome = app_in_project_view_with_task_count(12);
            chrome.viewport_scroll = scroll;
            if mode == 5 {
                chrome.notify_system(
                    "confirm action".into(),
                    super::Severity::Confirm,
                    super::cockpit_state::Origin::UserAction,
                );
            }
            chrome
        }
    };
    if mode < 2 {
        app.selected = 0;
    } else {
        app.selected = 1;
    }
    let row = if mode < 2 {
        (selectable_row_layout(&app)[target].start - app.viewport_scroll
            + super::feed_top_row(&app)) as u16
    } else {
        target as u16
    };
    assert!(matches!(
        handle_with_noop(&mut app, mouse_down(row), 10),
        EventLoopAction::Continue
    ));
    assert_eq!(app.selected, expected);
}

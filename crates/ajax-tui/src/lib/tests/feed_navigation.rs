use super::*;

#[test]
fn feed_inbox_appears_before_projects_in_render() {
    let mk = |name: &str, review: u32| RepoSummary {
        name: name.into(),
        path: format!("/p/{name}"),
        active_tasks: u32::from(name == "autodoctor"),
        attention_items: 0,
        reviewable_tasks: review,
        cleanable_tasks: 0,
    };
    let app = App::new(
        ReposResponse {
            repos: vec![mk("autodoctor", 0), mk("autosnooze", 1)],
        },
        sample_tasks(),
        sample_inbox(),
    );
    let content = render_to_string(80, 30, &app);
    let inbox_pos = content.find("needs_input").unwrap();
    assert!(inbox_pos < content.find("autodoctor").unwrap());
    assert!(inbox_pos < content.find("autosnooze").unwrap());
    assert_eq!(app.selected_action().unwrap().action, "resume");
}

#[test]
fn feed_inbox_selectables_ordered_by_severity() {
    let ordered = App::new(
        sample_repos(),
        vec![
            sample_card(
                "tr",
                "web/review",
                "Review",
                TaskStatus::Waiting,
                LifecycleStatus::Reviewable,
            ),
            sample_card(
                "tn",
                "web/needs-me",
                "Needs",
                TaskStatus::Waiting,
                LifecycleStatus::Active,
            ),
        ],
        InboxResponse {
            items: vec![
                AnnotationItem {
                    task_id: TaskId::new("tn"),
                    task_handle: "web/needs-me".into(),
                    reason: "waiting for input".into(),
                    severity: 1,
                    action: OperatorAction::Resume,
                },
                AnnotationItem {
                    task_id: TaskId::new("tr"),
                    task_handle: "web/review".into(),
                    reason: "review ready".into(),
                    severity: 3,
                    action: OperatorAction::Review,
                },
            ],
        },
    );
    assert!(
        matches!(ordered.selectables.first(), Some(SelectableKind::Inbox(i)) if i.task_handle == "web/needs-me")
    );
    assert!(
        matches!(ordered.selectables.get(1), Some(SelectableKind::Inbox(i)) if i.task_handle == "web/review")
    );
}

#[test]
fn feed_buffer_section_headers_use_distinct_styling() {
    let top_buf = render_buffer(
        80,
        30,
        &App::new(sample_repos(), sample_tasks(), sample_inbox()),
    );
    let row_text = row_text_finder(&top_buf);
    let inbox_y = (0..top_buf.area.height)
        .find(|&y| row_text(y).contains("-- inbox"))
        .expect("hdr");
    assert!(
        (0..top_buf.area.width).any(|x| top_buf[(x, inbox_y)].fg == secondary_accent()
            && top_buf[(x, inbox_y)].modifier.contains(Modifier::BOLD))
    );
    let projects_y = (0..top_buf.area.height)
        .find(|&y| row_text(y).contains("-- projects"))
        .expect("hdr");
    assert!(
        (0..top_buf.area.width).any(|x| top_buf[(x, projects_y)].fg == subtle_text()
            && !top_buf[(x, projects_y)].modifier.contains(Modifier::BOLD))
    );
}

#[test]
fn feed_buffer_inbox_row_parsing_and_section_labels() {
    let top_buf = render_buffer(
        80,
        30,
        &App::new(sample_repos(), sample_tasks(), sample_inbox()),
    );
    let inbox_row = find_buffer_row(&top_buf, |row| {
        row.contains('!') && row.contains("fix-login")
    })
    .expect("row");
    assert_eq!(
        parse_inbox_row(&inbox_row),
        Some(ParsedInboxRow {
            repo: "web".into(),
            task_id: "fix-login".into(),
            reason: "needs_input".into()
        })
    );
    assert_eq!(
        section_header_row(&top_buf, "projects").map(|r| r.trim().to_string()),
        Some("-- projects --".into())
    );
    assert_eq!(
        section_header_row(&top_buf, "tasks").map(|r| r.trim().to_string()),
        Some("-- tasks --".into())
    );
    assert!(!buffer_rows(&top_buf)
        .iter()
        .any(|row| row.trim() == "! fix-login: needs_input"));
}

#[test]
fn feed_top_level_deduplicates_inbox_from_tasks() {
    let dup = AnnotationItem {
        task_id: TaskId::new("task-1"),
        task_handle: "web/fix-login".into(),
        reason: "waiting for input".into(),
        severity: 6,
        action: OperatorAction::Resume,
    };
    let top = App::new(
        sample_repos(),
        sample_tasks(),
        InboxResponse {
            items: vec![dup.clone()],
        },
    );
    assert_eq!(
        top.selectables
            .iter()
            .filter(|s| matches!(s, SelectableKind::Inbox(_)))
            .count(),
        1
    );
    assert_eq!(
        top.selectables
            .iter()
            .filter(|s| matches!(s, SelectableKind::Task(_)))
            .count(),
        0
    );
}

#[test]
fn feed_annotated_task_shows_as_task_when_inbox_empty() {
    let mut tasks = sample_tasks();
    tasks[0].annotations = vec![Annotation::new(
        AnnotationKind::NeedsMe,
        Evidence::SideFlag(ajax_core::models::SideFlag::NeedsInput),
    )];
    assert_eq!(
        App::new(sample_repos(), tasks, empty_inbox())
            .selectables
            .iter()
            .filter(|s| matches!(s, SelectableKind::Task(_)))
            .count(),
        1
    );
}

#[test]
fn feed_drilled_project_deduplicates_inbox_into_task() {
    let dup = AnnotationItem {
        task_id: TaskId::new("task-1"),
        task_handle: "web/fix-login".into(),
        reason: "waiting for input".into(),
        severity: 6,
        action: OperatorAction::Resume,
    };
    let mut drilled = App::new(
        sample_repos(),
        sample_tasks(),
        InboxResponse { items: vec![dup] },
    );
    drill_project(&mut drilled);
    assert_eq!(
        drilled
            .selectables
            .iter()
            .filter(|s| matches!(s, SelectableKind::Inbox(_)))
            .count(),
        0
    );
    assert_eq!(
        drilled
            .selectables
            .iter()
            .filter(|s| matches!(s, SelectableKind::Task(_)))
            .count(),
        1
    );
}

#[rstest]
#[case(0)]
#[case(1)]
#[case(2)]
#[case(3)]
#[case(4)]
#[case(5)]
#[case(6)]
fn cockpit_back_navigation(#[case] mode: u8) {
    if mode >= 5 {
        let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
        if mode == 6 {
            drill_project(&mut app);
            assert_eq!(
                breadcrumb_words(&render_buffer(80, 30, &app)),
                vec!["Ajax", ">", "web"]
            );
        } else {
            assert!(row_text_finder(&render_buffer(80, 30, &app))(0)
                .trim_start()
                .starts_with("Ajax"));
            assert!(app
                .selectables
                .iter()
                .any(|s| matches!(s, SelectableKind::Project(r) if r.name == "web")));
        }
        let selected_before = app.selected;
        let before = render_to_string(80, 30, &app);
        assert!(!crate::navigation::is_back_key_event(
            KeyCode::Delete,
            KeyModifiers::NONE
        ));
        assert_eq!(render_to_string(80, 30, &app), before);
        assert_eq!(app.selected, selected_before);
        return;
    }
    let mut app = if mode >= 1 {
        let mut nested = App::new(sample_repos(), sample_tasks(), sample_inbox());
        drill_project(&mut nested);
        nested
    } else {
        App::new(sample_repos(), sample_tasks(), sample_inbox())
    };
    if mode == 0 {
        for (c, m) in [
            (KeyCode::Char('h'), KeyModifiers::NONE),
            (KeyCode::Char('\u{8}'), KeyModifiers::NONE),
            (KeyCode::Char('\u{7f}'), KeyModifiers::NONE),
            (KeyCode::Char('h'), KeyModifiers::CONTROL),
            (KeyCode::Left, KeyModifiers::NONE),
            (KeyCode::Esc, KeyModifiers::NONE),
            (KeyCode::Backspace, KeyModifiers::NONE),
        ] {
            assert!(crate::navigation::is_back_key_event(c, m));
            assert!(!app.go_back());
            assert_eq!(app.selected, 0);
        }
        assert!(!crate::navigation::is_back_key_event(
            KeyCode::Char('x'),
            KeyModifiers::NONE
        ));
        return;
    }
    let (code, modifiers, use_noop) = match mode {
        1 => (KeyCode::Esc, KeyModifiers::NONE, false),
        2 => (KeyCode::Backspace, KeyModifiers::NONE, false),
        3 => (KeyCode::Char('h'), KeyModifiers::NONE, true),
        _ => (KeyCode::Left, KeyModifiers::NONE, true),
    };
    assert!(crate::navigation::is_back_key_event(code, modifiers));
    if use_noop {
        assert!(matches!(
            handle_with_noop(&mut app, key_press(code, modifiers), 10),
            EventLoopAction::Continue
        ));
    } else {
        assert!(app.go_back());
        if mode == 1 {
            assert_eq!(
                row_text_finder(&render_buffer(80, 30, &app))(0).find("> web"),
                None
            );
        }
    }
    assert!(matches!(app.view, AppView::Projects));
}

#[rstest]
#[case::resume_expand(0, "resume", false)]
#[case::ship_inbox(1, "ship", false)]
#[case::drop_inbox(2, "drop", true)]
fn enter_on_inbox_row_expands_drawer_with_recommended_action(
    #[case] mode: u8,
    #[case] expected_action: &str,
    #[case] has_drop_action: bool,
) {
    let (reason, severity, action, cards) = match mode {
        1 => {
            let mut tasks = sample_tasks();
            tasks[0].lifecycle = LifecycleStatus::Reviewable;
            tasks[0].available_actions = vec![OperatorAction::Resume, OperatorAction::Ship];
            tasks[0].primary_action = OperatorAction::Ship;
            ("review ready", 30, OperatorAction::Ship, tasks)
        }
        2 => ("cleanable", 40, OperatorAction::Drop, sample_tasks()),
        _ => (
            "agent is running",
            90,
            OperatorAction::Resume,
            sample_tasks(),
        ),
    };
    let mut app = App::new(
        sample_repos(),
        cards,
        InboxResponse {
            items: vec![AnnotationItem {
                task_id: TaskId::new("task-1"),
                task_handle: "web/fix-login".into(),
                reason: reason.into(),
                severity,
                action,
            }],
        },
    );
    if mode == 0 {
        assert!(matches!(
            app.selectables.first(),
            Some(SelectableKind::Inbox(_))
        ));
    }
    assert!(app.activate_selected().is_none());
    if mode == 0 {
        assert!(app.expanded_task.is_some());
    }
    if has_drop_action {
        assert!(app
            .selectables
            .iter()
            .any(|s| matches!(s, SelectableKind::TaskAction { action, .. } if action == "drop")));
    }
    assert_eq!(app.selected_action().unwrap().action, expected_action);
}

#[test]
fn selected_project_only_shows_that_projects_tasks() {
    let app = dual_repo_api_project_app();
    assert!(matches!(&app.view, AppView::Project { repo } if repo == "api"));
    let buffer = render_buffer(100, 50, &app);
    assert_eq!(breadcrumb_words(&buffer), vec!["Ajax", ">", "api"]);
    assert_eq!(
        task_rows_from_buffer(&buffer)
            .into_iter()
            .find(|r| r.handle == "api/add-cache")
            .expect("api")
            .handle,
        "api/add-cache"
    );
    assert!(!task_rows_from_buffer(&buffer)
        .iter()
        .any(|r| r.handle == "web/fix-login"));
    assert_eq!(
        buffer_rows(&buffer)
            .iter()
            .filter_map(|r| r.find("agent needs input"))
            .count(),
        0
    );
}

#[rstest]
#[case(0)]
#[case(1)]
#[case(2)]
#[case(3)]
fn new_task_input_paths(#[case] mode: u8) {
    if mode == 3 {
        for (code, modifiers) in [
            (KeyCode::Backspace, KeyModifiers::NONE),
            (KeyCode::Delete, KeyModifiers::NONE),
            (KeyCode::Char('\u{8}'), KeyModifiers::NONE),
            (KeyCode::Char('\u{7f}'), KeyModifiers::NONE),
            (KeyCode::Char('h'), KeyModifiers::CONTROL),
        ] {
            assert!(crate::navigation::is_input_delete_key(code, modifiers));
        }
        assert!(!crate::navigation::is_input_delete_key(
            KeyCode::Char('h'),
            KeyModifiers::NONE
        ));
    }
    let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
    if mode == 0 {
        drill_project(&mut app);
        assert!(matches!(
            app.selectables.first(),
            Some(SelectableKind::NewTask { .. })
        ));
        assert!(app.activate_selected().is_none());
        assert!(
            matches!(&app.view, AppView::NewTaskInput { repo, title } if repo == "web" && title.is_empty())
        );
        let buffer = render_buffer(80, 30, &app);
        assert_eq!(
            breadcrumb_words(&buffer),
            vec!["Ajax", ">", "web", ">", "start"]
        );
        assert_eq!(
            find_buffer_row(&buffer, |row| row.contains("Task name"))
                .expect("input")
                .trim(),
            "+ Task name  <type a task name>"
        );
        assert!(app.submit_input().is_none());
        for c in ['F', 'i', 'x'] {
            app.push_input_char(c);
        }
        let pending = app.submit_input().unwrap();
        assert_eq!(
            (
                pending.task_handle.as_str(),
                pending.action.as_str(),
                pending.task_title.as_deref()
            ),
            ("web", "start", Some("Fix"))
        );
        return;
    }
    drill_new_task_input(&mut app);
    app.push_input_char('x');
    if mode == 3 {
        assert!(
            matches!(&app.view, AppView::NewTaskInput { repo, title } if repo == "web" && title == "x")
        );
        assert!(app.go_back());
        assert!(
            matches!(&app.view, AppView::NewTaskInput { repo, title } if repo == "web" && title.is_empty())
        );
        let buffer = render_buffer(80, 30, &app);
        assert_eq!(
            status_bar_line(&buffer).trim_end(),
            " up/down select   enter create   ? help   esc/h erase/back   q quit"
        );
        assert_eq!(
            breadcrumb_words(&buffer),
            vec!["Ajax", ">", "web", ">", "start"]
        );
        assert_eq!(
            find_buffer_row(&buffer, |row| row.contains("Task name"))
                .expect("input")
                .trim(),
            "+ Task name  <type a task name>"
        );
        return;
    }
    if mode == 2 {
        assert!(app.go_home());
    } else {
        assert!(app.go_back());
        assert!(
            matches!(&app.view, AppView::NewTaskInput { repo, title } if repo == "web" && title.is_empty())
        );
        assert!(app.go_back());
        assert_eq!(app.selected, 0);
    }
    assert!(matches!(app.view, AppView::Projects));
    assert_eq!(
        row_text_finder(&render_buffer(80, 30, &app))(0)
            .split_whitespace()
            .next(),
        Some("Ajax")
    );
    assert!(!buffer_rows(&render_buffer(80, 30, &app))
        .iter()
        .any(|row| row.contains("> start") || row.contains("Task name")));
}

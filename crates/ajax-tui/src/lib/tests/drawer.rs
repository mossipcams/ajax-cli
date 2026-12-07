use super::*;

#[test]
fn project_drill_view_selectables_and_rendering() {
    let mut project = App::new(sample_repos(), sample_tasks(), sample_inbox());
    drill_project(&mut project);
    let kinds: Vec<_> = project
        .selectables
        .iter()
        .map(|s| match s {
            SelectableKind::NewTask { .. } => "new_task",
            SelectableKind::Task(t) => t.qualified_handle.as_str(),
            SelectableKind::TaskAction { .. } => "task_action",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, vec!["new_task", "web/fix-login"]);
    let buffer = render_buffer(80, 30, &project);
    assert_eq!(
        find_buffer_row(&buffer, |row| row.contains("start a new task"))
            .map(|r| r.trim().to_string()),
        Some(">+ start a new task".into())
    );
    assert!(!buffer_rows(&buffer)
        .iter()
        .any(|row| row.split_whitespace().any(|w| w == "reconcile")));
    assert_eq!(
        task_rows_from_buffer(&buffer)
            .into_iter()
            .map(|r| r.handle)
            .collect::<Vec<_>>(),
        vec!["web/fix-login".to_string()]
    );
    assert_eq!(breadcrumb_words(&buffer), vec!["Ajax", ">", "web"]);
}

#[test]
fn project_inbox_activation_and_empty_cards_actions() {
    let mut inbox_proj = App::new(sample_repos(), sample_tasks(), empty_inbox());
    inbox_proj.activate_selected();
    assert_eq!(
        inbox_proj
            .selectables
            .iter()
            .filter(
                |s| matches!(s, SelectableKind::Task(t) if t.qualified_handle == "web/fix-login")
            )
            .count(),
        1
    );
    inbox_proj.select_next();
    assert_eq!(inbox_proj.selected_action().unwrap().action, "resume");
    let mut empty_cards = App::new(sample_repos(), vec![], empty_inbox());
    empty_cards.activate_selected();
    assert!(empty_cards
        .selectables
        .iter()
        .all(|s| !matches!(s, SelectableKind::Task(_))));
    assert_eq!(empty_cards.selected_action().unwrap().action, "start");
    assert!(App::new(sample_repos(), sample_tasks(), sample_inbox())
        .expanded_task
        .is_none());
}

#[test]
fn project_drawer_expand_collapse_dual_actions() {
    let mut dual = sample_tasks();
    dual[0].available_actions = vec![OperatorAction::Resume, OperatorAction::Review];
    let mut app = App::new(sample_repos(), dual, empty_inbox());
    app.activate_selected();
    expand_first_task(&mut app);
    assert_eq!(
        app.selectables
            .iter()
            .filter(|s| matches!(s, SelectableKind::TaskAction { .. }))
            .count(),
        2
    );
    assert!(app.go_back());
    assert!(app.expanded_task.is_none());
}

#[test]
fn project_switching_task_collapses_expanded_drawer() {
    let mut two = sample_tasks_with_count(2);
    for card in &mut two {
        card.available_actions = vec![OperatorAction::Resume];
    }
    let mut multi = App::new(sample_repos(), two, empty_inbox());
    multi.activate_selected();
    expand_first_task(&mut multi);
    loop {
        multi.select_next();
        if matches!(multi.selectables[multi.selected], SelectableKind::Task(_)) {
            let cur = multi.selected_task_id().cloned();
            if cur.as_ref() != multi.expanded_task.as_ref() {
                break;
            }
        }
        if multi.selected + 1 >= multi.selectables.len() {
            break;
        }
    }
    assert!(multi.expanded_task.is_none());
}

#[test]
fn project_activate_selected_dispatches_resume() {
    let mut dispatch = app_in_project_view();
    expand_first_task(&mut dispatch);
    let item = dispatch.activate_selected().unwrap();
    assert_eq!(item.task_handle, "web/fix-login");
    assert_eq!(item.action, "resume");
}

#[test]
fn project_task_row_parsed_from_buffer_at_varied_widths() {
    let parsed = task_rows_from_buffer(&render_buffer(
        80,
        30,
        &App::new(sample_repos(), sample_tasks(), empty_inbox()),
    ))
    .into_iter()
    .find(|r| r.handle == "web/fix-login")
    .expect("task row");
    assert_eq!(
        parsed,
        ParsedTaskRow {
            handle: "web/fix-login".into(),
            status: "Waiting - Waiting".into(),
            action: "Resume".into()
        }
    );
    assert_eq!(
        task_rows_from_buffer(&render_buffer(
            50,
            24,
            &App::new(sample_repos(), sample_tasks(), sample_inbox())
        ))
        .into_iter()
        .find(|r| r.handle == "web/fix-login")
        .expect("narrow")
        .handle,
        "web/fix-login"
    );
}

#[test]
fn project_expand_task_from_projects_view() {
    let mut expand = App::new(sample_repos(), sample_tasks(), empty_inbox());
    select_task_in_projects(&mut expand);
    let task_id = expand.selected_task_id().cloned().unwrap();
    assert!(expand.activate_selected().is_none());
    assert_eq!(expand.expanded_task.as_ref(), Some(&task_id));
    assert_eq!(expand.selected_action().unwrap().action, "resume");
}

#[test]
fn project_enter_defers_resume_action() {
    let mut defer_app = App::new(sample_repos(), sample_tasks(), empty_inbox());
    defer_app.select_next();
    assert!(defer_app.activate_selected().is_none());
    assert!(
        matches!(handle_cockpit_event(&mut defer_app, key_press(KeyCode::Enter, KeyModifiers::NONE), 10, &mut DeferHandler).unwrap(), EventLoopAction::Pending(PendingAction { action, .. }) if action == "resume")
    );
}

#[rstest]
#[case::canonical_annotation(false)]
#[case::probe_failure(true)]
fn cockpit_row_status_rendering(#[case] probe_failure: bool) {
    let mut tasks = sample_tasks();
    if probe_failure {
        tasks[0].status = ajax_core::ui_state::TaskStatus::Error;
        tasks[0].status_explanation =
            Some("status unavailable: tmux server unavailable".to_string());
    } else {
        tasks[0].annotations = vec![Annotation::new(
            AnnotationKind::NeedsMe,
            Evidence::LiveStatus(ajax_core::models::LiveStatusKind::WaitingForInput),
        )];
    }
    let content = render_cockpit(&sample_repos(), &tasks, &empty_inbox());
    let row = content
        .lines()
        .find(|line| line.starts_with("web/fix-login"))
        .expect("task row");
    if probe_failure {
        assert_eq!(
            row,
            "web/fix-login\tError - status unavailable: tmux server unavailable\tFix login"
        );
        assert!(!content
            .lines()
            .any(|line| line.split_whitespace().any(|w| w == "unknown")));
    } else {
        assert_eq!(row, "web/fix-login\tWaiting - Waiting\tFix login");
        for forbidden in ["blocked", "needs input", "LiveStatus"] {
            assert!(!content.contains(forbidden), "{content}");
        }
        let with_inbox = render_cockpit(&sample_repos(), &tasks, &sample_inbox());
        let lines: Vec<&str> = with_inbox.lines().collect();
        assert_eq!(
            (lines[0], lines[1], lines[3], lines[4], lines[5], lines[6]),
            (
                "Ajax Cockpit",
                "Repos: 1",
                "Task Statuses",
                "web/fix-login\tWaiting - Waiting\tFix login",
                "Inbox",
                "web/fix-login: needs_input -> resume"
            )
        );
        assert!(!with_inbox.lines().any(|line| line.starts_with("Review:")));
        assert_eq!(
            render_cockpit(&sample_repos(), &sample_tasks(), &empty_inbox())
                .lines()
                .find(|l| l.starts_with("web/fix-login"))
                .map(str::to_string),
            Some("web/fix-login\tWaiting - Waiting\tFix login".into())
        );
    }
}

#[test]
fn task_row_renders_primary_action_label_and_chrome() {
    let mut tasks = sample_tasks();
    tasks[0].primary_action = OperatorAction::Review;
    tasks[0].status = ajax_core::ui_state::TaskStatus::Waiting;
    tasks[0].status_explanation = Some("review ready".to_string());
    tasks[0].annotations = vec![Annotation::new(
        AnnotationKind::Reviewable,
        Evidence::Lifecycle(LifecycleStatus::Reviewable),
    )];
    let mut app = App::new(sample_repos(), tasks, empty_inbox());
    drill_project(&mut app);
    let parsed = task_rows_from_buffer(&render_buffer(80, 30, &app))
        .into_iter()
        .find(|row| row.handle == "web/fix-login")
        .expect("task row");
    assert_eq!(
        parsed,
        ParsedTaskRow {
            handle: "web/fix-login".to_string(),
            status: "Waiting - review ready".to_string(),
            action: "Review".to_string(),
        }
    );
}

#[test]
fn refresh_and_reload_update_snapshot_and_clamp_selection() {
    let mut app = App::new(sample_repos(), sample_tasks(), empty_inbox());
    app.select_next();
    let selected_before = app.selected;
    let mut refreshed_tasks = sample_tasks();
    refreshed_tasks[0].status = ajax_core::ui_state::TaskStatus::Waiting;
    refreshed_tasks[0].status_explanation = Some("waiting for approval".to_string());
    app.apply_refresh(snap(refreshed_tasks, empty_inbox()));
    assert_eq!(app.selected, selected_before);
    let row = task_rows_from_buffer(&render_buffer(80, 30, &app))
        .into_iter()
        .find(|row| row.handle == "web/fix-login")
        .expect("fix-login row");
    assert_eq!(row.status, "Waiting - waiting for approval");
    app.selected = 99;
    app.reload(sample_repos(), vec![], empty_inbox());
    assert_eq!(app.selected, 0);
    assert_eq!(app.selected_action().unwrap().action, "status");
    let mut removed = app_in_project_view();
    let task_idx = removed
        .selectables
        .iter()
        .position(|s| matches!(s, SelectableKind::Task(_)))
        .expect("task");
    removed.selected = task_idx;
    let item = removed.selected_action().expect("task row");
    removed.activate_selected();
    super::handle_action_result(
        &mut removed,
        &item,
        Ok(ActionOutcome::Refresh(snap(vec![], empty_inbox()))),
    )
    .unwrap();
    assert!(matches!(&removed.view, AppView::Projects));
    assert_eq!(removed.selected_action().unwrap().action, "status");
    let task_id = TaskId::new("task-1");
    let mut drop = expanded_project_app();
    drop.apply_refresh(snap(vec![], empty_inbox()));
    assert!(
        drop.expanded_task.is_none()
            && !drop.selectables.iter().any(|s| matches!(
                s,
                SelectableKind::Task(_) | SelectableKind::TaskAction { .. }
            ))
    );
    let mut archived = expanded_project_app();
    assert_eq!(
        archived.expanded_task.as_ref(),
        Some(&TaskId::new("task-1"))
    );
    let mut removed_cards = sample_tasks();
    removed_cards[0].lifecycle = LifecycleStatus::Removed;
    archived.apply_refresh(snap(removed_cards, empty_inbox()));
    assert!(
        archived.expanded_task.is_none()
            && !archived.selectables.iter().any(
                |s| matches!(s, SelectableKind::TaskAction { task, .. } if task.id == task_id)
            )
    );
    let mut restore = expanded_project_app();
    restore.optimistically_remove_task(&task_id);
    restore.apply_refresh(snap(sample_tasks(), sample_inbox()));
    assert!(restore
        .selectables
        .iter()
        .any(|s| matches!(s, SelectableKind::Task(t) if t.id == task_id)));
}

#[test]
fn feed_viewport_layout_and_scroll_bounds() {
    let mut app = app_in_project_view_with_task_count(3);
    assert_eq!(super::feed_screen_rows(&app, 10), 1..9);
    app.notify_system(
        "done".to_string(),
        super::Severity::Success,
        super::cockpit_state::Origin::UserAction,
    );
    assert_eq!(super::feed_screen_rows(&app, 10), 1..8);
    let mut top = App::new(sample_repos(), sample_tasks(), sample_inbox());
    top.select_next();
    top.select_next();
    top.ensure_visible(2);
    let range = selectable_row_layout(&top)[top.selected].clone();
    assert!(top.viewport_scroll <= range.start);
    assert!(range.end <= top.viewport_scroll + 2);
}

#[test]
fn cockpit_terminal_render_quality() {
    let top = App::new(sample_repos(), sample_tasks(), sample_inbox());
    let backend = TestBackend::new(80, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| render_ui(f, &top)).unwrap();
    let content = terminal.backend().buffer().content();
    assert_eq!(content.iter().filter(|c| c.symbol().is_empty()).count(), 0);
    assert!(render_to_string(80, 30, &top).is_ascii());
    let header = row_text_finder(&render_buffer(80, 30, &top))(0);
    assert_eq!(header.split_whitespace().next(), Some("Ajax"));
    assert_eq!(
        header.split_whitespace().rev().take(2).collect::<Vec<_>>(),
        vec!["repos", "1"]
    );
    assert_eq!(header.find("[AJAX]"), None);
    assert_eq!(feed_top_row(&top), 1);
    let mut two_repos = sample_repos();
    two_repos.repos.push(RepoSummary {
        name: "api".into(),
        path: "/repo/api".into(),
        active_tasks: 0,
        attention_items: 0,
        reviewable_tasks: 0,
        cleanable_tasks: 0,
    });
    let row0 = row_text_finder(&render_buffer(
        80,
        30,
        &App::new(two_repos, sample_tasks(), sample_inbox()),
    ))(0);
    assert_eq!(
        row0.split_whitespace().rev().take(2).collect::<Vec<_>>(),
        vec!["repos", "2"]
    );
    let mut subview = App::new(sample_repos(), sample_tasks(), sample_inbox());
    drill_project(&mut subview);
    assert_eq!(feed_top_row(&subview), 1);
    let mut drawer = app_in_project_view();
    drawer.select_next();
    drawer.select_next();
    drawer.activate_selected();
    let backend = TestBackend::new(80, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| render_ui(f, &drawer)).unwrap();
    let colors = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.fg)
        .collect::<Vec<_>>();
    assert_eq!(
        colors
            .iter()
            .copied()
            .filter(|c| *c == primary_accent() || *c == secondary_accent())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        2
    );
    for bad in [
        Color::LightCyan,
        Color::LightGreen,
        Color::LightBlue,
        Color::LightMagenta,
    ] {
        assert_eq!(
            colors.iter().filter(|&&c| c == bad).count(),
            0,
            "old accent {bad:?}"
        );
    }
}

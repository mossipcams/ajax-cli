use super::*;

#[test]
fn palette_has_no_other_hardcoded_colors_in_production() {
    let banned = [
        "Color::White",
        "Color::Yellow",
        "Color::LightYellow",
        "Color::LightCyan",
        "Color::LightGreen",
        "Color::LightBlue",
        "Color::LightMagenta",
        "Color::Red",
        "Color::Green",
        "Color::Blue",
        "Color::Cyan",
        "Color::Magenta",
        "Color::Black",
        "Color::Gray",
        "Color::DarkGray",
    ];
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in ["src/lib.rs", "src/actions.rs", "src/rendering.rs"] {
        let path = manifest_dir.join(relative);
        let source = std::fs::read_to_string(&path).unwrap();
        let cutoff = source.find("mod tests {").unwrap_or(source.len());
        let production = &source[..cutoff];
        for substring in banned {
            assert!(
                !production.contains(substring),
                "{relative} production should not contain `{substring}` — route through palette.rs"
            );
        }
    }
}

#[test]
fn palette_surface_is_four_accents_plus_two_greys() {
    let entries = [
        ("accent_primary", primary_accent(), Color::Indexed(110)),
        ("accent_warning", secondary_accent(), Color::Indexed(179)),
        ("accent_danger", danger_accent(), Color::Indexed(174)),
        ("accent_success", accent_success(), Color::Indexed(108)),
        ("text_data", muted_text(), Color::Indexed(248)),
        ("text_chrome", subtle_text(), Color::Indexed(244)),
    ];
    for (name, actual, expected) in entries {
        assert_eq!(actual, expected, "palette::{name} drift");
    }
    let colors: Vec<Color> = entries.iter().map(|(_, c, _)| *c).collect();
    for (i, a) in colors.iter().enumerate() {
        for b in &colors[i + 1..] {
            assert_ne!(a, b, "palette entries should be distinct");
        }
    }
    assert_eq!(
        selected_highlight(),
        Style::default().add_modifier(Modifier::BOLD)
    );
    assert_eq!(primary_accent(), bucket_color(StatusBucket::Active));
    assert_eq!(secondary_accent(), bucket_color(StatusBucket::NeedsYou));
    assert_eq!(danger_accent(), bucket_color(StatusBucket::Stuck));
    assert_eq!(muted_text(), bucket_color(StatusBucket::Idle));
    assert_eq!(subtle_text(), Color::Indexed(244));
    assert_eq!(
        crate::rendering::bucket_color(crate::rendering::StatusBucket::Active),
        primary_accent()
    );
    let subtle = match subtle_text() {
        Color::Indexed(v) => v,
        other => panic!("subtle_text Indexed; got {other:?}"),
    };
    let muted = match muted_text() {
        Color::Indexed(v) => v,
        other => panic!("muted_text Indexed; got {other:?}"),
    };
    assert!(subtle > 240);
    assert!(muted > subtle);
}

#[test]
fn row_chrome_helpers_preserve_visible_glyphs_and_styles() {
    let urgent_item = AnnotationItem {
        task_id: TaskId::new("task-1"),
        task_handle: "web/fix".to_string(),
        reason: "waiting for input".to_string(),
        severity: 30,
        action: OperatorAction::Resume,
    };

    assert_eq!(priority_accent(urgent_item.severity), secondary_accent());
    assert_eq!(action_glyph("help").content.as_ref(), "?");
    assert_eq!(
        action_glyph("help").style,
        Style::default()
            .fg(secondary_accent())
            .add_modifier(Modifier::BOLD)
    );
    assert_eq!(action_glyph("unknown").content.as_ref(), ".");
    assert_eq!(
        crate::actions::action_chrome("help").label_style,
        Style::default()
            .fg(primary_accent())
            .add_modifier(Modifier::BOLD)
    );
    assert_eq!(
        crate::actions::action_chrome("unknown").label_style,
        Style::default().fg(muted_text())
    );
    for action in OperatorAction::all() {
        assert_ne!(
            crate::actions::action_chrome(action.as_str()).glyph,
            ".",
            "{action:?}"
        );
    }
    let open_style = Style::default()
        .fg(primary_accent())
        .add_modifier(Modifier::BOLD);
    let open = crate::actions::action_chrome(OperatorAction::Resume.as_str());
    assert_eq!(open.glyph_style, open_style);
    assert_eq!(open.label_style, open_style);
    let ship_style = Style::default()
        .fg(secondary_accent())
        .add_modifier(Modifier::BOLD);
    let ship = crate::actions::action_chrome(OperatorAction::Ship.as_str());
    assert_eq!(ship.glyph_style, ship_style);
    assert_eq!(ship.label_style, ship_style);
    let typed = crate::actions::operator_action_chrome(OperatorAction::Resume);
    assert_eq!(typed.glyph, ">");
    assert_eq!(typed.label_style, open_style);
    for (priority, color) in [
        (0, danger_accent()),
        (19, danger_accent()),
        (20, secondary_accent()),
        (49, secondary_accent()),
        (50, primary_accent()),
    ] {
        assert_eq!(priority_accent(priority), color);
    }
    for (bucket, glyph) in [
        (StatusBucket::Active, "▸"),
        (StatusBucket::NeedsYou, "?"),
        (StatusBucket::Stuck, "!"),
        (StatusBucket::Done, "✓"),
        (StatusBucket::Idle, "·"),
    ] {
        assert_eq!(bucket_glyph(bucket), glyph);
        assert_eq!(crate::rendering::bucket_glyph(bucket), glyph);
    }
}

#[test]
fn project_subtitle_counts_and_pluralization() {
    let idle = RepoSummary {
        name: "web".into(),
        path: "/repo".into(),
        active_tasks: 0,
        attention_items: 0,
        reviewable_tasks: 0,
        cleanable_tasks: 0,
    };
    let busy = RepoSummary {
        active_tasks: 1,
        attention_items: 2,
        reviewable_tasks: 3,
        cleanable_tasks: 4,
        ..idle.clone()
    };
    assert_eq!(project_subtitle(&idle), "idle");
    assert_eq!(
        project_subtitle(&busy),
        "1 active - 2 need you - 3 review - 4 clean"
    );
    for (n, expected) in [(1, "1 needs you"), (2, "2 need you")] {
        let repo = RepoSummary {
            attention_items: n,
            ..idle.clone()
        };
        assert_eq!(project_subtitle(&repo), expected);
    }
}

#[test]
fn feed_row_column_layouts_use_pipes_and_tight_handles() {
    let task_app = app_in_project_view_with_task_count(1);
    let parsed = task_rows_from_buffer(&render_buffer(80, 20, &task_app))
        .into_iter()
        .find(|row| row.handle == "web/task-0")
        .expect("task row should render");
    assert_eq!(
        parsed,
        ParsedTaskRow {
            handle: "web/task-0".to_string(),
            status: "Idle - Idle".to_string(),
            action: "Resume".to_string(),
        }
    );
    let inbox_buffer = render_buffer(
        80,
        20,
        &App::new(sample_repos(), sample_tasks(), sample_inbox()),
    );
    let inbox_row = buffer_rows(&inbox_buffer)
        .into_iter()
        .find(|t| t.contains("fix-login") && t.contains("needs_input"))
        .expect("inbox row should render");
    assert_eq!(inbox_row.matches('|').count(), 2);
    let orphan_inbox = InboxResponse {
        items: vec![AnnotationItem {
            task_id: TaskId::new("t-1"),
            task_handle: "autosnooze/open-deps".into(),
            reason: "needs input".into(),
            severity: 30,
            action: OperatorAction::Resume,
        }],
    };
    let orphan_buf = render_buffer(120, 30, &App::new(sample_repos(), vec![], orphan_inbox));
    let orphan_row = find_buffer_row(&orphan_buf, |row| row.contains('!')).expect("orphan inbox");
    let parsed_orphan = parse_inbox_row(&orphan_row).expect("parsed");
    assert_eq!(
        parsed_orphan,
        ParsedInboxRow {
            repo: "autosnooze".into(),
            task_id: "open-deps".into(),
            reason: "needs input".into()
        }
    );
    assert!(buffer_rows(&orphan_buf)
        .iter()
        .all(|row| !row.split_whitespace().any(|w| w == "autosnooze/open-deps")));
    assert!(buffer_rows(&orphan_buf)
        .iter()
        .all(|row| !(row.split_whitespace().any(|w| w == "Resume") && row.contains('!'))));
    let project_row = buffer_rows(&render_buffer(
        80,
        20,
        &App::new(sample_repos(), sample_tasks(), empty_inbox()),
    ))
    .into_iter()
    .find(|t| t.contains("web") && t.contains("active"))
    .expect("project row should render");
    assert!(project_row.matches('|').count() >= 1);
    let mut repos = sample_repos();
    repos.repos[0].cleanable_tasks = 1;
    let project = parse_project_row(
        &find_buffer_row(
            &render_buffer(80, 30, &App::new(repos, sample_tasks(), sample_inbox())),
            |row| row.contains("web|") && row.contains("review"),
        )
        .expect("project"),
    )
    .expect("parsed");
    assert_eq!(
        project,
        ParsedProjectRow {
            name: "web".into(),
            subtitle: "1 active - 1 needs you - 1 review - 1 clean".into()
        }
    );
}

#[test]
fn task_rows_have_no_trailing_padding_when_handle_lengths_vary() {
    let mut cards = sample_tasks_with_count(2);
    cards[0].qualified_handle = "web/x".to_string();
    cards[1].qualified_handle = "web/very-long-handle-name".to_string();
    let mut app = App::new(sample_repos(), cards.clone(), empty_inbox());
    app.activate_selected();
    let buffer = render_buffer(120, 20, &app);
    let row_text = row_text_finder(&buffer);

    for card in &cards {
        let row = (0..buffer.area.height)
            .map(&row_text)
            .find(|t| t.contains(&card.qualified_handle))
            .unwrap_or_else(|| panic!("row for {} should render", card.qualified_handle));
        let after_handle = row
            .split(card.qualified_handle.as_str())
            .nth(1)
            .expect("handle present");
        let leading = after_handle.chars().take_while(|c| *c == ' ').count();
        assert_eq!(
            leading, 0,
            "row for {} should follow handle immediately with '|' (no leading space), got {leading}: {row:?}",
            card.qualified_handle
        );
    }
}

#[rstest]
#[case::top_level(false, " up/down select   enter open   ^T new task   ? help   q quit")]
#[case::nested_project(
    true,
    " up/down select   enter open   ^T new task   ? help   esc/h back   q quit"
)]
fn status_bar_advertises_actions_for_view_depth(#[case] nested: bool, #[case] expected: &str) {
    let buffer = if nested {
        let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
        drill_project(&mut app);
        render_buffer(80, 30, &app)
    } else {
        render_buffer(
            80,
            30,
            &App::new(sample_repos(), sample_tasks(), sample_inbox()),
        )
    };
    let status_bar = status_bar_line(&buffer);
    assert_eq!(status_bar.trim_end(), expected);
    if !nested {
        assert_eq!(status_bar.find("esc/h back"), None);
        assert_eq!(status_bar.find("esc/h erase/back"), None);
    }
}

#[test]
fn waiting_task_rows_render_live_status_and_needs_you_chrome() {
    let mut tasks = sample_tasks();
    tasks[0].status = ajax_core::ui_state::TaskStatus::Waiting;
    tasks[0].status_explanation = Some("waiting for approval".to_string());
    tasks[0].annotations = vec![Annotation::new(
        AnnotationKind::NeedsMe,
        Evidence::LiveStatus(ajax_core::models::LiveStatusKind::WaitingForInput),
    )];
    for evidence in [
        Evidence::SideFlag(ajax_core::models::SideFlag::NeedsInput),
        Evidence::LiveStatus(ajax_core::models::LiveStatusKind::WaitingForInput),
    ] {
        assert_eq!(evidence.attention_label(), "needs input");
    }
    let card = &tasks[0];
    assert_eq!(
        crate::rendering::task_card_bucket(card),
        StatusBucket::NeedsYou
    );
    assert_eq!(
        task_glyph(card).style.fg,
        Some(bucket_color(StatusBucket::NeedsYou))
    );
    let mut app = App::new(sample_repos(), tasks, empty_inbox());
    app.activate_selected();
    let parsed = task_rows_from_buffer(&render_buffer(80, 30, &app))
        .into_iter()
        .find(|row| row.handle == "web/fix-login")
        .expect("task row");
    assert_eq!(
        parsed,
        ParsedTaskRow {
            handle: "web/fix-login".to_string(),
            status: "Waiting - waiting for approval".to_string(),
            action: "Resume".to_string(),
        }
    );
}

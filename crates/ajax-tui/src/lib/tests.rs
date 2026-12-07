use crate::palette::{
    accent_danger as danger_accent, accent_primary as primary_accent, accent_success,
    accent_warning as secondary_accent, selected_highlight, text_chrome as subtle_text,
    text_data as muted_text,
};

use super::{
    action_glyph, bucket_color, bucket_glyph, cockpit_state, feed_screen_rows, feed_top_row,
    handle_action_result, handle_cockpit_event, priority_accent, project_subtitle, render_cockpit,
    render_ui, selectable_row_layout, task_glyph, ActionOutcome, App, AppView, CockpitEventHandler,
    CockpitSnapshot, EventLoopAction, PendingAction, SelectableKind, Severity, StatusBucket,
};
use ajax_core::{
    models::{
        Annotation, AnnotationKind, CockpitActionItem, Evidence, LifecycleStatus, OperatorAction,
        TaskId,
    },
    output::{AnnotationItem, InboxResponse, RepoSummary, ReposResponse, TaskCard},
    ui_state::TaskStatus,
};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::{
    backend::TestBackend,
    style::{Color, Modifier, Style},
    Terminal,
};
use rstest::rstest;

fn sample_repos() -> ReposResponse {
    ReposResponse {
        repos: vec![RepoSummary {
            name: "web".to_string(),
            path: "/Users/matt/projects/web".to_string(),
            active_tasks: 1,
            attention_items: 1,
            reviewable_tasks: 1,
            cleanable_tasks: 0,
        }],
    }
}

fn sample_card(
    id: &str,
    handle: &str,
    title: &str,
    status: TaskStatus,
    lifecycle: LifecycleStatus,
) -> TaskCard {
    TaskCard {
        id: TaskId::new(id),
        qualified_handle: handle.to_string(),
        title: title.to_string(),
        status,
        status_explanation: Some(status.as_str().to_string()),
        lifecycle,
        last_activity_at: std::time::UNIX_EPOCH,
        annotations: Vec::new(),
        primary_action: OperatorAction::Resume,
        available_actions: vec![OperatorAction::Resume],
        remediations: Vec::new(),
        attention: ajax_core::ui_state::AttentionBand::Idle,
    }
}

fn sample_tasks() -> Vec<TaskCard> {
    vec![sample_card(
        "task-1",
        "web/fix-login",
        "Fix login",
        TaskStatus::Waiting,
        LifecycleStatus::Active,
    )]
}

fn sample_tasks_with_count(count: usize) -> Vec<TaskCard> {
    (0..count)
        .map(|idx| {
            sample_card(
                &format!("task-{idx}"),
                &format!("web/task-{idx}"),
                &format!("Task {idx}"),
                TaskStatus::Idle,
                LifecycleStatus::Active,
            )
        })
        .collect()
}

fn sample_inbox() -> InboxResponse {
    InboxResponse {
        items: vec![AnnotationItem {
            task_id: TaskId::new("task-99"),
            task_handle: "web/fix-login".to_string(),
            reason: "needs_input".to_string(),
            severity: 30,
            action: OperatorAction::Resume,
        }],
    }
}

fn empty_inbox() -> InboxResponse {
    InboxResponse { items: vec![] }
}

fn snap(cards: Vec<TaskCard>, inbox: InboxResponse) -> CockpitSnapshot {
    CockpitSnapshot {
        repos: sample_repos(),
        cards,
        inbox,
    }
}

fn key_press(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

fn breadcrumb_words(buffer: &ratatui::buffer::Buffer) -> Vec<String> {
    row_text_finder(buffer)(0)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn drill_project(app: &mut App) {
    app.select_next();
    app.activate_selected();
}

fn drill_new_task_input(app: &mut App) {
    drill_project(app);
    app.activate_selected();
}

fn expand_first_task(app: &mut App) {
    let idx = app
        .selectables
        .iter()
        .position(|s| matches!(s, SelectableKind::Task(_)))
        .expect("task selectable");
    app.selected = idx;
    app.activate_selected();
}

fn expanded_project_app() -> App {
    let mut app = app_in_project_view();
    expand_first_task(&mut app);
    app
}

fn select_task_in_projects(app: &mut App) {
    while !matches!(
        app.selectables.get(app.selected),
        Some(SelectableKind::Task(_))
    ) {
        app.select_next();
    }
}

fn app_with_drawer_action_ready() -> App {
    let mut app = app_in_project_view();
    app.select_next();
    app.select_next();
    app.activate_selected();
    app
}

fn press_enter(app: &mut App, handler: &mut impl CockpitEventHandler) -> EventLoopAction {
    handle_cockpit_event(
        app,
        key_press(KeyCode::Enter, KeyModifiers::NONE),
        10,
        handler,
    )
    .unwrap()
}

fn dual_repo_api_project_app() -> App {
    let repo = |name: &str, attn: u32| RepoSummary {
        name: name.into(),
        path: format!("/p/{name}"),
        active_tasks: 1,
        attention_items: attn,
        reviewable_tasks: 0,
        cleanable_tasks: 0,
    };
    let repos = ReposResponse {
        repos: vec![repo("web", 1), repo("api", 0)],
    };
    let tasks = vec![
        sample_card(
            "task-1",
            "web/fix-login",
            "Fix login",
            TaskStatus::Waiting,
            LifecycleStatus::Active,
        ),
        sample_card(
            "task-2",
            "api/add-cache",
            "Add cache",
            TaskStatus::Idle,
            LifecycleStatus::Active,
        ),
    ];
    let inbox = InboxResponse {
        items: vec![
            AnnotationItem {
                task_id: TaskId::new("task-1"),
                task_handle: "web/fix-login".into(),
                reason: "needs_input".into(),
                severity: 10,
                action: OperatorAction::Resume,
            },
            AnnotationItem {
                task_id: TaskId::new("task-2"),
                task_handle: "api/add-cache".into(),
                reason: "stale task".into(),
                severity: 60,
                action: OperatorAction::Resume,
            },
        ],
    };
    let mut app = App::new(repos, tasks, inbox);
    app.select_next();
    app.select_next();
    app.select_next();
    app.activate_selected();
    app
}

fn row_text_finder<'a>(buffer: &'a ratatui::buffer::Buffer) -> impl Fn(u16) -> String + 'a {
    let width = buffer.area.width;
    move |y: u16| (0..width).map(|x| buffer[(x, y)].symbol()).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedTaskRow {
    handle: String,
    status: String,
    action: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedInboxRow {
    repo: String,
    task_id: String,
    reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedProjectRow {
    name: String,
    subtitle: String,
}

fn parse_task_row(row: &str) -> Option<ParsedTaskRow> {
    let trimmed = row.trim();
    let slash = trimmed.find('/')?;
    let handle_start = trimmed[..slash]
        .char_indices()
        .rev()
        .find(|(_, c)| !matches!(c, 'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_'))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let rest = trimmed[handle_start..].trim_start();
    let mut parts = rest.splitn(3, '|');
    let handle = parts.next()?.trim().to_string();
    if !handle.contains('/') {
        return None;
    }
    let status = parts.next()?.trim().to_string();
    let action_raw = parts.next()?.trim().to_string();
    let action = action_raw
        .split_whitespace()
        .next()
        .unwrap_or(action_raw.as_str())
        .to_string();
    Some(ParsedTaskRow {
        handle,
        status,
        action,
    })
}

fn parse_inbox_row(row: &str) -> Option<ParsedInboxRow> {
    let trimmed = row.trim();
    let bang = trimmed.find('!')?;
    let after = trimmed[bang + 1..].trim_start();
    let mut parts = after.splitn(3, '|');
    let repo = parts.next()?.trim().to_string();
    let task_id = parts.next()?.trim().to_string();
    let reason = parts.next()?.trim().to_string();
    if repo.is_empty() || task_id.is_empty() || reason.is_empty() {
        return None;
    }
    Some(ParsedInboxRow {
        repo,
        task_id,
        reason,
    })
}

fn parse_project_row(row: &str) -> Option<ParsedProjectRow> {
    let trimmed = row.trim();
    let pipe = trimmed.find('|')?;
    let name = trimmed[..pipe].split_whitespace().next_back()?.to_string();
    let subtitle = trimmed[pipe + 1..].trim().to_string();
    Some(ParsedProjectRow { name, subtitle })
}

fn buffer_rows(buffer: &ratatui::buffer::Buffer) -> Vec<String> {
    let row_text = row_text_finder(buffer);
    (0..buffer.area.height).map(row_text).collect()
}

fn find_buffer_row(
    buffer: &ratatui::buffer::Buffer,
    predicate: impl Fn(&str) -> bool,
) -> Option<String> {
    buffer_rows(buffer).into_iter().find(|row| predicate(row))
}

fn section_header_row(buffer: &ratatui::buffer::Buffer, section: &str) -> Option<String> {
    find_buffer_row(buffer, |row| {
        let trimmed = row.trim();
        trimmed.starts_with("-- ") && trimmed.contains(section)
    })
}

fn status_bar_line(buffer: &ratatui::buffer::Buffer) -> String {
    let y = buffer.area.height.saturating_sub(1);
    row_text_finder(buffer)(y)
}

fn task_rows_from_buffer(buffer: &ratatui::buffer::Buffer) -> Vec<ParsedTaskRow> {
    buffer_rows(buffer)
        .iter()
        .filter_map(|row| parse_task_row(row))
        .collect()
}

fn render_buffer(width: u16, height: u16, app: &App) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| render_ui(f, app)).unwrap();
    terminal.backend().buffer().clone()
}

fn render_to_string(width: u16, height: u16, app: &App) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| render_ui(f, app)).unwrap();
    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect()
}

fn app_in_project_view() -> App {
    let mut app = App::new(sample_repos(), sample_tasks(), sample_inbox());
    app.select_next();
    assert!(app.activate_selected().is_none());
    app
}

fn app_in_project_view_with_task_count(count: usize) -> App {
    let mut app = App::new(
        sample_repos(),
        sample_tasks_with_count(count),
        empty_inbox(),
    );
    app.activate_selected();
    app
}

fn app_in_empty_new_task_input() -> App {
    let mut app = app_in_project_view();
    assert!(app.activate_selected().is_none());
    assert!(matches!(
        &app.view,
        AppView::NewTaskInput { repo, title } if repo == "web" && title.is_empty()
    ));
    app
}

struct NoopHandler;

impl CockpitEventHandler for NoopHandler {
    fn on_action(&mut self, _: &CockpitActionItem) -> std::io::Result<ActionOutcome> {
        Ok(ActionOutcome::Message("ignored".to_string()))
    }
}

struct DeferHandler;

impl CockpitEventHandler for DeferHandler {
    fn on_action(&mut self, item: &CockpitActionItem) -> std::io::Result<ActionOutcome> {
        Ok(ActionOutcome::Defer(PendingAction {
            task_handle: item.task_handle.clone(),
            action: item.action.clone(),
            task_title: None,
        }))
    }
}

#[derive(Default)]
struct ConfirmHandler {
    asked: usize,
    confirmed: usize,
}

impl CockpitEventHandler for ConfirmHandler {
    fn on_action(&mut self, _: &CockpitActionItem) -> std::io::Result<ActionOutcome> {
        self.asked += 1;
        Ok(ActionOutcome::Confirm(
            "press enter again to confirm".to_string(),
        ))
    }

    fn on_confirmed_action(&mut self, _: &CockpitActionItem) -> std::io::Result<ActionOutcome> {
        self.confirmed += 1;
        Ok(ActionOutcome::Message("confirmed".to_string()))
    }
}

fn handle_with_noop(app: &mut App, event: Event, height: usize) -> EventLoopAction {
    let mut handler = NoopHandler;
    handle_cockpit_event(app, event, height, &mut handler).unwrap()
}

fn mouse_down(row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 2,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn mouse_scroll(kind: MouseEventKind) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column: 0,
        row: 1,
        modifiers: KeyModifiers::NONE,
    })
}

fn confirm_resume_item() -> CockpitActionItem {
    CockpitActionItem {
        task_id: TaskId::new("task-1"),
        task_handle: "web/fix-login".into(),
        reason: "open".into(),
        priority: 50,
        action: "resume".into(),
    }
}

#[path = "tests/rows.rs"]
mod rows;

#[path = "tests/drawer.rs"]
mod drawer;

#[path = "tests/input_keys.rs"]
mod input_keys;

#[path = "tests/feed_navigation.rs"]
mod feed_navigation;

#[path = "tests/task_actions.rs"]
mod task_actions;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend, layout::Position};

use crate::action::{Action, TasksAction};
use crate::components::Component;
use crate::repo_id::RepoId;
use crate::session::activity::LiveActivity;
use crate::session::backends::AgentState;
use crate::tasks::{TaskDetail, TaskItem, TaskReadiness};
use crate::theme::Theme;

use super::TasksPanel;

fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let area = buf.area;
    let mut out = String::new();
    for y in 0..area.height {
        for x in 0..area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn long_task_items() -> Vec<TaskItem> {
    vec![
        TaskItem {
            id: "demo-1".into(),
            title: "Inherit workspace source-tab working directory on pane split".into(),
            status: "in_progress".into(),
            readiness: TaskReadiness::InProgress,
            priority: Some(2),
            issue_type: Some("bug".into()),
            assignee: Some("alice".into()),
            updated_at: "2026-12-20".into(),
            blocked_by: Vec::new(),
            dependency_count: 0,
            dependent_count: 0,
            comment_count: 0,
        },
        TaskItem {
            id: "demo-2".into(),
            title: "Short".into(),
            status: "open".into(),
            readiness: TaskReadiness::Ready,
            priority: Some(1),
            issue_type: Some("task".into()),
            assignee: None,
            updated_at: "2026-12-20".into(),
            blocked_by: Vec::new(),
            dependency_count: 0,
            dependent_count: 0,
            comment_count: 0,
        },
    ]
}

fn empty_body_detail(id: &str, title: &str, readiness: TaskReadiness) -> TaskDetail {
    TaskDetail {
        id: id.into(),
        title: title.into(),
        status: readiness.label().into(),
        readiness,
        priority: Some(2),
        issue_type: Some("bug".into()),
        assignee: Some("Alice".into()),
        created_by: Some("Alice".into()),
        owner: Some("alice@example.com".into()),
        created_at: "2026-12-19".into(),
        started_at: "2026-12-20".into(),
        updated_at: "2026-12-20".into(),
        closed_at: String::new(),
        external_ref: Some("gh-42".into()),
        parent: Some("demo-epic".into()),
        labels: Vec::new(),
        description: String::new(),
        design: String::new(),
        acceptance_criteria: String::new(),
        notes: String::new(),
        close_reason: String::new(),
        dependencies: Vec::new(),
        dependents: Vec::new(),
        comments: Vec::new(),
    }
}

#[test]
fn horizontal_scroll_reveals_clipped_task_titles_via_keys_mouse_and_arrows() {
    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.focused = true;
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "demo-web", "active");
    panel.set_data("beads", long_task_items(), "demo-web", "active");

    let mut terminal = Terminal::new(TestBackend::new(36, 8)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let initial = buffer_text(&terminal);
    assert!(initial.contains("demo-1 Inherit workspace"), "{initial}");
    assert!(!initial.contains("pane split"), "{initial}");
    assert!(
        initial.contains('\u{203a}'),
        "right overflow arrow should render:\n{initial}"
    );
    assert!(
        !initial.contains('\u{2039}'),
        "left overflow arrow must stay hidden at offset 0:\n{initial}"
    );
    assert!(panel.activity_view.max_h_scroll > 0);
    let right_arrow = panel.activity_view.right_arrow.expect("right arrow hitbox");
    // Inset strictly from outer seam columns (0 and width - 1).
    assert!(right_arrow.x >= 1 && right_arrow.right() <= 35);
    assert!(panel.is_on_scroll_indicator(Position::new(right_arrow.x + 1, right_arrow.y)));

    // Clicking the right overflow arrow scrolls right and reveals the left arrow.
    let res = panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: right_arrow.x + 1,
            row: right_arrow.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert!(matches!(res, Some(Action::Render)));
    assert_eq!(panel.activity_view.h_scroll, 8);

    // Keyboard `l` / `Right` and mouse `ScrollRight` / `Shift+ScrollDown` reach the end.
    for _ in 0..10 {
        panel
            .handle_key_event(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE))
            .unwrap();
    }
    assert_eq!(
        panel.activity_view.h_scroll,
        panel.activity_view.max_h_scroll
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let at_end = buffer_text(&terminal);
    assert!(at_end.contains("pane split"), "{at_end}");
    assert!(at_end.contains('\u{2039}'), "{at_end}");
    assert!(!at_end.contains('\u{203a}'), "{at_end}");

    // Selecting a shorter row while scrolled far right still paints selection_bg across the row.
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(panel.selected_id(), Some("demo-2"));
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buf = terminal.backend().buffer();
    assert_eq!(
        buf[(4, 2)].bg,
        panel.theme.file_list.selection_bg,
        "selected row highlight must remain visible when horizontally scrolled"
    );

    // Trackpad ScrollLeft and Shift+ScrollUp scroll back toward column 0.
    let before = panel.activity_view.h_scroll;
    panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::ScrollLeft,
            column: 5,
            row: 1,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert_eq!(panel.activity_view.h_scroll, before - 4);
    panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 5,
            row: 1,
            modifiers: KeyModifiers::SHIFT,
        })
        .unwrap();
    assert_eq!(panel.activity_view.h_scroll, before - 8);
}

#[test]
fn split_mode_scrolls_activity_and_tasks_horizontally_independently() {
    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.focused = true;
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "demo-web", "active");
    panel.set_data("beads", long_task_items(), "demo-web", "active");
    panel.set_live_activities(
        vec![LiveActivity {
            handle: "block:a1".into(),
            location: "feat/long-branch-name".into(),
            app: "codex".into(),
            thread: None,
            state: Some(AgentState::Working),
            state_tag: "working".into(),
            goal: Some("Very long activity goal extending past narrow viewport".into()),
            now_lines: vec!["Running verification".into()],
            steps: vec![],
            recent_tail: vec![],
            cwd: PathBuf::from("/repo"),
            can_focus: true,
        }],
        Some("block:a1"),
    );

    let mut terminal = Terminal::new(TestBackend::new(36, 14)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    assert!(panel.activity_view.max_h_scroll > 0);
    assert!(panel.tasks_view.max_h_scroll > 0);

    // Mouse ScrollRight over Tasks scrolls only tasks_view.
    let task_pos = Position::new(4, panel.tasks_view.area.y + 1);
    panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::ScrollRight,
            column: task_pos.x,
            row: task_pos.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert_eq!(panel.activity_view.h_scroll, 0);
    assert_eq!(panel.tasks_view.h_scroll, 4);

    // Keyboard `l` while Activity is selected scrolls activity_view only.
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(panel.activity_view.h_scroll, 4);
    assert_eq!(panel.tasks_view.h_scroll, 4);

    // Moving selection down to Tasks routes `l` to tasks_view.
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(panel.selected_id(), Some("demo-1"));
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(panel.activity_view.h_scroll, 4);
    assert_eq!(panel.tasks_view.h_scroll, 8);
}

#[test]
fn narrow_task_detail_wraps_full_title_shows_metadata_and_handles_empty_description() {
    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.focused = true;
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "demo-web", "active");
    panel.set_data("beads", long_task_items(), "demo-web", "active");
    panel.set_linked_worktrees(HashMap::from([(
        "demo-1".to_owned(),
        "feat/demo-1-source-tab".to_owned(),
    )]));

    let open = panel
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .unwrap();
    let generation = match open {
        Some(Action::Tasks(TasksAction::OpenDetail { generation, .. })) => generation,
        other => panic!("expected OpenDetail, got {other:?}"),
    };
    panel.set_detail_loaded(
        generation,
        Ok(empty_body_detail(
            "demo-1",
            "Inherit workspace source-tab working directory on pane split",
            TaskReadiness::InProgress,
        )),
    );

    let mut terminal = Terminal::new(TestBackend::new(38, 28)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let rendered = buffer_text(&terminal);
    // Compact border title preserves `(Esc to close)` even at 38 columns.
    assert!(rendered.contains("demo-1 (Esc to close)"), "{rendered}");
    // Full wrapped title appears inside the detail body.
    assert!(
        rendered.contains("Inherit workspace source-tab"),
        "{rendered}"
    );
    assert!(rendered.contains("pane split"), "{rendered}");
    // Metadata, dates, parent, ref, linked worktree, empty fallback, and hint.
    assert!(
        rendered.contains("owner: alice@example.com"),
        "owner should appear while duplicate creator is suppressed:\n{rendered}"
    );
    assert!(!rendered.contains("by Alice"), "{rendered}");
    assert!(rendered.contains("created 2026-12-19"), "{rendered}");
    assert!(
        rendered.contains("started") && rendered.contains("2026-12-20"),
        "{rendered}"
    );
    assert!(rendered.contains("updated 2026-12-20"), "{rendered}");
    assert!(rendered.contains("parent: demo-epic"), "{rendered}");
    assert!(rendered.contains("ref: gh-42"), "{rendered}");
    assert!(
        rendered.contains("worktree: feat/demo-1-source-tab"),
        "{rendered}"
    );
    assert!(rendered.contains("(No description)"), "{rendered}");
    assert!(
        rendered.contains("Press w to work · y copy id"),
        "{rendered}"
    );

    // Arrow click on list bottom border while detail is open scrolls the list
    // without starting a detail-scrollbar drag.
    let right_arrow = panel
        .activity_view
        .right_arrow
        .expect("list overflow arrow");
    assert!(panel.is_on_scroll_indicator(Position::new(right_arrow.x + 1, right_arrow.y)));
    panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: right_arrow.x + 1,
            row: right_arrow.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert!(!panel.dragging_detail_bar);
    assert_eq!(panel.activity_view.h_scroll, 8);

    // Shift+ScrollDown over detail_area must not horizontally scroll the list.
    let detail_pos = Position::new(panel.detail_area.x + 2, panel.detail_area.y + 2);
    panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: detail_pos.x,
            row: detail_pos.y,
            modifiers: KeyModifiers::SHIFT,
        })
        .unwrap();
    assert_eq!(panel.activity_view.h_scroll, 8);

    // Clicking a different task row while detail is open switches detail immediately.
    let row2_y = panel.activity_view.area.y + 2;
    let switch = panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 4,
            row: row2_y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert_eq!(panel.selected_id(), Some("demo-2"));
    assert!(
        matches!(
            switch,
            Some(Action::Tasks(TasksAction::OpenDetail { ref id, .. })) if id == "demo-2"
        ),
        "expected OpenDetail for demo-2, got {switch:?}"
    );

    // Updating linked worktrees refreshes an already-open detail view.
    let gen2 = match switch {
        Some(Action::Tasks(TasksAction::OpenDetail { generation, .. })) => generation,
        _ => unreachable!(),
    };
    panel.set_detail_loaded(
        gen2,
        Ok(empty_body_detail(
            "demo-2",
            "Closed task",
            TaskReadiness::Closed,
        )),
    );
    panel.set_linked_worktrees(HashMap::from([(
        "demo-2".to_owned(),
        "feat/demo-2-late-bind".to_owned(),
    )]));
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let updated = buffer_text(&terminal);
    assert!(
        updated.contains("worktree: feat/demo-2-late-bind"),
        "{updated}"
    );
    assert!(updated.contains("Press y copy id · Esc close"), "{updated}");
    assert!(!updated.contains("Press w to work"), "{updated}");
}

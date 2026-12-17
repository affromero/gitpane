use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use crate::action::{Action, TasksAction};
use crate::components::Component;
use crate::repo_id::RepoId;
use crate::tasks::{TaskComment, TaskDetail, TaskItem, TaskReadiness, TaskRelation};
use crate::theme::Theme;

use super::TasksPanel;

fn sample_items() -> Vec<TaskItem> {
    vec![
        TaskItem {
            id: "demo-1".into(),
            title: "Add streaming parser".into(),
            status: "open".into(),
            readiness: TaskReadiness::Ready,
            priority: Some(1),
            issue_type: Some("feature".into()),
            assignee: None,
            updated_at: "2026-12-17".into(),
            blocked_by: Vec::new(),
            dependency_count: 0,
            dependent_count: 1,
            comment_count: 0,
        },
        TaskItem {
            id: "demo-2".into(),
            title: "Wire parser into UI".into(),
            status: "open".into(),
            readiness: TaskReadiness::Blocked,
            priority: Some(2),
            issue_type: Some("task".into()),
            assignee: None,
            updated_at: "2026-12-17".into(),
            blocked_by: vec!["demo-1".into()],
            dependency_count: 1,
            dependent_count: 0,
            comment_count: 1,
        },
    ]
}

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

#[test]
fn renders_tasks_with_readiness_glyphs_blockers_and_switch_hint() {
    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.focused = true;
    panel.set_github_switch_hint(true);
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "my-app", "active");
    panel.set_data("beads", sample_items(), "my-app", "active");

    let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let rendered = buffer_text(&terminal);
    assert!(
        rendered.contains("Tasks beads: my-app (active, 1R/0W)"),
        "{rendered}"
    );
    assert!(rendered.contains("GitHub [=]"), "{rendered}");
    assert!(
        rendered.contains("● P1 demo-1 Add streaming parser"),
        "{rendered}"
    );
    assert!(
        rendered.contains("⊘ P2 demo-2 Wire parser into UI ← demo-1"),
        "{rendered}"
    );
}

#[test]
fn keyboard_navigation_filter_and_detail_lifecycle() {
    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "my-app", "active");
    panel.set_data("beads", sample_items(), "my-app", "active");

    assert_eq!(panel.selected_id(), Some("demo-1"));
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(panel.selected_id(), Some("demo-2"));

    let filter_action = panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE))
        .unwrap();
    assert!(matches!(
        filter_action,
        Some(Action::Tasks(TasksAction::CycleFilter))
    ));

    let open_action = panel
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .unwrap();
    let generation = match open_action {
        Some(Action::Tasks(TasksAction::OpenDetail { id, generation, .. })) => {
            assert_eq!(id, "demo-2");
            generation
        }
        other => panic!("expected OpenDetail, got {other:?}"),
    };
    assert!(panel.has_detail());

    panel.set_detail_loaded(
        generation,
        Ok(TaskDetail {
            id: "demo-2".into(),
            title: "Wire parser into UI".into(),
            status: "open".into(),
            readiness: TaskReadiness::Blocked,
            priority: Some(2),
            issue_type: Some("task".into()),
            assignee: Some("andres".into()),
            labels: vec!["tui".into()],
            description: "Connect parser to rows.".into(),
            design: String::new(),
            acceptance_criteria: String::new(),
            notes: String::new(),
            close_reason: String::new(),
            dependencies: vec![TaskRelation {
                id: "demo-1".into(),
                title: "Add streaming parser".into(),
                status: "open".into(),
                relation_type: "blocks".into(),
            }],
            dependents: Vec::new(),
            comments: vec![TaskComment {
                author: "alice".into(),
                body: "Ready once demo-1 lands.".into(),
                created_at: "2026-12-17".into(),
            }],
        }),
    );

    let mut terminal = Terminal::new(TestBackend::new(70, 20)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let rendered = buffer_text(&terminal);
    assert!(rendered.contains("Depends on"), "{rendered}");
    assert!(rendered.contains("Connect parser to rows."), "{rendered}");
    assert!(rendered.contains("9/11"), "{rendered}");

    // Scrolling down inside the detail pane reveals the comment section.
    for _ in 0..3 {
        panel
            .handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
            .unwrap();
    }
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let scrolled = buffer_text(&terminal);
    assert!(scrolled.contains("@alice"), "{scrolled}");

    panel
        .handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .unwrap();
    assert!(!panel.has_detail());

    // Pressing `w` emits instant worktree launch for the selected task.
    let work_action = panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE))
        .unwrap();
    assert!(matches!(
        work_action,
        Some(Action::Tasks(TasksAction::WorkOnSelected {
            ref id,
            ref title,
            readiness: TaskReadiness::Blocked,
            ..
        })) if id == "demo-2" && title == "Wire parser into UI"
    ));
}

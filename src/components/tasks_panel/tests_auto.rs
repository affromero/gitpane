use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use crate::action::{Action, TasksAction};
use crate::components::Component;
use crate::repo_id::RepoId;
use crate::session::activity::LiveActivity;
use crate::session::backends::AgentState;
use crate::tasks::{TaskDetail, TaskItem, TaskReadiness};
use crate::theme::Theme;

use super::{TaskFetchState, TasksPanel};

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

fn sample_activity(handle: &str, goal: &str) -> LiveActivity {
    LiveActivity {
        handle: handle.into(),
        location: "main".into(),
        app: "codex".into(),
        state: Some(AgentState::Working),
        state_tag: "working".into(),
        goal: Some(goal.into()),
        now_lines: vec![format!("Working on {goal}")],
        steps: vec![],
        recent_tail: vec![],
        cwd: PathBuf::from("/repo"),
    }
}

fn sample_task(id: &str, title: &str) -> TaskItem {
    TaskItem {
        id: id.into(),
        title: title.into(),
        status: "open".into(),
        readiness: TaskReadiness::Ready,
        priority: Some(1),
        issue_type: Some("task".into()),
        assignee: None,
        updated_at: "2026-12-21".into(),
        blocked_by: Vec::new(),
        dependency_count: 0,
        dependent_count: 0,
        comment_count: 0,
    }
}

#[test]
fn compact_strip_distinguishes_no_store_loading_empty_and_errors_with_live_activity() {
    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "demo-web", "active");
    panel.set_live_activities(
        vec![sample_activity("block:a1", "Build feature")],
        Some("block:a1"),
    );

    let mut terminal = Terminal::new(TestBackend::new(68, 12)).unwrap();

    // 1. No store -> Activity gets full height, no Tasks strip.
    panel.apply_snapshot(None, "demo-web", "active", None, TaskFetchState::Idle);
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let no_store = buffer_text(&terminal);
    assert!(
        no_store.contains("Activity (1 live · demo-web)"),
        "{no_store}"
    );
    assert!(!no_store.contains("Tasks ("), "{no_store}");
    assert_eq!(panel.activity_view.area.height, 12);

    // 2. Store detected, initial fetch in flight -> 1-row loading strip.
    panel.apply_snapshot(
        Some("beads"),
        "demo-web",
        "active",
        None,
        TaskFetchState::Refreshing,
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let loading = buffer_text(&terminal);
    assert!(
        loading.contains("Tasks (beads · loading\u{2026})"),
        "{loading}"
    );
    assert_eq!(panel.activity_view.area.height, 11);
    assert_eq!(panel.tasks_view.area.height, 1);

    // 3. Store loaded with 0 active tasks -> 1-row empty strip (not 45% wasted space).
    panel.apply_snapshot(
        Some("beads"),
        "demo-web",
        "active",
        Some(Vec::new()),
        TaskFetchState::Idle,
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let empty = buffer_text(&terminal);
    assert!(
        empty.contains("Tasks (beads · active · 0R/0W) · No active tasks"),
        "{empty}"
    );
    assert_eq!(panel.activity_view.area.height, 11);
    assert_eq!(panel.tasks_view.area.height, 1);

    // 4. Subsequent refresh failure with cached 0 tasks -> strip marks stale.
    panel.apply_snapshot(
        Some("beads"),
        "demo-web",
        "active",
        Some(Vec::new()),
        TaskFetchState::Failed("dolt lock busy".into()),
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let stale_empty = buffer_text(&terminal);
    assert!(
        stale_empty.contains("Tasks (beads · active · 0R/0W · stale) · No active tasks"),
        "{stale_empty}"
    );

    // 5. Initial failure with no cached data -> 1-row error strip.
    panel.apply_snapshot(
        Some("beads"),
        "demo-web",
        "active",
        None,
        TaskFetchState::Failed("bd timed out\nextra details".into()),
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let initial_err = buffer_text(&terminal);
    assert!(
        initial_err.contains("Tasks (beads) · ! bd timed out"),
        "{initial_err}"
    );

    // 6. Switching to a repo without a store clears the previous provider_name.
    panel.set_target(Some(RepoId(PathBuf::from("/other"))), "demo-cli", "active");
    panel.apply_snapshot(None, "demo-cli", "active", None, TaskFetchState::Idle);
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let other_repo = buffer_text(&terminal);
    let title_line = other_repo.lines().next().unwrap_or("");
    assert!(
        !title_line.contains("beads"),
        "previous provider name must not leak into title:\n{other_repo}"
    );
    assert!(
        other_repo.contains("No live sessions or task store"),
        "{other_repo}"
    );
}

#[test]
fn content_fit_expands_tasks_preserves_stale_data_and_defers_collapse_for_detail_or_filter() {
    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.focused = true;
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "demo-web", "active");
    panel.set_live_activities(
        vec![sample_activity("block:a1", "Build feature")],
        Some("block:a1"),
    );

    // 1 active task expands to content-fit height (3 rows = 1 item + 2 borders),
    // giving Activity the remaining 17 rows of a 20-row panel.
    let one_task = vec![sample_task("demo-1", "Stabilize task layout")];
    panel.apply_snapshot(
        Some("beads"),
        "demo-web",
        "active",
        Some(one_task.clone()),
        TaskFetchState::Idle,
    );
    let mut terminal = Terminal::new(TestBackend::new(68, 20)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let expanded = buffer_text(&terminal);
    assert!(
        expanded.contains("Tasks (beads · active · 1R/0W)"),
        "{expanded}"
    );
    assert!(
        expanded.contains("demo-1 Stabilize task layout"),
        "{expanded}"
    );
    assert_eq!(panel.tasks_view.area.height, 3);
    assert_eq!(panel.activity_view.area.height, 17);

    // Transient refresh error keeps the loaded task visible and decorates title with `stale`.
    panel.apply_snapshot(
        Some("beads"),
        "demo-web",
        "active",
        Some(one_task),
        TaskFetchState::Failed("dolt lock contended".into()),
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let stale = buffer_text(&terminal);
    assert!(
        stale.contains("Tasks (beads · active · 1R/0W · stale)"),
        "{stale}"
    );
    assert!(stale.contains("demo-1 Stabilize task layout"), "{stale}");

    // Open task detail, then refresh to 0 active tasks -> collapse is deferred while detail is open.
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(panel.selected_id(), Some("demo-1"));
    let open = panel
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .unwrap();
    let req_gen = match open {
        Some(Action::Tasks(TasksAction::OpenDetail { generation, .. })) => generation,
        other => panic!("expected OpenDetail, got {other:?}"),
    };
    panel.set_detail_loaded(
        req_gen,
        Ok(TaskDetail {
            id: "demo-1".into(),
            title: "Stabilize task layout".into(),
            status: "open".into(),
            readiness: TaskReadiness::Ready,
            priority: Some(1),
            issue_type: None,
            assignee: None,
            created_by: None,
            owner: None,
            created_at: String::new(),
            started_at: String::new(),
            updated_at: String::new(),
            closed_at: String::new(),
            external_ref: None,
            parent: None,
            labels: Vec::new(),
            description: "Keep detail visible during refresh.".into(),
            design: String::new(),
            acceptance_criteria: String::new(),
            notes: String::new(),
            close_reason: String::new(),
            dependencies: Vec::new(),
            dependents: Vec::new(),
            comments: Vec::new(),
        }),
    );
    panel.apply_snapshot(
        Some("beads"),
        "demo-web",
        "active",
        Some(Vec::new()),
        TaskFetchState::Idle,
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let with_detail = buffer_text(&terminal);
    assert!(with_detail.contains("No matching tasks"), "{with_detail}");
    assert!(panel.tasks_view.area.height >= 3);

    // Closing detail allows empty active tasks to collapse back to the 1-row strip.
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    assert_eq!(panel.tasks_view.area.height, 1);

    // Non-default filter (e.g. `closed`) stays expanded even when empty so cycling filters does not jump.
    panel.apply_snapshot(
        Some("beads"),
        "demo-web",
        "closed",
        Some(Vec::new()),
        TaskFetchState::Idle,
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let empty_closed = buffer_text(&terminal);
    assert!(empty_closed.contains("No matching tasks"), "{empty_closed}");
    assert_eq!(panel.tasks_view.area.height, 3);

    // Manual forced open (`T`) also keeps Tasks expanded on `active` filter.
    panel.set_forced_open(true);
    panel.apply_snapshot(
        Some("beads"),
        "demo-web",
        "active",
        Some(Vec::new()),
        TaskFetchState::Idle,
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    assert_eq!(panel.tasks_view.area.height, 3);
}

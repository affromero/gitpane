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
        rendered.contains("Tasks (beads · active · 1R/0W)"),
        "{rendered}"
    );
    assert!(rendered.contains("[=]"), "{rendered}");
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
            created_by: None,
            owner: None,
            created_at: String::new(),
            started_at: String::new(),
            updated_at: String::new(),
            closed_at: String::new(),
            external_ref: None,
            parent: None,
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
    assert!(rendered.contains("Wire parser into UI"), "{rendered}");
    assert!(rendered.contains("Depends on"), "{rendered}");
    assert!(rendered.contains("Connect parser to rows."), "{rendered}");
    assert!(rendered.contains("9/14"), "{rendered}");

    // Scrolling down inside the detail pane reveals the comment section.
    for _ in 0..5 {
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

#[test]
fn renders_live_activity_with_goal_now_lines_ascii_progress_and_detail() {
    use crate::session::activity::{LiveActivity, ProgressStep, StepState};
    use crate::session::backends::AgentState;

    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.focused = true;
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "gitpane", "active");
    panel.set_data("beads", sample_items(), "gitpane", "active");
    panel.set_live_activities(
        vec![LiveActivity {
            handle: "block:agent-1".into(),
            location: "feat/five-pane".into(),
            app: "antigravity".into(),
            thread: None,
            state: Some(AgentState::Working),
            state_tag: "working 60%".into(),
            goal: Some("gp-3aq: 5-pane live activity".into()),
            now_lines: vec![
                "Compiling gitpane v0.23.0".into(),
                "Running 1200 unit tests".into(),
            ],
            steps: vec![
                ProgressStep {
                    state: StepState::Done,
                    label: "PR 357".into(),
                },
                ProgressStep {
                    state: StepState::Current,
                    label: "5-pane UI".into(),
                },
                ProgressStep {
                    state: StepState::Pending,
                    label: "Demo GIF".into(),
                },
            ],
            recent_tail: vec![
                "Compiling gitpane v0.23.0".into(),
                "Running 1200 unit tests".into(),
            ],
            cwd: PathBuf::from("/repo"),
            can_focus: true,
        }],
        None,
    );

    let mut terminal = Terminal::new(TestBackend::new(76, 12)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let rendered = buffer_text(&terminal);
    assert!(rendered.contains("Activity (1 live"), "{rendered}");
    assert!(
        rendered.contains("◐ antigravity [working 60%] · feat/five-pane"),
        "{rendered}"
    );
    assert!(
        rendered.contains("Goal: gp-3aq: 5-pane live activity"),
        "{rendered}"
    );
    assert!(
        rendered.contains("Now:  Compiling gitpane v0.23.0"),
        "{rendered}"
    );
    assert!(rendered.contains("Running 1200 unit tests"), "{rendered}");
    assert!(rendered.contains("✓ PR 357"), "{rendered}");
    assert!(rendered.contains("◐ 5-pane UI"), "{rendered}");
    assert!(
        rendered.contains("Tasks (beads · active · 1R/0W)"),
        "{rendered}"
    );
    assert!(
        rendered.contains("demo-1 Add streaming parser"),
        "{rendered}"
    );

    // Existing task selection survives a background live-activity refresh;
    // pressing `k` moves up to the live activity row, and Enter opens detail.
    assert_eq!(panel.selected_id(), Some("demo-1"));
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(panel.selected_activity_handle(), Some("block:agent-1"));
    let open = panel
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .unwrap();
    assert!(matches!(open, Some(Action::Render)));
    assert!(panel.has_detail());

    let mut detail_terminal = Terminal::new(TestBackend::new(76, 28)).unwrap();
    detail_terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let detail_view = buffer_text(&detail_terminal);
    assert!(
        detail_view.contains("Goal: gp-3aq: 5-pane live activity"),
        "{detail_view}"
    );
    assert!(detail_view.contains("── Progress ──"), "{detail_view}");
    assert!(
        detail_view.contains("[◐] 5-pane UI  <-- NOW"),
        "{detail_view}"
    );
    assert!(detail_view.contains("── Live output ──"), "{detail_view}");
    assert!(
        detail_view.contains("Running 1200 unit tests"),
        "{detail_view}"
    );

    // Esc closes detail; `j` moves selection from Activity down to the first Task.
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .unwrap();
    assert!(!panel.has_detail());
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(panel.selected_activity_handle(), None);
    assert_eq!(panel.selected_id(), Some("demo-1"));
}

#[test]
fn focused_pane_auto_selects_activity_updates_open_detail_and_dims_others() {
    use crate::session::activity::LiveActivity;
    use crate::session::backends::AgentState;
    use ratatui::style::Modifier;

    let make_act = |handle: &str, goal: &str, state: AgentState, tag: &str| LiveActivity {
        handle: handle.into(),
        location: "main".into(),
        app: "antigravity".into(),
        thread: None,
        state: Some(state),
        state_tag: tag.into(),
        goal: Some(goal.into()),
        now_lines: vec![format!("Working on {goal}")],
        steps: vec![],
        recent_tail: vec![format!("Tail for {handle}")],
        cwd: PathBuf::from("/repo"),
        can_focus: true,
    };
    let activities = vec![
        make_act("block:a1", "Alpha task", AgentState::Working, "working"),
        make_act("block:a2", "Beta task", AgentState::Done, "done"),
        make_act("block:a3", "Gamma task", AgentState::Idle, "idle"),
    ];

    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "gitpane", "active");
    panel.set_live_activities(activities.clone(), Some("block:a2"));
    assert_eq!(panel.selected_activity_handle(), Some("block:a2"));

    // Draw list and verify selected card (Beta) is undimmed while unselected cards (Alpha/Gamma) are dimmed.
    let mut terminal = Terminal::new(TestBackend::new(64, 14)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buf = terminal.backend().buffer();
    let row_has_dim = |needle: &str| {
        for y in 0..14 {
            let line: String = (0..64).map(|x| buf[(x, y)].symbol()).collect();
            if let Some(col) = line.find(needle) {
                return buf[(col as u16, y)].modifier.contains(Modifier::DIM);
            }
        }
        panic!("did not find {needle:?} in rendered buffer");
    };
    assert!(row_has_dim("Alpha task"), "unselected Alpha should be DIM");
    assert!(!row_has_dim("Beta task"), "selected Beta should not be DIM");
    assert!(row_has_dim("Gamma task"), "unselected Gamma should be DIM");

    // Open detail on Beta, then switch Rex focus to Gamma -> detail updates immediately.
    panel.focused = true;
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .unwrap();
    assert!(panel.has_detail());
    panel.set_live_activities(activities.clone(), Some("block:a3"));
    assert_eq!(panel.selected_activity_handle(), Some("block:a3"));
    let mut detail_term = Terminal::new(TestBackend::new(64, 24)).unwrap();
    detail_term
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let detail_out = buffer_text(&detail_term);
    assert!(detail_out.contains("Tail for block:a3"), "{detail_out}");

    // Clicking into GitPane clears focused_handle -> manual navigation is preserved.
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .unwrap();
    panel.set_live_activities(activities.clone(), None);
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(panel.selected_activity_handle(), Some("block:a2"));
    panel.set_live_activities(activities.clone(), None);
    assert_eq!(panel.selected_activity_handle(), Some("block:a2"));

    // Returning focus to an agent pane snaps selection back to that pane.
    panel.set_live_activities(activities, Some("block:a1"));
    assert_eq!(panel.selected_activity_handle(), Some("block:a1"));
}

#[test]
fn mouse_wheel_scrolls_activity_viewport_without_moving_selection() {
    use crate::session::activity::LiveActivity;
    use crate::session::backends::AgentState;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let make_act = |handle: &str, goal: &str| LiveActivity {
        handle: handle.into(),
        location: "main".into(),
        app: "antigravity".into(),
        thread: None,
        state: Some(AgentState::Working),
        state_tag: "working".into(),
        goal: Some(goal.into()),
        now_lines: vec![format!("Running {goal}")],
        steps: vec![],
        recent_tail: vec![],
        cwd: PathBuf::from("/repo"),
        can_focus: true,
    };
    let activities = vec![
        make_act("block:a1", "Alpha task"),
        make_act("block:a2", "Beta task"),
        make_act("block:a3", "Gamma task"),
    ];

    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "demo-web", "active");
    panel.set_live_activities(activities.clone(), Some("block:a1"));
    assert_eq!(panel.selected_activity_handle(), Some("block:a1"));

    // Short viewport (6 rows total -> 4 inner rows) cannot show all 3 cards at once.
    let mut terminal = Terminal::new(TestBackend::new(60, 6)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let before = buffer_text(&terminal);
    assert!(before.contains("Alpha task"), "{before}");
    assert!(!before.contains("Gamma task"), "{before}");

    // Scrolling down moves the viewport to reveal Gamma while keeping Alpha selected.
    for _ in 0..7 {
        panel
            .handle_mouse_event(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 5,
                row: 2,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
    }
    assert_eq!(panel.selected_activity_handle(), Some("block:a1"));
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let scrolled = buffer_text(&terminal);
    assert!(scrolled.contains("Gamma task"), "{scrolled}");
    assert!(!scrolled.contains("Alpha task"), "{scrolled}");

    // Scrolling back up returns to Alpha, still keeping Alpha selected.
    for _ in 0..7 {
        panel
            .handle_mouse_event(MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 5,
                row: 2,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
    }
    assert_eq!(panel.selected_activity_handle(), Some("block:a1"));
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let top = buffer_text(&terminal);
    assert!(top.contains("Alpha task"), "{top}");

    // Scroll down again, then a Rex focus change re-engages auto-scroll to the focused card.
    for _ in 0..5 {
        panel
            .handle_mouse_event(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 5,
                row: 2,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
    }
    panel.set_live_activities(activities.clone(), Some("block:a2"));
    assert_eq!(panel.selected_activity_handle(), Some("block:a2"));
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let refocused = buffer_text(&terminal);
    assert!(refocused.contains("Beta task"), "{refocused}");

    // Keyboard navigation (j/k) and mouse click re-engage auto-scroll.
    for _ in 0..5 {
        panel
            .handle_mouse_event(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 5,
                row: 2,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
    }
    assert!(panel.activity_view.manual_viewport);
    panel
        .handle_key_event(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE))
        .unwrap();
    assert!(!panel.activity_view.manual_viewport);
    assert_eq!(panel.selected_activity_handle(), Some("block:a1"));
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    assert!(buffer_text(&terminal).contains("Alpha task"));

    // Scroll down to Gamma, click it -> re-engages auto-scroll and selects Gamma.
    for _ in 0..8 {
        panel
            .handle_mouse_event(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 5,
                row: 2,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
    }
    assert!(panel.activity_view.manual_viewport);
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: 2,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert!(!panel.activity_view.manual_viewport);

    // If the selected card vanishes while manual_viewport is active, selection
    // falls back and auto-scroll re-engages so the fallback card is visible.
    panel.set_live_activities(activities.clone(), Some("block:a1"));
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    for _ in 0..6 {
        panel
            .handle_mouse_event(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 5,
                row: 2,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
    }
    assert!(panel.activity_view.manual_viewport);
    panel.set_live_activities(activities[1..].to_vec(), None);
    assert!(!panel.activity_view.manual_viewport);
    assert_eq!(panel.selected_activity_handle(), Some("block:a2"));

    // Wheel tick on a list that fits inside the viewport must not stick manual_viewport.
    let mut tall = Terminal::new(TestBackend::new(60, 20)).unwrap();
    tall.draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 5,
            row: 2,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert!(!panel.activity_view.manual_viewport);
}

#[test]
fn activity_cards_render_delimiters_between_cards_only_and_ignore_divider_clicks() {
    use crate::session::activity::LiveActivity;
    use crate::session::backends::AgentState;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let make_act = |handle: &str, goal: &str| LiveActivity {
        handle: handle.into(),
        location: "main".into(),
        app: "codex".into(),
        thread: None,
        state: Some(AgentState::Working),
        state_tag: "working".into(),
        goal: Some(goal.into()),
        now_lines: vec![format!("Running {goal}")],
        steps: vec![],
        recent_tail: vec![],
        cwd: PathBuf::from("/repo"),
        can_focus: true,
    };

    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "demo-web", "active");
    let mut terminal = Terminal::new(TestBackend::new(40, 14)).unwrap();

    // Single activity card: no internal horizontal rule inside inner rows.
    panel.set_live_activities(vec![make_act("block:a1", "Alpha task")], Some("block:a1"));
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let single_text = buffer_text(&terminal);
    let inner_rule = "\u{2500}".repeat(38);
    assert!(
        !single_text
            .lines()
            .skip(1)
            .take(12)
            .any(|line| line.contains(&inner_rule)),
        "single card should not render an internal divider:\n{single_text}"
    );

    // Two activity cards: one dimmed horizontal rule between them.
    panel.set_live_activities(
        vec![
            make_act("block:a1", "Alpha task"),
            make_act("block:a2", "Beta task"),
        ],
        Some("block:a1"),
    );
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let multi_text = buffer_text(&terminal);
    let divider_row = multi_text
        .lines()
        .enumerate()
        .skip(1)
        .take(12)
        .find(|(_, line)| line.contains(&inner_rule))
        .map(|(y, _)| y);
    let divider_y = divider_row.unwrap_or_else(|| {
        panic!("expected a horizontal rule between activity cards:\n{multi_text}")
    });

    // Clicking on the divider row must not change selection or open detail.
    let res = panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: divider_y as u16,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert!(res.is_none());
    assert_eq!(panel.selected_activity_handle(), Some("block:a1"));
    assert!(!panel.has_detail());
}

#[test]
fn activity_and_tasks_split_vertically_with_independent_scroll_click_and_selection_bounds() {
    use crate::session::activity::LiveActivity;
    use crate::session::backends::AgentState;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Position;

    let make_act = |handle: &str, goal: &str| LiveActivity {
        handle: handle.into(),
        location: "main".into(),
        app: "codex".into(),
        thread: None,
        state: Some(AgentState::Working),
        state_tag: "working".into(),
        goal: Some(goal.into()),
        now_lines: vec![format!("Running {goal}")],
        steps: vec![],
        recent_tail: vec![],
        cwd: PathBuf::from("/repo"),
        can_focus: true,
    };
    let activities = vec![
        make_act("block:a1", "Alpha work"),
        make_act("block:a2", "Beta work"),
        make_act("block:a3", "Gamma work"),
        make_act("block:a4", "Delta work"),
    ];
    let tasks: Vec<TaskItem> = (1..=8)
        .map(|i| TaskItem {
            id: format!("task-{i}"),
            title: format!("Implement milestone {i}"),
            status: "open".into(),
            readiness: TaskReadiness::Ready,
            priority: Some(2),
            issue_type: Some("task".into()),
            assignee: None,
            updated_at: "2026-12-19".into(),
            blocked_by: Vec::new(),
            dependency_count: 0,
            dependent_count: 0,
            comment_count: 0,
        })
        .collect();

    let mut panel = TasksPanel::new(Arc::new(Theme::default()));
    panel.focused = true;
    panel.set_target(Some(RepoId(PathBuf::from("/repo"))), "demo-web", "active");
    panel.set_data("beads", tasks, "demo-web", "active");
    panel.set_live_activities(activities, Some("block:a1"));
    assert_eq!(panel.selected_activity_handle(), Some("block:a1"));

    // Even with 4 stacked Activity cards overflowing the top sub-pane, Tasks stay visible below.
    let mut terminal = Terminal::new(TestBackend::new(64, 16)).unwrap();
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let initial = buffer_text(&terminal);
    assert!(
        initial.contains("Activity (4 live · demo-web)"),
        "{initial}"
    );
    assert!(
        initial.contains("Tasks (beads · active · 8R/0W)"),
        "{initial}"
    );
    assert!(initial.contains("Alpha work"), "{initial}");
    assert!(!initial.contains("Delta work"), "{initial}");
    assert!(
        initial.contains("task-1 Implement milestone 1"),
        "{initial}"
    );
    assert!(
        !initial.contains("task-8 Implement milestone 8"),
        "{initial}"
    );

    // Sub-pane bounds are disjoint and text_selection_area clamps per sub-pane.
    let act_pos = Position::new(4, panel.activity_view.area.y + 1);
    let task_pos = Position::new(4, panel.tasks_view.area.y + 1);
    let act_sel = panel.text_selection_area(act_pos).expect("activity inner");
    let task_sel = panel.text_selection_area(task_pos).expect("tasks inner");
    assert!(act_sel.y + act_sel.height <= task_sel.y);

    // Scrolling mouse wheel over Tasks scrolls ONLY Tasks without changing selection or Activity scroll.
    for _ in 0..4 {
        panel
            .handle_mouse_event(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: task_pos.x,
                row: task_pos.y,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
    }
    assert_eq!(panel.selected_activity_handle(), Some("block:a1"));
    assert_eq!(panel.activity_view.scroll, 0);
    assert!(panel.tasks_view.scroll > 0);
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let after_task_scroll = buffer_text(&terminal);
    assert!(
        after_task_scroll.contains("Alpha work"),
        "{after_task_scroll}"
    );
    assert!(
        after_task_scroll.contains("task-8 Implement milestone 8"),
        "{after_task_scroll}"
    );

    // Scrolling mouse wheel over Activity scrolls ONLY Activity without disturbing Tasks scroll.
    let saved_tasks_scroll = panel.tasks_view.scroll;
    for _ in 0..9 {
        panel
            .handle_mouse_event(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: act_pos.x,
                row: act_pos.y,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
    }
    assert_eq!(panel.selected_activity_handle(), Some("block:a1"));
    assert_eq!(panel.tasks_view.scroll, saved_tasks_scroll);
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let after_act_scroll = buffer_text(&terminal);
    assert!(
        after_act_scroll.contains("Delta work"),
        "{after_act_scroll}"
    );
    assert!(
        after_act_scroll.contains("task-8 Implement milestone 8"),
        "{after_act_scroll}"
    );

    // Clicking a task row in the bottom sub-pane selects that task and moves focus border to Tasks.
    panel
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: task_pos.x,
            row: task_pos.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert!(panel.selected_id().is_some());
    assert_eq!(panel.selected_activity_handle(), None);
    terminal
        .draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buf = terminal.backend().buffer();
    assert_eq!(
        buf[(0, panel.tasks_view.area.y)].fg,
        panel.theme.file_list.border_focused
    );
    assert_eq!(
        buf[(0, panel.activity_view.area.y)].fg,
        panel.theme.file_list.border_unfocused
    );

    // Tiny terminal (< 6 rows) falls back cleanly to a single combined pane without panicking.
    let mut tiny = Terminal::new(TestBackend::new(50, 5)).unwrap();
    tiny.draw(|frame| panel.draw(frame, frame.area()).unwrap())
        .unwrap();
    assert_eq!(panel.tasks_view.area, ratatui::layout::Rect::default());
}

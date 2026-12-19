use super::*;
use crate::git::status::{RefsFingerprint, RepoStatus};
use crate::session::backends::{AgentState, AgentStatus, LivePane};
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend};

fn render_app(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.draw(frame).unwrap()).unwrap();
    terminal.backend().buffer().clone()
}

fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn help_overlay_shows_symbol_legend_and_scrolls_vertically_on_short_panes() {
    let mut app = power_test_app();
    drain_actions(&mut app);

    app.handle_key_event(KeyCode::Char('?').into()).unwrap();
    assert!(app.show_help);

    // Narrow, short pane like a Rex sidebar forces vertical scrolling.
    let top_buf = render_app(&mut app, 44, 14);
    let top_text = buffer_text(&top_buf);
    assert!(top_text.contains("Symbols"), "{top_text}");
    assert!(
        top_text.contains("\u{25d0}"),
        "expected working glyph in legend: {top_text}"
    );
    assert!(top_text.contains("Agent working"), "{top_text}");
    assert!(app.help_max_scroll > 0);

    // Scrolling down advances help_scroll and reveals lower sections.
    for _ in 0..25 {
        app.handle_key_event(KeyCode::Char('j').into()).unwrap();
    }
    assert!(app.help_scroll > 0);
    assert!(app.show_help, "scroll keys must not dismiss help");

    let scrolled_buf = render_app(&mut app, 44, 14);
    let scrolled_text = buffer_text(&scrolled_buf);
    assert!(
        scrolled_text.contains("Global") || scrolled_text.contains("Repos"),
        "{scrolled_text}"
    );

    // Mouse wheel scrolls up and Esc closes without quitting.
    let before_wheel = app.help_scroll;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 10,
        row: 5,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert!(app.help_scroll < before_wheel);

    app.handle_key_event(KeyCode::Esc.into()).unwrap();
    assert!(!app.show_help);
    assert_eq!(app.help_scroll, 0);
    assert!(
        !drain_actions(&mut app)
            .iter()
            .any(|a| matches!(a, Action::Quit)),
        "closing help must not quit"
    );
}

#[test]
fn mouse_hover_updates_status_bar_only_when_symbol_changes_and_clears_on_blur() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo_dir = tmp.path().join("demo-repo");
    std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
    std::fs::write(repo_dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let config = Config {
        write_target_override: Some(tmp.path().join("config.toml")),
        root_dirs: vec![tmp.path().to_path_buf()],
        pinned_repos: vec![repo_dir],
        scan_depth: 2,
        ..Config::default()
    };
    let mut app = App::new(config).unwrap();
    app.repo_list.repos[0].status = Some(RepoStatus {
        branch: "main".into(),
        head_oid: None,
        files: Vec::new(),
        file_count_lower_bound: 0,
        ahead: 0,
        behind: 0,
        default_branch_lag: None,
        base_branch_lag: None,
        is_dirty: false,
        worktree_info: Vec::new(),
        has_submodules: false,
        submodules: Vec::new(),
        checkout_submodules: Vec::new(),
        has_dirty_submodules: false,
        has_unpushed_submodules: false,
        fetch_failed: false,
        stashes: Vec::new(),
        refs: RefsFingerprint::default(),
    });
    app.repo_list.set_live_panes(vec![LivePane {
        handle: "block:demo".into(),
        cwd: app.repo_list.repos[0].path.clone(),
        label: None,
        status: Some(AgentStatus {
            state: AgentState::Working,
            kind: None,
            app: Some("antigravity".into()),
            title: None,
            message: Some("Fixing bug".into()),
            progress: None,
        }),
        focused: false,
    }]);

    let buf = render_app(&mut app, 60, 18);
    drain_actions(&mut app);

    // Find the rendered `◐` column on row 1.
    let row = 1u16;
    let working_col = (0..buf.area.width)
        .find(|&x| buf[(x, row)].symbol() == "\u{25d0}")
        .expect("working glyph must be rendered");

    // Hovering `◐` sets hover_hint and requests one Render.
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Moved,
        column: working_col,
        row,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert!(app.hover_hint.as_ref().is_some_and(|h| {
        h.description
            .contains("Agent working (antigravity): Fixing bug")
    }));
    assert!(
        drain_actions(&mut app)
            .iter()
            .any(|a| matches!(a, Action::Render))
    );

    // Moving on the same glyph produces zero extra Render actions.
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Moved,
        column: working_col,
        row,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert!(drain_actions(&mut app).is_empty());

    // Rendering shows the hover description in the bottom status bar.
    let hovered_buf = render_app(&mut app, 60, 18);
    let bottom_y = hovered_buf.area.height - 1;
    let bottom: String = (0..hovered_buf.area.width)
        .map(|x| hovered_buf[(x, bottom_y)].symbol())
        .collect();
    assert!(
        bottom.contains("\u{25d0} Agent working (antigravity)"),
        "{bottom:?}"
    );

    // FocusLost clears hover_hint and repaints.
    drain_actions(&mut app);
    app.handle_event(Event::FocusLost).unwrap();
    assert!(app.hover_hint.is_none());
    assert!(
        drain_actions(&mut app)
            .iter()
            .any(|a| matches!(a, Action::Render))
    );

    // Clicking or scrolling on the status bar pans it without shifting panel focus.
    let status_y = app.status_area.y;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollRight,
        column: 2,
        row: status_y,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert!(app.status_bar.scroll_x() > 0);
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 0,
        row: status_y,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert_eq!(app.focus, FocusPanel::Repos);
}

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend, layout::Position};

use crate::action::Action;
use crate::components::Component;
use crate::git::github::{CheckState, GhItem, ItemDetail};
use crate::repo_id::RepoId;
use crate::theme::Theme;

use super::render::{diff_line_style, format_detail};
use super::{GithubPanel, PanelRow};

fn item(n: u64) -> GhItem {
    GhItem {
        number: n,
        title: format!("title {n}"),
        state: "OPEN".into(),
        is_draft: false,
        author: "octocat".into(),
        updated_at: "2026-01-02T03:04:05Z".into(),
        url: format!("https://github.com/o/r/issues/{n}"),
        checks: None,
    }
}

fn panel() -> GithubPanel {
    GithubPanel::new(Arc::new(Theme::default()))
}

fn detail(n: u64) -> ItemDetail {
    ItemDetail {
        number: n,
        title: format!("title {n}"),
        author: "alice".into(),
        body: "body".into(),
        comments: vec![],
        diff: None,
    }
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
fn pr_row_renders_check_glyph_by_state() {
    let p = panel();
    let glyph_for = |state: Option<CheckState>| -> String {
        let mut item = item(5);
        item.checks = state;
        let row = PanelRow { is_pr: true, item };
        let line = p.row_line(&row);
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    };
    assert!(glyph_for(Some(CheckState::Success)).contains('\u{2713}')); // ✓
    assert!(glyph_for(Some(CheckState::Failure)).contains('\u{2717}')); // ✗
    assert!(glyph_for(Some(CheckState::Pending)).contains('\u{25cf}')); // ●
    // No checks => none of the glyphs appear.
    let plain = glyph_for(None);
    assert!(
        !plain.contains('\u{2713}') && !plain.contains('\u{2717}') && !plain.contains('\u{25cf}')
    );
}

#[test]
fn set_data_orders_issues_before_prs_and_counts_each() {
    let mut p = panel();
    p.set_data(vec![item(1), item(2)], vec![item(3)], "repo", "open");
    assert_eq!(p.issue_count, 2);
    assert_eq!(p.pr_count, 1);
    assert_eq!(p.rows.len(), 3);
    assert!(!p.rows[0].is_pr);
    assert!(!p.rows[1].is_pr);
    assert!(p.rows[2].is_pr);
    // Selection lands on the first row; its URL is what Enter would open.
    assert_eq!(
        p.selected_url().as_deref(),
        Some("https://github.com/o/r/issues/1")
    );
}

#[test]
fn selection_persists_on_same_repo_and_resets_on_a_new_one() {
    let mut p = panel();
    p.set_data(vec![item(1), item(2), item(3)], vec![], "repo", "open");
    p.state.select(Some(2));
    p.set_data(vec![item(1), item(2), item(3)], vec![], "repo", "open");
    assert_eq!(p.state.selected(), Some(2), "same repo keeps selection");
    p.set_data(vec![item(9)], vec![], "other", "open");
    assert_eq!(p.state.selected(), Some(0), "new repo resets selection");
}

#[test]
fn empty_result_clears_selection_and_url() {
    let mut p = panel();
    p.set_data(vec![], vec![], "repo", "open");
    assert_eq!(p.state.selected(), None);
    assert!(p.selected_url().is_none());
}

#[test]
fn retargeting_to_a_new_repo_drops_stale_rows() {
    let mut p = panel();
    p.set_data(vec![item(1)], vec![item(2)], "repo", "open");
    p.set_loading("other");
    assert!(p.rows.is_empty(), "loading a new repo clears old rows");
    assert_eq!(p.issue_count, 0);
    assert_eq!(p.pr_count, 0);
}

#[test]
fn diff_line_colors_by_prefix() {
    let f = crate::theme::FileListTheme::default();
    // File headers are meta, not additions/removals, despite the +/- prefix.
    let meta = |l: &str| diff_line_style(l, &f).fg.unwrap();
    assert_eq!(meta("+++ b/x"), f.diff_meta);
    assert_eq!(meta("--- a/x"), f.diff_meta);
    assert_eq!(meta("+added"), f.diff_added);
    assert_eq!(meta("-removed"), f.diff_removed);
    assert_eq!(meta("@@ -1 +1 @@"), f.diff_hunk);
    assert_eq!(meta(" context"), f.diff_context);
}

#[test]
fn detail_opens_loads_and_discards_stale_results() {
    let mut p = panel();
    p.set_data(vec![item(1)], vec![], "repo", "open");
    let generation = match p.open_selected_detail().expect("enter yields an action") {
        Action::ShowGithubItem {
            generation, is_pr, ..
        } => {
            assert!(!is_pr, "issue, not PR");
            generation
        }
        other => panic!("expected ShowGithubItem, got {other:?}"),
    };
    assert!(p.has_detail(), "pane is open (loading) once requested");

    // A result from a superseded request is dropped.
    p.set_detail(generation.wrapping_sub(1), Ok(detail(99)));
    assert!(p.detail.is_none(), "stale generation ignored");

    // The current-generation result lands.
    p.set_detail(generation, Ok(detail(1)));
    assert_eq!(p.detail.as_ref().unwrap().number, 1);

    p.close_detail();
    assert!(!p.has_detail(), "closing clears the pane");
}

#[test]
fn closing_detail_rejects_its_pending_response() {
    let mut p = panel();
    p.set_data(vec![item(1)], vec![], "repo", "open");
    let Some(Action::ShowGithubItem { generation, .. }) =
        p.handle_key_event(KeyCode::Enter.into()).unwrap()
    else {
        panic!("expected a detail request")
    };
    p.handle_key_event(KeyCode::Esc.into()).unwrap();
    p.set_detail(generation, Ok(detail(1)));
    assert!(!p.has_detail(), "late response reopened the closed detail");
}

#[test]
fn switching_to_cached_repo_clears_previous_detail() {
    let mut p = panel();
    p.set_data(vec![item(1)], vec![], "first", "open");
    let Some(Action::ShowGithubItem { generation, .. }) =
        p.handle_key_event(KeyCode::Enter.into()).unwrap()
    else {
        panic!("expected a detail request")
    };
    p.set_detail(generation, Ok(detail(1)));
    p.set_data(vec![item(2)], vec![], "second", "open");
    assert!(!p.has_detail(), "new repo retained previous detail");
    assert!(p.selected_url().unwrap().ends_with("/2"));
}

#[test]
fn repositories_with_same_name_reject_previous_detail_responses() {
    let mut p = panel();
    p.set_target(Some(RepoId("/first/repo".into())), "repo", "open");
    p.set_data(vec![item(1)], vec![], "repo", "open");
    let Some(Action::ShowGithubItem { generation, .. }) =
        p.handle_key_event(KeyCode::Enter.into()).unwrap()
    else {
        panic!("expected a detail request")
    };
    p.set_target(Some(RepoId("/second/repo".into())), "repo", "open");
    p.set_data(vec![item(2)], vec![], "repo", "open");
    p.set_detail(generation, Ok(detail(1)));
    assert!(!p.has_detail());
    assert!(p.selected_url().unwrap().ends_with("/2"));
}

#[test]
fn changing_filter_clears_rows_until_matching_results_arrive() {
    let mut p = panel();
    let id = Some(RepoId("/repo".into()));
    p.set_target(id.clone(), "repo", "open");
    p.set_data(vec![item(1)], vec![], "repo", "open");
    p.set_target(id, "repo", "closed");
    p.set_loading("repo");
    assert!(p.selected_url().is_none());
    assert!(p.handle_key_event(KeyCode::Enter.into()).unwrap().is_none());
    p.set_data(vec![item(2)], vec![], "repo", "closed");
    assert!(p.selected_url().unwrap().ends_with("/2"));
}

#[test]
fn failed_refresh_surfaces_error_and_disables_old_rows() {
    let mut p = panel();
    p.set_data(vec![item(1)], vec![], "repo", "open");
    p.set_error("repo", "Authentication failed".into());
    let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
    terminal.draw(|f| p.draw(f, f.area()).unwrap()).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Authentication failed"));
    assert!(p.selected_url().is_none());
}

#[test]
fn renders_title_and_rows_to_a_buffer() {
    let mut p = panel();
    p.set_data(vec![item(1)], vec![item(2)], "myrepo", "open");
    let mut terminal = Terminal::new(TestBackend::new(80, 8)).unwrap();
    terminal
        .draw(|f| {
            p.draw(f, f.area()).unwrap();
        })
        .unwrap();

    let text = buffer_text(&terminal);
    for needle in ["GitHub", "myrepo", "open", "#1", "issue", "#2", "PR"] {
        assert!(
            text.contains(needle),
            "expected {needle:?} in render: {text:?}"
        );
    }
}

#[test]
fn detail_scroll_clamps_to_content_end_and_renders_cached_sections() {
    let mut p = panel();
    p.set_data(vec![item(7)], vec![], "repo", "open");
    let Some(Action::ShowGithubItem { generation, .. }) =
        p.handle_key_event(KeyCode::Enter.into()).unwrap()
    else {
        panic!("expected detail request");
    };
    let body = (0..12)
        .map(|i| format!("body line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let item_detail = ItemDetail {
        number: 7,
        title: "long item".into(),
        author: "alice".into(),
        body,
        comments: vec![crate::git::github::GhComment {
            author: "bob".into(),
            body: "looks good".into(),
            created_at: "2026-01-03T00:00:00Z".into(),
        }],
        diff: Some("+added line\n-removed line".into()),
    };
    let (text, kinds) = format_detail(&item_detail);
    assert_eq!(text.lines().count(), kinds.len());

    p.set_detail(generation, Ok(item_detail));
    let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
    terminal.draw(|f| p.draw(f, f.area()).unwrap()).unwrap();
    for _ in 0..200 {
        p.handle_key_event(KeyCode::Char('j').into()).unwrap();
    }
    assert!(
        p.detail_scroll < 30,
        "detail scroll must clamp to content end, got {}",
        p.detail_scroll
    );
    terminal.draw(|f| p.draw(f, f.area()).unwrap()).unwrap();
    let rendered = buffer_text(&terminal);
    assert!(rendered.contains("+added line"));

    // Open details are rebuilt when the interface language changes.
    crate::i18n::set_language("zh-TW");
    p.relocalize();
    crate::i18n::set_language("en");
    let (translated, _) = p.detail_text.clone().unwrap();
    assert_ne!(translated, text);
    assert!(translated.contains("body line 11") && translated.contains("looks good"));
}

#[test]
fn github_panel_scrolls_horizontally_via_keys_wheel_shift_wheel_and_arrows() {
    let mut p = panel();
    p.focused = true;
    let mut long_issue = item(42);
    long_issue.title = "Implement horizontal scrolling across narrow panels tail-marker-99".into();
    let mut short_pr = item(43);
    short_pr.title = "Short PR".into();
    short_pr.checks = Some(CheckState::Success);
    p.set_data(vec![long_issue], vec![short_pr], "demo-web", "open");

    let mut terminal = Terminal::new(TestBackend::new(36, 8)).unwrap();
    terminal
        .draw(|frame| p.draw(frame, frame.area()).unwrap())
        .unwrap();
    let initial = buffer_text(&terminal);
    assert!(initial.contains("#42 issue Implement"), "{initial}");
    assert!(!initial.contains("tail-marker-99"), "{initial}");
    assert!(initial.contains('\u{203a}'), "{initial}");
    assert!(!initial.contains('\u{2039}'), "{initial}");
    assert!(p.max_h_scroll > 0);

    let right_arrow = p.right_arrow.expect("right overflow arrow");
    assert!(right_arrow.x >= 1 && right_arrow.right() <= 35);
    assert!(p.is_on_scroll_indicator(Position::new(right_arrow.x + 1, right_arrow.y)));

    // Clicking the right overflow arrow scrolls horizontally without changing selection.
    let res = p
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: right_arrow.x + 1,
            row: right_arrow.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert!(matches!(res, Some(Action::Render)));
    assert_eq!(p.h_scroll, 8);
    assert_eq!(
        p.selected_url().as_deref(),
        Some("https://github.com/o/r/issues/42")
    );

    // Keyboard `l` reaches the right end and reveals the title tail + author/date.
    for _ in 0..20 {
        p.handle_key_event(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE))
            .unwrap();
    }
    assert_eq!(p.h_scroll, p.max_h_scroll);
    terminal
        .draw(|frame| p.draw(frame, frame.area()).unwrap())
        .unwrap();
    let at_end = buffer_text(&terminal);
    assert!(at_end.contains("marker-99"), "{at_end}");
    assert!(at_end.contains("octocat \u{00b7} 2026-01-02"), "{at_end}");
    assert!(at_end.contains('\u{2039}'), "{at_end}");
    assert!(!at_end.contains('\u{203a}'), "{at_end}");

    // Selecting the shorter second row while scrolled right keeps full-width highlight.
    p.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        .unwrap();
    terminal
        .draw(|frame| p.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buf = terminal.backend().buffer();
    assert_eq!(buf[(4, 2)].bg, p.theme.file_list.selection_bg);

    // Trackpad ScrollLeft and Shift+ScrollUp scroll back left.
    let before = p.h_scroll;
    p.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollLeft,
        column: 5,
        row: 2,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert_eq!(p.h_scroll, before - 4);
    p.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 5,
        row: 2,
        modifiers: KeyModifiers::SHIFT,
    })
    .unwrap();
    assert_eq!(p.h_scroll, before - 8);

    // Keyboard `h` returns to column 0.
    for _ in 0..20 {
        p.handle_key_event(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE))
            .unwrap();
    }
    assert_eq!(p.h_scroll, 0);
}

#[test]
fn github_panel_detail_keeps_h_to_close_and_guards_detail_scroll_events() {
    let mut p = panel();
    p.focused = true;
    p.horizontal_layout = true;
    let mut long_issue = item(42);
    long_issue.title = "Very long issue title that overflows a narrow split column tail-end".into();
    p.set_data(vec![long_issue], vec![], "demo-web", "open");
    let Some(Action::ShowGithubItem { generation, .. }) =
        p.handle_key_event(KeyCode::Enter.into()).unwrap()
    else {
        panic!("expected detail request");
    };
    p.set_detail(generation, Ok(detail(42)));

    let mut terminal = Terminal::new(TestBackend::new(36, 12)).unwrap();
    terminal
        .draw(|frame| p.draw(frame, frame.area()).unwrap())
        .unwrap();
    assert!(p.max_h_scroll > 0);

    // Mouse ScrollRight over the list half scrolls issue titles while detail is open.
    p.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollRight,
        column: p.list_area.x + 2,
        row: p.list_area.y + 1,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert_eq!(p.h_scroll, 4);

    // Shift+ScrollDown and ScrollRight over the detail half do not scroll the list.
    p.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: p.detail_area.x + 2,
        row: p.detail_area.y + 1,
        modifiers: KeyModifiers::SHIFT,
    })
    .unwrap();
    assert_eq!(p.h_scroll, 4);
    p.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollRight,
        column: p.detail_area.x + 2,
        row: p.detail_area.y + 1,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert_eq!(p.h_scroll, 4);

    // `h` still closes the open detail pane instead of scrolling horizontally.
    p.handle_key_event(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE))
        .unwrap();
    assert!(!p.has_detail());
    assert_eq!(p.h_scroll, 4);

    // Switching to another repo resets horizontal scroll.
    p.set_data(vec![item(9)], vec![], "demo-cli", "open");
    assert_eq!(p.h_scroll, 0);
}

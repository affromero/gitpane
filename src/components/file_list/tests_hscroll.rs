use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend, layout::Position};

use crate::action::Action;
use crate::components::Component;
use crate::git::status::{FileEntry, FileStatus};
use crate::repo_id::RepoId;
use crate::theme::Theme;

use super::FileList;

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

fn long_files() -> Vec<FileEntry> {
    vec![
        FileEntry {
            path: PathBuf::from(
                "projects/nested-workspace-directory-with-long-name/target-tail-01.txt",
            ),
            status: FileStatus::Untracked,
            staged: false,
            unstaged: true,
            is_submodule: false,
            submodule_state: None,
            submodule_head: None,
            submodule_warn: Default::default(),
            recorded_commits: None,
        },
        FileEntry {
            path: PathBuf::from("README.md"),
            status: FileStatus::Modified,
            staged: false,
            unstaged: true,
            is_submodule: false,
            submodule_state: None,
            submodule_head: None,
            submodule_warn: Default::default(),
            recorded_commits: None,
        },
    ]
}

#[test]
fn changes_panel_scrolls_horizontally_via_keys_wheel_shift_wheel_and_arrows() {
    let mut list = FileList::new(Arc::new(Theme::default()));
    list.focused = true;
    list.set_files(long_files(), "demo-web", RepoId(PathBuf::from("/repo")));

    let mut terminal = Terminal::new(TestBackend::new(36, 8)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let initial = buffer_text(&terminal);
    assert!(initial.contains("projects/nested-workspace"), "{initial}");
    assert!(!initial.contains("target-tail-01.txt"), "{initial}");
    assert!(initial.contains('\u{203a}'), "{initial}");
    assert!(!initial.contains('\u{2039}'), "{initial}");
    assert!(list.max_h_scroll > 0);

    let right_arrow = list.right_arrow.expect("right overflow arrow");
    assert!(right_arrow.x >= 1 && right_arrow.right() <= 35);
    assert!(list.is_on_scroll_indicator(Position::new(right_arrow.x + 1, right_arrow.y)));

    // Clicking the right overflow arrow scrolls horizontally without changing selection.
    let res = list
        .handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: right_arrow.x + 1,
            row: right_arrow.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
    assert!(matches!(res, Some(Action::Render)));
    assert_eq!(list.h_scroll, 8);
    assert_eq!(
        list.selected_path().as_deref(),
        Some("projects/nested-workspace-directory-with-long-name/target-tail-01.txt")
    );

    // Keyboard `l` reaches the right end and reveals the path suffix.
    for _ in 0..15 {
        list.handle_key_event(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE))
            .unwrap();
    }
    assert_eq!(list.h_scroll, list.max_h_scroll);
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let at_end = buffer_text(&terminal);
    assert!(at_end.contains("target-tail-01.txt"), "{at_end}");
    assert!(at_end.contains('\u{2039}'), "{at_end}");
    assert!(!at_end.contains('\u{203a}'), "{at_end}");

    // Selecting the shorter second row while scrolled right still shows full-width highlight.
    list.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        .unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buf = terminal.backend().buffer();
    assert_eq!(buf[(4, 2)].bg, list.theme.file_list.selection_bg);

    // Trackpad ScrollLeft and Shift+ScrollUp scroll back left.
    let before = list.h_scroll;
    list.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollLeft,
        column: 5,
        row: 2,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert_eq!(list.h_scroll, before - 4);
    list.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 5,
        row: 2,
        modifiers: KeyModifiers::SHIFT,
    })
    .unwrap();
    assert_eq!(list.h_scroll, before - 8);

    // Switching to another repository resets horizontal scroll.
    list.set_files(long_files(), "demo-cli", RepoId(PathBuf::from("/other")));
    assert_eq!(list.h_scroll, 0);
}

#[test]
fn changes_horizontal_scroll_preserves_h_to_close_diff_and_ignores_shift_wheel_on_diff() {
    let mut list = FileList::new(Arc::new(Theme::default()));
    list.focused = true;
    list.horizontal_layout = true;
    let repo = RepoId(PathBuf::from("/repo"));
    list.set_files(long_files(), "demo-web", repo.clone());
    let path = long_files()[0].path.clone();
    list.diff_path = Some(path);
    list.set_diff("diff --git a/x b/x\n+hello\n".into());

    let mut terminal = Terminal::new(TestBackend::new(36, 16)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    assert!(list.viewing_diff());
    assert!(list.max_h_scroll > 0);

    // Mouse ScrollRight over the file list sub-pane still scrolls file paths while diff is open.
    list.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollRight,
        column: list.file_list_area.x + 2,
        row: list.file_list_area.y + 1,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert_eq!(list.h_scroll, 4);

    // Shift+ScrollDown over the diff sub-pane does not scroll the file list.
    list.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: list.diff_area.x + 2,
        row: list.diff_area.y + 1,
        modifiers: KeyModifiers::SHIFT,
    })
    .unwrap();
    assert_eq!(list.h_scroll, 4);

    // Pressing `h` while viewing a diff still closes the diff instead of scrolling.
    list.handle_key_event(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE))
        .unwrap();
    assert!(!list.viewing_diff());
    assert_eq!(list.h_scroll, 4);
}

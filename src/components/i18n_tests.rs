use std::path::PathBuf;
use std::sync::Arc;

use ratatui::{Frame, Terminal, backend::TestBackend};

use super::Component;
use super::commit_box::CommitBox;
use super::confirm_dialog::ConfirmDialog;
use super::context_menu::{ContextMenu, FileMenuContext};
use super::file_list::FileList;
use super::git_graph::GitGraph;
use super::github_panel::GithubPanel;
use super::graph_menu::context_menu::GraphContextMenu;
use super::graph_menu::filter_picker::GraphFilterPicker;
use super::path_input::PathInput;
use super::picker::Picker;
use super::tasks_panel::TasksPanel;
use super::theme_picker::ThemePicker;
use crate::action::Action;
use crate::repo_id::RepoId;
use crate::theme::Theme;

/// Rendered rows. The cell covered by a wide character is dropped, and every
/// row is checked to still occupy exactly `width` cells.
pub(super) fn screen(width: u16, height: u16, draw: impl FnOnce(&mut Frame)) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(draw).unwrap();
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            let symbol = buffer[(x, y)].symbol();
            text.push_str(symbol);
            x += crate::text_width::width(symbol).max(1) as u16;
        }
        assert_eq!(x, width, "a wide character crosses the edge in row {y}");
        text.push('\n');
    }
    text
}

/// The right border of the box sits in one column on every row of the box.
fn assert_box_aligned(text: &str) {
    let right = |line: &str, marks: &[char]| {
        line.char_indices()
            .rfind(|(_, ch)| marks.contains(ch))
            .map(|(index, _)| crate::text_width::width(&line[..index]))
    };
    let top = text.lines().find_map(|line| right(line, &['┐']));
    let bottom = text.lines().rev().find_map(|line| right(line, &['┘']));
    assert!(top.is_some(), "{text}");
    assert_eq!(top, bottom, "{text}");
    let inside = text
        .lines()
        .skip_while(|line| !line.contains('┐'))
        .skip(1)
        .take_while(|line| !line.contains('┘'));
    for line in inside {
        assert_eq!(right(line, &['│', '┤']), top, "{text}");
    }
}

fn theme() -> Arc<Theme> {
    Arc::new(Theme::default())
}

/// Draw at a normal and a narrow width; `expected` must appear at normal width.
fn check(expected: &[&str], mut draw: impl FnMut(&mut Frame)) {
    let wide = screen(100, 24, &mut draw);
    for needle in expected {
        assert!(wide.contains(needle), "missing {needle}:\n{wide}");
    }
    assert_box_aligned(&wide);
    for width in [31, 30] {
        screen(width, 24, &mut draw);
    }
}

#[test]
fn popups_render_traditional_chinese_without_breaking_borders() {
    assert!(crate::i18n::set_language("zh-TW"));

    let mut dialog = ConfirmDialog::new(theme());
    dialog.show(
        "要捨棄這個檔案的變更嗎？這個動作無法復原喔".into(),
        Action::Render,
    );
    check(&["確認", "取消", "無法復原喔"], |f| {
        dialog.draw(f, f.area())
    });

    let mut picker = Picker::new(theme());
    picker.show(
        "介面語言",
        vec![("繁體中文（台灣）".into(), "zh-TW".into())],
    );
    check(
        &["介面語言 · ↑↓ 選取 · Enter · Esc 取消"],
        |f| picker.draw(f, f.area()),
    );

    let mut themes = ThemePicker::new(theme());
    themes.show(vec!["default".into()], "default", theme());
    check(
        &["主題 · ↑↓ 預覽 · Enter 套用 · Esc 取消"],
        |f| themes.draw(f, f.area()),
    );

    let mut commit = CommitBox::new(theme());
    commit.show(RepoId(PathBuf::from("/repo")), "示範", 2);
    check(
        &[
            "提交 示範 · 已暫存 2 個檔案",
            "摘要",
            "說明（選填）",
            "關閉",
        ],
        |f| commit.draw(f, f.area()),
    );

    let mut menu = ContextMenu::new(theme());
    menu.show_file(
        RepoId(PathBuf::from("/repo")),
        0,
        0,
        FileMenuContext {
            path: PathBuf::from("a.png"),
            directory: PathBuf::from("/repo"),
            staged: true,
            unstaged: true,
            is_untracked: false,
            is_submodule: false,
            conflicted: false,
            submodule_repo: None,
            has_leaf: true,
            has_rexstage: true,
        },
    );
    check(&["取消暫存", "比較圖片差異（RexStage）"], |f| {
        menu.draw(f, f.area()).unwrap()
    });

    let mut graph_menu = GraphContextMenu::new(theme());
    graph_menu.show("0".into(), "0".into(), "s".into(), false, true);
    check(&["提交動作", "啟用第一父提交檢視"], |f| {
        graph_menu.draw(f, f.area())
    });

    let mut filters = GraphFilterPicker::new(theme());
    filters.show(
        Default::default(),
        vec!["功能分支".into()],
        Vec::new(),
        false,
    );
    check(
        &["提交圖篩選", "分支（全部）", "重設篩選"],
        |f| filters.draw(f, f.area()),
    );

    let mut input = PathInput::new(theme());
    input.show();
    input.paste("~/專案");
    check(&["加入儲存庫：~/專案", "Esc 取消"], |f| {
        input.draw(f, f.area())
    });
}

#[test]
fn panels_render_traditional_chinese_without_breaking_borders() {
    assert!(crate::i18n::set_language("zh-TW"));

    let mut files = FileList::new(theme());
    files.set_files(Vec::new(), "示範", RepoId(PathBuf::from("/repo")));
    check(&["變更 — 示範", "沒有變更"], |f| {
        files.draw(f, f.area()).unwrap()
    });

    let mut graph = GitGraph::new(theme());
    graph.set_rows(Vec::new());
    check(&["提交圖", "沒有提交"], |f| {
        graph.draw(f, f.area()).unwrap()
    });

    let mut github = GithubPanel::new(theme());
    github.set_data(Vec::new(), Vec::new(), "示範", "open");
    check(
        &["開啟中（0 個 Issue，0 個 PR）", "沒有符合的 Issue 或 PR"],
        |f| github.draw(f, f.area()).unwrap(),
    );

    let mut tasks = TasksPanel::new(theme());
    tasks.set_data("beads", Vec::new(), "示範", "active");
    check(
        &["任務（beads · 進行中", "沒有符合的任務"],
        |f| tasks.draw(f, f.area()).unwrap(),
    );
}

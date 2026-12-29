use super::*;
use crate::git::status::RepoStatus;
use ratatui::{Terminal, backend::TestBackend};

/// Rendered rows as (cell column, symbol), skipping wide-character spacers.
fn rows(list: &mut RepoList, width: u16) -> Vec<Vec<(u16, String)>> {
    let mut terminal = Terminal::new(TestBackend::new(width, 6)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..6)
        .map(|y| {
            let mut cells = Vec::new();
            let mut x = 0;
            while x < width {
                let symbol = buffer[(x, y)].symbol().to_string();
                let step = crate::text_width::width(&symbol).max(1) as u16;
                cells.push((x, symbol));
                x += step;
            }
            cells
        })
        .collect()
}

fn text(row: &[(u16, String)]) -> String {
    row.iter().map(|(_, symbol)| symbol.as_str()).collect()
}

#[test]
fn traditional_chinese_rows_keep_borders_and_hover_aligned_with_wide_names() {
    crate::i18n::set_language("zh-TW");
    let mut list = make_list(&["/tmp/繁體中文儲存庫名稱"]);
    let status = RepoStatus {
        ahead: 2,
        ..empty_status("功能/中文分支")
    };
    list.update_status(0, status);

    for width in [60, 24] {
        let rows = rows(&mut list, width);
        assert!(text(&rows[0]).contains("儲存庫"), "{}", text(&rows[0]));
        let row = &rows[1];
        assert_eq!(row.last().unwrap(), &(width - 1, "│".to_string()));
        // At 24 cells the wide name pushes the tail out of view; only the
        // wider panel has a glyph to hover.
        if let Some((column, _)) = row.iter().find(|(_, symbol)| symbol == "↑") {
            let hint = list.hover_hint_at(*column, 1).expect("ahead hint");
            assert_eq!(hint.description, "領先上游 2 個提交（按 P 推送）");
        } else {
            assert_eq!(width, 24);
        }
    }
}

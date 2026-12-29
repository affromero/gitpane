//! Worktree detail lines: what they show, and that rows of more than one line
//! still click, hover, scroll and open correctly.

use crossterm::event::{KeyCode, KeyModifiers};

use super::*;
use crate::config::Config;
use crate::worktree_details::created::CreationFacts;
use crate::worktree_details::usage::{Measurement, Unavailable};

/// 2001-09-09 01:46:40 UTC.
const CREATED: i64 = 1_000_000_000;

fn details(created: bool, size: bool) -> Details {
    let mut config = Config::default();
    config.ui.show_worktree_created = created;
    config.ui.show_worktree_size = size;
    config.worktree.time_zone = "UTC".into();
    Details::new(&config)
}

/// One repository with a recorded and an undatable worktree, then another.
fn list() -> RepoList {
    let mut list = make_list(&["/first", "/second"]);
    let mut status = empty_status("main");
    let mut recorded = worktree_entry("recorded");
    recorded.is_dirty = true;
    recorded.file_count = 2;
    recorded.ahead = 3;
    recorded.bound_task_id = Some("demo-7".into());
    recorded.creation = CreationFacts {
        file_time: Some(CREATED),
        registration: None,
        log_time: Some(CREATED),
        log_is_creation: true,
        folder_time: None,
    };
    status.worktree_info.push(recorded);
    status.worktree_info.push(worktree_entry("undatable"));
    list.update_status(0, status);
    list
}

fn screen(list: &mut RepoList, width: u16, height: u16) -> Vec<String> {
    crate::components::test_screen(width, height, |frame| {
        list.draw(frame, frame.area()).unwrap()
    })
    .lines()
    .map(str::to_owned)
    .collect()
}

fn line_of(screen: &[String], text: &str) -> u16 {
    let found = screen.iter().position(|line| line.contains(text));
    u16::try_from(found.unwrap_or_else(|| panic!("{text:?} not on screen: {screen:#?}"))).unwrap()
}

fn click(list: &mut RepoList, row: u16) {
    list.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 8,
        row,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
}

#[test]
fn switches_add_and_remove_lines_under_worktree_rows() {
    let mut list = list();
    let plain = screen(&mut list, 80, 16);
    assert!(!plain.iter().any(|line| line.contains("created")));

    list.details = details(true, false);
    let dated = screen(&mut list, 80, 16);
    let recorded = line_of(&dated, "created 2001-09-09 01:46");
    assert_eq!(recorded, line_of(&plain, "recorded") + 1);
    assert_eq!(line_of(&dated, "created unknown"), recorded + 2);
    assert!(!dated.iter().any(|line| line.contains("not measured")));

    list.details = details(true, true);
    let both = screen(&mut list, 80, 16);
    let line = &both[usize::from(line_of(&both, "created 2001-09-09"))];
    assert!(line.contains("not measured"), "{line:?}");

    list.details = details(false, false);
    assert_eq!(screen(&mut list, 80, 16), plain);
}

#[test]
fn a_narrow_list_shortens_the_date_instead_of_cutting_it() {
    let mut list = list();
    list.details = details(true, false);
    let narrow = screen(&mut list, 28, 16);
    line_of(&narrow, "01-09-09 01:46");
}

#[test]
fn clicks_and_hover_follow_rows_taller_than_one_line() {
    let mut list = list();
    list.details = details(true, false);
    let drawn = screen(&mut list, 80, 16);

    click(&mut list, line_of(&drawn, "created unknown"));
    assert_eq!(
        list.selected_checkout_path(),
        Some(PathBuf::from("/wt/undatable"))
    );

    click(&mut list, line_of(&drawn, "second"));
    assert_eq!(
        list.selected_checkout_path(),
        Some(PathBuf::from("/second"))
    );

    let hint = list
        .hover_hint_at(8, line_of(&drawn, "created 2001"))
        .expect("detail line explains itself");
    assert!(hint.description.contains("recorded by Git"), "{hint:?}");
}

#[test]
fn keyboard_reaches_every_row_in_a_short_list() {
    let mut list = list();
    list.details = details(true, false);
    screen(&mut list, 80, 5);
    for _ in 0..3 {
        list.handle_key_event(KeyCode::Down.into()).unwrap();
        screen(&mut list, 80, 5);
    }
    let last = screen(&mut list, 80, 5);
    line_of(&last, "second");

    list.handle_key_event(KeyCode::Up.into()).unwrap();
    let up = screen(&mut list, 80, 5);
    // The selected worktree is shown with its detail line.
    assert_eq!(
        line_of(&up, "created unknown"),
        line_of(&up, "undatable") + 1
    );
}

#[test]
fn the_popup_opens_for_worktree_rows_only() {
    let mut list = list();
    list.show_details(None);
    assert!(list.details.popup.is_none(), "a repository row has none");

    list.handle_key_event(KeyCode::Down.into()).unwrap();
    list.show_details(None);
    let (title, lines) = list.popup_content().expect("popup open");
    assert_eq!(title, "recorded");
    let text = lines.join("\n");
    for detail in ["2 changed files", "3 ahead", "demo-7", "Age:"] {
        assert!(text.contains(detail), "{text:?}");
    }
}

#[test]
fn worktree_rows_and_open_details_follow_language_changes() {
    let mut list = list();
    list.details = details(true, true);
    list.show_details(Some(&PathBuf::from("/wt/recorded")));
    assert!(
        list.popup_content()
            .unwrap()
            .1
            .join("\n")
            .contains("2 changed files")
    );

    assert!(crate::i18n::set_language("zh-TW"));
    let (title, lines) = list.popup_content().unwrap();
    assert_eq!(title, "recorded");
    let text = lines.join("\n");
    for field in [
        "2 個變更的檔案",
        "領先 3 個提交",
        "任務：demo-7",
        "年前",
        "磁碟：尚未測量",
    ] {
        assert!(text.contains(field), "{text}");
    }
    list.details.popup = None;
    let rows = screen(&mut list, 76, 11).join("\n");
    let size = if cfg!(unix) {
        "磁碟 尚未測量"
    } else {
        "檔案 尚未測量"
    };
    assert!(
        rows.contains("建立時間不明") && rows.contains(size),
        "{rows}"
    );
}

#[test]
fn an_open_popup_follows_the_measurement() {
    let mut list = list();
    let path = PathBuf::from("/wt/recorded");
    list.show_details(Some(&path));
    let text = |list: &RepoList| list.popup_content().expect("popup open").1.join("\n");
    assert!(text(&list).contains("Disk: not measured"));

    let candidate = list.usage_candidates_for(&path).remove(0);
    list.details.usage.request(candidate, false);
    assert!(text(&list).contains("Disk: waiting"));
    let job = list.details.usage.start(1).remove(0);
    let done = Measurement::Unavailable(Unavailable::Missing);
    list.details.usage.complete(job.generation, done, CREATED);
    assert!(text(&list).contains("the directory is missing"));
}

#[test]
fn blank_lines_below_the_last_whole_row_select_nothing() {
    let mut list = list();
    list.details = details(true, false);
    // Four lines inside the border: the repository (1), one worktree with its
    // line (2), and one spare line the next two-line row does not fit in.
    let drawn = screen(&mut list, 80, 6);
    assert!(!drawn.iter().any(|line| line.contains("undatable")));

    click(&mut list, 4);

    assert_eq!(list.selected_checkout_path(), Some(PathBuf::from("/first")));
    assert!(list.hover_hint_at(8, 4).is_none());
}

//! Row markers for T3 Code threads, which have no pane to attach to.

use ratatui::{Terminal, backend::TestBackend};

use super::*;
use crate::session::backends::{AgentState, LivePane};
use crate::session::t3::{Placement, T3Pane, T3Thread, ThreadStatus};

fn thread_at(root: &str, state: AgentState) -> T3Pane {
    T3Thread {
        title: None,
        project_id: "p".into(),
        id: "thread-1".into(),
        app: "T3 Code".into(),
        status: ThreadStatus {
            state: Some(state),
            label: "running",
        },
        placement: Placement::Checkout {
            root: PathBuf::from(root),
            reported: PathBuf::from(root),
        },
    }
    .marker()
    .expect("a known state in a checkout has a marker")
}

/// Hint shown when hovering `glyph` on the rendered row containing `name`.
fn hint_for(list: &mut RepoList, name: &str, glyph: &str) -> Option<String> {
    let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buffer = terminal.backend().buffer().clone();
    let row = |y: u16| -> Vec<&str> { (0..60).map(|x| buffer[(x, y)].symbol()).collect() };
    let y = (0..8)
        .find(|y| row(*y).concat().contains(name))
        .expect("row is rendered");
    let x = row(y).iter().position(|cell| *cell == glyph)?;
    list.hover_hint_at(x as u16, y)
        .map(|hint| hint.description.to_string())
}

#[test]
fn t3_thread_marks_only_its_own_checkout() {
    // The linked worktree lives inside the main checkout, so a containment
    // match would wrongly mark the parent repository as busy too.
    let mut list = make_list(&["/outer-repo"]);
    let mut status = empty_status("main");
    let mut worktree = worktree_entry("nested-wt");
    worktree.path = PathBuf::from("/outer-repo/.worktrees/nested-wt");
    status.worktree_info.push(worktree);
    list.update_status(0, status);

    list.set_t3_panes(vec![thread_at(
        "/outer-repo/.worktrees/nested-wt",
        AgentState::Working,
    )]);
    let hint = hint_for(&mut list, "nested-wt", "\u{25d0}").expect("worktree is marked");
    assert!(hint.contains("working"), "{hint}");
    assert_eq!(hint_for(&mut list, "outer-repo", "\u{25d0}"), None);

    list.show_details(Some(std::path::Path::new(
        "/outer-repo/.worktrees/nested-wt",
    )));
    let details = list.popup_content().unwrap().1.join("\n");
    assert!(details.contains("T3 Code threads: 1"), "{details}");
    assert!(!details.contains("Active sessions:"), "{details}");

    list.set_t3_panes(Vec::new());
    assert!(
        !list
            .popup_content()
            .unwrap()
            .1
            .join("\n")
            .contains("T3 Code threads")
    );
    assert_eq!(hint_for(&mut list, "nested-wt", "\u{25d0}"), None);
}

#[test]
fn attach_hint_needs_a_multiplexer_pane() {
    let mut list = make_list(&["/solo-repo"]);
    list.set_t3_panes(vec![thread_at("/solo-repo", AgentState::Working)]);
    let hint = hint_for(&mut list, "solo-repo", "\u{25d0}").expect("repo is marked");
    assert!(!hint.contains("G to attach"), "{hint}");

    list.set_live_panes(vec![LivePane {
        handle: "%1".into(),
        cwd: PathBuf::from("/solo-repo"),
        label: None,
        status: None,
        focused: false,
    }]);
    let hint = hint_for(&mut list, "solo-repo", "\u{25d0}").expect("repo is marked");
    assert!(hint.contains("G attaches the terminal pane"), "{hint}");

    list.set_t3_panes(Vec::new());
    let hint = hint_for(&mut list, "solo-repo", "\u{25c9}").expect("repo is marked");
    assert!(hint.contains("G to attach"), "{hint}");
}

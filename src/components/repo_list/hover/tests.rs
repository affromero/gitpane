use super::*;
use crate::components::Component;
use crate::git::status::{
    DefaultBranchLag, FileEntry, FileStatus, RefsFingerprint, RepoStatus, StashEntry,
    SubmoduleHead, SubmoduleInfo, SubmoduleState, SubmoduleWarn, WorktreeEntry,
};
use crate::session::backends::{AgentState, AgentStatus, LivePane};
use crate::theme::Theme;
use ratatui::{Terminal, backend::TestBackend};
use std::path::PathBuf;
use std::sync::Arc;

fn render_and_find(list: &mut RepoList, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    terminal.backend().buffer().clone()
}

fn find_col(buf: &ratatui::buffer::Buffer, row: u16, needle: &str) -> u16 {
    let line: String = (0..buf.area.width)
        .map(|x| buf[(x, row)].symbol())
        .collect();
    let byte_idx = line
        .find(needle)
        .unwrap_or_else(|| panic!("expected {needle:?} in row {row}: {line:?}"));
    let prefix = &line[..byte_idx];
    Span::raw(prefix).width() as u16
}

#[test]
fn repo_row_hover_explains_every_rendered_glyph_at_its_drawn_column() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo_path = tmp.path().join("api");
    let wt_path = tmp.path().join("api-wt");
    let mut list = RepoList::new(
        vec![repo_path.clone()],
        vec![tmp.path().to_path_buf()],
        false,
        Arc::new(Theme::default()),
    );
    list.repos[0].status = Some(RepoStatus {
        branch: "feat".into(),
        head_oid: None,
        files: vec![FileEntry {
            path: "a.rs".into(),
            status: FileStatus::Modified,
            staged: false,
            unstaged: true,
            is_submodule: false,
            submodule_state: None,
            submodule_warn: SubmoduleWarn::default(),
            submodule_head: None,
            recorded_commits: None,
        }],
        file_count_lower_bound: 1,
        ahead: 2,
        behind: 3,
        default_branch_lag: Some(DefaultBranchLag {
            behind: 4,
            branch: "main".into(),
            short_branch: "main".into(),
        }),
        base_branch_lag: None,
        is_dirty: true,
        worktree_info: vec![WorktreeEntry {
            name: "wt".into(),
            admin_dir: Default::default(),
            creation: Default::default(),
            path: wt_path,
            branch: "feat/wt".into(),
            is_dirty: false,
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
            bound_task_id: None,
            has_dirty_submodules: false,
            has_unpushed_submodules: false,
            file_count: 0,
            checkout_submodules: Vec::new(),
        }],
        has_submodules: true,
        submodules: Vec::new(),
        checkout_submodules: vec![SubmoduleInfo {
            name: "core".into(),
            path: PathBuf::from("libs/core"),
            head: Some(SubmoduleHead::Branch("main".into())),
            head_oid: None,
            workdir_oid: None,
            state: Some(SubmoduleState::Dirty),
            ahead: 0,
            behind: 0,
            warn: SubmoduleWarn::default(),
        }],
        has_dirty_submodules: true,
        has_unpushed_submodules: true,
        fetch_failed: true,
        stashes: vec![StashEntry {
            index: 0,
            oid: "a".repeat(40),
            message: "wip".into(),
        }],
        refs: RefsFingerprint::default(),
    });
    list.set_live_panes(vec![LivePane {
        handle: "block:1".into(),
        cwd: repo_path,
        label: Some("desk".into()),
        status: Some(AgentStatus {
            state: AgentState::Working,
            kind: None,
            app: Some("claude".into()),
            title: None,
            message: Some("Running tests".into()),
            progress: None,
        }),
        focused: false,
    }]);

    let buf = render_and_find(&mut list, 90, 6);
    let row = 1;

    let checks = [
        ("*", "Uncommitted working tree changes"),
        ("\u{25b6}$1", "1 stash"),
        ("\u{25b6}1", "1 worktree"),
        ("\u{2191}2", "2 commits ahead of upstream"),
        ("\u{2193}3", "3 commits behind upstream"),
        ("\u{2193}4 main", "4 commits behind main"),
        ("\u{21e1}", "Unpushed submodule commits"),
        ("\u{26a0}", "Remote fetch failed"),
        ("\u{25be}\u{25c8}1", "1 submodule (dirty"),
        ("\u{25d0}", "Agent working (claude): Running tests"),
        ("[1]", "1 changed file"),
    ];
    for (needle, expected) in checks {
        let col = find_col(&buf, row, needle);
        let hint = list
            .hover_hint_at(col, row)
            .unwrap_or_else(|| panic!("expected hover hint for {needle:?} at col {col}"));
        assert!(
            hint.description.contains(expected),
            "for {needle:?} got {:?}",
            hint.description
        );
    }

    // Hovering plain repo name returns None.
    let name_col = find_col(&buf, row, "api");
    assert_eq!(list.hover_hint_at(name_col, row), None);
}

#[test]
fn worktree_submodule_and_stash_rows_explain_their_symbols() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo_path = tmp.path().join("app");
    let wt_path = tmp.path().join("app-wt");
    let mut list = RepoList::new(
        vec![repo_path.clone()],
        vec![tmp.path().to_path_buf()],
        true,
        Arc::new(Theme::default()),
    );
    list.repos[0].status = Some(RepoStatus {
        branch: "main".into(),
        head_oid: None,
        files: Vec::new(),
        file_count_lower_bound: 0,
        ahead: 0,
        behind: 0,
        default_branch_lag: None,
        base_branch_lag: None,
        is_dirty: false,
        worktree_info: vec![WorktreeEntry {
            name: "wt".into(),
            admin_dir: Default::default(),
            creation: Default::default(),
            path: wt_path.clone(),
            branch: "feat/demo".into(),
            is_dirty: true,
            ahead: 1,
            behind: 2,
            default_branch_lag: None,
            base_branch_lag: None,
            bound_task_id: None,
            has_dirty_submodules: false,
            has_unpushed_submodules: false,
            file_count: 3,
            checkout_submodules: vec![SubmoduleInfo {
                name: "sdk".into(),
                path: PathBuf::from("ext/sdk"),
                head: Some(SubmoduleHead::Branch("main".into())),
                head_oid: None,
                workdir_oid: None,
                state: Some(SubmoduleState::Modified),
                ahead: 1,
                behind: 0,
                warn: SubmoduleWarn::default(),
            }],
        }],
        has_submodules: true,
        submodules: Vec::new(),
        checkout_submodules: Vec::new(),
        has_dirty_submodules: false,
        has_unpushed_submodules: false,
        fetch_failed: false,
        stashes: vec![StashEntry {
            index: 0,
            oid: "b".repeat(40),
            message: "saved work".into(),
        }],
        refs: RefsFingerprint::default(),
    });
    list.toggle_stash_expand();
    list.set_live_panes(vec![LivePane {
        handle: "block:wt".into(),
        cwd: wt_path,
        label: None,
        status: Some(AgentStatus {
            state: AgentState::Blocked,
            kind: None,
            app: Some("codex".into()),
            title: None,
            message: None,
            progress: None,
        }),
        focused: false,
    }]);

    let buf = render_and_find(&mut list, 80, 10);
    // Row 1: repo, row 2: worktree, row 3: submodule, row 4: stash
    for (needle, expected) in [
        ("\u{2387}", "Linked worktree"),
        ("*", "Uncommitted worktree changes"),
        ("\u{25be}\u{25c8}1", "1 submodule"),
        ("\u{2191}1", "1 commit ahead"),
        ("\u{2193}2", "2 commits behind"),
        ("[3]", "3 changed files"),
        ("\u{25b2}", "Agent blocked"),
    ] {
        let col = find_col(&buf, 2, needle);
        let hint = list
            .hover_hint_at(col, 2)
            .unwrap_or_else(|| panic!("expected worktree hover for {needle:?}"));
        assert!(hint.description.contains(expected), "{hint:?}");
    }

    for (needle, expected) in [
        ("\u{2514}", "Git submodule"),
        ("*", "Submodule commit differs from parent"),
        ("\u{2191}1", "1 commit ahead"),
    ] {
        let col = find_col(&buf, 3, needle);
        let hint = list
            .hover_hint_at(col, 3)
            .unwrap_or_else(|| panic!("expected submodule hover for {needle:?}"));
        assert!(hint.description.contains(expected), "{hint:?}");
    }

    let stash_col = find_col(&buf, 4, "$");
    assert!(
        list.hover_hint_at(stash_col, 4)
            .unwrap()
            .description
            .contains("stash@{0}")
    );

    // A long branch must yield enough room for a wide task id. Locate
    // the actual glyph in the buffer, including wide continuation cells.
    let wt = &mut list.repos[0].status.as_mut().unwrap().worktree_info[0];
    wt.branch = "feature/改進工作區的顯示方式".into();
    list.worktree_tasks.insert(
        wt.path.clone(),
        crate::tasks::binding::WorktreeTaskBadge {
            id: "任務-7".into(),
            readiness: crate::tasks::TaskReadiness::Ready,
        },
    );
    let buf = render_and_find(&mut list, 40, 10);
    let column = |glyph: &str| (0..40).find(|&x| buf[(x, 2)].symbol() == glyph).unwrap();
    assert!(column("↑") < column("7"));
    assert_eq!(list.hover_hint_at(column("↑"), 2).unwrap().glyph, "↑1");
}

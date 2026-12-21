use super::*;
use crate::git::status::SubmoduleHead;
use crate::session::backends::{AgentStatus, LivePane};
use ratatui::{Terminal, backend::TestBackend, style::Color};

fn make_submodule(
    path: &str,
    state: Option<SubmoduleState>,
    head: Option<SubmoduleHead>,
    ahead: usize,
    behind: usize,
) -> SubmoduleInfo {
    SubmoduleInfo {
        name: path.into(),
        path: path.into(),
        state,
        head,
        head_oid: None,
        workdir_oid: None,
        ahead,
        behind,
        warn: SubmoduleWarn::default(),
    }
}

fn draw_rows(
    list: &mut RepoList,
    width: u16,
    height: u16,
) -> (Vec<String>, ratatui::buffer::Buffer) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buffer = terminal.backend().buffer().clone();
    let rows = (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    (rows, buffer)
}

#[test]
fn submodule_rows_render_branch_sync_counts_unborn_and_live_indicator() {
    let mut list = make_list(&["/parent-repository"]);
    let theme = Arc::make_mut(&mut list.theme);
    theme.repo_list.branch = Color::Cyan;
    theme.repo_list.branch_default = Color::DarkGray;
    theme.repo_list.ahead = Color::Green;
    theme.repo_list.behind = Color::Red;
    theme.repo_list.agent_working = Color::Yellow;

    let mut status = empty_status("main");
    status.checkout_submodules = vec![
        make_submodule(
            "alpha",
            None,
            Some(SubmoduleHead::Branch("main".into())),
            0,
            4,
        ),
        make_submodule(
            "beta",
            Some(SubmoduleState::Modified),
            Some(SubmoduleHead::Branch("feat".into())),
            2,
            1,
        ),
        make_submodule("delta", Some(SubmoduleState::Uninitialized), None, 0, 0),
        make_submodule("epsilon", None, Some(SubmoduleHead::Unborn), 0, 0),
        make_submodule("gamma", None, Some(SubmoduleHead::Detached), 0, 0),
    ];
    let mut worktree = worktree_entry("wt-branch");
    worktree.checkout_submodules = vec![make_submodule(
        "nested/sub",
        None,
        Some(SubmoduleHead::Branch("dev".into())),
        0,
        3,
    )];
    status.worktree_info.push(worktree);
    list.update_status(0, status);
    list.set_live_panes(vec![LivePane {
        handle: "p1".into(),
        cwd: PathBuf::from("/parent-repository/alpha"),
        label: None,
        status: AgentStatus::from_osc7501("working", None, None, None, None, None),
        focused: false,
    }]);

    let (rows, buffer) = draw_rows(&mut list, 80, 10);
    let find_y = |needle: &str| rows.iter().position(|r| r.contains(needle)).unwrap() as u16;
    let alpha_y = find_y("alpha");
    let beta_y = find_y("beta");
    let delta_y = find_y("delta");
    let epsilon_y = find_y("epsilon");
    let gamma_y = find_y("gamma");
    let wt_sub_y = find_y("nested/sub");

    for y in [alpha_y, beta_y, delta_y, epsilon_y, gamma_y, wt_sub_y] {
        assert!(!rows[y as usize].contains("[sub]"), "{}", rows[y as usize]);
    }
    assert!(
        rows[alpha_y as usize].contains("main")
            && rows[alpha_y as usize].contains("↓4")
            && rows[alpha_y as usize].contains("◐"),
        "{}",
        rows[alpha_y as usize]
    );
    assert!(
        rows[beta_y as usize].contains("* beta")
            && rows[beta_y as usize].contains("feat")
            && rows[beta_y as usize].contains("↑2")
            && rows[beta_y as usize].contains("↓1"),
        "{}",
        rows[beta_y as usize]
    );
    assert!(
        rows[gamma_y as usize].contains("HEAD"),
        "{}",
        rows[gamma_y as usize]
    );
    assert!(
        rows[epsilon_y as usize].contains("(no branch)"),
        "{}",
        rows[epsilon_y as usize]
    );
    assert!(
        !rows[delta_y as usize].contains("HEAD")
            && !rows[delta_y as usize].contains("(no branch)")
            && !rows[delta_y as usize].contains("↓")
            && !rows[delta_y as usize].contains("↑"),
        "{}",
        rows[delta_y as usize]
    );
    assert!(
        rows[wt_sub_y as usize].contains("dev") && rows[wt_sub_y as usize].contains("↓3"),
        "{}",
        rows[wt_sub_y as usize]
    );

    let col = |y: u16, needle: &str| {
        rows[y as usize]
            .split_once(needle)
            .unwrap()
            .0
            .chars()
            .count() as u16
    };
    assert_eq!(buffer[(col(alpha_y, "main"), alpha_y)].fg, Color::DarkGray);
    assert_eq!(buffer[(col(alpha_y, "↓4"), alpha_y)].fg, Color::Red);
    assert_eq!(buffer[(col(alpha_y, "◐"), alpha_y)].fg, Color::Yellow);
    assert_eq!(buffer[(col(beta_y, "feat"), beta_y)].fg, Color::Cyan);
    assert_eq!(buffer[(col(beta_y, "↑2"), beta_y)].fg, Color::Green);
    assert_eq!(buffer[(col(beta_y, "↓1"), beta_y)].fg, Color::Red);
    assert_eq!(buffer[(col(gamma_y, "HEAD"), gamma_y)].fg, Color::Cyan);
    assert_eq!(
        buffer[(col(epsilon_y, "(no branch)"), epsilon_y)].fg,
        Color::DarkGray
    );
}

#[test]
fn short_submodule_aligns_branch_and_sync_columns_with_parent_repo() {
    let mut list = make_list(&["/a-very-long-repository-name"]);
    let mut status = empty_status("main");
    status.behind = 5;
    status.checkout_submodules.push(make_submodule(
        "dep",
        None,
        Some(SubmoduleHead::Branch("main".into())),
        0,
        2,
    ));
    list.update_status(0, status);

    let (rows, _) = draw_rows(&mut list, 80, 6);
    let repo_row = &rows[1];
    let sub_row = &rows[2];
    let repo_branch_x = repo_row.split_once("main").unwrap().0.chars().count();
    let sub_branch_x = sub_row.split_once("main").unwrap().0.chars().count();
    let repo_sync_x = repo_row.split_once("↓5").unwrap().0.chars().count();
    let sub_sync_x = sub_row.split_once("↓2").unwrap().0.chars().count();
    assert_eq!(
        sub_branch_x, repo_branch_x,
        "repo: {repo_row}\nsub:  {sub_row}"
    );
    assert_eq!(sub_sync_x, repo_sync_x, "repo: {repo_row}\nsub:  {sub_row}");
}

#[test]
fn narrow_panels_keep_submodule_path_visible_and_never_clip_sync_counts() {
    let mut list = make_list(&["/raspberry-pi"]);
    let mut status = empty_status("main");
    status.checkout_submodules = vec![
        make_submodule(
            "street-timelapse/sony-pi-camera",
            None,
            Some(SubmoduleHead::Branch("main".into())),
            0,
            16,
        ),
        make_submodule(
            "模块/非常长的子模块名称",
            None,
            Some(SubmoduleHead::Branch("feature".into())),
            1,
            2,
        ),
    ];
    let mut wt = worktree_entry("wt-branch");
    wt.checkout_submodules = vec![make_submodule(
        "packages/groundcheck",
        None,
        Some(SubmoduleHead::Branch("main".into())),
        12,
        345,
    )];
    status.worktree_info.push(wt);
    list.update_status(0, status);
    list.set_live_panes(vec![LivePane {
        handle: "p1".into(),
        cwd: PathBuf::from("/wt/wt-branch/packages/groundcheck"),
        label: None,
        status: AgentStatus::from_osc7501("blocked", None, None, None, None, None),
        focused: false,
    }]);

    // Check narrow widths (inner widths 18, 23, 28, 33, 42): path never
    // vanishes and sync numbers are never truncated mid-digit.
    for panel_width in [20u16, 25, 30, 35, 44] {
        let (rows, _) = draw_rows(&mut list, panel_width, 8);
        let wt_sub_row = &rows[5];
        // The worktree submodule's path must always remain visible.
        assert!(
            wt_sub_row.contains("check") || wt_sub_row.contains("pack"),
            "width {panel_width} hid path: {wt_sub_row}"
        );
        // Any rendered ↑ or ↓ count must be complete, never truncated.
        if wt_sub_row.contains('↑') {
            assert!(
                wt_sub_row.contains("↑12"),
                "width {panel_width} clipped ahead count: {wt_sub_row}"
            );
        }
        if wt_sub_row.contains('↓') {
            assert!(
                wt_sub_row.contains("↓345"),
                "width {panel_width} clipped behind count: {wt_sub_row}"
            );
        }
    }

    // At 44 columns, both repo submodules fit path, branch, and full sync counts.
    let (rows, _) = draw_rows(&mut list, 44, 8);
    let ascii_row = rows
        .iter()
        .find(|r| r.contains("↓16"))
        .expect("↓16 clipped");
    assert!(
        ascii_row.contains("sony-pi-camera")
            && !ascii_row.contains("[sub]")
            && ascii_row.contains("main"),
        "{ascii_row}"
    );
    let wide_row = rows
        .iter()
        .find(|r| r.contains("↑1 ↓2"))
        .expect("wide row sync clipped");
    assert!(
        wide_row.contains('模') && !wide_row.contains("[sub]") && wide_row.contains("feature"),
        "{wide_row}"
    );
}

#[test]
fn combining_marks_are_measured_by_display_width_at_exact_boundary() {
    let mut list = make_list(&["/repo"]);
    let mut status = empty_status("main");
    // "e\u{0301}cole" has 6 Unicode scalars but only 5 display cells.
    status.checkout_submodules.push(make_submodule(
        "e\u{0301}cole",
        None,
        Some(SubmoduleHead::Branch("main".into())),
        0,
        0,
    ));
    list.update_status(0, status);

    // Inner width 16 = prefix(6) + path(5) + " main"(5): exact 5-cell
    // path budget must keep both the decomposed word and branch intact without ellipsis.
    let (rows, _) = draw_rows(&mut list, 18, 5);
    let exact_row = &rows[2];
    assert!(
        exact_row.contains("e\u{0301}cole")
            && exact_row.contains("main")
            && !exact_row.contains('…'),
        "decomposed grapheme should fit exact 5-cell budget without ellipsis: {exact_row:?}"
    );

    // Inner width 10 = prefix(6) + 4-cell path budget: must truncate cleanly at
    // a grapheme boundary ("e\u{0301}co…") rather than splitting the combining accent.
    let (rows, _) = draw_rows(&mut list, 12, 5);
    let truncated_row = &rows[2];
    assert!(
        truncated_row.contains("e\u{0301}co…"),
        "expected clean grapheme-boundary truncation: {truncated_row:?}"
    );
}

#[test]
fn submodule_status_updates_refresh_rendered_metadata_and_keep_selection() {
    let mut list = make_list(&["/repo"]);
    let mut status = empty_status("main");
    status.checkout_submodules.push(make_submodule(
        "dep",
        None,
        Some(SubmoduleHead::Branch("main".into())),
        0,
        2,
    ));
    list.update_status(0, status.clone());
    list.set_live_panes(vec![LivePane::simple("p1", PathBuf::from("/repo/dep"))]);
    list.state.select(Some(1));
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/repo/dep"))
    );

    let (rows, _) = draw_rows(&mut list, 60, 5);
    assert!(
        rows[2].contains("main") && rows[2].contains("↓2") && rows[2].contains('◉'),
        "{}",
        rows[2]
    );

    // Transition to a feature branch ahead of upstream, then detached with no live pane.
    status.checkout_submodules[0].head = Some(SubmoduleHead::Branch("feat".into()));
    status.checkout_submodules[0].ahead = 3;
    status.checkout_submodules[0].behind = 0;
    list.update_status(0, status.clone());
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/repo/dep"))
    );
    let (rows, _) = draw_rows(&mut list, 60, 5);
    assert!(
        rows[2].contains("feat") && rows[2].contains("↑3") && !rows[2].contains("↓"),
        "{}",
        rows[2]
    );

    status.checkout_submodules[0].head = Some(SubmoduleHead::Detached);
    status.checkout_submodules[0].ahead = 0;
    list.set_live_panes(Vec::new());
    list.update_status(0, status);
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/repo/dep"))
    );
    let (rows, _) = draw_rows(&mut list, 60, 5);
    assert!(
        rows[2].contains("HEAD") && !rows[2].contains("↑") && !rows[2].contains('◉'),
        "{}",
        rows[2]
    );
}

#[test]
fn jump_next_attention_visits_expanded_and_collapsed_submodules() {
    let mut list = make_list(&["/repo"]);
    let mut status = empty_status("main");
    status.checkout_submodules = vec![
        make_submodule(
            "first",
            None,
            Some(SubmoduleHead::Branch("main".into())),
            0,
            0,
        ),
        make_submodule(
            "second",
            None,
            Some(SubmoduleHead::Branch("main".into())),
            0,
            0,
        ),
    ];
    list.update_status(0, status);
    // Collapse the repo's submodules before jumping.
    list.collapsed_submodules
        .insert(PathBuf::from("/repo"), PathBuf::from("/repo"));
    list.rebuild_display_rows();

    list.set_live_panes(vec![
        LivePane {
            handle: "p1".into(),
            cwd: PathBuf::from("/repo/first"),
            label: None,
            status: AgentStatus::from_osc7501("blocked", None, None, None, None, None),
            focused: false,
        },
        LivePane {
            handle: "p2".into(),
            cwd: PathBuf::from("/repo/second"),
            label: None,
            status: AgentStatus::from_osc7501("done", None, None, None, None, None),
            focused: false,
        },
    ]);

    list.state.select(Some(0));
    // First jump expands submodules and lands on /repo/first.
    list.jump_next_attention();
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/repo/first"))
    );
    // Next jump advances to /repo/second.
    list.jump_next_attention();
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/repo/second"))
    );
    // Wrapping back selects /repo (whose live_summary aggregates child panes).
    list.jump_next_attention();
    assert_eq!(list.selected_submodule_path(), None);
}

#[test]
fn jump_next_attention_respects_reverse_submodule_order_and_collapsed_worktree_children() {
    let mut list = make_list(&["/repo"]);
    let mut status = empty_status("main");
    status.checkout_submodules = vec![
        make_submodule(
            "alpha",
            None,
            Some(SubmoduleHead::Branch("main".into())),
            0,
            0,
        ),
        make_submodule(
            "beta",
            None,
            Some(SubmoduleHead::Branch("main".into())),
            0,
            0,
        ),
    ];
    let mut wt = worktree_entry("feat");
    wt.checkout_submodules = vec![make_submodule(
        "wt-sub",
        None,
        Some(SubmoduleHead::Branch("main".into())),
        0,
        0,
    )];
    status.worktree_info.push(wt);
    list.update_status(0, status);
    list.reverse_submodules = true;
    list.collapsed_submodules
        .insert(PathBuf::from("/repo"), PathBuf::from("/repo"));
    list.collapsed_submodules
        .insert(PathBuf::from("/wt/feat"), PathBuf::from("/repo"));
    list.rebuild_display_rows();

    list.set_live_panes(vec![
        LivePane {
            handle: "p1".into(),
            cwd: PathBuf::from("/repo/alpha"),
            label: None,
            status: AgentStatus::from_osc7501("blocked", None, None, None, None, None),
            focused: false,
        },
        LivePane {
            handle: "p2".into(),
            cwd: PathBuf::from("/repo/beta"),
            label: None,
            status: AgentStatus::from_osc7501("blocked", None, None, None, None, None),
            focused: false,
        },
        LivePane {
            handle: "p3".into(),
            cwd: PathBuf::from("/wt/feat/wt-sub"),
            label: None,
            status: AgentStatus::from_osc7501("error", None, None, None, None, None),
            focused: false,
        },
    ]);

    list.state.select(Some(0));
    // Under reverse_submodules = true, beta appears before alpha when expanded.
    list.jump_next_attention();
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/repo/beta"))
    );
    list.jump_next_attention();
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/repo/alpha"))
    );
    // Next jump visits the worktree (which aggregates its child pane), then
    // expands and lands on the worktree's collapsed submodule.
    list.jump_next_attention();
    assert_eq!(list.selected_submodule_path(), None);
    list.jump_next_attention();
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/wt/feat/wt-sub"))
    );
}

#[test]
fn jump_next_attention_visits_expanded_submodule_before_collapsed_worktree_and_reaches_pinned_child()
 {
    let mut list = make_list_with_expand(&["/repo", "/repo/pinned"], false);
    list.repos[1].gitlink = true;
    let mut status = empty_status("main");
    status.checkout_submodules = vec![make_submodule(
        "visible-sub",
        None,
        Some(SubmoduleHead::Branch("main".into())),
        0,
        0,
    )];
    status.worktree_info.push(worktree_entry("collapsed-wt"));
    list.update_status(0, status);
    list.update_status(1, empty_status("main"));

    list.set_live_panes(vec![
        LivePane {
            handle: "p1".into(),
            cwd: PathBuf::from("/repo/visible-sub"),
            label: None,
            status: AgentStatus::from_osc7501("blocked", None, None, None, None, None),
            focused: false,
        },
        LivePane {
            handle: "p2".into(),
            cwd: PathBuf::from("/wt/collapsed-wt"),
            label: None,
            status: AgentStatus::from_osc7501("blocked", None, None, None, None, None),
            focused: false,
        },
        LivePane {
            handle: "p3".into(),
            cwd: PathBuf::from("/repo/pinned"),
            label: None,
            status: AgentStatus::from_osc7501("done", None, None, None, None, None),
            focused: false,
        },
    ]);

    // Submodules are expanded, worktrees are collapsed: jumping from /repo must
    // visit /repo/pinned and /repo/visible-sub BEFORE expanding /wt/collapsed-wt.
    list.state.select(Some(0));
    list.jump_next_attention();
    assert_eq!(
        list.selected_row_id(),
        Some(RowId::Repo("/repo/pinned".into()))
    );
    list.jump_next_attention();
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/repo/visible-sub"))
    );
    list.jump_next_attention();
    assert_eq!(
        list.selected_worktree().map(|(_, wt)| wt.path.as_path()),
        Some(Path::new("/wt/collapsed-wt"))
    );

    // Collapse repo submodules and jump from /repo: collapsed pinned child must
    // still be expanded and selected.
    list.collapsed_submodules
        .insert(PathBuf::from("/repo"), PathBuf::from("/repo"));
    list.rebuild_display_rows();
    list.state.select(Some(0));
    list.jump_next_attention();
    assert_eq!(
        list.selected_row_id(),
        Some(RowId::Repo("/repo/pinned".into()))
    );
}

#[test]
fn jump_next_attention_expands_hidden_pinned_repo_worktree_and_preserves_uninitialized_order() {
    // Case 1: pinned repo's worktrees are already expanded, but its ancestor
    // repo has collapsed submodules hiding both the pinned repo and its worktree.
    let mut list = make_list_with_expand(&["/repo", "/repo/pinned"], true);
    list.repos[1].gitlink = true;
    list.update_status(0, empty_status("main"));
    let mut pinned_status = empty_status("main");
    let mut pinned_wt = worktree_entry("pinned-wt");
    pinned_wt.path = PathBuf::from("/wt/pinned-wt");
    pinned_status.worktree_info.push(pinned_wt);
    list.update_status(1, pinned_status);
    list.collapsed_submodules
        .insert(PathBuf::from("/repo"), PathBuf::from("/repo"));
    list.rebuild_display_rows();
    list.set_live_panes(vec![LivePane {
        handle: "p1".into(),
        cwd: PathBuf::from("/wt/pinned-wt"),
        label: None,
        status: AgentStatus::from_osc7501("blocked", None, None, None, None, None),
        focused: false,
    }]);

    list.state.select(Some(0));
    list.jump_next_attention();
    assert_eq!(
        list.selected_worktree().map(|(_, wt)| wt.path.as_path()),
        Some(Path::new("/wt/pinned-wt"))
    );

    // Case 2: selecting a visible uninitialized submodule before a collapsed
    // worktree must still jump forward to that collapsed worktree rather than
    // treating the worktree as preceding the selection.
    let mut list = make_list_with_expand(&["/repo", "/other"], false);
    let mut status = empty_status("main");
    status.checkout_submodules.push(make_submodule(
        "uninit-sub",
        Some(SubmoduleState::Uninitialized),
        None,
        0,
        0,
    ));
    status.worktree_info.push(worktree_entry("collapsed-wt"));
    list.update_status(0, status);
    list.update_status(1, empty_status("main"));
    list.set_live_panes(vec![
        LivePane {
            handle: "p1".into(),
            cwd: PathBuf::from("/wt/collapsed-wt"),
            label: None,
            status: AgentStatus::from_osc7501("blocked", None, None, None, None, None),
            focused: false,
        },
        LivePane {
            handle: "p2".into(),
            cwd: PathBuf::from("/other"),
            label: None,
            status: AgentStatus::from_osc7501("done", None, None, None, None, None),
            focused: false,
        },
    ]);

    // Display rows: [0: /repo, 1: uninit-sub, 2: /other]. Select row 1.
    list.state.select(Some(1));
    list.jump_next_attention();
    assert_eq!(
        list.selected_worktree().map(|(_, wt)| wt.path.as_path()),
        Some(Path::new("/wt/collapsed-wt"))
    );
}

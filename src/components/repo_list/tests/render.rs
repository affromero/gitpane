use super::indicator_columns;
use super::*;

#[test]
fn worktree_row_keeps_branch_lag_visible_beside_the_upstream_count() {
    use crate::git::status::DefaultBranchLag;
    use ratatui::{Terminal, backend::TestBackend};

    let mut list = make_list(&["/repo"]);
    let mut status = empty_status("main");
    let mut worktree = worktree_entry("feature/a-branch-name-too-long-to-fit");
    worktree.behind = 2;
    worktree.default_branch_lag = Some(DefaultBranchLag {
        branch: "origin/main".into(),
        short_branch: "main".into(),
        behind: 6,
    });
    worktree.base_branch_lag = Some(Box::new(DefaultBranchLag {
        branch: "origin/dev".into(),
        short_branch: "origin/dev".into(),
        behind: 1,
    }));
    status.worktree_info.push(worktree);
    list.repos[0].status = Some(status);
    list.rebuild_display_rows();

    let mut terminal = Terminal::new(TestBackend::new(35, 6)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buffer = terminal.backend().buffer();
    let row = (0..35).map(|x| buffer[(x, 2)].symbol()).collect::<String>();
    assert!(row.contains("↓2 ↓6 main ↓1 origin/dev"), "{row}");
}

#[test]
fn submodule_worktree_is_indented_and_uses_the_worktree_palette() {
    use ratatui::{Terminal, backend::TestBackend, style::Modifier};

    let mut list = make_list(&["/repo", "/repo/dep", "/repo/other-module"]);
    list.repos[1].gitlink = true;
    list.repos[2].gitlink = true;
    let mut root = empty_status("main");
    root.worktree_info.push(worktree_entry("root-branch"));
    list.repos[0].status = Some(root);
    let mut submodule = empty_status("main");
    let mut worktree = worktree_entry("dep-branch");
    worktree.is_dirty = true;
    worktree.ahead = 2;
    worktree.file_count = 1;
    submodule.worktree_info.push(worktree);
    list.repos[1].status = Some(submodule);
    list.rebuild_display_rows();
    list.state.select(Some(2));

    let mut terminal = Terminal::new(TestBackend::new(85, 8)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buffer = terminal.backend().buffer();
    let row = |y| (0..85).map(|x| buffer[(x, y)].symbol()).collect::<String>();
    let column = |y, character| {
        (0..85)
            .find(|&x| buffer[(x, y)].symbol() == character)
            .unwrap()
    };
    assert!(
        row(2).contains("└ dep") && !row(2).contains("[sub]"),
        "{}",
        row(2)
    );
    assert!(
        row(3).contains("dep-branch")
            && row(3).contains("* ")
            && row(3).contains("↑2")
            && row(3).contains("[1]"),
        "{}",
        row(3)
    );
    assert!(row(4).contains("other-module"), "{}", row(4));
    assert!(row(5).contains("root-branch"), "{}", row(5));
    assert_eq!(column(3, "⎇"), column(2, "└") + 2);
    assert!(column(3, "⎇") > column(5, "⎇"));
    let branch = &buffer[(column(3, "d"), 3)];
    assert_eq!(branch.fg, buffer[(column(5, "r"), 5)].fg);
    assert_eq!(branch.fg, list.theme.repo_list.worktree_subtree_branch);
    assert_eq!(buffer[(column(3, "⎇"), 3)].fg, branch.fg);
    assert_eq!(branch.bg, list.theme.repo_list.selection_bg);
    assert!(branch.modifier.contains(Modifier::BOLD));
}

#[test]
fn pr_match_pulses_only_the_matching_worktree_and_preserves_selection() {
    use ratatui::{Terminal, backend::TestBackend, style::Modifier};

    let mut list = make_list(&["/repo"]);
    let mut status = empty_status("main");
    status.worktree_info = vec![worktree_entry("matching"), worktree_entry("other")];
    list.repos[0].status = Some(status);
    let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();

    for pulse in [true, false] {
        list.pr_worktree_highlight = Some((PathBuf::from("/wt/matching"), pulse));
        terminal
            .draw(|frame| list.draw(frame, frame.area()).unwrap())
            .unwrap();
        let buffer = terminal.backend().buffer();
        let marker = buffer
            .content()
            .iter()
            .find(|cell| cell.symbol() == "›")
            .unwrap();
        assert_eq!(
            buffer
                .content()
                .iter()
                .filter(|cell| cell.symbol() == "›")
                .count(),
            1
        );
        assert_eq!(marker.modifier.contains(Modifier::REVERSED), pulse);
        assert_eq!(list.state.selected(), Some(0));
    }

    list.pr_worktree_highlight = None;
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    assert!(
        !terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .any(|cell| cell.symbol() == "›")
    );
}

#[test]
fn indicator_columns_returns_none_when_neither_subtree_present() {
    let mut list = make_list(&["/r"]);
    list.repos[0].status = Some(empty_status("main"));
    let layout = row_layout(&list.repos, &[], 40, &hierarchy::child_counts(&list.repos));
    let cols = indicator_columns(&list.repos[0], 0, &layout);
    assert_eq!(cols.stash, None);
    assert_eq!(cols.worktree, None);
}

/// The status tail starts one gap after the branch column: marker (2) +
/// name "r" (1) + gap + branch "main" (4) + gap = column 9.
#[test]
fn indicator_columns_locates_stash_then_worktree() {
    let mut list = make_list(&["/r"]);
    let mut status = empty_status("main");
    status.stashes.push(stash_entry(0));
    status.worktree_info.push(worktree_entry("wt"));
    list.repos[0].status = Some(status);

    let layout = row_layout(&list.repos, &[], 40, &hierarchy::child_counts(&list.repos));
    let cols = indicator_columns(&list.repos[0], 0, &layout);
    // "▶$1" = 3 columns at the rail start.
    assert_eq!(cols.stash, Some((9, 12)));
    // "▶1" = 2 columns after the separating space.
    assert_eq!(cols.worktree, Some((13, 15)));
}

/// Toggles come first in the status tail; ahead/behind pack after them,
/// so the stash toggle stays at the rail start.
#[test]
fn indicator_columns_accounts_for_ahead_behind() {
    let mut list = make_list(&["/r"]);
    let mut status = empty_status("main");
    status.ahead = 3;
    status.behind = 22;
    status.stashes.push(stash_entry(0));
    list.repos[0].status = Some(status);

    let layout = row_layout(&list.repos, &[], 40, &hierarchy::child_counts(&list.repos));
    let cols = indicator_columns(&list.repos[0], 0, &layout);
    assert_eq!(cols.stash, Some((9, 12)));
}

/// Rows share the same attention rail regardless of name and branch length:
/// the name and branch columns are per-workspace maxima, so the stash toggle
/// sits at the same x on every row.
#[test]
fn rows_share_the_same_status_columns() {
    let mut list = make_list(&["/r", "/long-repo-name"]);
    let mut short = empty_status("main");
    short.stashes.push(stash_entry(0));
    let mut long = empty_status("feature/very-long-branch");
    long.stashes.push(stash_entry(0));
    list.repos[0].status = Some(short);
    list.repos[1].status = Some(long);

    let layout = row_layout(&list.repos, &[], 90, &hierarchy::child_counts(&list.repos));
    let starts: Vec<u16> = list
        .repos
        .iter()
        .map(|r| {
            indicator_columns(r, 0, &layout)
                .stash
                .expect("stash range")
                .0
        })
        .collect();
    assert_eq!(starts[0], starts[1], "attention rails are not aligned");
}

/// A single outlier branch name can't squeeze every repo name off the panel:
/// the branch column is capped to a third of the inner width.
#[test]
fn branch_cell_is_capped_to_a_third_of_the_panel() {
    let mut list = make_list(&["/r"]);
    list.repos[0].status = Some(empty_status(
        "codex/some-extremely-long-generated-branch-name",
    ));
    let layout = row_layout(&list.repos, &[], 30, &hierarchy::child_counts(&list.repos));
    assert_eq!(layout.branch_col, 10);
}

/// One repo with a linked worktree, expanded so the worktree row is
/// visible, with a render area set up for mouse hit-testing.

#[test]
fn display_path_uses_relative_path_under_a_root() {
    let roots = vec![PathBuf::from("/ws")];
    assert_eq!(
        display_path(&PathBuf::from("/ws/hbre/libmm"), &roots),
        "hbre/libmm"
    );
    // Outside every root → basename.
    assert_eq!(
        display_path(&PathBuf::from("/elsewhere/pinned"), &roots),
        "pinned"
    );
}

#[test]
fn display_path_keeps_basename_for_top_level_repo() {
    let roots = vec![PathBuf::from("/ws")];
    assert_eq!(
        display_path(&PathBuf::from("/ws/kernel-6.12"), &roots),
        "kernel-6.12"
    );
}

/// A configured root that is itself a repo (the `~/Code` case) strips to an
/// empty relative path, which would render as a blank, unclickable-looking
/// row. It falls back to the basename instead.
#[test]
fn display_path_names_a_root_that_is_itself_a_repo() {
    let roots = vec![PathBuf::from("/ws")];
    assert_eq!(display_path(&PathBuf::from("/ws"), &roots), "ws");
}

/// Breadcrumbs must survive a symlinked workspace root. Discovery hands the
/// list canonical repo paths while the config keeps the root as the user
/// wrote it, so the two only prefix-match once the root is canonicalized;
/// otherwise every label in the workspace degrades to a bare basename.
#[cfg(unix)]
#[test]
fn breadcrumbs_survive_a_symlinked_root() {
    let tmp = tempfile::TempDir::new().unwrap();
    let real = tmp.path().join("real");
    let repo = real.join("hbre").join("libmm");
    std::fs::create_dir_all(&repo).unwrap();
    let alias = tmp.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();

    let list = RepoList::new(
        vec![repo.canonicalize().unwrap()],
        vec![alias],
        true,
        Arc::new(Theme::default()),
    );
    assert_eq!(list.repos[0].display, "hbre/libmm");
}

#[test]
fn middle_ellipsize_keeps_head_and_tail() {
    assert_eq!(middle_ellipsize("模組/feature/分支", 7), "…/分支");
    assert_eq!(middle_ellipsize("模組/feature/分支", 11), "模組/…/分支");
    assert_eq!(middle_ellipsize("e\u{301}cole", 2), "e\u{301}…");
    assert_eq!(middle_ellipsize("👩‍💻abcd", 3), "👩‍💻…");
    assert_eq!(middle_ellipsize("🇹🇼abcd", 3), "🇹🇼…");
    assert_eq!(middle_ellipsize("hbre/camsys", 30), "hbre/camsys");
    let deep = "kernel-6.12/drivers/media/platform/horizon/camsys";
    assert_eq!(middle_ellipsize(deep, 20), "kernel-6.12/…/camsys");
    // Tight budget: prefer the disambiguating tail, then hard-truncate.
    assert_eq!(middle_ellipsize(deep, 12), "…/camsys");
    assert_eq!(middle_ellipsize(deep, 5), "kern…");
    assert_eq!(middle_ellipsize(deep, 0), "");
}

#[test]
fn middle_ellipsize_handles_windows_paths() {
    // A native Windows path uses backslashes. It must get the same
    // middle-ellipsis treatment as a POSIX path — keeping the repo basename
    // visible — instead of landing in one giant part and hard-truncating
    // the tail off (the regression behind the Windows CI failure).
    let deep = r"C:\Users\RUNNER~\.config\gitpane\config\gone";
    assert_eq!(middle_ellipsize(deep, 30), "C:/…/gone");
    assert_eq!(middle_ellipsize(deep, 6), "…/gone");
    assert_eq!(middle_ellipsize(deep, 5), "C:\\U…");
}

/// Headless render check: the list shows each repo's path relative to the
/// workspace root, so same-basename repos (e.g. three `camsys`) stay
/// distinguishable, and deep paths are middle-ellipsized to the panel width.
#[test]
fn renders_breadcrumb_paths_and_ellipsizes_deep_ones() {
    use ratatui::{Terminal, backend::TestBackend};

    let theme = Arc::new(Theme::default());
    let roots = vec![PathBuf::from("/ws")];
    let mut list = RepoList::new(
        vec![
            PathBuf::from("/ws/hbre/camsys"),
            PathBuf::from("/ws/kernel-6.1/drivers/media/platform/horizon/camsys"),
            PathBuf::from("/ws/kernel-6.12/drivers/media/platform/horizon/camsys"),
            PathBuf::from("/ws/build"),
        ],
        roots,
        true,
        theme,
    );
    // Narrow enough that the deep kernel paths must be ellipsized.
    list.render_area = Rect::new(0, 0, 40, 8);

    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    terminal
        .draw(|f| {
            list.draw(f, f.area()).unwrap();
        })
        .unwrap();

    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();

    // Breadcrumb paths, not bare basenames — the three same-named repos are
    // told apart by their parent path.
    assert!(text.contains("hbre/camsys"), "got: {text}");
    assert!(text.contains("kernel-6.1/…/camsys"), "got: {text}");
    assert!(text.contains("kernel-6.12/…/camsys"), "got: {text}");
    assert!(text.contains("build"), "got: {text}");
}

/// A configured root that doesn't exist on disk surfaces a persistent hint
/// above the list (discovery silently skips it), while repos that do exist
/// still render normally below it.
#[test]
fn renders_persistent_hint_for_missing_root_beside_normal_repos() {
    use ratatui::{Terminal, backend::TestBackend};

    let theme = Arc::new(Theme::default());
    let tmp = tempfile::tempdir().unwrap();
    let existing = tmp.path().to_path_buf();
    let missing = tmp.path().join("gone"); // never created
    let mut list = RepoList::new(
        vec![existing.join("repo-a"), existing.join("repo-b")],
        vec![existing.clone(), missing.clone()],
        true,
        theme,
    );
    list.render_area = Rect::new(0, 0, 40, 8);

    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    terminal
        .draw(|f| {
            list.draw(f, f.area()).unwrap();
        })
        .unwrap();

    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();

    // The tmp path overflows the 40-wide panel, so the hint's path is
    // middle-ellipsized — match the parts, not the full path.
    assert!(text.contains("root does not exist:"), "got: {text}");
    assert!(text.contains("gone"), "got: {text}");
    assert!(text.contains("repo-a"), "got: {text}");
    assert!(text.contains("repo-b"), "got: {text}");
}

#[test]
fn missing_root_hint_reserves_space_for_the_label() {
    use ratatui::{Terminal, backend::TestBackend};

    let theme = Arc::new(Theme::default());
    let tmp = tempfile::tempdir().unwrap();
    let existing = tmp.path().to_path_buf();
    // Long enough that ellipsizing lands in the hard-truncation branch:
    // the 3-cell " ! " label must be reserved from the budget, or the
    // paragraph clips the trailing ellipsis marker off the line.
    let missing = tmp
        .path()
        .join("this-repository-basename-is-very-long-indeed");
    let mut list = RepoList::new(
        vec![existing.join("repo-a")],
        vec![existing.clone(), missing.clone()],
        true,
        theme,
    );
    list.render_area = Rect::new(0, 0, 40, 8);

    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    terminal
        .draw(|f| {
            list.draw(f, f.area()).unwrap();
        })
        .unwrap();

    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(
        text.contains('…'),
        "ellipsis must survive the label budget: {text}"
    );
}

/// When every configured root exists, no hint is rendered — the hint is
/// reserved for the silent-skip case, not a permanent fixture of the panel.
#[test]
fn renders_no_hint_when_all_roots_exist() {
    use ratatui::{Terminal, backend::TestBackend};

    let theme = Arc::new(Theme::default());
    let tmp = tempfile::tempdir().unwrap();
    let mut list = RepoList::new(
        vec![tmp.path().join("repo-a")],
        vec![tmp.path().to_path_buf()],
        true,
        theme,
    );
    list.render_area = Rect::new(0, 0, 40, 8);

    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    terminal
        .draw(|f| {
            list.draw(f, f.area()).unwrap();
        })
        .unwrap();

    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();

    assert!(text.contains("repo-a"), "got: {text}");
    assert!(!text.contains("root does not exist"), "got: {text}");
}

/// Every row shows its branch — a hidden branch reads as missing data — but
/// the default branch renders in the dimmed color while deviations keep the
/// branch color.
#[test]
fn default_branch_shown_dimmed_deviating_branch_colored() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut list = make_list(&["/a", "/b"]);
    list.repos[0].status = Some(empty_status("main"));
    list.repos[1].status = Some(empty_status("devel"));

    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    terminal
        .draw(|f| {
            list.draw(f, f.area()).unwrap();
        })
        .unwrap();
    let buf = terminal.backend().buffer();
    let row_fg_at = |row_y: usize, needle: &str| {
        let row: String = buf.content[row_y * 40..(row_y + 1) * 40]
            .iter()
            .map(|c| c.symbol())
            .collect();
        let at = row
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} not drawn in row {row_y}: {row}"));
        // These rows are pure ASCII, so the byte offset is the column.
        buf.content[row_y * 40 + at].style().fg
    };

    let t = &Theme::default().repo_list;
    assert_eq!(row_fg_at(1, "main"), Some(t.branch_default));
    assert_eq!(row_fg_at(2, "devel"), Some(t.branch));
}

/// Draw and hit-test must agree: the stash chevron is drawn at exactly the
/// column `indicator_columns` reports clickable. Both sides walk the same
/// `attention_cells` from the same rail — this pins them together (they
/// drifted by one column in 0.10.0).
#[test]
fn stash_toggle_glyph_sits_where_the_hit_test_says() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut list = make_list(&["/界面", "/app"]);
    let mut status = empty_status("分支");
    status.stashes.push(stash_entry(0));
    list.repos[0].status = Some(status);
    let mut other = empty_status("main");
    other.stashes.push(stash_entry(0));
    list.repos[1].status = Some(other);

    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    terminal
        .draw(|f| {
            list.draw(f, f.area()).unwrap();
        })
        .unwrap();

    let buf = terminal.backend().buffer();
    let drawn = |row| {
        (0..40)
            .find(|&x| buf[(x, row)].symbol() == "▶")
            .expect("chevron drawn")
    };
    assert_eq!(drawn(1), drawn(2));

    // Same anchors the mouse handler uses: content starts one column in from
    // the border, inner width excludes both borders.
    let layout = row_layout(&list.repos, &[], 38, &hierarchy::child_counts(&list.repos));
    let cols = indicator_columns(&list.repos[0], 1, &layout);
    assert_eq!(drawn(1), cols.stash.expect("stash range").0);
}

/// The attention cell packs each row's own indicators against the shared
/// rail — a row whose first indicator differs still starts at the same x,
/// with no columns reserved for indicators it doesn't have.
#[test]
fn attention_cell_packs_per_row_without_reserved_columns() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut list = make_list(&["/a", "/b"]);
    let mut a = empty_status("main");
    a.stashes.push(stash_entry(0)); // "▶$1 ↑4"
    a.ahead = 4;
    let mut b = empty_status("main");
    b.behind = 1; // just "↓1"
    list.repos[0].status = Some(a);
    list.repos[1].status = Some(b);

    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    terminal
        .draw(|f| {
            list.draw(f, f.area()).unwrap();
        })
        .unwrap();
    let buf = terminal.backend().buffer();
    let glyph_x = |row_y: usize, glyph: char| -> usize {
        let row: String = buf.content[row_y * 40..(row_y + 1) * 40]
            .iter()
            .map(|c| c.symbol())
            .collect();
        row.chars()
            .position(|c| c == glyph)
            .unwrap_or_else(|| panic!("{glyph} not drawn in row {row_y}"))
    };

    let rail = 1 + row_layout(&list.repos, &[], 38, &hierarchy::child_counts(&list.repos))
        .attention_x() as usize;
    assert_eq!(glyph_x(1, '\u{25b6}'), rail, "row a starts at the rail");
    assert_eq!(glyph_x(2, '\u{2193}'), rail, "row b starts at the rail too");
}

/// On a wide panel the attention rail hugs the widest name (one gap after
/// "long-repo-name") instead of drifting to the far edge; on a narrow panel
/// the name column gives way and the rail lands flush against the border.
/// Both rows share the rail either way.
#[test]
fn status_block_hugs_widest_name_and_clamps_to_the_edge() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut list = make_list(&["/r", "/long-repo-name"]);
    let mut short = empty_status("main");
    short.stashes.push(stash_entry(0));
    let mut long = empty_status("main");
    long.stashes.push(stash_entry(0));
    list.repos[0].status = Some(short);
    list.repos[1].status = Some(long);

    let stash_cell = |list: &mut RepoList, width: u16, at: usize| -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, 8)).unwrap();
        terminal
            .draw(|f| {
                list.draw(f, f.area()).unwrap();
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        [1usize, 2]
            .iter()
            .map(|row_y| {
                let chars: Vec<char> = buf.content
                    [row_y * width as usize..(row_y + 1) * width as usize]
                    .iter()
                    .flat_map(|c| c.symbol().chars())
                    .collect();
                chars[at..at + 3].iter().collect()
            })
            .collect()
    };

    // Wide: marker (2) + widest name (14) + gap + branch "main" (4) + gap =
    // column 22; +1 for the panel border → 23. Far short of the right edge.
    for cell in stash_cell(&mut list, 40, 23) {
        assert_eq!(cell, "\u{25b6}$1");
    }
    // Narrow: the name column caps at 7 (inner 18 minus marker, gap, branch
    // column, and the 3-wide tail), putting the rail at 15; +1 border → 16,
    // flush against the right border at column 19.
    for cell in stash_cell(&mut list, 20, 16) {
        assert_eq!(cell, "\u{25b6}$1");
    }
}

/// A panel dragged down to a sliver must degrade (clip) rather than panic on
/// the zone arithmetic.
#[test]
fn narrow_panel_renders_without_panic() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut list = make_list(&["/long-repo-name"]);
    let mut status = empty_status("feature/very-long-branch");
    status.ahead = 3;
    status.stashes.push(stash_entry(0));
    status.worktree_info.push(worktree_entry("wt"));
    list.repos[0].status = Some(status);

    for width in 3..=6u16 {
        let mut terminal = Terminal::new(TestBackend::new(width, 4)).unwrap();
        terminal
            .draw(|f| {
                list.draw(f, f.area()).unwrap();
            })
            .unwrap();
        let inner = width.saturating_sub(2);
        let layout = row_layout(
            &list.repos,
            &[],
            inner,
            &hierarchy::child_counts(&list.repos),
        );
        let _ = indicator_columns(&list.repos[0], 1, &layout);
    }
}

/// Focus mode dims by repo, not by row: the selected repo's worktree and
/// stash subrows stay bright with it, and only the other repos dim.
/// Selecting a subrow itself keeps the whole repo bright too.
#[test]
fn focus_mode_keeps_selected_repos_subrows_bright() {
    use ratatui::style::Modifier;
    use ratatui::{Terminal, backend::TestBackend};

    let mut list = make_list(&["/a", "/b"]);
    let mut status = empty_status("main");
    status.worktree_info.push(worktree_entry("feature"));
    status.stashes.push(stash_entry(0));
    list.expanded_stashes.insert(RepoId(PathBuf::from("/a")));
    list.update_status(0, status);
    list.repos[1].status = Some(empty_status("devel"));
    list.select_repo_row(0);

    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    let mut row_dimmed = |list: &mut RepoList, row_y: usize| {
        terminal
            .draw(|f| {
                list.draw(f, f.area()).unwrap();
            })
            .unwrap();
        terminal.backend().buffer().content[row_y * 40 + 2]
            .style()
            .add_modifier
            .contains(Modifier::DIM)
    };

    // Display rows: 1 = /a, 2 = /a's worktree, 3 = /a's stash, 4 = /b.
    assert!(!row_dimmed(&mut list, 1), "selected repo stays bright");
    assert!(!row_dimmed(&mut list, 2), "its worktree stays bright");
    assert!(!row_dimmed(&mut list, 3), "its stash stays bright");
    assert!(row_dimmed(&mut list, 4), "the other repo dims");

    // Moving onto a subrow keeps the whole repo bright.
    for subrow in [1, 2] {
        list.state.select(Some(subrow));
        assert!(!row_dimmed(&mut list, 1), "parent repo stays bright");
        assert!(!row_dimmed(&mut list, 2), "worktree stays bright");
        assert!(!row_dimmed(&mut list, 3), "stash stays bright");
        assert!(row_dimmed(&mut list, 4), "the other repo still dims");
    }
}

/// A pinned submodule row (gitlink checkout) drops its breadcrumb for
/// connector + basename, structurally — no status needed, so a clean
/// submodule stays nested — and the shared name column budgets for the
/// connector so the branch rail stays aligned.
#[test]
fn pinned_submodule_labels_as_nested_basename() {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().join("parent");
    let sub = parent.join("modules").join("module");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join(".git"), "gitdir: ../../.git/modules/module\n").unwrap();
    let list = make_list(&[&parent.display().to_string(), &sub.display().to_string()]);

    let (nested, label) = row_label(&list.repos, &list.repos[1]);
    assert!(
        nested,
        "gitlink under a listed parent must nest without status"
    );
    assert_eq!(label, "module");
    let (parent_nested, parent_label) = row_label(&list.repos, &list.repos[0]);
    assert!(!parent_nested);
    assert_eq!(parent_label, "parent");

    // The name column budgets connector + basename for the nested
    // row: "\u{2514} " + "module" (8) outweighs "parent" (6).
    let layout = row_layout(&list.repos, &[], 60, &hierarchy::child_counts(&list.repos));
    assert_eq!(layout.name_col, 8);
}

/// A plain repo that merely lives inside another listed repo (real `.git`
/// directory, not a gitlink) keeps its breadcrumb: nesting is reserved for
/// checkouts the parent owns.
#[test]
fn plain_nested_repo_keeps_its_breadcrumb() {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().join("parent");
    let plain = parent.join("tools").join("side");
    std::fs::create_dir_all(plain.join(".git")).unwrap();
    let list = make_list(&[&parent.display().to_string(), &plain.display().to_string()]);

    let (nested, _) = row_label(&list.repos, &list.repos[1]);
    assert!(!nested);
}

/// The rendered row shows the dim connector glyph before the submodule name.
#[test]
fn nested_submodule_row_draws_the_connector() {
    use ratatui::{Terminal, backend::TestBackend};

    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().join("parent");
    let sub = parent.join("dep");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join(".git"), "gitdir: ../.git/modules/dep\n").unwrap();
    let mut list = make_list(&[&parent.display().to_string(), &sub.display().to_string()]);
    list.render_area = Rect::new(0, 0, 40, 6);

    let mut terminal = Terminal::new(TestBackend::new(40, 6)).unwrap();
    terminal
        .draw(|f| {
            list.draw(f, f.area()).unwrap();
        })
        .unwrap();

    let text: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol().to_string())
        .collect();
    assert!(
        text.contains("\u{2514} dep"),
        "no nested connector in: {text}"
    );
    assert!(
        !text.contains("parent/dep") && !text.contains("parent\\dep"),
        "nested row still shows its breadcrumb: {text}"
    );
    let buffer = terminal.backend().buffer();
    let row: String = (0..40).map(|x| buffer[(x, 2)].symbol()).collect();
    let position = row.chars().position(|ch| ch == 'd').unwrap() as u16;
    assert_eq!(
        buffer[(position, 2)].fg,
        list.theme.file_list.submodule_path
    );
    assert_ne!(buffer[(position, 2)].fg, list.theme.repo_list.repo_name);
    list.state.select(Some(1));
    terminal.draw(|f| list.draw(f, f.area()).unwrap()).unwrap();
    assert_eq!(
        terminal.backend().buffer()[(position, 2)].fg,
        list.theme.file_list.submodule_path
    );
}

#[test]
fn renders_submodules_beneath_their_own_checkout() {
    use ratatui::{Terminal, backend::TestBackend};

    let sub = |name: &str, state| SubmoduleInfo {
        name: name.into(),
        path: name.into(),
        state,
        head: None,
        head_oid: None,
        workdir_oid: None,
        ahead: 0,
        behind: 0,
        warn: SubmoduleWarn::default(),
    };
    let mut list = make_list(&["/repo"]);
    let theme = Arc::make_mut(&mut list.theme);
    theme.file_list.submodule_path = ratatui::style::Color::Magenta;
    theme.repo_list.repo_name = ratatui::style::Color::White;
    let mut status = empty_status("main");
    status.checkout_submodules.push(sub("main-child", None));
    let mut worktree = worktree_entry("feature");
    worktree
        .checkout_submodules
        .push(sub("worktree-child", Some(SubmoduleState::Dirty)));
    status.worktree_info.push(worktree);
    list.update_status(0, status);
    let mut terminal = Terminal::new(TestBackend::new(80, 8)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buffer = terminal.backend().buffer();
    let line = |y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>();
    assert!(line(2).contains("main-child") && !line(2).contains("[sub]"));
    assert!(line(3).contains("feature"));
    assert!(line(4).contains("* worktree-child") && !line(4).contains("[sub]"));
    let main = line(2).chars().position(|ch| ch == '└').unwrap();
    let linked = line(3).chars().position(|ch| ch == '⎇').unwrap();
    let linked_child = line(4).chars().position(|ch| ch == '└').unwrap();
    assert_eq!(main, linked);
    assert_eq!(linked_child, linked + 2);
    for (y, name) in [(2, "main-child"), (4, "worktree-child")] {
        let x = line(y).split_once(name).unwrap().0.chars().count() as u16;
        assert_eq!(buffer[(x, y)].fg, ratatui::style::Color::Magenta);
    }
    list.state.select(Some(3));
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buffer = terminal.backend().buffer();
    let row: String = (0..80).map(|x| buffer[(x, 4)].symbol()).collect();
    let x = row.split_once("worktree-child").unwrap().0.chars().count() as u16;
    assert_eq!(buffer[(x, 4)].fg, ratatui::style::Color::Magenta);
}

#[test]
fn agent_status_renders_distinct_glyphs_and_theme_colors_on_repos_and_worktrees() {
    use crate::session::backends::{AgentStatus, LivePane};
    use ratatui::{Terminal, backend::TestBackend};

    let mut list = make_list(&[
        "/r-blocked",
        "/r-working",
        "/r-done",
        "/r-error",
        "/r-plain",
    ]);
    let mut status = empty_status("main");
    let mut wt = worktree_entry("feat");
    wt.path = PathBuf::from("/wt-blocked");
    status.worktree_info.push(wt);
    list.update_status(4, status);

    list.set_live_panes(vec![
        LivePane {
            handle: "p1".into(),
            cwd: PathBuf::from("/r-blocked"),
            label: None,
            status: AgentStatus::from_osc7501("working", None, Some("codex"), None, None, None),
            focused: false,
        },
        LivePane {
            handle: "p2".into(),
            cwd: PathBuf::from("/r-blocked"),
            label: None,
            status: AgentStatus::from_osc7501(
                "blocked",
                Some("permission"),
                Some("claude-code"),
                None,
                Some("Allow?"),
                None,
            ),
            focused: false,
        },
        LivePane {
            handle: "p3".into(),
            cwd: PathBuf::from("/r-working"),
            label: None,
            status: AgentStatus::from_osc7501("working", None, None, None, None, None),
            focused: false,
        },
        LivePane {
            handle: "p4".into(),
            cwd: PathBuf::from("/r-done"),
            label: None,
            status: AgentStatus::from_osc7501("done", None, None, None, None, None),
            focused: false,
        },
        LivePane {
            handle: "p5".into(),
            cwd: PathBuf::from("/r-error"),
            label: None,
            status: AgentStatus::from_osc7501("error", None, None, None, None, None),
            focused: false,
        },
        LivePane::simple("p6", PathBuf::from("/r-plain")),
        LivePane {
            handle: "p7".into(),
            cwd: PathBuf::from("/wt-blocked"),
            label: None,
            status: AgentStatus::from_osc7501("blocked", None, None, None, None, None),
            focused: false,
        },
    ]);

    let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
    terminal
        .draw(|frame| list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buffer = terminal.backend().buffer();
    let t = &list.theme.repo_list;
    let find_cell = |y: u16, glyph: &str| {
        (0..80)
            .find(|&x| buffer[(x, y)].symbol() == glyph)
            .map(|x| buffer[(x, y)].fg)
    };
    assert_eq!(find_cell(1, "\u{25b2}"), Some(t.agent_blocked));
    assert_eq!(find_cell(2, "\u{25d0}"), Some(t.agent_working));
    assert_eq!(find_cell(3, "\u{2713}"), Some(t.agent_done));
    assert_eq!(find_cell(4, "\u{2715}"), Some(t.agent_error));
    assert_eq!(find_cell(5, "\u{25c9}"), Some(t.live));
    assert_eq!(find_cell(6, "\u{25b2}"), Some(t.agent_blocked));
}

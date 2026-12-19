use super::*;

#[test]
fn wheel_moves_viewport_and_keyboard_reveals_selection() {
    use crossterm::event::{KeyCode, KeyModifiers, MouseEvent, MouseEventKind};
    use ratatui::{Terminal, backend::TestBackend};

    let mut list = make_list(&["/first", "/second", "/third", "/fourth", "/fifth"]);
    let mut terminal = Terminal::new(TestBackend::new(40, 4)).unwrap();
    let mut draw = |list: &mut RepoList| {
        terminal.draw(|f| list.draw(f, f.area()).unwrap()).unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    assert!(draw(&mut list).contains("first"));
    for _ in 0..10 {
        let action = list
            .handle_mouse_event(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 2,
                row: 1,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
        assert!(matches!(action, Some(Action::Render)));
        draw(&mut list);
    }
    let scrolled = draw(&mut list);
    assert!(scrolled.contains("fifth"));
    assert!(!scrolled.contains("first"));
    assert_eq!(list.selected_repo().unwrap().path, PathBuf::from("/first"));
    list.handle_key_event(KeyCode::Down.into()).unwrap();
    assert!(draw(&mut list).contains("second"));
    assert_eq!(list.selected_repo().unwrap().path, PathBuf::from("/second"));
}

#[test]
fn pinned_submodules_follow_their_own_repo_or_worktree() {
    let mut list = make_list(&["/repo", "/repo/module", "/linked/module", "/other"]);
    list.repos[1].gitlink = true;
    list.repos[2].gitlink = true;
    let mut status = empty_status("main");
    let mut worktree = worktree_entry("feature");
    worktree.path = PathBuf::from("/linked");
    status.worktree_info.push(worktree);
    list.update_status(0, status);
    assert!(matches!(
        list.display_rows.as_slice(),
        [
            DisplayRow::Repo(0),
            DisplayRow::Repo(1),
            DisplayRow::Worktree(0, 0),
            DisplayRow::Repo(2),
            DisplayRow::Repo(3)
        ]
    ));
    assert!(row_label(&list.repos, &list.repos[2]).0);
    list.state.select(Some(0));
    list.toggle_expand();
    assert!(matches!(
        list.display_rows.as_slice(),
        [
            DisplayRow::Repo(0),
            DisplayRow::Repo(1),
            DisplayRow::Repo(3)
        ]
    ));
}

#[test]
fn crossing_worktree_paths_do_not_hide_repositories() {
    let mut list = make_list(&["/y/a", "/x/b"]);
    list.repos[0].gitlink = true;
    list.repos[1].gitlink = true;
    for (index, path) in [(0, "/x"), (1, "/y")] {
        let mut status = empty_status("main");
        let mut worktree = worktree_entry("feature");
        worktree.path = path.into();
        status.worktree_info.push(worktree);
        list.update_status(index, status);
    }
    for index in 0..2 {
        assert_eq!(
            list.display_rows
                .iter()
                .filter(|row| matches!(row, DisplayRow::Repo(i) if *i == index))
                .count(),
            1
        );
    }
}

#[test]
fn changed_submodules_appear_under_the_checkout_that_owns_them() {
    let mut list = make_list(&["/repo"]);
    let sub = |name: &str| SubmoduleInfo {
        name: name.into(),
        path: name.into(),
        state: Some(SubmoduleState::Dirty),
        head: None,
        head_oid: None,
        workdir_oid: None,
        ahead: 0,
        behind: 0,
        warn: SubmoduleWarn::default(),
    };
    let mut status = empty_status("main");
    status.checkout_submodules.push(sub("main-child"));
    let mut worktree = worktree_entry("feature");
    worktree.checkout_submodules.push(sub("worktree-child"));
    status.worktree_info.push(worktree);
    list.update_status(0, status.clone());
    assert!(matches!(
        list.display_rows.as_slice(),
        [
            DisplayRow::Repo(0),
            DisplayRow::Submodule(0, None, 0),
            DisplayRow::Worktree(0, 0),
            DisplayRow::Submodule(0, Some(0), 0)
        ]
    ));
    list.state.select(Some(3));
    assert!(
        matches!(list.emit_selection_action(), Some(Action::SelectWorktree { worktree_path, .. })
        if worktree_path == std::path::Path::new("/wt/feature/worktree-child"))
    );
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/wt/feature/worktree-child"))
    );
    assert!(list.selected_worktree().is_none());
    assert!(list.selected_menu().is_none());
    status.worktree_info[0]
        .checkout_submodules
        .insert(0, sub("new-child"));
    list.update_status(0, status);
    assert!(
        matches!(list.emit_selection_action(), Some(Action::SelectWorktree { worktree_path, .. })
        if worktree_path == std::path::Path::new("/wt/feature/worktree-child")),
        "selection follows the submodule path after refresh"
    );
    let mut status = list.repos[0].status.clone().unwrap();
    status.worktree_info[0].checkout_submodules[1].state = None;
    list.update_status(0, status.clone());
    assert_eq!(
        list.selected_submodule_path(),
        Some(PathBuf::from("/wt/feature/worktree-child")),
        "a clean submodule remains visible and selected"
    );
    status.worktree_info[0].checkout_submodules.clear();
    list.update_status(0, status);
    assert!(
        list.selected_worktree().is_some(),
        "a removed child falls back to its worktree"
    );
}

#[test]
fn uninitialized_submodule_cannot_open_a_graph() {
    let mut list = make_list(&["/repo"]);
    let mut status = empty_status("main");
    status.checkout_submodules.push(SubmoduleInfo {
        name: "child".into(),
        path: "child".into(),
        state: Some(SubmoduleState::Uninitialized),
        head: None,
        head_oid: None,
        workdir_oid: None,
        ahead: 0,
        behind: 0,
        warn: SubmoduleWarn::default(),
    });
    list.update_status(0, status);
    list.state.select(Some(1));
    assert!(list.selected_submodule_uninitialized());
    assert!(
        matches!(list.emit_selection_action(), Some(Action::Error(message)) if message.contains("not initialized"))
    );
}

#[test]
fn selected_sync_target_id_resolves_repo_worktree_and_stash() {
    let mut list = make_list(&["/a", "/b"]);

    // Repo row: target is the repo's own path.
    list.state.select(Some(0));
    assert_eq!(
        list.selected_sync_target_id(),
        Some(RepoId(PathBuf::from("/a")))
    );

    // Worktree row: target is the worktree's path, mirroring the right-click menu.
    let mut status = empty_status("main");
    status.worktree_info = vec![worktree_entry("one")];
    list.update_status(1, status);
    list.state.select(Some(2)); // display rows: [/a, /b, /b's worktree]
    assert_eq!(
        list.selected_sync_target_id(),
        Some(RepoId(PathBuf::from("/wt/one")))
    );

    // Stash row: no sync target.
    let mut stash_status = empty_status("main");
    stash_status.stashes = vec![stash_entry(0)];
    list.expanded_stashes.insert(RepoId(PathBuf::from("/a")));
    list.update_status(0, stash_status);
    let stash_row = list
        .display_rows
        .iter()
        .position(|r| matches!(r, DisplayRow::Stash(_, _)))
        .expect("stash row present");
    list.state.select(Some(stash_row));
    assert_eq!(list.selected_sync_target_id(), None);
}

#[test]
fn selected_menu_targets_the_selected_row_at_its_right_edge() {
    let mut list = make_list(&["/a", "/b"]);
    list.render_area = Rect::new(2, 4, 40, 20);

    // Repo row: not a worktree, anchored at the row's right edge.
    list.state.select(Some(0));
    assert_eq!(
        list.selected_menu(),
        Some((RepoId(PathBuf::from("/a")), false, 41, 5))
    );

    // Worktree row: targets the worktree's own path and flags is_worktree.
    let mut status = empty_status("main");
    status.worktree_info = vec![worktree_entry("one")];
    list.update_status(1, status);
    list.state.select(Some(2)); // display rows: [/a, /b, /b's worktree]
    assert_eq!(
        list.selected_menu(),
        Some((RepoId(PathBuf::from("/wt/one")), true, 41, 7))
    );

    // Stash row: no context menu, mirroring right-click.
    let mut stash_status = empty_status("main");
    stash_status.stashes = vec![stash_entry(0)];
    list.expanded_stashes.insert(RepoId(PathBuf::from("/a")));
    list.update_status(0, stash_status);
    let stash_row = list
        .display_rows
        .iter()
        .position(|r| matches!(r, DisplayRow::Stash(_, _)))
        .expect("stash row present");
    list.state.select(Some(stash_row));
    assert_eq!(list.selected_menu(), None);
}

#[test]
fn sync_paths_noop_when_set_unchanged() {
    let mut list = make_list(&["/a", "/b"]);
    let diff = list.sync_paths(vec![PathBuf::from("/a"), PathBuf::from("/b")]);
    assert!(diff.is_empty());
    assert_eq!(list.repos.len(), 2);
}

/// Same set in a different order must not reorder the list: the caller only
/// re-sorts on a non-empty diff, so adopting discovery order here would
/// silently override the user's sort (pinned repos jumped to the top on
/// every watcher-driven rescan).
#[test]
fn sync_paths_ignores_discovery_order() {
    let mut list = make_list(&["/a", "/b"]);
    let diff = list.sync_paths(vec![PathBuf::from("/b"), PathBuf::from("/a")]);
    assert!(diff.is_empty());
    assert_eq!(list.repos[0].path, PathBuf::from("/a"));
    assert_eq!(list.repos[1].path, PathBuf::from("/b"));
}

#[test]
fn sync_paths_reports_added_paths() {
    let mut list = make_list(&["/a"]);
    let diff = list.sync_paths(vec![PathBuf::from("/a"), PathBuf::from("/b")]);
    assert!(!diff.is_empty());
    assert_eq!(diff.added, vec![PathBuf::from("/b")]);
    assert!(diff.removed.is_empty());
    assert_eq!(list.repos.len(), 2);
}

#[test]
fn sync_paths_reports_removed_paths_and_prunes_expansion() {
    let mut list = make_list(&["/a", "/b"]);
    list.worktrees_toggled.insert(RepoId(PathBuf::from("/b")));
    list.expanded_stashes.insert(RepoId(PathBuf::from("/b")));

    let diff = list.sync_paths(vec![PathBuf::from("/a")]);
    assert_eq!(diff.removed, vec![PathBuf::from("/b")]);
    assert!(diff.added.is_empty());
    assert_eq!(list.repos.len(), 1);
    assert!(
        !list
            .worktrees_toggled
            .contains(&RepoId(PathBuf::from("/b")))
    );
    assert!(!list.expanded_stashes.contains(&RepoId(PathBuf::from("/b"))));
}

#[test]
fn sync_paths_preserves_existing_entry_status() {
    let mut list = make_list(&["/a"]);
    list.repos[0].git_op = true;
    let diff = list.sync_paths(vec![PathBuf::from("/a"), PathBuf::from("/b")]);
    assert_eq!(diff.added, vec![PathBuf::from("/b")]);
    // Original entry kept its in-progress flag.
    let a = list
        .repos
        .iter()
        .find(|r| r.path == std::path::Path::new("/a"))
        .unwrap();
    assert!(a.git_op);
    // Newly-added entry starts clean.
    let b = list
        .repos
        .iter()
        .find(|r| r.path == std::path::Path::new("/b"))
        .unwrap();
    assert!(!b.git_op);
    assert!(b.status.is_none());
}

/// A discovery change rebuilds the backing repo vector in scanner order.
/// The selected repo must stay selected even when that rebuild moves it.
#[test]
fn sync_paths_keeps_selection_when_repo_set_changes() {
    let mut list = make_list(&["/a", "/b"]);
    list.select_repo_row(1);

    list.sync_paths(vec![
        PathBuf::from("/new"),
        PathBuf::from("/a"),
        PathBuf::from("/b"),
    ]);

    assert_eq!(list.selected_repo().unwrap().path, PathBuf::from("/b"));
}

fn list_with_expanded_worktree() -> RepoList {
    let mut list = make_list(&["/r"]);
    let mut status = empty_status("main");
    status.worktree_info.push(worktree_entry("feature"));
    list.repos[0].status = Some(status);
    list.rebuild_display_rows();
    list.render_area = Rect::new(0, 0, 40, 10);
    list
}

fn right_click(row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: 5,
        row,
        modifiers: crossterm::event::KeyModifiers::empty(),
    }
}

#[test]
fn resolve_target_maps_worktree_path_to_its_branch_and_parent() {
    let list = list_with_expanded_worktree();
    let target = list
        .resolve_target(&RepoId(PathBuf::from("/wt/feature")))
        .expect("worktree path resolves to a target");
    assert_eq!(target.exec_path, PathBuf::from("/wt/feature"));
    assert_eq!(target.branch, "feature");
    assert_eq!(target.parent_index, 0);
    // Submodule menu items stay hidden for worktree targets.
    assert!(!target.has_submodules);
}

#[test]
fn resolve_target_maps_repo_path_to_itself() {
    let list = list_with_expanded_worktree();
    let target = list
        .resolve_target(&RepoId(PathBuf::from("/r")))
        .expect("repo path resolves to a target");
    assert_eq!(target.exec_path, PathBuf::from("/r"));
    assert_eq!(target.branch, "main");
    assert_eq!(target.parent_index, 0);
}

#[test]
fn resolve_target_returns_none_for_unknown_path() {
    let list = list_with_expanded_worktree();
    assert!(
        list.resolve_target(&RepoId(PathBuf::from("/nope")))
            .is_none()
    );
}

#[test]
fn right_click_on_worktree_row_opens_menu_targeting_the_worktree() {
    let mut list = list_with_expanded_worktree();
    // content_y = render_area.y + 1 = 1; display rows: 0 = repo, 1 = worktree,
    // so the worktree row is at mouse.row 2.
    let action = list
        .handle_mouse_event(right_click(2))
        .expect("handler ok")
        .expect("worktree right-click yields an action");
    match action {
        Action::ShowContextMenu { id, .. } => {
            assert_eq!(id, RepoId(PathBuf::from("/wt/feature")));
        }
        other => panic!("expected ShowContextMenu, got {other:?}"),
    }
}

#[test]
fn right_click_on_repo_row_opens_menu_targeting_the_repo() {
    let mut list = list_with_expanded_worktree();
    let action = list
        .handle_mouse_event(right_click(1))
        .expect("handler ok")
        .expect("repo right-click yields an action");
    match action {
        Action::ShowContextMenu { id, .. } => {
            assert_eq!(id, RepoId(PathBuf::from("/r")));
        }
        other => panic!("expected ShowContextMenu, got {other:?}"),
    }
}

#[test]
fn right_click_on_stash_row_opens_no_menu() {
    let mut list = make_list(&["/r"]);
    let mut status = empty_status("main");
    status.stashes.push(stash_entry(0));
    list.repos[0].status = Some(status);
    list.expanded_stashes.insert(RepoId(PathBuf::from("/r")));
    list.rebuild_display_rows();
    list.render_area = Rect::new(0, 0, 40, 10);
    // display rows: 0 = repo, 1 = stash → stash row is mouse.row 2.
    let action = list.handle_mouse_event(right_click(2)).expect("handler ok");
    assert!(action.is_none(), "stash rows have no context menu");
}

#[test]
fn selected_worktree_reports_worktree_when_worktree_row_is_selected() {
    let mut list = list_with_expanded_worktree();
    // display rows: 0 = repo, 1 = worktree.
    list.state.select(Some(1));
    let (repo_id, wt) = list.selected_worktree().expect("worktree selected");
    assert_eq!(repo_id, RepoId(PathBuf::from("/r")));
    assert_eq!(wt.path, PathBuf::from("/wt/feature"));
    assert_eq!(wt.branch, "feature");

    // A repo row selection is not a worktree.
    list.state.select(Some(0));
    assert!(list.selected_worktree().is_none());
}

/// Regression: a status update that adds worktree subrows to an expanded repo
/// above the selection used to shift every display index below it, silently
/// moving the selection onto a different row.
#[test]
fn update_status_keeps_selection_when_subrows_appear_above() {
    let mut list = make_list(&["/a", "/b"]);
    list.select_repo_row(1);
    assert_eq!(list.selected_repo().unwrap().path, PathBuf::from("/b"));

    // `/a`'s status arrives with two worktrees: two subrows appear above `/b`.
    let mut status = empty_status("main");
    status.worktree_info = vec![worktree_entry("one"), worktree_entry("two")];
    list.update_status(0, status);

    assert_eq!(list.selected_repo().unwrap().path, PathBuf::from("/b"));
}

/// Regression: sorting reset the selection to the first row. `resync_rows`
/// re-anchors the captured selection by repo path after any reorder.
#[test]
fn resync_rows_follows_the_selected_repo_across_a_reorder() {
    let mut list = make_list(&["/a", "/b", "/c"]);
    list.select_repo_row(2);

    let keep = list.selected_row_id();
    list.repos.reverse();
    list.resync_rows(keep);

    assert_eq!(list.selected_repo().unwrap().path, PathBuf::from("/c"));
    assert_eq!(list.selected_index(), Some(0), "/c moved to the top");
}

/// A selected worktree subrow survives a reorder; if the worktree later
/// disappears, the selection falls back to its parent repo row.
#[test]
fn resync_rows_restores_worktree_subrow_then_falls_back_to_parent() {
    let mut list = make_list(&["/a", "/b"]);
    let mut status = empty_status("main");
    status.worktree_info = vec![worktree_entry("one")];
    list.update_status(1, status);

    // Select /b's worktree row (display rows: [/a, /b, /b's worktree]).
    list.state.select(Some(2));
    assert!(list.selected_worktree().is_some());

    let keep = list.selected_row_id();
    list.repos.swap(0, 1);
    list.resync_rows(keep);
    let (parent, wt) = list.selected_worktree().expect("worktree row survives");
    assert_eq!(parent.0, PathBuf::from("/b"));
    assert_eq!(wt.name, "one");

    // The worktree vanishes on the next status: parent repo row takes over.
    list.update_status(0, empty_status("main"));
    assert!(list.selected_worktree().is_none());
    assert_eq!(list.selected_repo().unwrap().path, PathBuf::from("/b"));
}

/// Press `w` on the currently selected row.
fn press_w(list: &mut RepoList) {
    use crossterm::event::{KeyCode, KeyEvent};
    list.handle_key_event(KeyEvent::from(KeyCode::Char('w')))
        .unwrap();
}

fn worktree_rows(list: &RepoList) -> usize {
    list.display_rows
        .iter()
        .filter(|row| matches!(row, DisplayRow::Worktree(..)))
        .count()
}

/// Issue 49: worktrees are visible as soon as the status lands, without
/// anyone pressing `w` first.
#[test]
fn worktrees_show_by_default_once_status_arrives() {
    let mut list = make_list(&["/a"]);
    assert_eq!(worktree_rows(&list), 0, "no status yet, so no subrows");

    let mut status = empty_status("main");
    status.worktree_info = vec![worktree_entry("one"), worktree_entry("two")];
    list.update_status(0, status);

    assert_eq!(worktree_rows(&list), 2);
}

/// `ui.expand_worktrees = false` keeps the old collapsed startup, and `w`
/// still toggles from there.
#[test]
fn expand_worktrees_disabled_starts_collapsed_and_still_toggles() {
    let mut list = make_list_with_expand(&["/a"], false);
    let mut status = empty_status("main");
    status.worktree_info = vec![worktree_entry("one")];
    list.update_status(0, status);
    assert_eq!(worktree_rows(&list), 0);

    list.select_repo_row(0);
    press_w(&mut list);
    assert_eq!(worktree_rows(&list), 1);

    press_w(&mut list);
    assert_eq!(worktree_rows(&list), 0);
}

/// Collapsing with `w` sticks; creating a worktree in that repo brings the
/// subrows back.
#[test]
fn expand_repo_reverses_a_session_collapse() {
    let mut list = make_list(&["/a"]);
    let mut status = empty_status("main");
    status.worktree_info = vec![worktree_entry("one")];
    list.update_status(0, status);

    list.select_repo_row(0);
    press_w(&mut list);
    assert_eq!(worktree_rows(&list), 0);

    // A status refresh must not undo the collapse.
    let mut status = empty_status("main");
    status.worktree_info = vec![worktree_entry("one")];
    list.update_status(0, status);
    assert_eq!(worktree_rows(&list), 0);

    list.expand_repo(&PathBuf::from("/a"));
    assert_eq!(worktree_rows(&list), 1);
}

#[test]
fn stash_row_emits_select_stash_with_the_immutable_oid() {
    let mut list = make_list(&["/a"]);
    let mut status = empty_status("main");
    status.stashes = vec![stash_entry(2)];
    list.expanded_stashes.insert(RepoId(PathBuf::from("/a")));
    list.update_status(0, status);
    let stash_row = list
        .display_rows
        .iter()
        .position(|r| matches!(r, DisplayRow::Stash(_, _)))
        .expect("stash row present");
    list.state.select(Some(stash_row));

    assert!(matches!(
        list.emit_selection_action(),
        Some(Action::SelectStash { repo_id, oid, label, summary })
            if repo_id == RepoId(PathBuf::from("/a"))
                && oid == format!("{:040x}", 2)
                && label == "stash@{2}"
                && summary == "WIP 2"
    ));
}

#[test]
fn stash_selection_survives_renumbering_and_falls_back_on_deletion() {
    let mut list = make_list(&["/a"]);
    list.expanded_stashes.insert(RepoId(PathBuf::from("/a")));

    let mut status = empty_status("main");
    status.stashes = vec![stash_entry(0), stash_entry(1)];
    list.update_status(0, status);

    let stash_row = list
        .display_rows
        .iter()
        .position(|row| matches!(row, DisplayRow::Stash(0, si) if *si == 1))
        .expect("second stash row present");
    list.state.select(Some(stash_row));
    let oid = format!("{:040x}", 1);

    // An external push renumbers the list: the same OID moves to index 0.
    let mut renumbered = empty_status("main");
    renumbered.stashes = vec![stash_entry(1), stash_entry(0)];
    list.update_status(0, renumbered);

    let selected = list.state.selected().expect("selection restored");
    match &list.display_rows[selected] {
        DisplayRow::Stash(ri, si) => assert_eq!(
            list.repos[*ri].status.as_ref().unwrap().stashes[*si].oid,
            oid,
            "selection must follow the OID, not the old index"
        ),
        other => panic!("expected stash row, got {other:?}"),
    }

    // Dropping that stash falls back to its parent repo row.
    let mut deleted = empty_status("main");
    deleted.stashes = vec![stash_entry(0)];
    list.update_status(0, deleted);
    let selected = list.state.selected().expect("parent row selected");
    assert!(matches!(list.display_rows[selected], DisplayRow::Repo(0)));
}

#[test]
fn jump_next_attention_cycles_attention_rows_expands_collapsed_worktree_and_wraps() {
    use crate::session::backends::{AgentStatus, LivePane};

    let mut list = RepoList::new(
        vec![
            PathBuf::from("/a"),
            PathBuf::from("/b"),
            PathBuf::from("/c"),
        ],
        vec![],
        false, // worktrees start collapsed
        Arc::new(Theme::default()),
    );
    let mut b_status = empty_status("main");
    let mut wt = worktree_entry("topic");
    wt.path = PathBuf::from("/b-topic");
    b_status.worktree_info.push(wt);
    list.update_status(1, b_status);

    // No attention states -> returns None.
    list.set_live_panes(vec![LivePane {
        handle: "p1".into(),
        cwd: PathBuf::from("/a"),
        label: None,
        status: AgentStatus::from_osc7501("working", None, None, None, None, None),
        focused: false,
    }]);
    assert!(list.jump_next_attention().is_none());

    // Blocked on collapsed worktree /b-topic, Done on /c.
    list.set_live_panes(vec![
        LivePane::simple("p0", PathBuf::from("/a")),
        LivePane {
            handle: "p1".into(),
            cwd: PathBuf::from("/b-topic"),
            label: None,
            status: AgentStatus::from_osc7501(
                "blocked",
                None,
                Some("claude-code"),
                None,
                None,
                None,
            ),
            focused: false,
        },
        LivePane {
            handle: "p2".into(),
            cwd: PathBuf::from("/c"),
            label: None,
            status: AgentStatus::from_osc7501("done", None, Some("codex"), None, None, None),
            focused: false,
        },
    ]);
    // Starting on /a -> expands /b and selects worktree /b-topic.
    assert!(matches!(
        list.jump_next_attention(),
        Some(Action::SelectWorktree { worktree_path, .. }) if worktree_path == Path::new("/b-topic")
    ));
    // Next -> selects /c.
    assert!(matches!(
        list.jump_next_attention(),
        Some(Action::SelectRepo(id)) if id == RepoId(PathBuf::from("/c"))
    ));
    // Next -> wraps around to /b-topic.
    assert!(matches!(
        list.jump_next_attention(),
        Some(Action::SelectWorktree { worktree_path, .. }) if worktree_path == Path::new("/b-topic")
    ));
}

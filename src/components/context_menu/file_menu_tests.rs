use super::*;

fn item_labels(menu: &ContextMenu) -> Vec<String> {
    menu.rows
        .iter()
        .filter_map(|r| match r {
            MenuRow::Item(i) => Some(i.label.clone()),
            MenuRow::Separator => None,
        })
        .collect()
}

fn show(staged: bool, unstaged: bool, is_untracked: bool, is_submodule: bool) -> ContextMenu {
    show_pinned(staged, unstaged, is_untracked, is_submodule, false)
}

fn show_pinned(
    staged: bool,
    unstaged: bool,
    is_untracked: bool,
    is_submodule: bool,
    pinned: bool,
) -> ContextMenu {
    let repo = PathBuf::from("/repo");
    let mut menu = ContextMenu::new(Arc::new(Theme::default()));
    menu.show_file(
        RepoId(repo.clone()),
        0,
        0,
        FileMenuContext {
            path: PathBuf::from("a.txt"),
            directory: repo.clone(),
            staged,
            unstaged,
            is_untracked,
            is_submodule,
            conflicted: false,
            submodule_repo: pinned.then(|| RepoId(repo.join("a.txt"))),
            has_leaf: false,
            has_rexstage: false,
        },
    );
    menu
}

#[test]
fn untracked_offers_stage_and_delete_but_not_unstage() {
    let labels = item_labels(&show(false, true, true, false));
    assert!(labels.contains(&"Stage".to_string()));
    assert!(labels.contains(&"Delete file".to_string()));
    assert!(!labels.iter().any(|l| l == "Unstage"));
    assert!(!labels.iter().any(|l| l == "Discard changes"));
    assert!(labels.contains(&"Open".to_string()));
    assert!(labels.contains(&"Open folder".to_string()));
}

#[test]
fn staged_only_offers_unstage_not_stage() {
    let labels = item_labels(&show(true, false, false, false));
    assert!(labels.contains(&"Unstage".to_string()));
    assert!(!labels.iter().any(|l| l == "Stage"));
    assert!(labels.contains(&"Discard changes".to_string()));
}

#[test]
fn staged_and_unstaged_offers_both_plus_discard() {
    let labels = item_labels(&show(true, true, false, false));
    assert!(labels.contains(&"Stage".to_string()));
    assert!(labels.contains(&"Unstage".to_string()));
    assert!(labels.contains(&"Discard changes".to_string()));
    assert!(labels.contains(&"Commit…".to_string()));
}

#[test]
fn submodule_row_offers_inspect_and_graph_no_mutations() {
    let labels = item_labels(&show(false, true, false, true));
    // A submodule is its own repo: inspect + browse its graph, never
    // stage/unstage/discard the pointer.
    assert_eq!(
        labels,
        vec![
            "Open".to_string(),
            "Open folder".to_string(),
            "Copy path".to_string(),
            "Open in graph".to_string(),
            "Add to repositories".to_string(),
        ]
    );
}

#[test]
fn pinned_submodule_row_offers_remove_instead_of_add() {
    let labels = item_labels(&show_pinned(false, true, false, true, true));
    assert!(labels.contains(&"Remove from repositories".to_string()));
    assert!(!labels.iter().any(|l| l == "Add to repositories"));
}

#[test]
fn menu_fits_a_wide_label_near_the_right_edge() {
    let mut menu = show(false, true, false, false);
    menu.position = (75, 0);
    menu.rows = vec![MenuRow::Item(MenuItem {
        label: format!("{}X", "選項".repeat(9)),
        action: MenuAction::Open,
    })];
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 5)).unwrap();
    terminal
        .draw(|frame| menu.draw(frame, frame.area()).unwrap())
        .unwrap();
    assert!(
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .any(|cell| cell.symbol() == "X")
    );
}

#[test]
fn single_live_session_uses_readable_label_and_dispatches_exact_handle() {
    use crate::session::backends::{AgentStatus, LivePane};
    use crate::session::env::Multiplexer;

    let mut menu = ContextMenu::new(Arc::new(Theme::default()));
    menu.show(
        RepoId(PathBuf::from("/repo")),
        0,
        0,
        MenuContext {
            ahead: 0,
            behind: 0,
            has_submodules: false,
            is_worktree: false,
            live_sessions: vec![LivePane {
                handle: "t17".into(),
                cwd: PathBuf::from("/repo"),
                label: Some("main / agent".into()),
                status: AgentStatus::from_osc7501(
                    "blocked",
                    Some("permission"),
                    Some("claude-code"),
                    None,
                    Some("Allow bash?"),
                    None,
                ),
                focused: false,
            }],
            goto_command: String::new(),
            mux: Multiplexer::HerdrApp,
            has_leaf: false,
            show_created: false,
            show_size: false,
        },
    );
    let idx = menu
        .rows
        .iter()
        .position(|row| {
            matches!(
                row,
                MenuRow::Item(item) if item.label.contains("claude-code [blocked: permission]")
            )
        })
        .expect("readable single-session label present");
    menu.state.select(Some(idx));
    assert!(matches!(
        menu.activate_selected(),
        Some(Action::GotoSession(handle)) if handle == "t17"
    ));
}

#[test]
fn repo_menu_offers_new_worktree_and_open_after_flag() {
    use crate::session::env::Multiplexer;

    let mut menu = ContextMenu::new(Arc::new(Theme::default()));
    menu.show(
        RepoId(PathBuf::from("/repo")),
        0,
        0,
        MenuContext {
            ahead: 0,
            behind: 0,
            has_submodules: false,
            is_worktree: false,
            live_sessions: Vec::new(),
            goto_command: String::new(),
            mux: Multiplexer::None,
            has_leaf: false,
            show_created: false,
            show_size: false,
        },
    );
    let idx = menu
        .rows
        .iter()
        .position(|row| matches!(row, MenuRow::Item(item) if item.label == "New worktree & open…"))
        .expect("new worktree & open item present");
    menu.state.select(Some(idx));
    assert!(matches!(
        menu.activate_selected(),
        Some(Action::OpenNewWorktree {
            repo_id,
            open_after: true,
        }) if repo_id == RepoId(PathBuf::from("/repo"))
    ));
}

#[test]
fn worktree_detail_items_show_switch_state_and_stay_bound_to_the_row() {
    use crate::session::env::Multiplexer;

    let path = PathBuf::from("/repo-wt");
    let mut menu = ContextMenu::new(Arc::new(Theme::default()));
    let context = |is_worktree, show_created| MenuContext {
        ahead: 0,
        behind: 0,
        has_submodules: false,
        is_worktree,
        live_sessions: Vec::new(),
        goto_command: String::new(),
        mux: Multiplexer::None,
        has_leaf: false,
        show_created,
        show_size: false,
    };
    let activate = |menu: &mut ContextMenu, is_worktree, label: &str| {
        menu.show(RepoId(path.clone()), 0, 0, context(is_worktree, true));
        let idx = menu
            .rows
            .iter()
            .position(|row| matches!(row, MenuRow::Item(item) if item.label == label))?;
        menu.state.select(Some(idx));
        menu.activate_selected()
    };

    assert!(matches!(
        activate(&mut menu, true, "[x] Show created date"),
        Some(Action::ToggleWorktreeCreated)
    ));
    assert!(matches!(
        activate(&mut menu, true, "[ ] Show disk size"),
        Some(Action::ToggleWorktreeSize)
    ));
    assert!(matches!(
        activate(&mut menu, true, "Worktree details…"),
        Some(Action::ShowWorktreeDetails(Some(target))) if target == path
    ));
    assert!(matches!(
        activate(&mut menu, true, "Measure disk usage"),
        Some(Action::MeasureWorktrees(target)) if target == path
    ));
    assert!(activate(&mut menu, false, "Worktree details…").is_none());
    assert!(activate(&mut menu, false, "Measure disk usage").is_none());
}

#[test]
fn leaf_and_rexstage_menu_items_gate_on_availability_and_file_kind() {
    use crate::session::env::Multiplexer;

    let repo = PathBuf::from("/repo");
    let mut repo_menu = ContextMenu::new(Arc::new(Theme::default()));
    repo_menu.show(
        RepoId(repo.clone()),
        0,
        0,
        MenuContext {
            ahead: 0,
            behind: 0,
            has_submodules: false,
            is_worktree: false,
            live_sessions: Vec::new(),
            goto_command: String::new(),
            mux: Multiplexer::Rex,
            has_leaf: true,
            show_created: false,
            show_size: false,
        },
    );
    let r_idx = repo_menu
        .rows
        .iter()
        .position(|row| matches!(row, MenuRow::Item(item) if item.label == "Review in Leaf"))
        .expect("Review in Leaf item present");
    repo_menu.state.select(Some(r_idx));
    assert!(matches!(
        repo_menu.activate_selected(),
        Some(Action::ReviewInLeaf(id)) if id == RepoId(repo.clone())
    ));

    let mut img_menu = ContextMenu::new(Arc::new(Theme::default()));
    img_menu.show_file(
        RepoId(repo.clone()),
        0,
        0,
        FileMenuContext {
            path: PathBuf::from("plots/loss.png"),
            directory: repo.clone(),
            staged: false,
            unstaged: true,
            is_untracked: false,
            is_submodule: false,
            conflicted: false,
            submodule_repo: None,
            has_leaf: true,
            has_rexstage: true,
        },
    );
    let labels = item_labels(&img_menu);
    assert!(labels.contains(&"Preview in Leaf".to_string()));
    assert!(labels.contains(&"Diff image (RexStage)".to_string()));
    let d_idx = img_menu
        .rows
        .iter()
        .position(|row| matches!(row, MenuRow::Item(item) if item.label == "Diff image (RexStage)"))
        .expect("Diff image item present");
    img_menu.state.select(Some(d_idx));
    assert!(matches!(
        img_menu.activate_selected(),
        Some(Action::DiffImageInRexStage(id, p))
            if id == RepoId(repo.clone()) && p == std::path::Path::new("plots/loss.png")
    ));

    // Untracked image offers Preview in Leaf, not Diff image (no HEAD version).
    let mut untracked_img = ContextMenu::new(Arc::new(Theme::default()));
    untracked_img.show_file(
        RepoId(repo.clone()),
        0,
        0,
        FileMenuContext {
            path: PathBuf::from("plots/new.png"),
            directory: repo.clone(),
            staged: false,
            unstaged: true,
            is_untracked: true,
            is_submodule: false,
            conflicted: false,
            submodule_repo: None,
            has_leaf: true,
            has_rexstage: true,
        },
    );
    let u_labels = item_labels(&untracked_img);
    assert!(u_labels.contains(&"Preview in Leaf".to_string()));
    assert!(!u_labels.contains(&"Diff image (RexStage)".to_string()));
}

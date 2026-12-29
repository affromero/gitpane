use color_eyre::Result;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState},
};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

use crate::action::Action;
use crate::components::Component;
use crate::i18n::t;
use crate::repo_id::RepoId;
use crate::theme::Theme;

const MENU_WIDTH: u16 = 26;

#[derive(Clone, Debug)]
enum MenuAction {
    Open,
    Review,
    ReviewInLeaf,
    /// Attach a single live session directly.
    GotoSession(String),
    /// Several live sessions: open the picker to choose.
    GotoSessionPicker,
    NewWorktree,
    NewWorktreeAndOpen,
    RemoveWorktree,
    OpenGraph,
    Refresh,
    CopyPath,
    Push,
    Pull,
    PullRebase,
    PullSubmodules,
    SubmoduleUpdate,
    SubmoduleSync,
    SubmoduleUpdateLatest,
    // File-row actions (menu opened via `show_file`).
    OpenFile,
    PreviewInLeaf,
    DiffImageInRexStage,
    OpenMergeTool,
    RevealFile,
    CopyFilePath,
    /// Submodule row only: retarget the graph/changes panels onto the submodule.
    OpenSubmoduleGraph,
    /// Submodule row only: pin the submodule as its own entry in the repo list.
    AddSubmoduleAsRepo,
    /// Submodule row only, when already pinned: unpin it (with confirmation).
    RemoveSubmoduleRepo,
    StageFile,
    UnstageFile,
    /// Discard a changed file; `bool` is `is_untracked` (delete vs restore).
    DiscardFile(bool),
    /// Open the commit box for the checkout the file belongs to.
    Commit,
}

struct MenuItem {
    label: String,
    action: MenuAction,
}

/// A rendered menu row: a selectable item or a non-selectable group divider.
enum MenuRow {
    Item(MenuItem),
    Separator,
}

/// Row context that decides which items the menu offers.
#[derive(Clone)]
pub(crate) struct MenuContext {
    pub ahead: usize,
    pub behind: usize,
    pub has_submodules: bool,
    pub is_worktree: bool,
    /// Sessions/tabs live in this row's path; surfaced as session menu items.
    pub live_sessions: Vec<crate::session::backends::LivePane>,
    /// The resolved `[goto] command`, used to label the session item with where
    /// it opens (new tab / new window).
    pub goto_command: String,
    /// Which multiplexer this runs under, so live-session items say "tmux" or
    /// "herdr tab" and the attach suffix matches the backend.
    pub mux: crate::session::env::Multiplexer,
    /// Whether `leaf` is installed on `PATH` (offers `Review in Leaf`).
    pub has_leaf: bool,
}

/// File-row context that decides which file actions the menu offers.
pub(crate) struct FileMenuContext {
    pub path: PathBuf,
    pub directory: PathBuf,
    /// Index side dirty: offer Unstage.
    pub staged: bool,
    /// Worktree side dirty (or conflicted): offer Stage.
    pub unstaged: bool,
    /// Untracked file: Discard means delete, not restore.
    pub is_untracked: bool,
    /// Submodule row: no stage/unstage/discard (only Open / Open folder).
    pub is_submodule: bool,
    pub conflicted: bool,
    /// Submodule row that is already pinned in the repo list: its entry's id,
    /// resolved by the caller so Remove targets the exact listed path.
    pub submodule_repo: Option<RepoId>,
    /// Whether `leaf` is installed on `PATH` (offers `Preview in Leaf`).
    pub has_leaf: bool,
    /// Whether `rexstage` is installed on `PATH` (offers `Diff image (RexStage)`).
    pub has_rexstage: bool,
}

pub(crate) struct ContextMenu {
    pub visible: bool,
    pub repo_id: Option<RepoId>,
    /// Set in file mode (`show_file`); the right-clicked file's repo-relative
    /// path. `None` in repo mode (`show`).
    pub file_path: Option<PathBuf>,
    /// Set in file mode when the row is a pinned submodule; see
    /// [`FileMenuContext::submodule_repo`].
    submodule_repo: Option<RepoId>,
    file_directory: Option<PathBuf>,
    pub position: (u16, u16), // (col, row)
    rows: Vec<MenuRow>,
    state: ListState,
    last_rendered_area: Rect,
    action_tx: Option<UnboundedSender<Action>>,
    theme: Arc<Theme>,
}

impl ContextMenu {
    pub fn new(theme: Arc<Theme>) -> Self {
        Self {
            visible: false,
            repo_id: None,
            file_path: None,
            submodule_repo: None,
            file_directory: None,
            position: (0, 0),
            rows: Vec::new(),
            state: ListState::default(),
            last_rendered_area: Rect::default(),
            action_tx: None,
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Arc<Theme>) {
        self.theme = theme;
    }

    pub fn show(&mut self, repo_id: RepoId, col: u16, row: u16, ctx: MenuContext) {
        let MenuContext {
            ahead,
            behind,
            has_submodules,
            is_worktree,
            live_sessions,
            goto_command,
            mux,
            has_leaf,
        } = ctx;
        self.visible = true;
        self.repo_id = Some(repo_id);
        self.file_path = None;
        self.submodule_repo = None;
        self.file_directory = None;
        self.position = (col, row);

        let item = |label: String, action: MenuAction| MenuItem { label, action };

        // Items are grouped by topic; groups are joined with separators so the
        // menu reads as sections instead of one long list.

        // Launch / inspect.
        let mut launch = vec![
            item(t!("menu.open").into(), MenuAction::Open),
            item(t!("menu.review_changes").into(), MenuAction::Review),
        ];
        if has_leaf {
            launch.push(item(
                t!("menu.review_in_leaf").into(),
                MenuAction::ReviewInLeaf,
            ));
        }
        // The session item label says what is live and where it opens.
        let (live_kind, live_plural) = mux.session_nouns();
        let where_suffix = mux.focus_suffix(&goto_command);
        match live_sessions.len() {
            0 => {}
            1 => {
                let pane = live_sessions.into_iter().next().unwrap();
                let item_label = if pane.label.is_none() && pane.status.is_none() {
                    t!(
                        "menu.open_active_session",
                        handle = pane.handle,
                        kind = live_kind,
                        suffix = where_suffix
                    )
                } else {
                    t!(
                        "menu.open_session",
                        label = pane.format_picker_label(),
                        suffix = where_suffix
                    )
                };
                launch.push(item(item_label, MenuAction::GotoSession(pane.handle)));
            }
            _ => launch.push(item(
                t!(
                    "menu.open_active_sessions",
                    kind = live_plural,
                    suffix = where_suffix
                ),
                MenuAction::GotoSessionPicker,
            )),
        }
        launch.push(item(
            t!("menu.open_git_graph").into(),
            MenuAction::OpenGraph,
        ));

        // Repo housekeeping.
        let housekeeping = vec![
            item(t!("menu.refresh").into(), MenuAction::Refresh),
            item(t!("menu.copy_path").into(), MenuAction::CopyPath),
        ];

        // Sync (push/pull, plus submodules when present).
        let push_label = if ahead > 0 {
            t!("menu.push_ahead", count = ahead)
        } else {
            t!("menu.push").into()
        };
        let pull_label = if behind > 0 {
            t!("menu.pull_behind", count = behind)
        } else {
            t!("menu.pull").into()
        };
        let mut sync = vec![
            item(push_label, MenuAction::Push),
            item(pull_label, MenuAction::Pull),
            item(t!("menu.pull_rebase").into(), MenuAction::PullRebase),
        ];
        if has_submodules {
            sync.push(item(
                t!("menu.pull_recurse_subs").into(),
                MenuAction::PullSubmodules,
            ));
            sync.push(item(
                t!("menu.sub_update_init").into(),
                MenuAction::SubmoduleUpdate,
            ));
            sync.push(item(t!("menu.sub_sync").into(), MenuAction::SubmoduleSync));
            sync.push(item(
                t!("menu.sub_pull_latest").into(),
                MenuAction::SubmoduleUpdateLatest,
            ));
        }

        // Worktree management.
        let worktree = if is_worktree {
            vec![item(
                t!("menu.remove_worktree").into(),
                MenuAction::RemoveWorktree,
            )]
        } else {
            vec![
                item(t!("menu.new_worktree").into(), MenuAction::NewWorktree),
                item(
                    t!("menu.new_worktree_open").into(),
                    MenuAction::NewWorktreeAndOpen,
                ),
            ]
        };

        self.rows.clear();
        for group in [launch, housekeeping, sync, worktree] {
            if group.is_empty() {
                continue;
            }
            if !self.rows.is_empty() {
                self.rows.push(MenuRow::Separator);
            }
            self.rows.extend(group.into_iter().map(MenuRow::Item));
        }

        self.state.select(self.first_item_index());
    }

    /// Open the menu for a changed-file row. Mutation items are gated by what the
    /// row supports (see [`FileMenuContext`]); Open / Open folder are always
    /// available. The menu is path-bound, so an async row re-sort can't retarget.
    pub fn show_file(&mut self, repo_id: RepoId, col: u16, row: u16, ctx: FileMenuContext) {
        let FileMenuContext {
            path,
            directory,
            staged,
            unstaged,
            is_untracked,
            is_submodule,
            conflicted,
            submodule_repo,
            has_leaf,
            has_rexstage,
        } = ctx;
        self.visible = true;
        self.repo_id = Some(repo_id);
        self.file_path = Some(path);
        self.file_directory = Some(directory);
        self.submodule_repo = submodule_repo;
        self.position = (col, row);

        let item = |label: String, action: MenuAction| MenuItem { label, action };

        // Mutations, gated. Submodule rows get none: staging a submodule pointer
        // from the file menu would surprise more than help.
        let mut mutate = Vec::new();
        if !is_submodule {
            if unstaged {
                mutate.push(item(t!("menu.stage").into(), MenuAction::StageFile));
            }
            if staged {
                mutate.push(item(t!("menu.unstage").into(), MenuAction::UnstageFile));
            }
            if staged || unstaged {
                let label = if is_untracked {
                    t!("menu.delete_file")
                } else {
                    t!("menu.discard_changes")
                };
                mutate.push(item(label.into(), MenuAction::DiscardFile(is_untracked)));
            }
        }

        // Always available: inspect the file or its enclosing folder.
        let mut inspect = vec![item(t!("menu.open").into(), MenuAction::OpenFile)];
        if !is_submodule {
            if has_leaf {
                inspect.push(item(
                    t!("menu.preview_in_leaf").into(),
                    MenuAction::PreviewInLeaf,
                ));
            }
            if has_rexstage
                && !is_untracked
                && crate::app::launch::preview::is_image_path(
                    self.file_path
                        .as_deref()
                        .unwrap_or_else(|| std::path::Path::new("")),
                )
            {
                inspect.push(item(
                    t!("menu.diff_image").into(),
                    MenuAction::DiffImageInRexStage,
                ));
            }
        }
        inspect.push(item(t!("menu.open_folder").into(), MenuAction::RevealFile));
        inspect.push(item(t!("menu.copy_path").into(), MenuAction::CopyFilePath));
        if conflicted && !is_submodule {
            inspect.insert(
                0,
                item(t!("menu.open_merge_tool").into(), MenuAction::OpenMergeTool),
            );
        }
        // A submodule is its own repo: offer to browse its graph in the
        // panels, and to pin it to (or unpin it from) the repo list.
        let mut graph = Vec::new();
        let mut manage = Vec::new();
        if is_submodule {
            graph.push(item(
                t!("menu.open_in_graph").into(),
                MenuAction::OpenSubmoduleGraph,
            ));
            if self.submodule_repo.is_some() {
                manage.push(item(
                    t!("menu.remove_repo").into(),
                    MenuAction::RemoveSubmoduleRepo,
                ));
            } else {
                manage.push(item(
                    t!("menu.add_repo").into(),
                    MenuAction::AddSubmoduleAsRepo,
                ));
            }
        }

        let mut commit = Vec::new();
        if !is_submodule {
            commit.push(item(t!("menu.commit").into(), MenuAction::Commit));
        }

        self.rows.clear();
        for group in [mutate, commit, inspect, graph, manage] {
            if group.is_empty() {
                continue;
            }
            if !self.rows.is_empty() {
                self.rows.push(MenuRow::Separator);
            }
            self.rows.extend(group.into_iter().map(MenuRow::Item));
        }

        self.state.select(self.first_item_index());
    }

    pub fn hide(&mut self) {
        self.visible = false;
    }

    fn first_item_index(&self) -> Option<usize> {
        self.rows.iter().position(|r| matches!(r, MenuRow::Item(_)))
    }

    /// Width that fits the longest item label (min `MENU_WIDTH`), so labels like
    /// "Open fairtrail active tmux (new window)" aren't truncated.
    fn menu_width(&self) -> u16 {
        let longest = self
            .rows
            .iter()
            .filter_map(|r| match r {
                MenuRow::Item(i) => Some(crate::text_width::cells(&i.label)),
                MenuRow::Separator => None,
            })
            .max()
            .unwrap_or(0);
        longest.saturating_add(4).max(MENU_WIDTH) // +2 border, +2 list padding
    }

    fn menu_rect(&self, terminal_area: Rect) -> Rect {
        let width = self.menu_width().min(terminal_area.width);
        let height = (self.rows.len() as u16) + 2; // +2 for border

        let x = self
            .position
            .0
            .min(terminal_area.width.saturating_sub(width));
        let y = self
            .position
            .1
            .min(terminal_area.height.saturating_sub(height));

        Rect::new(x, y, width, height)
    }

    fn select_next(&mut self) {
        let cur = self.state.selected().unwrap_or(0);
        if let Some(next) =
            ((cur + 1)..self.rows.len()).find(|&i| matches!(self.rows[i], MenuRow::Item(_)))
        {
            self.state.select(Some(next));
        }
    }

    fn select_prev(&mut self) {
        let cur = self.state.selected().unwrap_or(0);
        if let Some(prev) = (0..cur)
            .rev()
            .find(|&i| matches!(self.rows[i], MenuRow::Item(_)))
        {
            self.state.select(Some(prev));
        }
    }

    fn activate_selected(&mut self) -> Option<Action> {
        let idx = self.state.selected()?;
        let MenuRow::Item(item) = self.rows.get(idx)? else {
            return None;
        };
        let id = self.repo_id.clone()?;
        // Every menu action is path-bound (carries the right-clicked row's id) so
        // an async row re-sort while the menu is open can't retarget a different
        // repo/worktree than was clicked.
        let action = match item.action {
            MenuAction::Open => Action::OpenAt(id),
            MenuAction::Review => Action::ReviewAt(id),
            MenuAction::ReviewInLeaf => Action::ReviewInLeaf(id),
            MenuAction::GotoSession(ref s) => Action::GotoSession(s.clone()),
            MenuAction::GotoSessionPicker => Action::GotoSessionPicker(id),
            MenuAction::NewWorktree => Action::OpenNewWorktree {
                repo_id: id,
                open_after: false,
            },
            MenuAction::NewWorktreeAndOpen => Action::OpenNewWorktree {
                repo_id: id,
                open_after: true,
            },
            MenuAction::RemoveWorktree => Action::RemoveWorktreeAt(id),
            MenuAction::OpenGraph => Action::ShowGitGraph,
            MenuAction::Refresh => Action::RefreshRepo(id),
            MenuAction::CopyPath => Action::CopyPath(id),
            MenuAction::Push => Action::GitPush(id),
            MenuAction::Pull => Action::GitPull(id),
            MenuAction::PullRebase => Action::GitPullRebase(id),
            MenuAction::PullSubmodules => Action::GitPullSubmodules(id),
            MenuAction::SubmoduleUpdate => Action::GitSubmoduleUpdate(id),
            MenuAction::SubmoduleSync => Action::GitSubmoduleSync(id),
            MenuAction::SubmoduleUpdateLatest => Action::GitSubmoduleUpdateLatest(id),
            // File actions carry the right-clicked path; `?` makes them no-ops if
            // the menu is somehow in repo mode (no file_path).
            MenuAction::OpenFile => Action::OpenFile(id, self.file_path.clone()?),
            MenuAction::PreviewInLeaf => Action::PreviewInLeaf(id, self.file_path.clone()?),
            MenuAction::DiffImageInRexStage => {
                Action::DiffImageInRexStage(id, self.file_path.clone()?)
            }
            MenuAction::OpenMergeTool => Action::OpenMergeTool(id, self.file_path.clone()?),
            MenuAction::RevealFile => Action::RevealFile(id, self.file_path.clone()?),
            MenuAction::CopyFilePath => Action::CopyFilePath(id, self.file_path.clone()?),
            MenuAction::OpenSubmoduleGraph => Action::SelectSubmodule {
                repo_id: id,
                sub_path: self.file_path.clone()?,
            },
            MenuAction::AddSubmoduleAsRepo => {
                Action::AddRepo(self.file_directory.as_ref()?.join(self.file_path.clone()?))
            }
            MenuAction::RemoveSubmoduleRepo => {
                Action::ConfirmRemoveRepo(self.submodule_repo.clone()?)
            }
            MenuAction::StageFile => Action::StageFile(id, self.file_path.clone()?),
            MenuAction::UnstageFile => Action::UnstageFile(id, self.file_path.clone()?),
            MenuAction::DiscardFile(is_untracked) => {
                Action::DiscardFile(id, self.file_path.clone()?, is_untracked)
            }
            MenuAction::Commit => Action::OpenCommitBox,
        };
        self.hide();
        Some(action)
    }

    fn click_item_index(&self, col: u16, row: u16) -> Option<usize> {
        let rect = self.menu_rect(self.last_rendered_area);
        let content_x = rect.x + 1;
        let content_y = rect.y + 1;
        let content_right = rect.x + rect.width.saturating_sub(1);
        let content_bottom = content_y + self.rows.len() as u16;

        if col >= content_x && col < content_right && row >= content_y && row < content_bottom {
            Some((row - content_y) as usize)
        } else {
            None
        }
    }
}

impl Component for ContextMenu {
    fn register_action_handler(&mut self, tx: UnboundedSender<Action>) -> Result<()> {
        self.action_tx = Some(tx);
        Ok(())
    }

    fn handle_key_event(&mut self, key: KeyEvent) -> Result<Option<Action>> {
        if !self.visible {
            return Ok(None);
        }

        match key.code {
            KeyCode::Esc => {
                self.hide();
                Ok(None)
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.select_next();
                Ok(None)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.select_prev();
                Ok(None)
            }
            KeyCode::Enter => Ok(self.activate_selected()),
            _ => {
                self.hide();
                Ok(Some(Action::HideContextMenu))
            }
        }
    }

    fn handle_mouse_event(&mut self, mouse: MouseEvent) -> Result<Option<Action>> {
        if !self.visible {
            return Ok(None);
        }

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(idx) = self.click_item_index(mouse.column, mouse.row) {
                    // Clicking a separator does nothing; only items activate.
                    if matches!(self.rows.get(idx), Some(MenuRow::Item(_))) {
                        self.state.select(Some(idx));
                        return Ok(self.activate_selected());
                    }
                    return Ok(None);
                }
                self.hide();
                Ok(None)
            }
            MouseEventKind::Down(_) => {
                self.hide();
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn draw(&mut self, frame: &mut Frame, area: Rect) -> Result<()> {
        if !self.visible {
            return Ok(());
        }

        self.last_rendered_area = area;
        let rect = self.menu_rect(area);

        frame.render_widget(Clear, rect);

        let t = &self.theme.overlay;
        let divider = "─".repeat((rect.width.saturating_sub(2)) as usize);
        let items: Vec<ListItem> = self
            .rows
            .iter()
            .map(|row| match row {
                MenuRow::Separator => ListItem::new(Line::from(Span::styled(
                    divider.clone(),
                    Style::default()
                        .fg(t.context_menu_border)
                        .add_modifier(Modifier::DIM),
                ))),
                MenuRow::Item(item) => {
                    let style = match item.action {
                        MenuAction::Push => Style::default().fg(t.context_menu_push),
                        MenuAction::Pull | MenuAction::PullRebase | MenuAction::PullSubmodules => {
                            Style::default().fg(t.context_menu_pull)
                        }
                        MenuAction::SubmoduleUpdate
                        | MenuAction::SubmoduleSync
                        | MenuAction::SubmoduleUpdateLatest => {
                            Style::default().fg(t.context_menu_submodule)
                        }
                        _ => Style::default(),
                    };
                    ListItem::new(Line::from(Span::styled(&item.label, style)))
                }
            })
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(t.context_menu_border)),
            )
            .highlight_style(
                Style::default()
                    .bg(t.context_menu_selection_bg)
                    .add_modifier(Modifier::BOLD),
            );

        frame.render_stateful_widget(list, rect, &mut self.state);
        Ok(())
    }
}

#[cfg(test)]
mod file_menu_tests {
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
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 5)).unwrap();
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
            },
        );
        let idx = menu
            .rows
            .iter()
            .position(
                |row| matches!(row, MenuRow::Item(item) if item.label == "New worktree & open…"),
            )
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
            .position(
                |row| matches!(row, MenuRow::Item(item) if item.label == "Diff image (RexStage)"),
            )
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
}

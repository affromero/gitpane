use super::*;
use crate::i18n::t;

impl App {
    /// Index of the first user keybinding whose `key` is exactly the character
    /// `c`, or `None`. Keys are single characters; a multi-char `key` never
    /// matches (so it is inert rather than an error).
    fn custom_keybinding_index(&self, c: char) -> Option<usize> {
        self.config
            .keybindings
            .iter()
            .position(|kb| crate::config::key_matches(&kb.key, c))
    }

    pub(super) fn handle_key_event(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        if self.text_selection_blocked() {
            self.text_selection.clear();
        }
        let control_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        if (control_c || (key.code == KeyCode::Char('y') && key.modifiers.is_empty()))
            && self.text_selection.has_selection()
        {
            if let Some(text) = self.text_selection.copy_text() {
                self.action_tx.send(Action::CopyText(text))?;
            }
            return Ok(());
        }
        // Raw mode clears ISIG; without selected text Ctrl+C remains the global
        // quit binding, including while an overlay is open.
        if control_c {
            self.action_tx.send(Action::Quit)?;
            return Ok(());
        }
        // The worktree details popup is drawn over everything; any key closes it.
        if self.repo_list.details.popup.take().is_some() {
            return Ok(());
        }
        if self.fetch_diagnostics.is_some() {
            self.fetch_diagnostics_key(key.code)?;
            return Ok(());
        }
        if self.workflow.is_open() {
            self.workflow_key(key)?;
            return Ok(());
        }
        if self.text_selection.origin().is_some() {
            self.text_selection.clear();
            self.action_tx.send(Action::Render)?;
            if key.code == KeyCode::Esc {
                return Ok(());
            }
        }

        // Confirm dialog gets top priority
        if self.confirm_dialog.visible {
            if let Some(action) = self.confirm_dialog.handle_key_event(key)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        // Below the confirm dialog, which asks whether to stage everything.
        if self.commit_box.visible {
            if let Some(action) = self.commit_box.handle_key_event(key)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        // Path input gets priority
        if self.path_input.visible {
            if let Some(action) = self.path_input.handle_key_event(key)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        // Theme picker gets priority once visible; blocks the global `t` /
        // help / focus-routed keys until the user commits or cancels.
        if self.theme_picker.visible {
            if let Some(action) = self.theme_picker.handle_key_event(key)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        if self.graph_filter_picker.visible {
            if let Some(action) = self.graph_filter_picker.handle_key_event(key)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        if self.graph_context_menu.visible {
            if let Some(action) = self.graph_context_menu.handle_key_event(key)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        if self.picker.visible {
            if let Some(action) = self.picker.handle_key_event(key)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        // Search input gets priority when active
        if self.focus == FocusPanel::Graph && self.git_graph.search_visible() {
            self.git_graph.handle_search_key(key)?;
            return Ok(());
        }

        // Context menu is modal: it consumes every key while open (an unknown key
        // dismisses it) so e.g. `q`/`d` can't both close the menu AND fire the
        // global quit/delete action.
        if self.context_menu.visible {
            if let Some(action) = self.context_menu.handle_key_event(key)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        if !self.show_help {
            let active = match self.focus {
                FocusPanel::Changes => self.file_list.search_active(),
                FocusPanel::Graph => self.git_graph.file_search_active(),
                _ => false,
            };
            if active {
                let action = match self.focus {
                    FocusPanel::Changes => self.file_list.handle_key_event(key)?,
                    FocusPanel::Graph => self.git_graph.handle_key_event(key)?,
                    _ => None,
                };
                if let Some(action) = action {
                    self.action_tx.send(action)?;
                }
                return Ok(());
            }
        }

        // Help overlay: ? toggles; scroll keys navigate; Esc / q / ? close.
        if key.code == KeyCode::Char('?') {
            self.show_help = !self.show_help;
            self.help_scroll = 0;
            return Ok(());
        } else if self.show_help {
            let page = self.help_area.height.saturating_sub(3).max(1);
            match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    self.help_scroll = self.help_scroll.saturating_add(1).min(self.help_max_scroll);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.help_scroll = self.help_scroll.saturating_sub(1);
                }
                KeyCode::PageDown | KeyCode::Char(' ') => {
                    self.help_scroll = self
                        .help_scroll
                        .saturating_add(page)
                        .min(self.help_max_scroll);
                }
                KeyCode::PageUp => {
                    self.help_scroll = self.help_scroll.saturating_sub(page);
                }
                KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.help_scroll = self
                        .help_scroll
                        .saturating_add(page)
                        .min(self.help_max_scroll);
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.help_scroll = self.help_scroll.saturating_sub(page);
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.help_scroll = 0;
                }
                KeyCode::Char('G') | KeyCode::End => {
                    self.help_scroll = self.help_max_scroll;
                }
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.show_help = false;
                    self.help_scroll = 0;
                }
                _ => {}
            }
            return Ok(());
        }

        if self.workflow_key(key)? {
            return Ok(());
        }

        match key.code {
            KeyCode::F(7) if self.focus == FocusPanel::Repos => {
                if let Some(repo) = self.repo_list.selected_repo() {
                    self.start_fetch_diagnostics(RepoId(repo.path.clone()));
                    self.action_tx.send(Action::Render)?;
                }
            }
            KeyCode::Char('q') => {
                // If viewing a diff or the GitHub detail, close it instead of quitting.
                if self.focus == FocusPanel::Changes && self.file_list.viewing_diff() {
                    self.file_list.handle_key_event(key)?;
                    return Ok(());
                }
                if self.focus == FocusPanel::GitHub && self.github_panel.has_detail() {
                    self.github_panel.handle_key_event(key)?;
                    return Ok(());
                }
                if self.focus == FocusPanel::Tasks && self.tasks.panel.has_detail() {
                    self.tasks.panel.handle_key_event(key)?;
                    return Ok(());
                }
                self.action_tx.send(Action::Quit)?;
            }
            KeyCode::Esc => {
                // Close active detail/diff first, then navigate panels
                if self.focus == FocusPanel::Changes && self.file_list.viewing_diff() {
                    self.file_list.handle_key_event(key)?;
                } else if self.focus == FocusPanel::Graph && self.git_graph.has_detail() {
                    self.git_graph.handle_key_event(key)?;
                } else if self.focus == FocusPanel::GitHub && self.github_panel.has_detail() {
                    self.github_panel.handle_key_event(key)?;
                } else if self.focus == FocusPanel::Tasks && self.tasks.panel.has_detail() {
                    self.tasks.panel.handle_key_event(key)?;
                } else if self.file_list.is_stash() {
                    // A stash preview is a read-only view of a source the repo
                    // panel no longer points at. Esc returns to the working
                    // tree before falling through to panel navigation/quit.
                    self.action_tx.send(Action::ExitStashView)?;
                } else {
                    match self.focus {
                        FocusPanel::Graph => {
                            self.git_graph.close_detail();
                            self.focus = if self.tasks.visible {
                                FocusPanel::Tasks
                            } else if self.github_visible {
                                FocusPanel::GitHub
                            } else {
                                FocusPanel::Changes
                            };
                        }
                        FocusPanel::Tasks => {
                            self.focus = if self.github_visible {
                                FocusPanel::GitHub
                            } else {
                                FocusPanel::Changes
                            };
                        }
                        FocusPanel::GitHub => self.focus = FocusPanel::Changes,
                        FocusPanel::Changes => self.focus = FocusPanel::Repos,
                        FocusPanel::Repos => self.action_tx.send(Action::Quit)?,
                    }
                }
            }
            KeyCode::Tab => {
                // Cycle focus forward in visual order:
                // Repos -> Changes -> [GitHub] -> [Tasks] -> Graph.
                self.focus = match self.focus {
                    FocusPanel::Repos => FocusPanel::Changes,
                    FocusPanel::Changes if self.github_visible => FocusPanel::GitHub,
                    FocusPanel::Changes if self.tasks.visible => FocusPanel::Tasks,
                    FocusPanel::Changes => FocusPanel::Graph,
                    FocusPanel::GitHub if self.tasks.visible => FocusPanel::Tasks,
                    FocusPanel::GitHub | FocusPanel::Tasks => FocusPanel::Graph,
                    FocusPanel::Graph => FocusPanel::Repos,
                };
            }
            KeyCode::BackTab => {
                // Cycle focus backward in visual order:
                // Graph -> [Tasks] -> [GitHub] -> Changes -> Repos.
                self.focus = match self.focus {
                    FocusPanel::Repos => FocusPanel::Graph,
                    FocusPanel::Graph if self.tasks.visible => FocusPanel::Tasks,
                    FocusPanel::Graph if self.github_visible => FocusPanel::GitHub,
                    FocusPanel::Graph => FocusPanel::Changes,
                    FocusPanel::Tasks if self.github_visible => FocusPanel::GitHub,
                    FocusPanel::GitHub | FocusPanel::Tasks => FocusPanel::Changes,
                    FocusPanel::Changes => FocusPanel::Repos,
                };
            }
            KeyCode::Char('r') => {
                self.action_tx.send(Action::RefreshAll)?;
            }
            KeyCode::Char('t') => {
                self.action_tx.send(Action::OpenThemePicker)?;
            }
            KeyCode::Char('L')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    // Existing configs may already bind `L`; those keep working.
                    && self.custom_keybinding_index('L').is_none() =>
            {
                self.action_tx.send(Action::OpenLanguagePicker)?;
            }
            KeyCode::Char('R') => {
                self.action_tx.send(Action::RescanRepos)?;
            }
            KeyCode::Char('g') => {
                self.action_tx.send(Action::ShowGitGraph)?;
            }
            // Pull/push mutate the repo, so a modified key (Ctrl-p, Alt-p)
            // must not trigger them; unmatched, it falls through to `_`.
            KeyCode::Char('p')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                // lazygit-style: pull the selected repo/worktree.
                if let Some(id) = self.repo_list.selected_sync_target_id() {
                    self.action_tx.send(Action::GitPull(id))?;
                }
            }
            KeyCode::Char('P')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                // lazygit-style: push the selected repo/worktree.
                if let Some(id) = self.repo_list.selected_sync_target_id() {
                    self.action_tx.send(Action::GitPush(id))?;
                }
            }
            KeyCode::Char('=') => {
                // GitHub panel toggle, moved off `p` so pull can use it.
                self.toggle_github_panel();
            }
            KeyCode::Char('T')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.toggle_tasks_panel();
            }
            KeyCode::Char('G') => {
                if self.focus == FocusPanel::Tasks
                    && let Some(activity) = self.tasks.panel.selected_activity()
                {
                    let action = if activity.can_focus {
                        Action::GotoSession(activity.handle.clone())
                    } else {
                        Action::Error(t!("t3.open_app", app = activity.app))
                    };
                    self.action_tx.send(action)?;
                } else {
                    self.action_tx.send(Action::GotoSessionSelected)?;
                }
            }
            KeyCode::Char('A')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.action_tx.send(Action::JumpNextAttention)?;
            }
            KeyCode::Char('o') => {
                self.action_tx.send(Action::OpenSelected)?;
            }
            KeyCode::Char('v') => {
                self.action_tx.send(Action::ReviewSelected)?;
            }
            KeyCode::Menu => {
                // Keyboard context menu: the right-click fallback for
                // terminals/multiplexers (herdr, …) that swallow the gesture.
                self.open_context_menu_at_selection()?;
            }
            KeyCode::Char('a') => {
                self.action_tx.send(Action::OpenAddRepo)?;
            }
            KeyCode::Char('d') => {
                // On a worktree row, `d` removes that worktree; on a repo row it
                // removes the repo. Both go through a confirmation.
                if self.repo_list.selected_worktree().is_some() {
                    self.action_tx.send(Action::RemoveWorktreeSelected)?;
                } else if self.repo_list.selected_submodule_path().is_none()
                    && let Some(idx) = self.repo_list.selected_index()
                {
                    let repo_id = RepoId(self.repo_list.repos[idx].path.clone());
                    self.action_tx.send(Action::ConfirmRemoveRepo(repo_id))?;
                }
            }
            KeyCode::Char('s') => {
                self.action_tx.send(Action::CycleSortOrder)?;
            }
            KeyCode::Char('y') => {
                // Copy selected item to clipboard (OSC 52)
                let text = match self.focus {
                    FocusPanel::Repos => self
                        .selected_launch_path()
                        .map(|path| path.to_string_lossy().to_string()),
                    FocusPanel::Changes => self.file_list.selected_path(),
                    FocusPanel::Graph => self.git_graph.selected_text(),
                    FocusPanel::GitHub => self.github_panel.selected_url(),
                    FocusPanel::Tasks => self.tasks.panel.selected_copy_text(),
                };
                if let Some(text) = text {
                    emit_osc52_copy(&text);
                }
            }
            _ => {
                // A user-defined keybinding (config `[[keybindings]]`) fires
                // before panel routing, so it can shadow a panel-local key. It
                // never reaches keys claimed by the built-in globals above,
                // which are matched first and return — those stay reserved.
                if let KeyCode::Char(c) = key.code
                    && !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT)
                    && let Some(idx) = self.custom_keybinding_index(c)
                {
                    self.action_tx.send(Action::RunKeybinding(idx))?;
                    return Ok(());
                }
                // Both panels show the working tree `c` commits.
                if key.code == KeyCode::Char('c')
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && matches!(self.focus, FocusPanel::Repos | FocusPanel::Changes)
                {
                    self.action_tx.send(Action::OpenCommitBox)?;
                    return Ok(());
                }
                // Route to focused panel
                match self.focus {
                    FocusPanel::Repos => {
                        if let Some(action) = self.repo_list.handle_key_event(key)? {
                            self.action_tx.send(action)?;
                        }
                        if key.code == KeyCode::Char('m') {
                            self.save_submodule_disclosures();
                        }
                    }
                    FocusPanel::Changes => {
                        if let Some(action) = self.file_list.handle_key_event(key)? {
                            self.action_tx.send(action)?;
                        }
                    }
                    FocusPanel::Graph => {
                        if let Some(action) = self.git_graph.handle_key_event(key)? {
                            self.action_tx.send(action)?;
                        }
                    }
                    FocusPanel::GitHub => {
                        if let Some(action) = self.github_panel.handle_key_event(key)? {
                            self.action_tx.send(action)?;
                        }
                    }
                    FocusPanel::Tasks => {
                        if let Some(action) = self.tasks.panel.handle_key_event(key)? {
                            self.action_tx.send(action)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Open the context menu for the focused panel's selected row (the
    /// Menu key path). Modal overlays take precedence; a panel without a
    /// selectable row (e.g. the GitHub panel) is a no-op.
    pub(super) fn open_context_menu_at_selection(&mut self) -> Result<()> {
        if self.selection_modal_visible() {
            return Ok(());
        }
        let action = match self.focus {
            FocusPanel::Repos => {
                self.repo_list
                    .selected_menu()
                    .map(|(id, is_worktree, col, row)| Action::ShowContextMenu {
                        id,
                        row,
                        col,
                        is_worktree,
                    })
            }
            FocusPanel::Changes => self.file_list.selected_menu(),
            FocusPanel::Graph => Some(Action::OpenGraphContextMenu),
            FocusPanel::GitHub | FocusPanel::Tasks => None,
        };
        if let Some(action) = action {
            self.action_tx.send(action)?;
        }
        Ok(())
    }
    pub(super) fn handle_mouse_event(&mut self, mouse: crossterm::event::MouseEvent) -> Result<()> {
        if self.repo_list.details.popup.is_some() {
            if matches!(mouse.kind, crossterm::event::MouseEventKind::Down(_)) {
                self.cancel_mouse_gestures();
                self.repo_list.details.popup = None;
                self.action_tx.send(Action::Render)?;
            }
            return Ok(());
        }
        if self.workflow.is_open() || self.fetch_diagnostics.is_some() {
            return Ok(());
        }
        use crossterm::event::{MouseButton, MouseEventKind};

        if self.selection_modal_visible() {
            self.cancel_mouse_gestures();
        }
        // Modal overlays swallow mouse input so a click can't leak through to a
        // panel or open a context menu hidden behind them.
        if self.graph_context_menu.visible {
            if let Some(action) = self.graph_context_menu.handle_mouse_event(mouse)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        if self.graph_filter_picker.visible {
            if let Some(action) = self.graph_filter_picker.handle_mouse_event(mouse)? {
                self.action_tx.send(action)?;
            }
            return Ok(());
        }

        if self.show_help {
            let pos = ratatui::layout::Position::new(mouse.column, mouse.row);
            match mouse.kind {
                MouseEventKind::ScrollDown => {
                    self.help_scroll = self.help_scroll.saturating_add(3).min(self.help_max_scroll);
                }
                MouseEventKind::ScrollUp => {
                    self.help_scroll = self.help_scroll.saturating_sub(3);
                }
                MouseEventKind::Down(MouseButton::Left) if !self.help_area.contains(pos) => {
                    self.show_help = false;
                    self.help_scroll = 0;
                }
                _ => {}
            }
            return Ok(());
        }

        if self.picker.visible
            || self.theme_picker.visible
            || self.path_input.visible
            || self.commit_box.visible
            || self.confirm_dialog.visible
        {
            return Ok(());
        }

        if self.context_menu.visible {
            if let Some(action) = self.context_menu.handle_mouse_event(mouse)? {
                self.action_tx.send(action)?;
            } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.context_menu.hide();
            }
            return Ok(());
        }

        let pos = ratatui::layout::Position::new(mouse.column, mouse.row);

        // Mouse hover: update symbol explanation in the bottom bar and only
        // trigger a redraw when the resolved hint actually changes.
        if matches!(mouse.kind, MouseEventKind::Moved) {
            let next_hover = if self.dragging_border.is_none()
                && !self.text_selection.is_pressed()
                && !self.status_bar.is_dragging()
                && self.repo_area.contains(pos)
            {
                self.repo_list.hover_hint_at(mouse.column, mouse.row)
            } else {
                None
            };
            if next_hover != self.hover_hint {
                self.hover_hint = next_hover;
                self.action_tx.send(Action::Render)?;
            }
            return Ok(());
        }

        // Bottom status bar horizontal scroll, overflow-arrow clicks, and drag.
        if self.status_bar.is_dragging() || self.status_area.contains(pos) {
            self.hover_hint = None;
            self.status_bar.handle_mouse_event(mouse);
            return Ok(());
        }
        if matches!(
            mouse.kind,
            MouseEventKind::Down(_)
                | MouseEventKind::ScrollUp
                | MouseEventKind::ScrollDown
                | MouseEventKind::ScrollLeft
                | MouseEventKind::ScrollRight
        ) {
            self.text_selection.clear();
        }
        if self.text_selection.is_pressed() {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    self.text_selection.extend(pos);
                    self.action_tx.send(Action::Render)?;
                    return Ok(());
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    if let Some(press) = self.text_selection.release(pos) {
                        self.route_panel_mouse(press)?;
                        self.route_panel_mouse(crossterm::event::MouseEvent {
                            kind: MouseEventKind::Up(MouseButton::Left),
                            ..press
                        })?;
                    } else if let Some(text) = self.text_selection.take_copy() {
                        self.action_tx.send(Action::CopyText(text))?;
                    }
                    self.action_tx.send(Action::Render)?;
                    return Ok(());
                }
                _ => {}
            }
        }
        const GRAB_ZONE: u16 = 2; // ±2 cells hit zone for border grab

        // A press anywhere starts a new gesture, so it ends any drag a panel is
        // still holding: a release outside the panel that started the drag is
        // routed to whatever is under the pointer, never back to that panel.
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.status_bar.cancel_drag();
            self.repo_list.cancel_drag();
            self.file_list.cancel_drag();
            self.git_graph.cancel_drag();
            self.github_panel.cancel_drag();
            self.tasks.panel.cancel_drag();
        }

        // Border dragging for panel resize (works in both orientations)
        if self.repo_area.width > 0 {
            let areas = self.visible_panel_areas();
            let (mouse_pos, total, origin) = if self.horizontal_layout {
                (
                    mouse.column,
                    areas.iter().map(|r| r.width).sum::<u16>(),
                    self.repo_area.x,
                )
            } else {
                (
                    mouse.row,
                    areas.iter().map(|r| r.height).sum::<u16>(),
                    self.repo_area.y,
                )
            };

            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    // Text and scroll indicators own their visible cells; the
                    // border's wider hit zone must not steal text selection.
                    if self.git_graph.is_on_scroll_indicator(pos)
                        || self.file_list.is_on_scroll_indicator(pos)
                        || (self.github_visible && self.github_panel.is_on_scroll_indicator(pos))
                        || (self.tasks.visible && self.tasks.panel.is_on_scroll_indicator(pos))
                        || self.text_selection_area(pos).is_some()
                    {
                        self.dragging_border = None;
                    } else {
                        // Grab the nearest visible seam within the hit zone.
                        self.dragging_border = areas[..areas.len() - 1]
                            .iter()
                            .enumerate()
                            .map(|(idx, area)| {
                                let edge = if self.horizontal_layout {
                                    area.x + area.width
                                } else {
                                    area.y + area.height
                                };
                                (idx as u8, mouse_pos.abs_diff(edge))
                            })
                            .filter(|(_, d)| *d <= GRAB_ZONE)
                            .min_by_key(|(_, d)| *d)
                            .map(|(id, _)| id);
                    }
                    // Don't return: let the click propagate to panels
                    // so items near borders remain clickable. The drag
                    // will only engage on MouseEventKind::Drag.
                }
                MouseEventKind::Drag(MouseButton::Left) if self.dragging_border.is_some() => {
                    self.resize_panel_border(
                        total,
                        mouse_pos.saturating_sub(origin),
                        self.dragging_border.unwrap(),
                    );
                    return Ok(());
                }
                MouseEventKind::Up(MouseButton::Left) if self.dragging_border.is_some() => {
                    self.dragging_border = None;
                    return Ok(());
                }
                _ => {}
            }
        }

        // Set focus on left click based on which panel was clicked
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            if self.repo_area.contains(pos) {
                self.focus = FocusPanel::Repos;
            } else if self.changes_area.contains(pos) {
                self.focus = FocusPanel::Changes;
            } else if self.graph_area.contains(pos) {
                self.focus = FocusPanel::Graph;
            } else if self.github_visible && self.github_area.contains(pos) {
                self.focus = FocusPanel::GitHub;
            } else if self.tasks.visible && self.tasks_area.contains(pos) {
                self.focus = FocusPanel::Tasks;
            }
        }

        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && self.dragging_border.is_none()
            && !self.text_selection_blocked()
            && let Some(area) = self.text_selection_area(pos)
        {
            // Defer the normal click until release: a drag must not open a diff
            // or switch commits underneath the text the user is selecting.
            self.text_selection.begin(area, mouse);
            self.action_tx.send(Action::Render)?;
            return Ok(());
        }

        self.route_panel_mouse(mouse)
    }
}

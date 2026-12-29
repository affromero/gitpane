use color_eyre::Result;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};
use tokio::sync::mpsc::UnboundedSender;

use crate::action::Action;
use crate::components::Component;
use crate::repo_id::RepoId;

use super::*;

/// Half-open column ranges `[start, end)` of the subtree indicators rendered
/// on a repo row. `None` means the indicator is not drawn for this entry.
/// Used by the click handler to route a click to the right toggle.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IndicatorColumns {
    pub(super) stash: Option<(u16, u16)>,
    pub(super) worktree: Option<(u16, u16)>,
}

/// Compute the absolute column ranges of the stash and worktree toggle
/// segments for a repo row, given the leftmost content column. Both this
/// hit-test and [`RepoList::render_repo_item`] walk the same
/// [`attention_cells`] from [`RowLayout::attention_x`] — keep the two in
/// sync.
pub(super) fn indicator_columns(
    entry: &RepoEntry,
    base_x: u16,
    layout: &RowLayout,
) -> IndicatorColumns {
    let mut out = IndicatorColumns::default();
    let Some(status) = entry.status.as_ref() else {
        return out;
    };
    let mut x = base_x.saturating_add(layout.attention_x());
    for (text, kind) in attention_cells(status, false, false, false) {
        let width = ratatui::text::Span::raw(text).width() as u16;
        match kind {
            AttentionCell::Stash => out.stash = Some((x, x + width)),
            AttentionCell::Worktree => out.worktree = Some((x, x + width)),
            _ => {}
        }
        x += width + 1;
    }
    out
}

pub(super) fn repo_attention_start(nested: bool, entry: &RepoEntry, layout: &RowLayout) -> u16 {
    let (nested, label) = row_label_with_nested(nested, entry);
    let decoration = if nested {
        NESTED_CONNECTOR.chars().count()
    } else {
        0
    };
    let name = middle_ellipsize(label, (layout.name_col as usize).saturating_sub(decoration));
    let connector = if nested { NESTED_CONNECTOR } else { "" };
    let mut x = 2 + decoration as u16 + name.chars().count() as u16;
    let mut visible = 2 + Span::raw(connector).width() + Span::raw(name.as_str()).width();
    if let Some(status) = &entry.status
        && layout.branch_col > 0
    {
        let padding = layout.branch_x().saturating_sub(x);
        let branch = middle_ellipsize(&status.branch, layout.branch_col as usize);
        x += padding + branch.chars().count() as u16;
        visible += padding as usize + Span::raw(branch.as_str()).width();
    }
    visible += layout.attention_x().saturating_sub(x).max(1) as usize;
    visible.min(u16::MAX as usize) as u16
}

impl Component for RepoList {
    fn register_action_handler(&mut self, tx: UnboundedSender<Action>) -> Result<()> {
        self.action_tx = Some(tx);
        Ok(())
    }

    fn init(&mut self) -> Result<()> {
        Ok(())
    }

    fn handle_key_event(&mut self, key: KeyEvent) -> Result<Option<Action>> {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.manual_viewport = false;
                self.select_next();
                Ok(self.emit_selection_action())
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.manual_viewport = false;
                self.select_prev();
                Ok(self.emit_selection_action())
            }
            KeyCode::Char('w') => {
                self.toggle_expand();
                Ok(self.emit_selection_action())
            }
            KeyCode::Char('m') => {
                let changed = self.toggle_selected_submodules();
                Ok(changed.then(|| self.emit_selection_action()).flatten())
            }
            KeyCode::Char('S') => {
                self.toggle_stash_expand();
                Ok(self.emit_selection_action())
            }
            KeyCode::Char('f') => {
                self.focus_mode = !self.focus_mode;
                Ok(None)
            }
            KeyCode::Char('D') => Ok(Some(Action::ToggleWorktreeCreated)),
            KeyCode::Char('z') => Ok(Some(Action::ToggleWorktreeSize)),
            KeyCode::Char('i') => Ok(Some(Action::ShowWorktreeDetails(None))),
            KeyCode::Char('Z') => Ok(self.selected_checkout_path().map(Action::MeasureWorktrees)),
            _ => Ok(None),
        }
    }

    fn handle_mouse_event(&mut self, mouse: MouseEvent) -> Result<Option<Action>> {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let content_y = self.render_area.y + 1 + u16::from(!self.missing_roots.is_empty());
                if mouse.column >= self.render_area.x
                    && mouse.column < self.render_area.x + self.render_area.width.saturating_sub(1)
                    && mouse.row >= content_y
                    && mouse.row < self.render_area.y + self.render_area.height.saturating_sub(1)
                {
                    self.ensure_display_rows();
                    if let Some((idx, line)) = self.row_at_line((mouse.row - content_y) as usize) {
                        let base_x = self.render_area.x + 1;
                        let inner_width = self.render_area.width.saturating_sub(2);
                        let layout = row_layout_with_nested(
                            &self.repos,
                            &self.is_nested,
                            &self.live_panes,
                            inner_width,
                            &self.submodule_counts,
                        );
                        // Disclosure markers sit on a row's first line only.
                        let owner = match self.display_rows.get(idx).filter(|_| line == 0) {
                            Some(DisplayRow::Repo(i)) => {
                                let entry = &self.repos[*i];
                                let owner = hierarchy::Parent::Repo(*i);
                                let count =
                                    self.submodule_counts.get(&entry.path).copied().unwrap_or(0);
                                let cells = entry
                                    .status
                                    .as_ref()
                                    .map(|s| attention_cells(s, false, false, count > 0))
                                    .unwrap_or_default();
                                let preceding = packed_width(&cells);
                                let start = base_x
                                    + repo_attention_start(self.is_repo_nested(*i), entry, &layout)
                                    + preceding
                                    + u16::from(!cells.is_empty());
                                (count > 0
                                    && mouse.column >= start
                                    && mouse.column
                                        < start
                                            + hierarchy::disclosure(count, true).chars().count()
                                                as u16)
                                    .then_some(owner)
                            }
                            Some(DisplayRow::Worktree(i, w)) => {
                                let (_, columns) =
                                    self.render_worktree_item(*i, &self.repos[*i], *w, inner_width);
                                columns
                                    .filter(|columns| {
                                        mouse.column >= base_x
                                            && columns.contains(&(mouse.column - base_x))
                                    })
                                    .map(|_| hierarchy::Parent::Worktree(*i, *w))
                            }
                            _ => None,
                        };
                        if let Some(owner) = owner {
                            let changed = self.toggle_submodules(owner);
                            return Ok(changed.then(|| self.emit_selection_action()).flatten());
                        }
                        // Click on the already-selected repo row toggles a subtree.
                        // When both worktrees and stashes are present we hit-test
                        // the click column against each indicator's range so the
                        // user can target either. A click elsewhere on the row
                        // falls back to whichever subtree exists (worktrees first).
                        if self.state.selected() == Some(idx)
                            && let Some(DisplayRow::Repo(i)) = self.display_rows.get(idx)
                            && let Some(status) = self.repos[*i].status.as_ref()
                        {
                            let cols = indicator_columns(&self.repos[*i], base_x, &layout);
                            let clicked_stash = cols
                                .stash
                                .is_some_and(|(s, e)| mouse.column >= s && mouse.column < e);
                            let clicked_worktree = cols
                                .worktree
                                .is_some_and(|(s, e)| mouse.column >= s && mouse.column < e);
                            if clicked_stash {
                                self.toggle_stash_expand();
                                return Ok(self.emit_selection_action());
                            }
                            if clicked_worktree {
                                self.toggle_expand();
                                return Ok(self.emit_selection_action());
                            }
                            if !status.worktree_info.is_empty() {
                                self.toggle_expand();
                                return Ok(self.emit_selection_action());
                            }
                            if !status.stashes.is_empty() {
                                self.toggle_stash_expand();
                                return Ok(self.emit_selection_action());
                            }
                        }
                        self.manual_viewport = false;
                        self.state.select(Some(idx));
                        return Ok(self.emit_selection_action());
                    }
                }
                Ok(None)
            }
            MouseEventKind::Down(MouseButton::Right) => {
                let content_y = self.render_area.y + 1 + u16::from(!self.missing_roots.is_empty());
                if mouse.column >= self.render_area.x
                    && mouse.column < self.render_area.x + self.render_area.width
                    && mouse.row >= content_y
                    && let Some((idx, _)) = self.row_at_line((mouse.row - content_y) as usize)
                {
                    self.manual_viewport = false;
                    self.state.select(Some(idx));
                    // Repo and worktree rows get a context menu. A worktree
                    // menu targets the worktree's own path so pull/push act
                    // on it directly. Stash rows have no menu.
                    let menu = match self.display_rows.get(idx) {
                        Some(DisplayRow::Repo(i)) => {
                            Some((RepoId(self.repos[*i].path.clone()), false))
                        }
                        Some(DisplayRow::Worktree(ri, wi)) => self.repos[*ri]
                            .status
                            .as_ref()
                            .and_then(|s| s.worktree_info.get(*wi))
                            .map(|wt| (RepoId(wt.path.clone()), true)),
                        _ => None,
                    };
                    if let Some((id, is_worktree)) = menu {
                        return Ok(Some(Action::ShowContextMenu {
                            id,
                            row: mouse.row,
                            col: mouse.column,
                            is_worktree,
                        }));
                    }
                }
                Ok(None)
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let offset = self.state.offset();
                let next = if mouse.kind == MouseEventKind::ScrollUp {
                    offset.saturating_sub(1)
                } else {
                    (offset + 1).min(self.max_viewport_offset())
                };
                self.manual_viewport = true;
                *self.state.offset_mut() = next;
                Ok(Some(Action::Render))
            }
            _ => Ok(None),
        }
    }

    fn update(&mut self, action: Action) -> Result<Option<Action>> {
        match action {
            Action::RepoStatusUpdated { ref id, ref status } => {
                if let Some(idx) = self.resolve_index(id) {
                    self.update_status(idx, status.clone());
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn draw(&mut self, frame: &mut Frame, area: Rect) -> Result<()> {
        self.render_area = area;
        // Rebuild display_rows only when repo/expansion structure changed.
        self.ensure_display_rows();

        let t = &self.theme.repo_list;
        let border_color = if self.focused {
            t.border_focused
        } else {
            t.border_unfocused
        };

        // Persistent warning for configured roots that don't exist on disk.
        // Discovery silently skips them, so without this the workspace can
        // shrink (or vanish) with no explanation. Rendered above the list for
        // the whole session — not a toast that expires after a few seconds.
        let missing_hint = if self.missing_roots.is_empty() {
            None
        } else {
            let names = self
                .missing_roots
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("root does not exist: {names}"))
        };
        let list_area = if let Some(text) = missing_hint {
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(1), Constraint::Min(0)])
                .split(area);
            let s = &self.theme.status_bar;
            let label = Span::styled(
                " ! ",
                Style::default()
                    .fg(s.error_label_fg)
                    .bg(s.error_label_bg)
                    .add_modifier(Modifier::BOLD),
            );
            // The rendered line is the 3-cell " ! " label plus the text;
            // give the ellipsize budget the text's share so the ellipsis
            // marker itself isn't clipped by the paragraph.
            let text = middle_ellipsize(&text, area.width.saturating_sub(3) as usize);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    label,
                    Span::styled(text, Style::default().fg(s.error_text)),
                ])),
                rows[0],
            );
            rows[1]
        } else {
            area
        };

        let block = Block::default()
            .title(" Repositories ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));
        let list_inner = block.inner(list_area);
        let (visible_range, mut local_state) = if self.manual_viewport {
            let offset = self.state.offset().min(self.max_viewport_offset());
            // A selection scrolled out of view must not pull the viewport back.
            let mut remaining = usize::from(list_area.height.saturating_sub(2));
            let mut end = offset;
            while end < self.display_rows.len() {
                let height = self.row_height(end, list_inner.width);
                if height > remaining {
                    break;
                }
                remaining -= height;
                end += 1;
            }
            let selected = self
                .state
                .selected()
                .filter(|index| (offset..end).contains(index));
            let mut viewport = ratatui::widgets::ListState::default()
                .with_offset(offset)
                .with_selected(selected);
            let window = self.window(list_inner, list_inner.width, &mut viewport);
            *self.state.offset_mut() = viewport.offset();
            window
        } else {
            let mut state = std::mem::take(&mut self.state);
            let window = self.window(list_inner, list_inner.width, &mut state);
            self.state = state;
            window
        };

        let inner_width = area.width.saturating_sub(2);
        let layout = row_layout_with_nested(
            &self.repos,
            &self.is_nested,
            &self.live_panes,
            inner_width,
            &self.submodule_counts,
        );
        let selected_repo = self
            .state
            .selected()
            .and_then(|s| self.display_rows.get(s))
            .map(|row| match row {
                DisplayRow::Repo(i) => *i,
                DisplayRow::Worktree(ri, _)
                | DisplayRow::Submodule(ri, _, _)
                | DisplayRow::Stash(ri, _) => *ri,
            });
        let items: Vec<ListItem> = self.display_rows[visible_range]
            .iter()
            .map(|row| {
                let (item, repo_idx) = match row {
                    DisplayRow::Repo(i) => {
                        (self.render_repo_item(*i, &self.repos[*i], &layout), *i)
                    }
                    DisplayRow::Worktree(ri, wi) => (
                        self.render_worktree_item(*ri, &self.repos[*ri], *wi, inner_width)
                            .0,
                        *ri,
                    ),
                    DisplayRow::Submodule(ri, wi, si) => (
                        self.render_submodule_item(*ri, *wi, *si, &layout, inner_width),
                        *ri,
                    ),
                    DisplayRow::Stash(ri, si) => {
                        (self.render_stash_item(&self.repos[*ri], *si), *ri)
                    }
                };
                // Focus mode: dim every repo but the selected one; the
                // selected repo's worktree/stash rows stay bright too.
                let highlighted = match row {
                    DisplayRow::Worktree(ri, wi) => self
                        .pr_worktree_highlight
                        .as_ref()
                        .is_some_and(|(path, _)| {
                            self.repos[*ri]
                                .status
                                .as_ref()
                                .is_some_and(|status| status.worktree_info[*wi].path == *path)
                        }),
                    _ => false,
                };
                if !highlighted && self.focus_mode && selected_repo.is_some_and(|s| s != repo_idx) {
                    item.style(Style::default().add_modifier(Modifier::DIM))
                } else {
                    item
                }
            })
            .collect();

        let selection_bg = self.theme.repo_list.selection_bg;
        let list = List::new(items).block(block).highlight_style(
            Style::default()
                .bg(selection_bg)
                .add_modifier(Modifier::BOLD),
        );

        frame.render_stateful_widget(list, list_area, &mut local_state);
        Ok(())
    }
}

impl RepoList {
    fn max_viewport_offset(&self) -> usize {
        let height = self
            .render_area
            .height
            .saturating_sub(2 + u16::from(!self.missing_roots.is_empty()));
        self.last_offset(usize::from(height))
    }
}

use color_eyre::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Position, Rect},
    widgets::ListState,
};
use std::sync::Arc;

use crate::action::Action;
use crate::components::Component;
use crate::components::scroll_pane;
use crate::git::github::{GhItem, ItemDetail};
use crate::repo_id::RepoId;
use crate::theme::Theme;

mod render;
#[cfg(test)]
mod tests;

/// Visual section for each source line in the cached GitHub detail text.
#[derive(Clone, Copy)]
pub(super) enum DetailLineKind {
    Author,
    Body,
    CommentHeader,
    DiffHeader,
    DiffLine,
}

/// One selectable row: either an issue or a pull request.
pub(super) struct PanelRow {
    pub(super) is_pr: bool,
    pub(super) item: GhItem,
}

/// What the panel shows when it has no rows to list.
pub(super) enum PanelStatus {
    /// Rows are authoritative (may still be empty = "no open items").
    Ready,
    /// A fetch is in flight and there is nothing cached yet.
    Loading,
    /// The selected repo has no github.com `origin`.
    NotGithub,
    /// A `gh` invocation failed; the message is its first stderr line.
    Error(String),
}

/// The 4th panel: open issues and pull requests for the selected repo, fetched
/// through the `gh` CLI. It is a pure view; [`crate::app::App`] owns the cache
/// and feeds this component on selection change and when a fetch completes.
pub(crate) struct GithubPanel {
    pub(super) rows: Vec<PanelRow>,
    pub(super) issue_count: usize,
    pub(super) pr_count: usize,
    pub(super) state: ListState,
    pub(super) repo_name: String,
    repo_id: Option<RepoId>,
    /// Filter label shown in the title ("open" / "all" / "closed").
    pub(super) state_label: String,
    pub(super) status: PanelStatus,
    pub focused: bool,
    /// Fed by `App` each frame: split direction follows the main layout.
    pub horizontal_layout: bool,
    pub(super) render_area: Rect,
    pub(super) list_area: Rect,
    pub(super) detail_area: Rect,
    pub(super) h_scroll: u16,
    pub(super) max_h_scroll: u16,
    pub(super) left_arrow: Option<Rect>,
    pub(super) right_arrow: Option<Rect>,
    /// Loaded body + comments for the selected item; `Some` opens the detail
    /// pane. `None` with `detail_loading`/`detail_error` covers the in-flight
    /// and failed states.
    pub(super) detail: Option<ItemDetail>,
    /// Flattened detail text and per-line section tags, built once per loaded item.
    pub(super) detail_text: Option<(String, Vec<DetailLineKind>)>,
    /// Memoized wrapped-row index for `detail_text`, keyed by `(detail_generation, inner_width)`.
    pub(super) detail_rows: Option<(u64, u16, scroll_pane::PaneRows)>,
    pub(super) detail_loading: bool,
    pub(super) detail_error: Option<String>,
    pub(super) detail_scroll: u16,
    /// Bumped per detail request so a late `gh view` result is discarded.
    pub(super) detail_generation: u64,
    pub(super) theme: Arc<Theme>,
}

impl GithubPanel {
    pub fn new(theme: Arc<Theme>) -> Self {
        Self {
            rows: Vec::new(),
            issue_count: 0,
            pr_count: 0,
            state: ListState::default(),
            repo_name: String::new(),
            repo_id: None,
            state_label: "open".to_string(),
            status: PanelStatus::Loading,
            focused: false,
            horizontal_layout: false,
            render_area: Rect::default(),
            list_area: Rect::default(),
            detail_area: Rect::default(),
            h_scroll: 0,
            max_h_scroll: 0,
            left_arrow: None,
            right_arrow: None,
            detail: None,
            detail_text: None,
            detail_rows: None,
            detail_loading: false,
            detail_error: None,
            detail_scroll: 0,
            detail_generation: 0,
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Arc<Theme>) {
        self.theme = theme;
    }

    pub fn set_target(&mut self, repo_id: Option<RepoId>, repo_name: &str, state_label: &str) {
        if self.repo_id != repo_id || self.state_label != state_label {
            self.clear_content();
            self.status = PanelStatus::Loading;
        }
        self.repo_id = repo_id;
        self.repo_name = repo_name.to_string();
        self.state_label = state_label.to_string();
    }

    fn clear_content(&mut self) {
        self.rows.clear();
        self.issue_count = 0;
        self.pr_count = 0;
        self.state.select(None);
        self.clear_h_scroll();
        self.close_detail();
    }

    /// Replace the panel's data. Selection is preserved when the repo is
    /// unchanged (a refetch of the same repo), reset to the top otherwise.
    pub fn set_data(
        &mut self,
        issues: Vec<GhItem>,
        prs: Vec<GhItem>,
        repo_name: &str,
        state_label: &str,
    ) {
        let same_repo = self.repo_name == repo_name;
        let prev = self.state.selected();
        self.reset_if_new(repo_name);
        self.state_label = state_label.to_string();
        self.issue_count = issues.len();
        self.pr_count = prs.len();
        self.rows = issues
            .into_iter()
            .map(|item| PanelRow { is_pr: false, item })
            .chain(prs.into_iter().map(|item| PanelRow { is_pr: true, item }))
            .collect();
        self.repo_name = repo_name.to_string();
        self.status = PanelStatus::Ready;

        if self.rows.is_empty() {
            self.state.select(None);
            self.clear_h_scroll();
        } else if same_repo {
            let idx = prev.map(|i| i.min(self.rows.len() - 1)).unwrap_or(0);
            self.state.select(Some(idx));
        } else {
            self.state.select(Some(0));
            self.clear_h_scroll();
        }
    }

    pub fn set_loading(&mut self, repo_name: &str) {
        self.reset_if_new(repo_name);
        self.status = PanelStatus::Loading;
    }

    pub fn set_not_github(&mut self, repo_name: &str) {
        self.reset_if_new(repo_name);
        self.clear_content();
        self.status = PanelStatus::NotGithub;
    }

    pub fn set_error(&mut self, repo_name: &str, message: String) {
        self.reset_if_new(repo_name);
        self.clear_content();
        self.status = PanelStatus::Error(message);
    }

    /// Drop stale rows when the panel retargets a different repo. On a same-repo
    /// status change (e.g. a refetch) the rows stay put so the list doesn't
    /// flicker while new data loads.
    fn reset_if_new(&mut self, repo_name: &str) {
        if self.repo_name != repo_name {
            self.clear_content();
        }
        self.repo_name = repo_name.to_string();
    }

    /// Web URL of the selected row, for opening in the browser.
    pub fn selected_url(&self) -> Option<String> {
        let idx = self.state.selected()?;
        self.rows.get(idx).map(|r| r.item.url.clone())
    }

    /// Whether the detail (body + comments) pane is open (loading, loaded, or
    /// showing a fetch error).
    pub fn has_detail(&self) -> bool {
        self.detail_loading || self.detail.is_some() || self.detail_error.is_some()
    }

    /// The list or detail text under the pointer, excluding either block's border.
    pub(crate) fn text_selection_area(&self, pos: Position) -> Option<Rect> {
        [self.list_area, self.detail_area]
            .into_iter()
            .map(scroll_pane::bordered_inner)
            .find(|area| area.contains(pos))
    }

    /// Whether `pos` sits on one of the list's horizontal-scroll overflow arrows.
    pub(crate) fn is_on_scroll_indicator(&self, pos: Position) -> bool {
        self.hit_test_h_arrow(pos).is_some()
    }

    /// Close the detail pane and reset its scroll.
    pub fn close_detail(&mut self) {
        self.detail_generation = self.detail_generation.wrapping_add(1);
        self.detail = None;
        self.detail_text = None;
        self.detail_rows = None;
        self.detail_loading = false;
        self.detail_error = None;
        self.detail_scroll = 0;
    }

    /// Apply a detail fetch result, discarding it if a newer request superseded
    /// this one (generation mismatch).
    pub fn set_detail(&mut self, generation: u64, result: Result<ItemDetail, String>) {
        if generation != self.detail_generation {
            return;
        }
        self.detail_loading = false;
        self.detail_rows = None;
        self.detail_scroll = 0;
        match result {
            Ok(detail) => {
                self.detail_text = Some(render::format_detail(&detail));
                self.detail = Some(detail);
                self.detail_error = None;
            }
            Err(e) => {
                self.detail = None;
                self.detail_text = None;
                self.detail_error = Some(e);
            }
        }
    }

    /// Rebuild cached detail text after the interface language changes.
    pub(crate) fn relocalize(&mut self) {
        if let Some(detail) = self.detail.as_ref() {
            self.detail_text = Some(render::format_detail(detail));
            self.detail_rows = None;
        }
    }

    /// Begin loading the selected item's detail: bump the generation, mark the
    /// pane loading, and return the fetch action for `App` to run.
    pub(super) fn open_selected_detail(&mut self) -> Option<Action> {
        let idx = self.state.selected()?;
        let row = self.rows.get(idx)?;
        self.detail_generation = self.detail_generation.wrapping_add(1);
        self.detail_loading = true;
        self.detail = None;
        self.detail_text = None;
        self.detail_rows = None;
        self.detail_error = None;
        self.detail_scroll = 0;
        Some(Action::ShowGithubItem {
            url: row.item.url.clone(),
            is_pr: row.is_pr,
            generation: self.detail_generation,
        })
    }

    pub(super) fn ensure_detail_rows(&mut self, pane: Rect) -> bool {
        let Some((text, _)) = self.detail_text.as_ref() else {
            return false;
        };
        let inner = scroll_pane::bordered_inner(pane);
        let visible = usize::from(inner.height);
        let generation = self.detail_generation;
        let hit =
            matches!(&self.detail_rows, Some((g, w, _)) if *g == generation && *w == inner.width);
        if hit {
            let (_, _, rows) = self.detail_rows.as_mut().expect("hit");
            rows.retarget(text, inner.width, visible);
        } else {
            self.detail_rows = Some((
                generation,
                inner.width,
                scroll_pane::pane_rows(text, inner.width, visible),
            ));
        }
        true
    }

    fn step_detail_scroll(&mut self, delta: i16) {
        let next = self.detail_scroll.saturating_add_signed(delta);
        if !self.ensure_detail_rows(self.detail_area) {
            self.detail_scroll = 0;
            return;
        }
        let inner = scroll_pane::bordered_inner(self.detail_area);
        self.detail_scroll = self
            .detail_rows
            .as_ref()
            .map(|(_, _, rows)| {
                scroll_pane::pane_scroll_layout(inner, rows, next)
                    .gauge
                    .offset()
            })
            .unwrap_or(0);
    }

    fn select_next(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        let i = match self.state.selected() {
            Some(i) => (i + 1).min(self.rows.len() - 1),
            None => 0,
        };
        self.state.select(Some(i));
    }

    fn select_prev(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        let i = match self.state.selected() {
            Some(i) => i.saturating_sub(1),
            None => 0,
        };
        self.state.select(Some(i));
    }
}

impl Component for GithubPanel {
    fn handle_key_event(&mut self, key: KeyEvent) -> Result<Option<Action>> {
        // Detail pane open: keys scroll or close it, or open the item in the
        // browser. ghpeek-style: Enter in the list previews, Enter again opens.
        if self.has_detail() {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('h') | KeyCode::Left => {
                    self.close_detail();
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    self.step_detail_scroll(1);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.step_detail_scroll(-1);
                }
                KeyCode::Enter => return Ok(self.selected_url().map(Action::OpenUrl)),
                _ => {}
            }
            return Ok(None);
        }

        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.select_next();
                Ok(None)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.select_prev();
                Ok(None)
            }
            KeyCode::Char('h') | KeyCode::Left => {
                let changed = self.scroll_left(render::H_SCROLL_STEP);
                Ok(changed.then_some(Action::Render))
            }
            KeyCode::Char('l') | KeyCode::Right => {
                let changed = self.scroll_right(render::H_SCROLL_STEP);
                Ok(changed.then_some(Action::Render))
            }
            KeyCode::Char('c') => Ok(Some(Action::CycleGithubStateFilter)),
            KeyCode::Enter => Ok(self.open_selected_detail()),
            _ => Ok(None),
        }
    }

    fn handle_mouse_event(&mut self, mouse: MouseEvent) -> Result<Option<Action>> {
        let pos = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(arrow) = self.hit_test_h_arrow(pos) {
                    let changed = match arrow {
                        render::HScrollArrow::Left => self.scroll_left(render::H_SCROLL_ARROW_STEP),
                        render::HScrollArrow::Right => {
                            self.scroll_right(render::H_SCROLL_ARROW_STEP)
                        }
                    };
                    return Ok(changed.then_some(Action::Render));
                }

                // When split, only the list half selects rows.
                let click_area = if self.has_detail() {
                    self.list_area
                } else {
                    self.render_area
                };
                if click_area.contains(pos) {
                    let content_y = click_area.y + 1; // +1 for top border
                    let bottom_y = click_area.y + click_area.height.saturating_sub(1);
                    if mouse.row >= content_y && mouse.row < bottom_y {
                        let idx = (mouse.row - content_y) as usize + self.state.offset();
                        if idx < self.rows.len() {
                            // Click the already-selected row to open its detail.
                            if self.state.selected() == Some(idx) {
                                return Ok(self.open_selected_detail());
                            }
                            self.state.select(Some(idx));
                        }
                    }
                }
                Ok(None)
            }
            MouseEventKind::ScrollLeft => {
                if self.has_detail() && self.detail_area.contains(pos) {
                    return Ok(None);
                }
                let changed = self.scroll_left(render::H_SCROLL_STEP);
                Ok(changed.then_some(Action::Render))
            }
            MouseEventKind::ScrollRight => {
                if self.has_detail() && self.detail_area.contains(pos) {
                    return Ok(None);
                }
                let changed = self.scroll_right(render::H_SCROLL_STEP);
                Ok(changed.then_some(Action::Render))
            }
            MouseEventKind::ScrollUp => {
                if self.has_detail() && self.detail_area.contains(pos) {
                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                        return Ok(None);
                    }
                    self.step_detail_scroll(-1);
                } else if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                    let changed = self.scroll_left(render::H_SCROLL_STEP);
                    return Ok(changed.then_some(Action::Render));
                } else if self.has_detail() && !self.list_area.contains(pos) {
                    self.step_detail_scroll(-1);
                } else {
                    self.select_prev();
                }
                Ok(None)
            }
            MouseEventKind::ScrollDown => {
                if self.has_detail() && self.detail_area.contains(pos) {
                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                        return Ok(None);
                    }
                    self.step_detail_scroll(1);
                } else if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                    let changed = self.scroll_right(render::H_SCROLL_STEP);
                    return Ok(changed.then_some(Action::Render));
                } else if self.has_detail() && !self.list_area.contains(pos) {
                    self.step_detail_scroll(1);
                } else {
                    self.select_next();
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn draw(&mut self, frame: &mut Frame, area: Rect) -> Result<()> {
        self.render_area = area;
        if self.has_detail() {
            // A narrow column (horizontal main layout) stacks list over detail;
            // a wide short row splits them side by side. Mirrors the changes
            // panel's diff split.
            let dir = if self.horizontal_layout {
                Direction::Vertical
            } else {
                Direction::Horizontal
            };
            let chunks = Layout::default()
                .direction(dir)
                .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
                .split(area);
            self.draw_list(frame, chunks[0]);
            self.draw_detail(frame, chunks[1]);
        } else {
            self.detail_area = Rect::default();
            self.draw_list(frame, area);
        }
        Ok(())
    }
}

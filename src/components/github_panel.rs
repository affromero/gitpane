use color_eyre::Result;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use std::sync::Arc;

use crate::action::Action;
use crate::components::Component;
use crate::components::scroll_pane::{self, BarColors};
use crate::git::github::{CheckState, GhItem, ItemDetail};
use crate::repo_id::RepoId;
use crate::theme::Theme;

/// Visual section for each source line in the cached GitHub detail text.
#[derive(Clone, Copy)]
enum DetailLineKind {
    Author,
    Body,
    CommentHeader,
    DiffHeader,
    DiffLine,
}

/// One selectable row: either an issue or a pull request.
struct PanelRow {
    is_pr: bool,
    item: GhItem,
}

/// What the panel shows when it has no rows to list.
enum PanelStatus {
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
/// through the `gh` CLI. It is a pure view — [`crate::app::App`] owns the cache
/// and feeds this component on selection change and when a fetch completes.
pub(crate) struct GithubPanel {
    rows: Vec<PanelRow>,
    issue_count: usize,
    pr_count: usize,
    state: ListState,
    repo_name: String,
    repo_id: Option<RepoId>,
    /// Filter label shown in the title ("open" / "all" / "closed").
    state_label: String,
    status: PanelStatus,
    pub focused: bool,
    /// Fed by `App` each frame: split direction follows the main layout.
    pub horizontal_layout: bool,
    render_area: Rect,
    list_area: Rect,
    detail_area: Rect,
    /// Loaded body + comments for the selected item; `Some` opens the detail
    /// pane. `None` with `detail_loading`/`detail_error` covers the in-flight
    /// and failed states.
    detail: Option<ItemDetail>,
    /// Flattened detail text and per-line section tags, built once per loaded item.
    detail_text: Option<(String, Vec<DetailLineKind>)>,
    /// Memoized wrapped-row index for `detail_text`, keyed by `(detail_generation, inner_width)`.
    detail_rows: Option<(u64, u16, scroll_pane::PaneRows)>,
    detail_loading: bool,
    detail_error: Option<String>,
    detail_scroll: u16,
    /// Bumped per detail request so a late `gh view` result is discarded.
    detail_generation: u64,
    theme: Arc<Theme>,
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
        } else if same_repo {
            let idx = prev.map(|i| i.min(self.rows.len() - 1)).unwrap_or(0);
            self.state.select(Some(idx));
        } else {
            self.state.select(Some(0));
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

    /// Whether the detail (body + comments) pane is open — loading, loaded, or
    /// showing a fetch error.
    pub fn has_detail(&self) -> bool {
        self.detail_loading || self.detail.is_some() || self.detail_error.is_some()
    }

    /// The list or detail text under the pointer, excluding either block's border.
    pub(crate) fn text_selection_area(&self, pos: ratatui::layout::Position) -> Option<Rect> {
        [self.list_area, self.detail_area]
            .into_iter()
            .map(crate::components::scroll_pane::bordered_inner)
            .find(|area| area.contains(pos))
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
                self.detail_text = Some(format_detail(&detail));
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

    /// Begin loading the selected item's detail: bump the generation, mark the
    /// pane loading, and return the fetch action for `App` to run.
    fn open_selected_detail(&mut self) -> Option<Action> {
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

    fn ensure_detail_rows(&mut self, pane: Rect) -> bool {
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

    fn row_line<'a>(&self, row: &'a PanelRow) -> Line<'a> {
        let f = &self.theme.file_list;
        let g = &self.theme.graph;
        let r = &self.theme.repo_list;

        let (tag, tag_color) = if row.is_pr {
            if row.item.is_draft {
                ("PR draft ", f.empty_text)
            } else {
                ("PR ", r.ahead)
            }
        } else {
            ("issue ", f.status_modified)
        };

        let date = row
            .item
            .updated_at
            .get(..10)
            .unwrap_or(&row.item.updated_at);

        let mut spans = vec![
            Span::styled(
                format!("#{} ", row.item.number),
                Style::default()
                    .fg(g.commit_id)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(tag, Style::default().fg(tag_color)),
        ];
        // CI/checks glyph for PRs: ✓ green passed, ✗ red failed, ● yellow
        // running. Reuses the file-status palette for consistent semantics.
        if let Some(check) = row.item.checks {
            let (glyph, color) = match check {
                CheckState::Success => ("\u{2713} ", f.status_added),
                CheckState::Failure => ("\u{2717} ", f.status_deleted),
                CheckState::Pending => ("\u{25cf} ", f.status_modified),
            };
            spans.push(Span::styled(glyph, Style::default().fg(color)));
        }
        // Mark non-open rows, visible under the closed/all filter.
        if !row.item.state.eq_ignore_ascii_case("open") {
            let (label, color) = if row.item.state.eq_ignore_ascii_case("merged") {
                ("merged ", f.submodule_path)
            } else {
                ("closed ", r.behind)
            };
            spans.push(Span::styled(label, Style::default().fg(color)));
        }
        spans.push(Span::styled(
            row.item.title.as_str(),
            Style::default().fg(f.regular_path),
        ));
        spans.push(Span::styled(
            format!("  {} \u{00b7} {}", row.item.author, date),
            Style::default().fg(g.time),
        ));
        Line::from(spans)
    }

    fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        self.list_area = area;
        let f = &self.theme.file_list;
        let border_color = if self.focused && !self.has_detail() {
            f.border_focused
        } else {
            f.border_unfocused
        };

        let title = if self.repo_name.is_empty() {
            " GitHub ".to_string()
        } else {
            format!(
                " GitHub \u{2014} {} \u{00b7} {} ({} issues, {} PRs) ",
                self.repo_name, self.state_label, self.issue_count, self.pr_count
            )
        };

        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        if self.rows.is_empty() {
            let msg = match &self.status {
                PanelStatus::Loading => "Loading\u{2026}",
                PanelStatus::NotGithub => "No github.com remote",
                PanelStatus::Error(e) => e.as_str(),
                PanelStatus::Ready => "No matching issues or PRs",
            };
            let paragraph = Paragraph::new(msg)
                .style(Style::default().fg(f.empty_text))
                .block(block);
            frame.render_widget(paragraph, area);
            return;
        }

        let (visible_range, mut local_state) = crate::components::list_viewport_window(
            self.rows.len(),
            block.inner(area),
            &mut self.state,
        );
        let items: Vec<ListItem> = self.rows[visible_range]
            .iter()
            .map(|row| ListItem::new(self.row_line(row)))
            .collect();

        let selection_bg = self.theme.file_list.selection_bg;
        let list = List::new(items).block(block).highlight_style(
            Style::default()
                .bg(selection_bg)
                .add_modifier(Modifier::BOLD),
        );

        frame.render_stateful_widget(list, area, &mut local_state);
    }

    fn draw_detail(&mut self, frame: &mut Frame, area: Rect) {
        self.detail_area = area;
        let f = &self.theme.file_list;
        let g = &self.theme.graph;

        let title = match &self.detail {
            Some(d) => format!(" #{} \u{2014} {} (Esc to close) ", d.number, d.title),
            None => " GitHub item (Esc to close) ".to_string(),
        };
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(f.diff_border));

        if self.detail_loading {
            let paragraph = Paragraph::new(Line::from(Span::styled(
                "Loading\u{2026}",
                Style::default().fg(f.empty_text),
            )))
            .block(block)
            .wrap(Wrap { trim: false });
            frame.render_widget(paragraph, area);
            return;
        }
        if let Some(e) = &self.detail_error {
            let paragraph = Paragraph::new(Line::from(Span::styled(
                e.as_str(),
                Style::default().fg(g.error_text),
            )))
            .block(block)
            .wrap(Wrap { trim: false });
            frame.render_widget(paragraph, area);
            return;
        }
        if !self.ensure_detail_rows(area) {
            frame.render_widget(block, area);
            return;
        }
        let inner = scroll_pane::bordered_inner(area);
        let Some((text, kinds)) = self.detail_text.as_ref() else {
            return;
        };
        let Some((_, _, rows)) = self.detail_rows.as_ref() else {
            return;
        };
        let layout = scroll_pane::pane_scroll_layout(inner, rows, self.detail_scroll);
        let f = &self.theme.file_list;
        let g = &self.theme.graph;
        let lines = scroll_pane::window_lines_indexed(
            text,
            rows.index(),
            layout.gauge.offset(),
            usize::from(layout.content.height),
            |line_idx, line| match kinds.get(line_idx).copied().unwrap_or(DetailLineKind::Body) {
                DetailLineKind::Author => Style::default().fg(g.time),
                DetailLineKind::Body => Style::default().fg(f.regular_path),
                DetailLineKind::CommentHeader => Style::default().fg(g.commit_id),
                DetailLineKind::DiffHeader => Style::default()
                    .fg(f.diff_border)
                    .add_modifier(Modifier::BOLD),
                DetailLineKind::DiffLine => diff_line_style(line, f),
            },
        );
        let colors = BarColors {
            thumb: f.diff_scrollbar_thumb,
            track: f.diff_scrollbar_track,
        };
        let gauge = scroll_pane::render_window_pane(frame, area, block, lines, layout, colors);
        self.detail_scroll = gauge.offset();
    }
}

/// Flatten body, comments, and optional PR diff once so `scroll_pane` can
/// virtualize and index rows without rebuilding lines on every frame.
fn format_detail(d: &ItemDetail) -> (String, Vec<DetailLineKind>) {
    let mut text = String::new();
    let mut kinds = Vec::new();
    let mut push = |line: &str, kind: DetailLineKind| {
        if !kinds.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
        kinds.push(kind);
    };
    push(&format!("@{}", d.author), DetailLineKind::Author);
    push("", DetailLineKind::Body);
    for line in d.body.lines() {
        push(line, DetailLineKind::Body);
    }
    for c in &d.comments {
        push("", DetailLineKind::Body);
        let date = c.created_at.get(..10).unwrap_or(&c.created_at);
        push(
            &format!("\u{2500}\u{2500} @{} \u{00b7} {}", c.author, date),
            DetailLineKind::CommentHeader,
        );
        for line in c.body.lines() {
            push(line, DetailLineKind::Body);
        }
    }
    if let Some(diff) = &d.diff {
        push("", DetailLineKind::Body);
        push(
            "\u{2500}\u{2500} Files changed \u{2500}\u{2500}",
            DetailLineKind::DiffHeader,
        );
        for line in diff.lines() {
            push(line, DetailLineKind::DiffLine);
        }
    }
    if text.ends_with('\n') {
        // `str::lines()` drops a single trailing newline; add one so a final
        // empty separator line keeps a 1:1 index with `kinds`.
        text.push('\n');
    }
    (text, kinds)
}

/// Style one unified-diff line by its prefix (matches the changes panel).
fn diff_line_style(line: &str, f: &crate::theme::FileListTheme) -> Style {
    let color = if line.starts_with("+++")
        || line.starts_with("---")
        || line.starts_with("diff ")
        || line.starts_with("index ")
    {
        f.diff_meta
    } else if line.starts_with('+') {
        f.diff_added
    } else if line.starts_with('-') {
        f.diff_removed
    } else if line.starts_with("@@") {
        f.diff_hunk
    } else {
        f.diff_context
    };
    Style::default().fg(color)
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
            KeyCode::Char('c') => Ok(Some(Action::CycleGithubStateFilter)),
            KeyCode::Enter => Ok(self.open_selected_detail()),
            _ => Ok(None),
        }
    }

    fn handle_mouse_event(&mut self, mouse: MouseEvent) -> Result<Option<Action>> {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let pos = ratatui::layout::Position::new(mouse.column, mouse.row);
                // When split, only the list half selects rows.
                let click_area = if self.has_detail() {
                    self.list_area
                } else {
                    self.render_area
                };
                if click_area.contains(pos) {
                    let content_y = click_area.y + 1; // +1 for border
                    if mouse.row >= content_y {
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
            MouseEventKind::ScrollUp => {
                if self.has_detail() {
                    self.step_detail_scroll(-1);
                } else {
                    self.select_prev();
                }
                Ok(None)
            }
            MouseEventKind::ScrollDown => {
                if self.has_detail() {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn item(n: u64) -> GhItem {
        GhItem {
            number: n,
            title: format!("title {n}"),
            state: "OPEN".into(),
            is_draft: false,
            author: "octocat".into(),
            updated_at: "2026-01-02T03:04:05Z".into(),
            url: format!("https://github.com/o/r/issues/{n}"),
            checks: None,
        }
    }

    fn panel() -> GithubPanel {
        GithubPanel::new(Arc::new(Theme::default()))
    }

    #[test]
    fn pr_row_renders_check_glyph_by_state() {
        let p = panel();
        let glyph_for = |state: Option<CheckState>| -> String {
            let mut item = item(5);
            item.checks = state;
            let row = PanelRow { is_pr: true, item };
            let line = p.row_line(&row);
            line.spans.iter().map(|s| s.content.as_ref()).collect()
        };
        assert!(glyph_for(Some(CheckState::Success)).contains('\u{2713}')); // ✓
        assert!(glyph_for(Some(CheckState::Failure)).contains('\u{2717}')); // ✗
        assert!(glyph_for(Some(CheckState::Pending)).contains('\u{25cf}')); // ●
        // No checks ⇒ none of the glyphs appear.
        let plain = glyph_for(None);
        assert!(
            !plain.contains('\u{2713}')
                && !plain.contains('\u{2717}')
                && !plain.contains('\u{25cf}')
        );
    }

    #[test]
    fn set_data_orders_issues_before_prs_and_counts_each() {
        let mut p = panel();
        p.set_data(vec![item(1), item(2)], vec![item(3)], "repo", "open");
        assert_eq!(p.issue_count, 2);
        assert_eq!(p.pr_count, 1);
        assert_eq!(p.rows.len(), 3);
        assert!(!p.rows[0].is_pr);
        assert!(!p.rows[1].is_pr);
        assert!(p.rows[2].is_pr);
        // Selection lands on the first row; its URL is what Enter would open.
        assert_eq!(
            p.selected_url().as_deref(),
            Some("https://github.com/o/r/issues/1")
        );
    }

    #[test]
    fn selection_persists_on_same_repo_and_resets_on_a_new_one() {
        let mut p = panel();
        p.set_data(vec![item(1), item(2), item(3)], vec![], "repo", "open");
        p.state.select(Some(2));
        p.set_data(vec![item(1), item(2), item(3)], vec![], "repo", "open");
        assert_eq!(p.state.selected(), Some(2), "same repo keeps selection");
        p.set_data(vec![item(9)], vec![], "other", "open");
        assert_eq!(p.state.selected(), Some(0), "new repo resets selection");
    }

    #[test]
    fn empty_result_clears_selection_and_url() {
        let mut p = panel();
        p.set_data(vec![], vec![], "repo", "open");
        assert_eq!(p.state.selected(), None);
        assert!(p.selected_url().is_none());
    }

    #[test]
    fn retargeting_to_a_new_repo_drops_stale_rows() {
        let mut p = panel();
        p.set_data(vec![item(1)], vec![item(2)], "repo", "open");
        p.set_loading("other");
        assert!(p.rows.is_empty(), "loading a new repo clears old rows");
        assert_eq!(p.issue_count, 0);
        assert_eq!(p.pr_count, 0);
    }

    fn detail(n: u64) -> ItemDetail {
        ItemDetail {
            number: n,
            title: format!("title {n}"),
            author: "alice".into(),
            body: "body".into(),
            comments: vec![],
            diff: None,
        }
    }

    #[test]
    fn diff_line_colors_by_prefix() {
        let f = crate::theme::FileListTheme::default();
        // File headers are meta, not additions/removals, despite the +/- prefix.
        let meta = |l: &str| diff_line_style(l, &f).fg.unwrap();
        assert_eq!(meta("+++ b/x"), f.diff_meta);
        assert_eq!(meta("--- a/x"), f.diff_meta);
        assert_eq!(meta("+added"), f.diff_added);
        assert_eq!(meta("-removed"), f.diff_removed);
        assert_eq!(meta("@@ -1 +1 @@"), f.diff_hunk);
        assert_eq!(meta(" context"), f.diff_context);
    }

    #[test]
    fn detail_opens_loads_and_discards_stale_results() {
        let mut p = panel();
        p.set_data(vec![item(1)], vec![], "repo", "open");
        let generation = match p.open_selected_detail().expect("enter yields an action") {
            Action::ShowGithubItem {
                generation, is_pr, ..
            } => {
                assert!(!is_pr, "issue, not PR");
                generation
            }
            other => panic!("expected ShowGithubItem, got {other:?}"),
        };
        assert!(p.has_detail(), "pane is open (loading) once requested");

        // A result from a superseded request is dropped.
        p.set_detail(generation.wrapping_sub(1), Ok(detail(99)));
        assert!(p.detail.is_none(), "stale generation ignored");

        // The current-generation result lands.
        p.set_detail(generation, Ok(detail(1)));
        assert_eq!(p.detail.as_ref().unwrap().number, 1);

        p.close_detail();
        assert!(!p.has_detail(), "closing clears the pane");
    }

    #[test]
    fn closing_detail_rejects_its_pending_response() {
        let mut p = panel();
        p.set_data(vec![item(1)], vec![], "repo", "open");
        let Some(Action::ShowGithubItem { generation, .. }) =
            p.handle_key_event(KeyCode::Enter.into()).unwrap()
        else {
            panic!("expected a detail request")
        };
        p.handle_key_event(KeyCode::Esc.into()).unwrap();
        p.set_detail(generation, Ok(detail(1)));
        assert!(!p.has_detail(), "late response reopened the closed detail");
    }

    #[test]
    fn switching_to_cached_repo_clears_previous_detail() {
        let mut p = panel();
        p.set_data(vec![item(1)], vec![], "first", "open");
        let Some(Action::ShowGithubItem { generation, .. }) =
            p.handle_key_event(KeyCode::Enter.into()).unwrap()
        else {
            panic!("expected a detail request")
        };
        p.set_detail(generation, Ok(detail(1)));
        p.set_data(vec![item(2)], vec![], "second", "open");
        assert!(!p.has_detail(), "new repo retained previous detail");
        assert!(p.selected_url().unwrap().ends_with("/2"));
    }

    #[test]
    fn repositories_with_same_name_reject_previous_detail_responses() {
        let mut p = panel();
        p.set_target(Some(RepoId("/first/repo".into())), "repo", "open");
        p.set_data(vec![item(1)], vec![], "repo", "open");
        let Some(Action::ShowGithubItem { generation, .. }) =
            p.handle_key_event(KeyCode::Enter.into()).unwrap()
        else {
            panic!("expected a detail request")
        };
        p.set_target(Some(RepoId("/second/repo".into())), "repo", "open");
        p.set_data(vec![item(2)], vec![], "repo", "open");
        p.set_detail(generation, Ok(detail(1)));
        assert!(!p.has_detail());
        assert!(p.selected_url().unwrap().ends_with("/2"));
    }

    #[test]
    fn changing_filter_clears_rows_until_matching_results_arrive() {
        let mut p = panel();
        let id = Some(RepoId("/repo".into()));
        p.set_target(id.clone(), "repo", "open");
        p.set_data(vec![item(1)], vec![], "repo", "open");
        p.set_target(id, "repo", "closed");
        p.set_loading("repo");
        assert!(p.selected_url().is_none());
        assert!(p.handle_key_event(KeyCode::Enter.into()).unwrap().is_none());
        p.set_data(vec![item(2)], vec![], "repo", "closed");
        assert!(p.selected_url().unwrap().ends_with("/2"));
    }

    #[test]
    fn failed_refresh_surfaces_error_and_disables_old_rows() {
        let mut p = panel();
        p.set_data(vec![item(1)], vec![], "repo", "open");
        p.set_error("repo", "Authentication failed".into());
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 10)).unwrap();
        terminal.draw(|f| p.draw(f, f.area()).unwrap()).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Authentication failed"));
        assert!(p.selected_url().is_none());
    }

    #[test]
    fn renders_title_and_rows_to_a_buffer() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut p = panel();
        p.set_data(vec![item(1)], vec![item(2)], "myrepo", "open");
        let mut terminal = Terminal::new(TestBackend::new(80, 8)).unwrap();
        terminal
            .draw(|f| {
                p.draw(f, f.area()).unwrap();
            })
            .unwrap();

        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();

        for needle in ["GitHub", "myrepo", "open", "#1", "issue", "#2", "PR"] {
            assert!(
                text.contains(needle),
                "expected {needle:?} in render: {text:?}"
            );
        }
    }

    #[test]
    fn detail_scroll_clamps_to_content_end_and_renders_cached_sections() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut p = panel();
        p.set_data(vec![item(7)], vec![], "repo", "open");
        let Some(Action::ShowGithubItem { generation, .. }) =
            p.handle_key_event(KeyCode::Enter.into()).unwrap()
        else {
            panic!("expected detail request");
        };
        let body = (0..12)
            .map(|i| format!("body line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let item_detail = ItemDetail {
            number: 7,
            title: "long item".into(),
            author: "alice".into(),
            body,
            comments: vec![crate::git::github::GhComment {
                author: "bob".into(),
                body: "looks good".into(),
                created_at: "2026-01-03T00:00:00Z".into(),
            }],
            diff: Some("+added line\n-removed line".into()),
        };
        let (text, kinds) = format_detail(&item_detail);
        assert_eq!(text.lines().count(), kinds.len());

        p.set_detail(generation, Ok(item_detail));
        let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
        terminal.draw(|f| p.draw(f, f.area()).unwrap()).unwrap();
        for _ in 0..200 {
            p.handle_key_event(KeyCode::Char('j').into()).unwrap();
        }
        assert!(
            p.detail_scroll < 30,
            "detail scroll must clamp to content end, got {}",
            p.detail_scroll
        );
        terminal.draw(|f| p.draw(f, f.area()).unwrap()).unwrap();
        let rendered: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(rendered.contains("+added line"));
    }
}

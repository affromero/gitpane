mod activity;
mod detail;
#[cfg(test)]
mod tests;

use color_eyre::Result;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use std::collections::HashSet;
use std::sync::Arc;

use crate::action::{Action, TasksAction};
use crate::components::Component;
use crate::components::scroll_pane;
use crate::repo_id::RepoId;
use crate::session::activity::LiveActivity;
use crate::tasks::{TaskDetail, TaskItem, TaskReadiness};
use crate::theme::Theme;

use activity::{PanelEntry, RenderedRow, format_activity_detail, render_activity_rows};
use detail::{DetailLineKind, format_detail};

enum PanelStatus {
    Ready,
    Loading,
    NoStore,
    Error(String),
}

/// Optional 5th panel showing live process/agent activity (goal, 1-2 live
/// output lines, ASCII progress diagram) and local repository tasks (e.g.
/// Beads `.beads/` or `TASKS.md`).
pub(crate) struct TasksPanel {
    activities: Vec<LiveActivity>,
    items: Vec<TaskItem>,
    provider_name: String,
    selected_entry: Option<PanelEntry>,
    last_focused_activity_handle: Option<String>,
    list_scroll: usize,
    list_max_scroll: usize,
    manual_viewport: bool,
    visible_row_owners: Vec<Option<PanelEntry>>,
    repo_name: String,
    repo_id: Option<RepoId>,
    filter_label: String,
    linked_task_ids: HashSet<String>,
    show_github_switch_hint: bool,
    status: PanelStatus,
    pub focused: bool,
    pub horizontal_layout: bool,
    render_area: Rect,
    list_area: Rect,
    detail_area: Rect,
    detail: Option<TaskDetail>,
    activity_detail_handle: Option<String>,
    detail_text: Option<(String, Vec<DetailLineKind>)>,
    detail_rows: Option<(u64, u16, scroll_pane::PaneRows)>,
    detail_loading: bool,
    detail_error: Option<String>,
    detail_scroll: u16,
    detail_generation: u64,
    dragging_detail_bar: bool,
    theme: Arc<Theme>,
}

impl TasksPanel {
    pub(crate) fn new(theme: Arc<Theme>) -> Self {
        Self {
            activities: Vec::new(),
            items: Vec::new(),
            provider_name: String::new(),
            selected_entry: None,
            last_focused_activity_handle: None,
            list_scroll: 0,
            list_max_scroll: 0,
            manual_viewport: false,
            visible_row_owners: Vec::new(),
            repo_name: String::new(),
            repo_id: None,
            filter_label: "active".to_owned(),
            linked_task_ids: HashSet::new(),
            show_github_switch_hint: false,
            status: PanelStatus::NoStore,
            focused: false,
            horizontal_layout: true,
            render_area: Rect::default(),
            list_area: Rect::default(),
            detail_area: Rect::default(),
            detail: None,
            activity_detail_handle: None,
            detail_text: None,
            detail_rows: None,
            detail_loading: false,
            detail_error: None,
            detail_scroll: 0,
            detail_generation: 0,
            dragging_detail_bar: false,
            theme,
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Arc<Theme>) {
        self.theme = theme;
    }

    pub(crate) fn set_github_switch_hint(&mut self, show: bool) {
        self.show_github_switch_hint = show;
    }

    pub(crate) fn set_linked_task_ids(&mut self, ids: HashSet<String>) {
        self.linked_task_ids = ids;
    }

    pub(crate) fn set_live_activities(
        &mut self,
        activities: Vec<LiveActivity>,
        focused_handle: Option<&str>,
    ) {
        let prev_handle = self.selected_activity_handle().map(str::to_owned);
        let prev_task = self.selected_id().map(str::to_owned);
        self.activities = activities;

        // Follow multiplexer pane focus changes (e.g. clicking between panes in
        // a 2x2 agents grid) without fighting manual navigation while GitPane
        // itself is focused (when `focused_handle` is `None`).
        let mut preferred_handle = prev_handle.as_deref();
        let mut preferred_task = prev_task.as_deref();
        match focused_handle {
            None => {
                self.last_focused_activity_handle = None;
            }
            Some(handle) if self.activities.iter().any(|a| a.handle == handle) => {
                if self.last_focused_activity_handle.as_deref() != Some(handle) {
                    self.last_focused_activity_handle = Some(handle.to_owned());
                    self.manual_viewport = false;
                    preferred_handle = Some(handle);
                    preferred_task = None;
                    if self.activity_detail_handle.is_some()
                        && self.detail.is_none()
                        && !self.detail_loading
                        && self.activity_detail_handle.as_deref() != Some(handle)
                    {
                        self.activity_detail_handle = Some(handle.to_owned());
                        self.detail_scroll = 0;
                    }
                }
            }
            Some(_) => {}
        }

        // Refresh open live-activity detail in place so progress/output stay live.
        if let Some(open_handle) = self.activity_detail_handle.clone() {
            if let Some(act) = self.activities.iter().find(|a| a.handle == open_handle) {
                let next_detail = format_activity_detail(act);
                let text_changed = self
                    .detail_text
                    .as_ref()
                    .is_none_or(|(prev, _)| prev != &next_detail.0);
                if text_changed {
                    self.detail_text = Some(next_detail);
                    self.detail_rows = None;
                    self.detail_generation = self.detail_generation.wrapping_add(1);
                }
            } else {
                self.close_detail();
            }
        }

        self.reconcile_selection(preferred_handle, preferred_task);
    }

    pub(crate) fn set_target(
        &mut self,
        repo_id: Option<RepoId>,
        repo_name: &str,
        filter_label: &str,
    ) {
        let repo_changed = self.repo_id != repo_id;
        let filter_changed = self.filter_label != filter_label;
        self.repo_id = repo_id;
        self.repo_name = repo_name.to_owned();
        self.filter_label = filter_label.to_owned();
        if repo_changed {
            self.activities.clear();
            self.last_focused_activity_handle = None;
        }
        if repo_changed || filter_changed {
            self.items.clear();
            self.list_scroll = 0;
            self.list_max_scroll = 0;
            self.manual_viewport = false;
            self.close_detail();
            self.status = PanelStatus::Loading;
            self.reconcile_selection(None, None);
        }
    }

    pub(crate) fn set_loading(&mut self, repo_name: &str) {
        self.repo_name = repo_name.to_owned();
        self.items.clear();
        self.status = PanelStatus::Loading;
        self.reconcile_selection(
            self.selected_activity_handle()
                .map(str::to_owned)
                .as_deref(),
            None,
        );
    }

    pub(crate) fn set_no_store(&mut self, repo_name: &str) {
        self.repo_name = repo_name.to_owned();
        self.items.clear();
        if self.detail.is_some() {
            self.close_detail();
        }
        self.status = PanelStatus::NoStore;
        self.reconcile_selection(
            self.selected_activity_handle()
                .map(str::to_owned)
                .as_deref(),
            None,
        );
    }

    pub(crate) fn set_error(&mut self, repo_name: &str, message: String) {
        self.repo_name = repo_name.to_owned();
        self.items.clear();
        self.status = PanelStatus::Error(message);
        self.reconcile_selection(
            self.selected_activity_handle()
                .map(str::to_owned)
                .as_deref(),
            None,
        );
    }

    pub(crate) fn set_data(
        &mut self,
        provider: &str,
        items: Vec<TaskItem>,
        repo_name: &str,
        filter_label: &str,
    ) {
        let prev_handle = self.selected_activity_handle().map(str::to_owned);
        let prev_task = self.selected_id().map(str::to_owned);
        self.provider_name = provider.to_owned();
        self.repo_name = repo_name.to_owned();
        self.filter_label = filter_label.to_owned();
        self.items = items;
        self.status = PanelStatus::Ready;
        self.reconcile_selection(prev_handle.as_deref(), prev_task.as_deref());
    }

    fn reconcile_selection(&mut self, prev_handle: Option<&str>, prev_task_id: Option<&str>) {
        let next = if let Some(handle) = prev_handle
            && let Some(pos) = self.activities.iter().position(|a| a.handle == handle)
        {
            Some(PanelEntry::Activity(pos))
        } else if let Some(id) = prev_task_id
            && let Some(pos) = self.items.iter().position(|item| item.id == id)
        {
            Some(PanelEntry::Task(pos))
        } else {
            match self.selected_entry {
                Some(PanelEntry::Activity(idx)) if idx < self.activities.len() => {
                    Some(PanelEntry::Activity(idx))
                }
                Some(PanelEntry::Task(idx)) if idx < self.items.len() => {
                    Some(PanelEntry::Task(idx))
                }
                _ if !self.activities.is_empty() => Some(PanelEntry::Activity(0)),
                _ if !self.items.is_empty() => Some(PanelEntry::Task(0)),
                _ => None,
            }
        };
        self.selected_entry = next;
        if self.selected_activity_handle() != prev_handle || self.selected_id() != prev_task_id {
            self.manual_viewport = false;
        }
    }

    pub(crate) fn selected_activity(&self) -> Option<&LiveActivity> {
        match self.selected_entry {
            Some(PanelEntry::Activity(idx)) => self.activities.get(idx),
            _ => None,
        }
    }

    pub(crate) fn selected_activity_handle(&self) -> Option<&str> {
        self.selected_activity().map(|a| a.handle.as_str())
    }

    pub(crate) fn selected_item(&self) -> Option<&TaskItem> {
        match self.selected_entry {
            Some(PanelEntry::Task(idx)) => self.items.get(idx),
            _ => None,
        }
    }

    pub(crate) fn selected_id(&self) -> Option<&str> {
        self.selected_item().map(|item| item.id.as_str())
    }

    /// Text copied by `y`: task ID on a task row, or goal/live line on an
    /// activity row.
    pub(crate) fn selected_copy_text(&self) -> Option<String> {
        if let Some(id) = self.selected_id() {
            return Some(id.to_owned());
        }
        self.selected_activity().map(|act| {
            act.goal
                .clone()
                .or_else(|| act.now_lines.first().cloned())
                .unwrap_or_else(|| act.app.clone())
        })
    }

    pub(crate) fn has_detail(&self) -> bool {
        self.detail.is_some()
            || self.activity_detail_handle.is_some()
            || self.detail_loading
            || self.detail_error.is_some()
    }

    pub(crate) fn close_detail(&mut self) {
        self.detail = None;
        self.activity_detail_handle = None;
        self.detail_text = None;
        self.detail_rows = None;
        self.detail_loading = false;
        self.detail_error = None;
        self.detail_scroll = 0;
        self.dragging_detail_bar = false;
        self.detail_generation = self.detail_generation.wrapping_add(1);
    }

    pub(crate) fn set_detail_loaded(
        &mut self,
        generation: u64,
        result: Result<TaskDetail, String>,
    ) {
        if generation != self.detail_generation {
            return;
        }
        self.detail_loading = false;
        self.activity_detail_handle = None;
        match result {
            Ok(detail) => {
                self.detail_text = Some(format_detail(&detail));
                self.detail_rows = None;
                self.detail = Some(detail);
                self.detail_error = None;
                self.detail_scroll = 0;
            }
            Err(error) => {
                self.detail = None;
                self.detail_text = None;
                self.detail_rows = None;
                self.detail_error = Some(error);
            }
        }
    }

    pub(crate) fn text_selection_area(&self, position: Position) -> Option<Rect> {
        if self.has_detail() && self.detail_area.contains(position) {
            let inner = scroll_pane::bordered_inner(self.detail_area);
            return inner.contains(position).then_some(inner);
        }
        if self.list_area.contains(position) {
            let inner = scroll_pane::bordered_inner(self.list_area);
            return inner.contains(position).then_some(inner);
        }
        None
    }

    pub(crate) fn is_on_scroll_indicator(&mut self, position: Position) -> bool {
        if !self.has_detail() || !self.detail_area.contains(position) {
            return false;
        }
        if !self.ensure_detail_rows(self.detail_area) {
            return false;
        }
        let inner = scroll_pane::bordered_inner(self.detail_area);
        let Some((_, _, rows)) = self.detail_rows.as_ref() else {
            return false;
        };
        let layout = scroll_pane::pane_scroll_layout(inner, rows, self.detail_scroll);
        layout.bar.is_some_and(|bar| bar.contains(position))
    }

    fn request_selected_detail(&mut self) -> Option<Action> {
        if let Some(act) = self.selected_activity().cloned() {
            if self.activity_detail_handle.as_deref() == Some(act.handle.as_str()) {
                self.close_detail();
            } else {
                self.detail_generation = self.detail_generation.wrapping_add(1);
                self.detail = None;
                self.detail_loading = false;
                self.detail_error = None;
                self.detail_scroll = 0;
                self.detail_rows = None;
                self.detail_text = Some(format_activity_detail(&act));
                self.activity_detail_handle = Some(act.handle);
            }
            return Some(Action::Render);
        }

        let repo_id = self.repo_id.clone()?;
        let id = self.selected_id()?.to_owned();
        if self.detail.as_ref().is_some_and(|d| d.id == id) {
            self.close_detail();
            return Some(Action::Render);
        }
        self.detail_generation = self.detail_generation.wrapping_add(1);
        self.detail = None;
        self.activity_detail_handle = None;
        self.detail_text = None;
        self.detail_rows = None;
        self.detail_error = None;
        self.detail_scroll = 0;
        self.detail_loading = true;
        Some(Action::Tasks(TasksAction::OpenDetail {
            repo_id,
            id,
            generation: self.detail_generation,
        }))
    }

    fn entry_order(&self) -> Vec<PanelEntry> {
        let mut order = Vec::with_capacity(self.activities.len() + self.items.len());
        for idx in 0..self.activities.len() {
            order.push(PanelEntry::Activity(idx));
        }
        for idx in 0..self.items.len() {
            order.push(PanelEntry::Task(idx));
        }
        order
    }

    fn select_next(&mut self) {
        let order = self.entry_order();
        if order.is_empty() {
            return;
        }
        let next = self
            .selected_entry
            .and_then(|cur| order.iter().position(|e| *e == cur))
            .map(|pos| (pos + 1).min(order.len() - 1))
            .unwrap_or(0);
        self.selected_entry = Some(order[next]);
    }

    fn select_prev(&mut self) {
        let order = self.entry_order();
        if order.is_empty() {
            return;
        }
        let prev = self
            .selected_entry
            .and_then(|cur| order.iter().position(|e| *e == cur))
            .map(|pos| pos.saturating_sub(1))
            .unwrap_or(0);
        self.selected_entry = Some(order[prev]);
    }

    pub(super) fn ensure_detail_rows(&mut self, area: Rect) -> bool {
        let Some((text, _)) = self.detail_text.as_ref() else {
            return false;
        };
        let inner = scroll_pane::bordered_inner(area);
        if inner.width == 0 || inner.height == 0 {
            return false;
        }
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

    fn scrub_detail_bar(&mut self, row: u16) -> bool {
        if !self.ensure_detail_rows(self.detail_area) {
            return false;
        }
        let inner = scroll_pane::bordered_inner(self.detail_area);
        let Some((_, _, rows)) = self.detail_rows.as_ref() else {
            return false;
        };
        let layout = scroll_pane::pane_scroll_layout(inner, rows, self.detail_scroll);
        let Some(bar) = layout.bar else {
            return false;
        };
        self.detail_scroll =
            scroll_pane::offset_for_track_row(layout.gauge, bar.height, row.saturating_sub(bar.y));
        true
    }

    fn row_line(&self, item: &TaskItem) -> Line<'static> {
        let r = &self.theme.repo_list;
        let g = &self.theme.graph;
        let f = &self.theme.file_list;

        let glyph_color = match item.readiness {
            TaskReadiness::Ready => r.task_ready,
            TaskReadiness::InProgress => r.task_in_progress,
            TaskReadiness::Blocked => r.task_blocked,
            TaskReadiness::Closed => r.task_closed,
            TaskReadiness::Deferred | TaskReadiness::Other => f.empty_text,
        };
        let mut spans = vec![Span::styled(
            format!("{} ", item.readiness.glyph()),
            Style::default().fg(glyph_color),
        )];
        if let Some(priority) = item.priority {
            let p_color = match priority {
                0 => r.agent_error,
                1 => r.agent_blocked,
                _ => g.time,
            };
            spans.push(Span::styled(
                format!("P{priority} "),
                Style::default().fg(p_color),
            ));
        }
        spans.push(Span::styled(
            format!("{} ", item.id),
            Style::default().fg(g.commit_id),
        ));
        let title_style = if item.readiness == TaskReadiness::Closed {
            Style::default().fg(f.empty_text)
        } else {
            Style::default().fg(f.regular_path)
        };
        spans.push(Span::styled(item.title.clone(), title_style));

        if self.linked_task_ids.contains(&item.id.to_ascii_lowercase()) {
            spans.push(Span::styled(
                " \u{2387}",
                Style::default().fg(r.worktree_count),
            ));
        }

        if item.readiness == TaskReadiness::Blocked && !item.blocked_by.is_empty() {
            spans.push(Span::styled(
                format!(" \u{2190} {}", item.blocked_by.join(",")),
                Style::default().fg(r.agent_blocked),
            ));
        } else if item.dependency_count > 0 && item.readiness == TaskReadiness::Blocked {
            spans.push(Span::styled(
                format!(" ({} blk)", item.dependency_count),
                Style::default().fg(r.agent_blocked),
            ));
        }
        Line::from(spans)
    }

    fn build_title(&self) -> String {
        let switch_hint = if self.show_github_switch_hint {
            " \u{00b7} [=]"
        } else {
            ""
        };
        let live_count = self.activities.len();
        if self.repo_name.is_empty() {
            return if live_count > 0 {
                format!(" Activity ({live_count} live){switch_hint} ")
            } else {
                format!(" Tasks [T]{switch_hint} ")
            };
        }
        let ready = self
            .items
            .iter()
            .filter(|item| item.readiness == TaskReadiness::Ready)
            .count();
        let active = self
            .items
            .iter()
            .filter(|item| item.readiness == TaskReadiness::InProgress)
            .count();
        let provider = if self.provider_name.is_empty() {
            String::new()
        } else {
            format!("{} \u{00b7} ", self.provider_name)
        };

        if live_count > 0 && !self.items.is_empty() {
            format!(
                " Activity & Tasks ({live_count} live \u{00b7} {provider}{} \u{00b7} {ready}R/{active}W){switch_hint} ",
                self.filter_label
            )
        } else if live_count > 0 {
            format!(
                " Activity ({live_count} live \u{00b7} {}){switch_hint} ",
                self.repo_name
            )
        } else {
            format!(
                " Tasks ({provider}{} \u{00b7} {ready}R/{active}W){switch_hint} ",
                self.filter_label
            )
        }
    }

    fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        self.list_area = area;
        self.visible_row_owners.clear();
        let f = &self.theme.file_list;
        let border_color = if self.focused && !self.has_detail() {
            f.border_focused
        } else {
            f.border_unfocused
        };

        let block = Block::default()
            .title(self.build_title())
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        if self.activities.is_empty() && self.items.is_empty() {
            let msg = match &self.status {
                PanelStatus::Loading => "Loading\u{2026}",
                PanelStatus::NoStore => "No live sessions or task store (.beads/ or TASKS.md)",
                PanelStatus::Error(error) => error.as_str(),
                PanelStatus::Ready => "No matching tasks",
            };
            let paragraph = Paragraph::new(msg)
                .style(Style::default().fg(f.empty_text))
                .block(block);
            frame.render_widget(paragraph, area);
            return;
        }

        let inner = block.inner(area);
        let max_width = usize::from(inner.width);
        let compact_now = self.activities.len() > 1 || inner.height < 8;

        let mut rows: Vec<RenderedRow> = Vec::new();
        let card_divider_style = Style::default()
            .fg(f.border_unfocused)
            .add_modifier(Modifier::DIM);
        for (idx, act) in self.activities.iter().enumerate() {
            if idx > 0 {
                rows.push(RenderedRow {
                    line: Line::from(Span::styled(
                        "\u{2500}".repeat(max_width),
                        card_divider_style,
                    )),
                    owner: None,
                    is_header: false,
                });
            }
            rows.extend(render_activity_rows(
                idx,
                act,
                max_width,
                compact_now,
                &self.theme,
            ));
        }
        if !self.activities.is_empty() && !self.items.is_empty() {
            let sep_len = max_width.saturating_sub(10).min(24);
            rows.push(RenderedRow {
                line: Line::from(Span::styled(
                    format!("\u{2500}\u{2500} Tasks {}", "\u{2500}".repeat(sep_len)),
                    Style::default().fg(f.border_unfocused),
                )),
                owner: None,
                is_header: false,
            });
        }
        for (idx, item) in self.items.iter().enumerate() {
            rows.push(RenderedRow {
                line: self.row_line(item),
                owner: Some(PanelEntry::Task(idx)),
                is_header: true,
            });
        }

        let height = usize::from(inner.height);
        if height == 0 {
            frame.render_widget(block, area);
            return;
        }

        // Keep the selected entry's header row inside the viewport unless the
        // user manually scrolled with the mouse wheel.
        if !self.manual_viewport
            && let Some(selected) = self.selected_entry
            && let Some(first_row) = rows
                .iter()
                .position(|r| r.owner == Some(selected) && r.is_header)
        {
            let last_row = rows
                .iter()
                .rposition(|r| r.owner == Some(selected))
                .unwrap_or(first_row);
            if first_row < self.list_scroll {
                self.list_scroll = first_row;
            } else if last_row >= self.list_scroll + height {
                let desired = last_row + 1 - height;
                self.list_scroll = desired.min(first_row);
            }
        }
        let max_scroll = rows.len().saturating_sub(height);
        self.list_max_scroll = max_scroll;
        self.list_scroll = self.list_scroll.min(max_scroll);
        if max_scroll == 0 {
            self.manual_viewport = false;
        }

        let end = (self.list_scroll + height).min(rows.len());
        let highlight_style = Style::default()
            .bg(f.selection_bg)
            .add_modifier(Modifier::BOLD);
        let dim_other_activities = self.activities.len() > 1
            && matches!(self.selected_entry, Some(PanelEntry::Activity(_)));
        let dim_style = Style::default().add_modifier(Modifier::DIM);

        let mut visible_lines: Vec<Line<'static>> = Vec::with_capacity(end - self.list_scroll);
        for row in &rows[self.list_scroll..end] {
            self.visible_row_owners.push(row.owner);
            let mut line = row.line.clone();
            if row.is_header && row.owner.is_some() && row.owner == self.selected_entry {
                line = line.patch_style(highlight_style);
            } else if dim_other_activities
                && matches!(row.owner, Some(PanelEntry::Activity(_)))
                && row.owner != self.selected_entry
            {
                line = line.patch_style(dim_style);
            }
            visible_lines.push(line);
        }

        let paragraph = Paragraph::new(visible_lines).block(block);
        frame.render_widget(paragraph, area);
    }
}

impl Component for TasksPanel {
    fn handle_key_event(&mut self, key: KeyEvent) -> Result<Option<Action>> {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if self.has_detail() {
                    self.detail_scroll = self.detail_scroll.saturating_add(1);
                } else {
                    self.manual_viewport = false;
                    self.select_next();
                }
                Ok(Some(Action::Render))
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.has_detail() {
                    self.detail_scroll = self.detail_scroll.saturating_sub(1);
                } else {
                    self.manual_viewport = false;
                    self.select_prev();
                }
                Ok(Some(Action::Render))
            }
            KeyCode::Enter => Ok(self.request_selected_detail()),
            KeyCode::Esc | KeyCode::Char('q') if self.has_detail() => {
                self.close_detail();
                Ok(Some(Action::Render))
            }
            KeyCode::Char('c') => Ok(Some(Action::Tasks(TasksAction::CycleFilter))),
            KeyCode::Char('w') => {
                let action =
                    self.repo_id
                        .clone()
                        .zip(self.selected_item())
                        .map(|(repo_id, item)| {
                            Action::Tasks(TasksAction::WorkOnSelected {
                                repo_id,
                                id: item.id.clone(),
                                title: item.title.clone(),
                                readiness: item.readiness,
                            })
                        });
                Ok(action)
            }
            _ => Ok(None),
        }
    }

    fn handle_mouse_event(&mut self, mouse: MouseEvent) -> Result<Option<Action>> {
        let pos = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.has_detail() && self.is_on_scroll_indicator(pos) {
                    self.dragging_detail_bar = true;
                    if self.scrub_detail_bar(mouse.row) {
                        return Ok(Some(Action::Render));
                    }
                    return Ok(None);
                }
                if self.list_area.contains(pos) {
                    let inner = scroll_pane::bordered_inner(self.list_area);
                    if inner.contains(pos) {
                        let row_idx = usize::from(mouse.row - inner.y);
                        if let Some(Some(entry)) = self.visible_row_owners.get(row_idx).copied() {
                            self.manual_viewport = false;
                            if self.selected_entry == Some(entry) {
                                return Ok(self.request_selected_detail());
                            }
                            self.selected_entry = Some(entry);
                            return Ok(Some(Action::Render));
                        }
                    }
                }
                Ok(None)
            }
            MouseEventKind::Drag(MouseButton::Left) if self.dragging_detail_bar => {
                if self.scrub_detail_bar(mouse.row) {
                    return Ok(Some(Action::Render));
                }
                Ok(None)
            }
            MouseEventKind::Up(MouseButton::Left) if self.dragging_detail_bar => {
                self.dragging_detail_bar = false;
                Ok(None)
            }
            MouseEventKind::ScrollUp => {
                if self.has_detail() && self.detail_area.contains(pos) {
                    self.detail_scroll = self.detail_scroll.saturating_sub(3);
                } else if self.list_area.contains(pos) {
                    let next = self.list_scroll.saturating_sub(1);
                    if next != self.list_scroll {
                        self.list_scroll = next;
                        self.manual_viewport = true;
                    }
                }
                Ok(Some(Action::Render))
            }
            MouseEventKind::ScrollDown => {
                if self.has_detail() && self.detail_area.contains(pos) {
                    self.detail_scroll = self.detail_scroll.saturating_add(3);
                } else if self.list_area.contains(pos) {
                    let next = (self.list_scroll + 1).min(self.list_max_scroll);
                    if next != self.list_scroll {
                        self.list_scroll = next;
                        self.manual_viewport = true;
                    }
                }
                Ok(Some(Action::Render))
            }
            _ => Ok(None),
        }
    }

    fn cancel_drag(&mut self) {
        self.dragging_detail_bar = false;
    }

    fn draw(&mut self, frame: &mut Frame, area: Rect) -> Result<()> {
        self.render_area = area;
        if self.has_detail() {
            let direction = if self.horizontal_layout {
                Direction::Vertical
            } else {
                Direction::Horizontal
            };
            let chunks = Layout::default()
                .direction(direction)
                .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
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

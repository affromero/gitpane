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
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};
use std::collections::HashSet;
use std::sync::Arc;

use crate::action::{Action, TasksAction};
use crate::components::Component;
use crate::components::scroll_pane;
use crate::repo_id::RepoId;
use crate::tasks::{TaskDetail, TaskItem, TaskReadiness};
use crate::theme::Theme;

use detail::{DetailLineKind, format_detail};

enum PanelStatus {
    Ready,
    Loading,
    NoStore,
    Error(String),
}

/// Optional 4th panel showing local repository tasks (e.g. Beads `.beads/`).
/// Mirrors `GithubPanel`: a pure view fed by `App`'s cached task state.
pub(crate) struct TasksPanel {
    items: Vec<TaskItem>,
    provider_name: String,
    state: ListState,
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
            items: Vec::new(),
            provider_name: String::new(),
            state: ListState::default(),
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

    pub(crate) fn set_target(
        &mut self,
        repo_id: Option<RepoId>,
        repo_name: &str,
        filter_label: &str,
    ) {
        let changed = self.repo_id != repo_id || self.filter_label != filter_label;
        self.repo_id = repo_id;
        self.repo_name = repo_name.to_owned();
        self.filter_label = filter_label.to_owned();
        if changed {
            self.items.clear();
            self.state.select(None);
            self.close_detail();
            self.status = PanelStatus::Loading;
        }
    }

    pub(crate) fn set_loading(&mut self, repo_name: &str) {
        self.repo_name = repo_name.to_owned();
        self.items.clear();
        self.state.select(None);
        self.status = PanelStatus::Loading;
    }

    pub(crate) fn set_no_store(&mut self, repo_name: &str) {
        self.repo_name = repo_name.to_owned();
        self.items.clear();
        self.state.select(None);
        self.close_detail();
        self.status = PanelStatus::NoStore;
    }

    pub(crate) fn set_error(&mut self, repo_name: &str, message: String) {
        self.repo_name = repo_name.to_owned();
        self.items.clear();
        self.state.select(None);
        self.status = PanelStatus::Error(message);
    }

    pub(crate) fn set_data(
        &mut self,
        provider: &str,
        items: Vec<TaskItem>,
        repo_name: &str,
        filter_label: &str,
    ) {
        let selected_id = self.selected_id().map(str::to_owned);
        self.provider_name = provider.to_owned();
        self.repo_name = repo_name.to_owned();
        self.filter_label = filter_label.to_owned();
        self.items = items;
        self.status = PanelStatus::Ready;
        if self.items.is_empty() {
            self.state.select(None);
        } else if let Some(id) = selected_id
            && let Some(pos) = self.items.iter().position(|item| item.id == id)
        {
            self.state.select(Some(pos));
        } else {
            let clamped = self
                .state
                .selected()
                .map(|idx| idx.min(self.items.len() - 1))
                .unwrap_or(0);
            self.state.select(Some(clamped));
        }
    }

    pub(crate) fn selected_item(&self) -> Option<&TaskItem> {
        self.state.selected().and_then(|idx| self.items.get(idx))
    }

    pub(crate) fn selected_id(&self) -> Option<&str> {
        self.selected_item().map(|item| item.id.as_str())
    }

    pub(crate) fn has_detail(&self) -> bool {
        self.detail.is_some() || self.detail_loading || self.detail_error.is_some()
    }

    pub(crate) fn close_detail(&mut self) {
        self.detail = None;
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
        let repo_id = self.repo_id.clone()?;
        let id = self.selected_id()?.to_owned();
        if self.detail.as_ref().is_some_and(|d| d.id == id) {
            self.close_detail();
            return Some(Action::Render);
        }
        self.detail_generation = self.detail_generation.wrapping_add(1);
        self.detail = None;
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

    fn select_next(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let next = self
            .state
            .selected()
            .map(|idx| (idx + 1).min(self.items.len() - 1))
            .unwrap_or(0);
        self.state.select(Some(next));
    }

    fn select_prev(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let prev = self
            .state
            .selected()
            .map(|idx| idx.saturating_sub(1))
            .unwrap_or(0);
        self.state.select(Some(prev));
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

    fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        self.list_area = area;
        let f = &self.theme.file_list;
        let border_color = if self.focused && !self.has_detail() {
            f.border_focused
        } else {
            f.border_unfocused
        };

        let switch_hint = if self.show_github_switch_hint {
            " \u{00b7} [=]"
        } else {
            ""
        };
        let title = if self.repo_name.is_empty() {
            format!(" Tasks [T]{switch_hint} ")
        } else {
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
            format!(
                " Tasks ({provider}{} \u{00b7} {ready}R/{active}W){switch_hint} ",
                self.filter_label
            )
        };

        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        if self.items.is_empty() {
            let msg = match &self.status {
                PanelStatus::Loading => "Loading\u{2026}",
                PanelStatus::NoStore => "No task store detected (.beads/ or TASKS.md)",
                PanelStatus::Error(error) => error.as_str(),
                PanelStatus::Ready => "No matching tasks",
            };
            let paragraph = Paragraph::new(msg)
                .style(Style::default().fg(f.empty_text))
                .block(block);
            frame.render_widget(paragraph, area);
            return;
        }

        let (visible_range, mut local_state) = crate::components::list_viewport_window(
            self.items.len(),
            block.inner(area),
            &mut self.state,
        );
        let items: Vec<ListItem> = self.items[visible_range]
            .iter()
            .map(|item| ListItem::new(self.row_line(item)))
            .collect();

        let list = List::new(items).block(block).highlight_style(
            Style::default()
                .bg(f.selection_bg)
                .add_modifier(Modifier::BOLD),
        );
        frame.render_stateful_widget(list, area, &mut local_state);
    }
}

impl Component for TasksPanel {
    fn handle_key_event(&mut self, key: KeyEvent) -> Result<Option<Action>> {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if self.has_detail() {
                    self.detail_scroll = self.detail_scroll.saturating_add(1);
                } else {
                    self.select_next();
                }
                Ok(Some(Action::Render))
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.has_detail() {
                    self.detail_scroll = self.detail_scroll.saturating_sub(1);
                } else {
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
                        let idx = usize::from(mouse.row - inner.y) + self.state.offset();
                        if idx < self.items.len() {
                            if self.state.selected() == Some(idx) {
                                return Ok(self.request_selected_detail());
                            }
                            self.state.select(Some(idx));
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
                    self.select_prev();
                }
                Ok(Some(Action::Render))
            }
            MouseEventKind::ScrollDown => {
                if self.has_detail() && self.detail_area.contains(pos) {
                    self.detail_scroll = self.detail_scroll.saturating_add(3);
                } else if self.list_area.contains(pos) {
                    self.select_next();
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

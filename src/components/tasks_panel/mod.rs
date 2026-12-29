mod activity;
mod detail;
pub(super) use detail::readiness_caption;
mod render;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_auto;
#[cfg(test)]
mod tests_scroll_detail;

use color_eyre::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Position, Rect},
};
use std::collections::HashMap;
use std::sync::Arc;

use crate::action::{Action, TasksAction};
use crate::components::Component;
use crate::components::scroll_pane;
use crate::repo_id::RepoId;
use crate::session::activity::LiveActivity;
use crate::tasks::{TaskDetail, TaskItem};
use crate::theme::Theme;

use activity::{PanelEntry, format_activity_detail};
use detail::{DetailLineKind, format_detail};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum TaskFetchState {
    #[default]
    Idle,
    Refreshing,
    Failed(String),
}

const H_SCROLL_STEP: u16 = 4;
const H_SCROLL_ARROW_STEP: u16 = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HScrollArrow {
    Left,
    Right,
}

#[derive(Default)]
struct ListViewport {
    area: Rect,
    scroll: usize,
    max_scroll: usize,
    h_scroll: u16,
    max_h_scroll: u16,
    left_arrow: Option<Rect>,
    right_arrow: Option<Rect>,
    manual_viewport: bool,
    visible_row_owners: Vec<Option<PanelEntry>>,
}

impl ListViewport {
    fn reset(&mut self) {
        self.clear_scroll_state(Rect::default());
    }

    fn clear_scroll_state(&mut self, area: Rect) {
        self.area = area;
        self.scroll = 0;
        self.max_scroll = 0;
        self.h_scroll = 0;
        self.max_h_scroll = 0;
        self.left_arrow = None;
        self.right_arrow = None;
        self.manual_viewport = false;
        self.visible_row_owners.clear();
    }

    fn scroll_up(&mut self) -> bool {
        let next = self.scroll.saturating_sub(1);
        if next != self.scroll {
            self.scroll = next;
            self.manual_viewport = true;
            true
        } else {
            false
        }
    }

    fn scroll_down(&mut self) -> bool {
        let next = (self.scroll + 1).min(self.max_scroll);
        if next != self.scroll {
            self.scroll = next;
            self.manual_viewport = true;
            true
        } else {
            false
        }
    }

    fn scroll_left(&mut self, cols: u16) -> bool {
        let next = self.h_scroll.saturating_sub(cols);
        if next != self.h_scroll {
            self.h_scroll = next;
            true
        } else {
            false
        }
    }

    fn scroll_right(&mut self, cols: u16) -> bool {
        let next = self.h_scroll.saturating_add(cols).min(self.max_h_scroll);
        if next != self.h_scroll {
            self.h_scroll = next;
            true
        } else {
            false
        }
    }

    fn hit_test_h_arrow(&self, pos: Position) -> Option<HScrollArrow> {
        if self.left_arrow.is_some_and(|rect| rect.contains(pos)) {
            return Some(HScrollArrow::Left);
        }
        if self.right_arrow.is_some_and(|rect| rect.contains(pos)) {
            return Some(HScrollArrow::Right);
        }
        None
    }

    fn hit_test(&self, pos: Position) -> Option<PanelEntry> {
        if !self.area.contains(pos) {
            return None;
        }
        let inner = scroll_pane::bordered_inner(self.area);
        if !inner.contains(pos) {
            return None;
        }
        let row_idx = usize::from(pos.y - inner.y);
        self.visible_row_owners.get(row_idx).copied().flatten()
    }
}

/// Optional 5th panel showing live process/agent activity (goal, 1-2 live
/// output lines, ASCII progress diagram) and local repository tasks (e.g.
/// Beads `.beads/` or `TASKS.md`). When both sections have content, the panel
/// splits vertically into independently scrollable Activity (~55%) and Tasks
/// (~45%) sub-panes.
pub(crate) struct TasksPanel {
    activities: Vec<LiveActivity>,
    items: Vec<TaskItem>,
    provider_name: Option<String>,
    has_data: bool,
    fetch_state: TaskFetchState,
    forced_open: bool,
    selected_entry: Option<PanelEntry>,
    last_focused_activity_handle: Option<String>,
    activity_view: ListViewport,
    tasks_view: ListViewport,
    repo_name: String,
    repo_id: Option<RepoId>,
    filter_label: String,
    linked_worktrees: HashMap<String, String>,
    show_github_switch_hint: bool,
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
            provider_name: None,
            has_data: false,
            fetch_state: TaskFetchState::Idle,
            forced_open: false,
            selected_entry: None,
            last_focused_activity_handle: None,
            activity_view: ListViewport::default(),
            tasks_view: ListViewport::default(),
            repo_name: String::new(),
            repo_id: None,
            filter_label: "active".to_owned(),
            linked_worktrees: HashMap::new(),
            show_github_switch_hint: false,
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

    pub(crate) fn set_forced_open(&mut self, forced: bool) {
        self.forced_open = forced;
    }

    pub(crate) fn set_linked_worktrees(&mut self, worktrees: HashMap<String, String>) {
        let prev_branch = self.detail.as_ref().and_then(|d| {
            self.linked_worktrees
                .get(&d.id.to_ascii_lowercase())
                .cloned()
        });
        self.linked_worktrees = worktrees;
        if let Some(detail) = self.detail.as_ref() {
            let next_branch = self
                .linked_worktrees
                .get(&detail.id.to_ascii_lowercase())
                .map(String::as_str);
            if prev_branch.as_deref() != next_branch {
                self.detail_text = Some(format_detail(detail, next_branch));
                self.detail_rows = None;
                self.detail_generation = self.detail_generation.wrapping_add(1);
            }
        }
    }

    /// Rebuild cached detail text after the interface language changes. Open
    /// live-activity details are rebuilt by the next `set_live_activities`.
    pub(crate) fn relocalize(&mut self) {
        if let Some(detail) = self.detail.as_ref() {
            let branch = self.linked_branch_for(&detail.id);
            self.detail_text = Some(format_detail(detail, branch));
            self.detail_rows = None;
        }
    }

    fn linked_branch_for(&self, id: &str) -> Option<&str> {
        self.linked_worktrees
            .get(&id.to_ascii_lowercase())
            .map(String::as_str)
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
                    self.activity_view.manual_viewport = false;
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
            self.linked_worktrees.clear();
            self.provider_name = None;
            self.last_focused_activity_handle = None;
            self.activity_view.reset();
        }
        if repo_changed || filter_changed {
            self.items.clear();
            self.has_data = false;
            self.fetch_state = TaskFetchState::Idle;
            self.tasks_view.reset();
            if self.activities.is_empty() {
                self.activity_view.reset();
            }
            self.close_detail();
            self.reconcile_selection(None, None);
        }
    }

    pub(crate) fn apply_snapshot(
        &mut self,
        provider: Option<&str>,
        repo_name: &str,
        filter_label: &str,
        data: Option<Vec<TaskItem>>,
        fetch_state: TaskFetchState,
    ) {
        let prev_handle = self.selected_activity_handle().map(str::to_owned);
        let prev_task = self.selected_id().map(str::to_owned);
        self.repo_name = repo_name.to_owned();
        self.filter_label = filter_label.to_owned();
        self.provider_name = provider.filter(|p| !p.is_empty()).map(str::to_owned);
        match data {
            Some(items) => {
                self.items = items;
                self.has_data = true;
                self.fetch_state = fetch_state;
            }
            None => {
                self.items.clear();
                self.has_data = false;
                if self.provider_name.is_none() && !matches!(fetch_state, TaskFetchState::Failed(_))
                {
                    if self.detail.is_some() {
                        self.close_detail();
                    }
                    self.fetch_state = TaskFetchState::Idle;
                } else {
                    self.fetch_state = fetch_state;
                }
            }
        }
        self.reconcile_selection(prev_handle.as_deref(), prev_task.as_deref());
    }

    #[cfg(test)]
    pub(crate) fn set_data(
        &mut self,
        provider: &str,
        items: Vec<TaskItem>,
        repo_name: &str,
        filter_label: &str,
    ) {
        self.apply_snapshot(
            Some(provider),
            repo_name,
            filter_label,
            Some(items),
            TaskFetchState::Idle,
        );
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
        if self.selected_activity_handle() != prev_handle {
            self.activity_view.manual_viewport = false;
        }
        if self.selected_id() != prev_task_id {
            self.tasks_view.manual_viewport = false;
            if self.activities.is_empty() {
                self.activity_view.manual_viewport = false;
            }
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

    /// Text copied by `y`: task ID on a task row, or thread name, goal, or live
    /// line on an activity row.
    pub(crate) fn selected_copy_text(&self) -> Option<String> {
        if let Some(id) = self.selected_id() {
            return Some(id.to_owned());
        }
        self.selected_activity().map(|act| {
            act.thread
                .as_ref()
                .and_then(|thread| thread.title.clone())
                .or_else(|| act.goal.clone())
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
                let linked_branch = self.linked_branch_for(&detail.id);
                self.detail_text = Some(format_detail(&detail, linked_branch));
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
        if self.activity_view.area.contains(position) {
            let inner = scroll_pane::bordered_inner(self.activity_view.area);
            return inner.contains(position).then_some(inner);
        }
        if self.tasks_view.area.contains(position) {
            let inner = scroll_pane::bordered_inner(self.tasks_view.area);
            return inner.contains(position).then_some(inner);
        }
        None
    }

    fn is_on_h_scroll_arrow(&self, position: Position) -> bool {
        self.activity_view.hit_test_h_arrow(position).is_some()
            || self.tasks_view.hit_test_h_arrow(position).is_some()
    }

    fn is_on_detail_scrollbar(&mut self, position: Position) -> bool {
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

    pub(crate) fn is_on_scroll_indicator(&mut self, position: Position) -> bool {
        self.is_on_h_scroll_arrow(position) || self.is_on_detail_scrollbar(position)
    }

    fn active_list_viewport_mut(&mut self) -> &mut ListViewport {
        if self.tasks_view.area.width > 0
            && matches!(self.selected_entry, Some(PanelEntry::Task(_)))
        {
            &mut self.tasks_view
        } else {
            &mut self.activity_view
        }
    }

    fn horizontal_scroll_at(&mut self, pos: Position, right: bool, cols: u16) -> bool {
        let view = if self.activity_view.area.contains(pos) {
            &mut self.activity_view
        } else if self.tasks_view.area.contains(pos) {
            &mut self.tasks_view
        } else {
            return false;
        };
        if right {
            view.scroll_right(cols)
        } else {
            view.scroll_left(cols)
        }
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
}

impl Component for TasksPanel {
    fn handle_key_event(&mut self, key: KeyEvent) -> Result<Option<Action>> {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if self.has_detail() {
                    self.detail_scroll = self.detail_scroll.saturating_add(1);
                } else {
                    self.activity_view.manual_viewport = false;
                    self.tasks_view.manual_viewport = false;
                    self.select_next();
                }
                Ok(Some(Action::Render))
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.has_detail() {
                    self.detail_scroll = self.detail_scroll.saturating_sub(1);
                } else {
                    self.activity_view.manual_viewport = false;
                    self.tasks_view.manual_viewport = false;
                    self.select_prev();
                }
                Ok(Some(Action::Render))
            }
            KeyCode::Char('h') | KeyCode::Left => {
                let changed = self.active_list_viewport_mut().scroll_left(H_SCROLL_STEP);
                Ok(changed.then_some(Action::Render))
            }
            KeyCode::Char('l') | KeyCode::Right => {
                let changed = self.active_list_viewport_mut().scroll_right(H_SCROLL_STEP);
                Ok(changed.then_some(Action::Render))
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
                if let Some(arrow) = self.activity_view.hit_test_h_arrow(pos) {
                    let changed = match arrow {
                        HScrollArrow::Left => self.activity_view.scroll_left(H_SCROLL_ARROW_STEP),
                        HScrollArrow::Right => self.activity_view.scroll_right(H_SCROLL_ARROW_STEP),
                    };
                    return Ok(changed.then_some(Action::Render));
                }
                if let Some(arrow) = self.tasks_view.hit_test_h_arrow(pos) {
                    let changed = match arrow {
                        HScrollArrow::Left => self.tasks_view.scroll_left(H_SCROLL_ARROW_STEP),
                        HScrollArrow::Right => self.tasks_view.scroll_right(H_SCROLL_ARROW_STEP),
                    };
                    return Ok(changed.then_some(Action::Render));
                }
                if self.has_detail() && self.is_on_detail_scrollbar(pos) {
                    self.dragging_detail_bar = true;
                    if self.scrub_detail_bar(mouse.row) {
                        return Ok(Some(Action::Render));
                    }
                    return Ok(None);
                }
                if let Some(entry) = self.activity_view.hit_test(pos) {
                    self.activity_view.manual_viewport = false;
                    if self.selected_entry == Some(entry) {
                        return Ok(self.request_selected_detail().or(Some(Action::Render)));
                    }
                    self.selected_entry = Some(entry);
                    if self.has_detail() {
                        return Ok(self.request_selected_detail().or(Some(Action::Render)));
                    }
                    return Ok(Some(Action::Render));
                }
                if let Some(entry) = self.tasks_view.hit_test(pos) {
                    self.tasks_view.manual_viewport = false;
                    if self.selected_entry == Some(entry) {
                        return Ok(self.request_selected_detail().or(Some(Action::Render)));
                    }
                    self.selected_entry = Some(entry);
                    if self.has_detail() {
                        return Ok(self.request_selected_detail().or(Some(Action::Render)));
                    }
                    return Ok(Some(Action::Render));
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
            MouseEventKind::ScrollLeft => {
                let changed = self.horizontal_scroll_at(pos, false, H_SCROLL_STEP);
                Ok(changed.then_some(Action::Render))
            }
            MouseEventKind::ScrollRight => {
                let changed = self.horizontal_scroll_at(pos, true, H_SCROLL_STEP);
                Ok(changed.then_some(Action::Render))
            }
            MouseEventKind::ScrollUp => {
                if self.has_detail() && self.detail_area.contains(pos) {
                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                        return Ok(None);
                    }
                    self.detail_scroll = self.detail_scroll.saturating_sub(3);
                } else if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                    let changed = self.horizontal_scroll_at(pos, false, H_SCROLL_STEP);
                    return Ok(changed.then_some(Action::Render));
                } else if self.activity_view.area.contains(pos) {
                    self.activity_view.scroll_up();
                } else if self.tasks_view.area.contains(pos) {
                    self.tasks_view.scroll_up();
                }
                Ok(Some(Action::Render))
            }
            MouseEventKind::ScrollDown => {
                if self.has_detail() && self.detail_area.contains(pos) {
                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                        return Ok(None);
                    }
                    self.detail_scroll = self.detail_scroll.saturating_add(3);
                } else if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                    let changed = self.horizontal_scroll_at(pos, true, H_SCROLL_STEP);
                    return Ok(changed.then_some(Action::Render));
                } else if self.activity_view.area.contains(pos) {
                    self.activity_view.scroll_down();
                } else if self.tasks_view.area.contains(pos) {
                    self.tasks_view.scroll_down();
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

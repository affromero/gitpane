use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::tasks::{TaskItem, TaskReadiness};

use super::activity::{PanelEntry, RenderedRow, render_activity_rows};
use super::{ListViewport, TaskFetchState, TasksPanel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TasksSectionMode {
    Hidden,
    CompactStrip,
    Expanded,
}

impl TasksPanel {
    fn tasks_section_mode(&self) -> TasksSectionMode {
        let has_store = self.provider_name.is_some();
        let has_error = matches!(self.fetch_state, TaskFetchState::Failed(_));
        if !has_store && self.items.is_empty() && !has_error {
            return TasksSectionMode::Hidden;
        }
        if !self.items.is_empty()
            || self.forced_open
            || self.filter_label != "active"
            || self.detail.is_some()
            || (self.focused && matches!(self.selected_entry, Some(PanelEntry::Task(_))))
        {
            TasksSectionMode::Expanded
        } else {
            TasksSectionMode::CompactStrip
        }
    }

    fn has_tasks_section(&self) -> bool {
        self.tasks_section_mode() != TasksSectionMode::Hidden
    }

    fn is_stale(&self) -> bool {
        self.has_data && matches!(self.fetch_state, TaskFetchState::Failed(_))
    }

    fn provider_prefix(&self) -> String {
        self.provider_name
            .as_deref()
            .map(|p| format!("{p} \u{00b7} "))
            .unwrap_or_default()
    }

    fn task_counts(&self) -> (usize, usize) {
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
        (ready, active)
    }

    pub(super) fn row_line(&self, item: &TaskItem) -> Line<'static> {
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

        if self
            .linked_worktrees
            .contains_key(&item.id.to_ascii_lowercase())
        {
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

    fn switch_hint(&self) -> &'static str {
        if self.show_github_switch_hint {
            " \u{00b7} [=]"
        } else {
            ""
        }
    }

    /// Entries with a known pane or state; notices about unknowns do not count.
    fn live_count(&self) -> usize {
        self.activities.iter().filter(|a| a.is_live()).count()
    }

    fn build_activity_title(&self) -> String {
        let switch_hint = self.switch_hint();
        let live_count = self.live_count();
        if self.repo_name.is_empty() {
            format!(" Activity ({live_count} live){switch_hint} ")
        } else {
            format!(
                " Activity ({live_count} live \u{00b7} {}){switch_hint} ",
                self.repo_name
            )
        }
    }

    fn build_tasks_title(&self, include_switch_hint: bool) -> String {
        let switch_hint = if include_switch_hint {
            self.switch_hint()
        } else {
            ""
        };
        if self.repo_name.is_empty() {
            return format!(" Tasks [T]{switch_hint} ");
        }
        let provider = self.provider_prefix();
        if !self.has_data {
            return match &self.fetch_state {
                TaskFetchState::Failed(_) => format!(" Tasks ({provider}error){switch_hint} "),
                TaskFetchState::Refreshing => {
                    format!(" Tasks ({provider}loading\u{2026}){switch_hint} ")
                }
                TaskFetchState::Idle if self.provider_name.is_some() => {
                    format!(" Tasks ({provider}loading\u{2026}){switch_hint} ")
                }
                TaskFetchState::Idle => format!(" Tasks ({}){switch_hint} ", self.filter_label),
            };
        }
        let (ready, active) = self.task_counts();
        let stale = if self.is_stale() {
            " \u{00b7} stale"
        } else {
            ""
        };
        format!(
            " Tasks ({provider}{} \u{00b7} {ready}R/{active}W{stale}){switch_hint} ",
            self.filter_label
        )
    }

    fn build_combined_title(&self) -> String {
        let has_activities = !self.activities.is_empty();
        let switch_hint = self.switch_hint();
        let live_count = self.live_count();
        if self.repo_name.is_empty() {
            return if has_activities {
                format!(" Activity ({live_count} live){switch_hint} ")
            } else {
                format!(" Tasks [T]{switch_hint} ")
            };
        }
        if has_activities && self.has_tasks_section() {
            let provider = self.provider_prefix();
            if !self.has_data {
                let state_tag = match &self.fetch_state {
                    TaskFetchState::Failed(_) => "error",
                    _ => "loading\u{2026}",
                };
                return format!(
                    " Activity & Tasks ({live_count} live \u{00b7} {provider}{state_tag}){switch_hint} "
                );
            }
            let (ready, active) = self.task_counts();
            let stale = if self.is_stale() {
                " \u{00b7} stale"
            } else {
                ""
            };
            format!(
                " Activity & Tasks ({live_count} live \u{00b7} {provider}{} \u{00b7} {ready}R/{active}W{stale}){switch_hint} ",
                self.filter_label
            )
        } else if has_activities {
            self.build_activity_title()
        } else {
            self.build_tasks_title(true)
        }
    }

    fn build_activity_rows(&self, max_width: usize, inner_height: u16) -> Vec<RenderedRow> {
        let f = &self.theme.file_list;
        let compact_now = self.activities.len() > 1 || inner_height < 5;
        let card_divider_style = Style::default()
            .fg(f.border_unfocused)
            .add_modifier(Modifier::DIM);
        let cards: Vec<Vec<RenderedRow>> = self
            .activities
            .iter()
            .enumerate()
            .map(|(idx, act)| render_activity_rows(idx, act, max_width, compact_now, &self.theme))
            .collect();
        let divider_width = cards
            .iter()
            .flatten()
            .map(|row| row.line.width())
            .max()
            .unwrap_or(0)
            .max(max_width);
        let mut rows: Vec<RenderedRow> = Vec::new();
        for (idx, card_rows) in cards.into_iter().enumerate() {
            if idx > 0 {
                rows.push(RenderedRow {
                    line: Line::from(Span::styled(
                        "\u{2500}".repeat(divider_width),
                        card_divider_style,
                    )),
                    owner: None,
                    is_header: false,
                });
            }
            rows.extend(card_rows);
        }
        rows
    }

    fn build_task_rows(&self) -> Vec<RenderedRow> {
        self.items
            .iter()
            .enumerate()
            .map(|(idx, item)| RenderedRow {
                line: self.row_line(item),
                owner: Some(PanelEntry::Task(idx)),
                is_header: true,
            })
            .collect()
    }

    pub(super) fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        self.list_area = area;
        let has_activities = !self.activities.is_empty();
        let mode = self.tasks_section_mode();

        if has_activities {
            match mode {
                TasksSectionMode::Expanded if area.height >= 6 => {
                    let max_tasks = ((u32::from(area.height) * 45) / 100).max(3) as u16;
                    let desired_tasks = (self.items.len().max(1) as u16).saturating_add(2);
                    let tasks_height = desired_tasks
                        .min(max_tasks)
                        .min(area.height.saturating_sub(3))
                        .max(3);
                    let chunks = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([Constraint::Min(3), Constraint::Length(tasks_height)])
                        .split(area);
                    self.draw_activity_subpane(frame, chunks[0]);
                    self.draw_tasks_subpane(frame, chunks[1]);
                }
                TasksSectionMode::CompactStrip if area.height >= 4 => {
                    let chunks = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([Constraint::Min(3), Constraint::Length(1)])
                        .split(area);
                    self.draw_activity_subpane(frame, chunks[0]);
                    self.draw_tasks_strip(frame, chunks[1]);
                }
                _ => {
                    self.tasks_view.reset();
                    self.draw_single_pane(frame, area);
                }
            }
        } else {
            self.tasks_view.reset();
            self.draw_single_pane(frame, area);
        }
    }

    fn draw_tasks_strip(&mut self, frame: &mut Frame, area: Rect) {
        self.tasks_view.clear_scroll_state(area);
        let f = &self.theme.file_list;
        let r = &self.theme.repo_list;
        let rule_style = Style::default().fg(f.border_unfocused);
        let label_style = Style::default().fg(f.empty_text);
        let provider = self.provider_prefix();

        let mut spans: Vec<Span<'static>> = vec![Span::styled("\u{2500} ", rule_style)];
        if !self.has_data {
            match &self.fetch_state {
                TaskFetchState::Failed(err) => {
                    let summary = err.lines().next().unwrap_or("Refresh failed").trim();
                    let head = match self.provider_name.as_deref() {
                        Some(p) => format!("Tasks ({p}) \u{00b7} "),
                        None => "Tasks \u{00b7} ".to_owned(),
                    };
                    spans.push(Span::styled(head, label_style));
                    spans.push(Span::styled(
                        format!("! {summary}"),
                        Style::default().fg(r.agent_blocked),
                    ));
                }
                TaskFetchState::Refreshing | TaskFetchState::Idle => {
                    spans.push(Span::styled(
                        format!("Tasks ({provider}loading\u{2026})"),
                        label_style,
                    ));
                }
            }
        } else {
            let (ready, active) = self.task_counts();
            spans.push(Span::styled(
                format!(
                    "Tasks ({provider}{} \u{00b7} {ready}R/{active}W",
                    self.filter_label
                ),
                label_style,
            ));
            if self.is_stale() {
                spans.push(Span::styled(
                    " \u{00b7} stale",
                    Style::default().fg(r.agent_blocked),
                ));
            }
            spans.push(Span::styled(") \u{00b7} No active tasks", label_style));
        }

        let used_width: usize = spans.iter().map(Span::width).sum();
        let total_width = usize::from(area.width);
        if total_width > used_width + 1 {
            spans.push(Span::styled(
                format!(" {}", "\u{2500}".repeat(total_width - used_width - 1)),
                rule_style,
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn draw_activity_subpane(&mut self, frame: &mut Frame, area: Rect) {
        let f = &self.theme.file_list;
        let active_pane = self.focused
            && !self.has_detail()
            && !matches!(self.selected_entry, Some(PanelEntry::Task(_)));
        let border_color = if active_pane {
            f.border_focused
        } else {
            f.border_unfocused
        };
        let block = Block::default()
            .title(self.build_activity_title())
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));
        let inner = block.inner(area);
        let rows = self.build_activity_rows(usize::from(inner.width), inner.height);
        let style = ViewportStyle {
            selected_entry: self.selected_entry,
            dim_other_activities: self.activities.len() > 1
                && matches!(self.selected_entry, Some(PanelEntry::Activity(_))),
            selection_bg: self.theme.file_list.selection_bg,
            arrow_fg: self.theme.file_list.border_focused,
        };
        render_rows_into_viewport(frame, area, block, &rows, style, &mut self.activity_view);
    }

    fn empty_tasks_message(&self, combined_empty: bool) -> &str {
        if self.has_data {
            return "No matching tasks";
        }
        if let TaskFetchState::Failed(error) = &self.fetch_state {
            return error.as_str();
        }
        if self.provider_name.is_some() || matches!(self.fetch_state, TaskFetchState::Refreshing) {
            return "Loading\u{2026}";
        }
        if combined_empty {
            "No live sessions or task store (.beads/ or TASKS.md)"
        } else {
            "No task store (.beads/ or TASKS.md)"
        }
    }

    fn draw_tasks_subpane(&mut self, frame: &mut Frame, area: Rect) {
        let f = &self.theme.file_list;
        let active_pane = self.focused
            && !self.has_detail()
            && matches!(self.selected_entry, Some(PanelEntry::Task(_)));
        let border_color = if active_pane {
            f.border_focused
        } else {
            f.border_unfocused
        };
        let block = Block::default()
            .title(self.build_tasks_title(false))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        if self.items.is_empty() {
            self.tasks_view.clear_scroll_state(area);
            let msg = self.empty_tasks_message(false);
            let paragraph = Paragraph::new(msg)
                .style(Style::default().fg(f.empty_text))
                .block(block);
            frame.render_widget(paragraph, area);
            return;
        }

        let rows = self.build_task_rows();
        let style = ViewportStyle {
            selected_entry: self.selected_entry,
            dim_other_activities: false,
            selection_bg: self.theme.file_list.selection_bg,
            arrow_fg: self.theme.file_list.border_focused,
        };
        render_rows_into_viewport(frame, area, block, &rows, style, &mut self.tasks_view);
    }

    fn draw_single_pane(&mut self, frame: &mut Frame, area: Rect) {
        let f = &self.theme.file_list;
        let border_color = if self.focused && !self.has_detail() {
            f.border_focused
        } else {
            f.border_unfocused
        };
        let block = Block::default()
            .title(self.build_combined_title())
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        if self.activities.is_empty() && self.items.is_empty() {
            self.activity_view.clear_scroll_state(area);
            let msg = self.empty_tasks_message(true);
            let paragraph = Paragraph::new(msg)
                .style(Style::default().fg(f.empty_text))
                .block(block);
            frame.render_widget(paragraph, area);
            return;
        }

        let inner = block.inner(area);
        let max_width = usize::from(inner.width);
        let mut rows = self.build_activity_rows(max_width, inner.height);
        let task_rows = self.build_task_rows();
        if !self.activities.is_empty() && !task_rows.is_empty() {
            let content_width = rows
                .iter()
                .chain(task_rows.iter())
                .map(|row| row.line.width())
                .max()
                .unwrap_or(0)
                .max(max_width);
            let sep_len = content_width.saturating_sub(9);
            rows.push(RenderedRow {
                line: Line::from(Span::styled(
                    format!("\u{2500}\u{2500} Tasks {}", "\u{2500}".repeat(sep_len)),
                    Style::default().fg(f.border_unfocused),
                )),
                owner: None,
                is_header: false,
            });
        }
        rows.extend(task_rows);

        let style = ViewportStyle {
            selected_entry: self.selected_entry,
            dim_other_activities: self.activities.len() > 1
                && matches!(self.selected_entry, Some(PanelEntry::Activity(_))),
            selection_bg: self.theme.file_list.selection_bg,
            arrow_fg: self.theme.file_list.border_focused,
        };
        render_rows_into_viewport(frame, area, block, &rows, style, &mut self.activity_view);
    }
}

struct ViewportStyle {
    selected_entry: Option<PanelEntry>,
    dim_other_activities: bool,
    selection_bg: ratatui::style::Color,
    arrow_fg: ratatui::style::Color,
}

fn render_rows_into_viewport(
    frame: &mut Frame,
    area: Rect,
    mut block: Block<'_>,
    rows: &[RenderedRow],
    style: ViewportStyle,
    view: &mut ListViewport,
) {
    view.area = area;
    view.visible_row_owners.clear();
    view.left_arrow = None;
    view.right_arrow = None;
    let inner = block.inner(area);
    let height = usize::from(inner.height);
    if height == 0 {
        view.clear_scroll_state(area);
        frame.render_widget(block, area);
        return;
    }

    // Keep the selected entry's header row inside its viewport unless the
    // user manually scrolled this viewport with the mouse wheel.
    if !view.manual_viewport
        && let Some(selected) = style.selected_entry
        && let Some(first_row) = rows
            .iter()
            .position(|r| r.owner == Some(selected) && r.is_header)
    {
        let last_row = rows
            .iter()
            .rposition(|r| r.owner == Some(selected))
            .unwrap_or(first_row);
        if first_row < view.scroll {
            view.scroll = first_row;
        } else if last_row >= view.scroll + height {
            let desired = last_row + 1 - height;
            view.scroll = desired.min(first_row);
        }
    }
    let max_scroll = rows.len().saturating_sub(height);
    view.max_scroll = max_scroll;
    view.scroll = view.scroll.min(max_scroll);
    if max_scroll == 0 {
        view.manual_viewport = false;
    }

    let max_line_width = rows.iter().map(|row| row.line.width()).max().unwrap_or(0);
    let max_h_scroll = max_line_width
        .saturating_sub(usize::from(inner.width))
        .min(usize::from(u16::MAX)) as u16;
    view.max_h_scroll = max_h_scroll;
    view.h_scroll = view.h_scroll.min(max_h_scroll);

    if max_h_scroll > 0 && area.height >= 2 {
        let bottom_y = area.y + area.height - 1;
        let show_left = view.h_scroll > 0;
        let show_right = view.h_scroll < max_h_scroll;
        let inner_w = area.width.saturating_sub(2);
        let arrow_style = Style::default()
            .fg(style.arrow_fg)
            .add_modifier(Modifier::BOLD);
        // Keep arrows strictly inside `area.x + 1 .. area.right() - 1` so the
        // outer panel seam renderer never overwrites them and left/right arrows
        // never overlap on narrow columns.
        if show_left && show_right {
            if inner_w >= 6 {
                block = block
                    .title_bottom(
                        Line::from(Span::styled(" \u{2039} ", arrow_style)).left_aligned(),
                    )
                    .title_bottom(
                        Line::from(Span::styled(" \u{203a} ", arrow_style)).right_aligned(),
                    );
                view.left_arrow = Some(Rect::new(area.x + 1, bottom_y, 3, 1));
                view.right_arrow = Some(Rect::new(area.right() - 4, bottom_y, 3, 1));
            }
        } else if show_left && inner_w >= 3 {
            block = block
                .title_bottom(Line::from(Span::styled(" \u{2039} ", arrow_style)).left_aligned());
            view.left_arrow = Some(Rect::new(area.x + 1, bottom_y, 3, 1));
        } else if show_right && inner_w >= 3 {
            block = block
                .title_bottom(Line::from(Span::styled(" \u{203a} ", arrow_style)).right_aligned());
            view.right_arrow = Some(Rect::new(area.right() - 4, bottom_y, 3, 1));
        }
    }

    let end = (view.scroll + height).min(rows.len());
    let highlight_style = Style::default()
        .bg(style.selection_bg)
        .add_modifier(Modifier::BOLD);
    let dim_style = Style::default().add_modifier(Modifier::DIM);

    let mut visible_lines: Vec<Line<'static>> = Vec::with_capacity(end - view.scroll);
    let mut selected_visual_row: Option<usize> = None;
    for (visual_idx, row) in rows[view.scroll..end].iter().enumerate() {
        view.visible_row_owners.push(row.owner);
        let mut line = row.line.clone();
        if row.is_header && row.owner.is_some() && row.owner == style.selected_entry {
            line = line.patch_style(highlight_style);
            selected_visual_row = Some(visual_idx);
        } else if style.dim_other_activities
            && matches!(row.owner, Some(PanelEntry::Activity(_)))
            && row.owner != style.selected_entry
        {
            line = line.patch_style(dim_style);
        }
        scroll_row(&mut line, usize::from(view.h_scroll));
        visible_lines.push(line);
    }

    let paragraph = Paragraph::new(visible_lines).block(block);
    frame.render_widget(paragraph, area);

    // Keep the selected row highlight spanning the inner width even when a
    // shorter row is scrolled horizontally past its own text.
    if let Some(visual_idx) = selected_visual_row {
        let y = inner.y + visual_idx as u16;
        let buf = frame.buffer_mut();
        for x in inner.x..inner.right() {
            buf[(x, y)].set_bg(style.selection_bg);
        }
    }
}

/// Paragraph's horizontal scroll keeps a wide grapheme when the viewport
/// starts inside it. Leave its remaining cells blank so the end of a thread
/// label stays reachable at the maximum scroll offset.
fn scroll_row(line: &mut Line<'_>, mut columns: usize) {
    if columns == 0 {
        return;
    }
    line.spans.retain_mut(|span| {
        if columns == 0 {
            return true;
        }
        let width = span.width();
        if columns >= width {
            columns -= width;
            return false;
        }
        let mut visible = String::new();
        for grapheme in span.styled_graphemes(Style::default()) {
            if columns == 0 {
                visible.push_str(grapheme.symbol);
                continue;
            }
            let cells = crate::text_width::width(grapheme.symbol);
            visible.extend(std::iter::repeat_n(' ', cells.saturating_sub(columns)));
            columns = columns.saturating_sub(cells);
        }
        span.content = visible.into();
        true
    });
}

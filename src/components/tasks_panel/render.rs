use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::tasks::{TaskItem, TaskReadiness};

use super::activity::{PanelEntry, RenderedRow, render_activity_rows};
use super::{ListViewport, PanelStatus, TasksPanel};

impl TasksPanel {
    fn has_tasks_section(&self) -> bool {
        !self.items.is_empty()
            || matches!(self.status, PanelStatus::Error(_))
            || (matches!(self.status, PanelStatus::Ready) && !self.provider_name.is_empty())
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

    fn switch_hint(&self) -> &'static str {
        if self.show_github_switch_hint {
            " \u{00b7} [=]"
        } else {
            ""
        }
    }

    fn build_activity_title(&self) -> String {
        let switch_hint = self.switch_hint();
        let live_count = self.activities.len();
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
    }

    fn build_combined_title(&self) -> String {
        let switch_hint = self.switch_hint();
        let live_count = self.activities.len();
        if self.repo_name.is_empty() {
            return if live_count > 0 {
                format!(" Activity ({live_count} live){switch_hint} ")
            } else {
                format!(" Tasks [T]{switch_hint} ")
            };
        }
        if live_count > 0 && self.has_tasks_section() {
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
                " Activity & Tasks ({live_count} live \u{00b7} {provider}{} \u{00b7} {ready}R/{active}W){switch_hint} ",
                self.filter_label
            )
        } else if live_count > 0 {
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
        let mut rows: Vec<RenderedRow> = Vec::new();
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
        let has_tasks = self.has_tasks_section();

        if has_activities && has_tasks && area.height >= 6 {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
                .split(area);
            self.draw_activity_subpane(frame, chunks[0]);
            self.draw_tasks_subpane(frame, chunks[1]);
        } else {
            self.tasks_view.reset();
            self.draw_single_pane(frame, area);
        }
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
        };
        render_rows_into_viewport(frame, area, block, &rows, style, &mut self.activity_view);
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
            self.tasks_view.area = area;
            self.tasks_view.scroll = 0;
            self.tasks_view.max_scroll = 0;
            self.tasks_view.manual_viewport = false;
            self.tasks_view.visible_row_owners.clear();
            let msg = match &self.status {
                PanelStatus::Loading => "Loading\u{2026}",
                PanelStatus::NoStore => "No task store (.beads/ or TASKS.md)",
                PanelStatus::Error(error) => error.as_str(),
                PanelStatus::Ready => "No matching tasks",
            };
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
            self.activity_view.area = area;
            self.activity_view.scroll = 0;
            self.activity_view.max_scroll = 0;
            self.activity_view.manual_viewport = false;
            self.activity_view.visible_row_owners.clear();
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
        let mut rows = self.build_activity_rows(max_width, inner.height);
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
        rows.extend(self.build_task_rows());

        let style = ViewportStyle {
            selected_entry: self.selected_entry,
            dim_other_activities: self.activities.len() > 1
                && matches!(self.selected_entry, Some(PanelEntry::Activity(_))),
            selection_bg: self.theme.file_list.selection_bg,
        };
        render_rows_into_viewport(frame, area, block, &rows, style, &mut self.activity_view);
    }
}

struct ViewportStyle {
    selected_entry: Option<PanelEntry>,
    dim_other_activities: bool,
    selection_bg: ratatui::style::Color,
}

fn render_rows_into_viewport(
    frame: &mut Frame,
    area: Rect,
    block: Block<'_>,
    rows: &[RenderedRow],
    style: ViewportStyle,
    view: &mut ListViewport,
) {
    view.area = area;
    view.visible_row_owners.clear();
    let inner = block.inner(area);
    let height = usize::from(inner.height);
    if height == 0 {
        view.max_scroll = 0;
        view.scroll = 0;
        view.manual_viewport = false;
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

    let end = (view.scroll + height).min(rows.len());
    let highlight_style = Style::default()
        .bg(style.selection_bg)
        .add_modifier(Modifier::BOLD);
    let dim_style = Style::default().add_modifier(Modifier::DIM);

    let mut visible_lines: Vec<Line<'static>> = Vec::with_capacity(end - view.scroll);
    for row in &rows[view.scroll..end] {
        view.visible_row_owners.push(row.owner);
        let mut line = row.line.clone();
        if row.is_header && row.owner.is_some() && row.owner == style.selected_entry {
            line = line.patch_style(highlight_style);
        } else if style.dim_other_activities
            && matches!(row.owner, Some(PanelEntry::Activity(_)))
            && row.owner != style.selected_entry
        {
            line = line.patch_style(dim_style);
        }
        visible_lines.push(line);
    }

    let paragraph = Paragraph::new(visible_lines).block(block);
    frame.render_widget(paragraph, area);
}

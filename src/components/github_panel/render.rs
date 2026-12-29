use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::components::scroll_pane::{self, BarColors};
use crate::git::github::{CheckState, ItemDetail};
use crate::i18n::t;

use super::{DetailLineKind, GithubPanel, PanelRow, PanelStatus};

pub(super) const H_SCROLL_STEP: u16 = 4;
pub(super) const H_SCROLL_ARROW_STEP: u16 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HScrollArrow {
    Left,
    Right,
}

impl GithubPanel {
    pub(super) fn clear_h_scroll(&mut self) {
        self.h_scroll = 0;
        self.max_h_scroll = 0;
        self.left_arrow = None;
        self.right_arrow = None;
    }

    pub(super) fn scroll_left(&mut self, cols: u16) -> bool {
        let next = self.h_scroll.saturating_sub(cols);
        if next != self.h_scroll {
            self.h_scroll = next;
            return true;
        }
        false
    }

    pub(super) fn scroll_right(&mut self, cols: u16) -> bool {
        let next = self.h_scroll.saturating_add(cols).min(self.max_h_scroll);
        if next != self.h_scroll {
            self.h_scroll = next;
            return true;
        }
        false
    }

    pub(super) fn hit_test_h_arrow(&self, pos: Position) -> Option<HScrollArrow> {
        if self.left_arrow.is_some_and(|rect| rect.contains(pos)) {
            return Some(HScrollArrow::Left);
        }
        if self.right_arrow.is_some_and(|rect| rect.contains(pos)) {
            return Some(HScrollArrow::Right);
        }
        None
    }

    pub(super) fn row_line(&self, row: &PanelRow) -> Line<'static> {
        let f = &self.theme.file_list;
        let g = &self.theme.graph;
        let r = &self.theme.repo_list;

        let (tag, tag_color) = if row.is_pr {
            if row.item.is_draft {
                (t!("github.tag_pr_draft"), f.empty_text)
            } else {
                (t!("github.tag_pr"), r.ahead)
            }
        } else {
            (t!("github.tag_issue"), f.status_modified)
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
                (t!("github.tag_merged"), f.submodule_path)
            } else {
                (t!("github.tag_closed"), r.behind)
            };
            spans.push(Span::styled(label, Style::default().fg(color)));
        }
        spans.push(Span::styled(
            row.item.title.clone(),
            Style::default().fg(f.regular_path),
        ));
        spans.push(Span::styled(
            format!("  {} \u{00b7} {}", row.item.author, date),
            Style::default().fg(g.time),
        ));
        Line::from(spans)
    }

    pub(super) fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        self.list_area = area;
        let border_focused = self.theme.file_list.border_focused;
        let border_unfocused = self.theme.file_list.border_unfocused;
        let empty_text = self.theme.file_list.empty_text;
        let selection_bg = self.theme.file_list.selection_bg;
        let border_color = if self.focused && !self.has_detail() {
            border_focused
        } else {
            border_unfocused
        };

        let title = if self.repo_name.is_empty() {
            " GitHub ".to_string()
        } else {
            // `state_label` is the filter's value; only its caption is translated.
            let state = match self.state_label.as_str() {
                "open" => t!("github.filter_open"),
                "closed" => t!("github.filter_closed"),
                "all" => t!("github.filter_all"),
                other => other,
            };
            t!(
                "github.title",
                repo = self.repo_name,
                state = state,
                issues = self.issue_count,
                prs = self.pr_count
            )
        };

        let mut block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        if self.rows.is_empty() {
            self.clear_h_scroll();
            let msg = match &self.status {
                PanelStatus::Loading => t!("github.loading"),
                PanelStatus::NotGithub => t!("github.no_remote"),
                PanelStatus::Error(e) => e.as_str(),
                PanelStatus::Ready => t!("github.no_matching"),
            };
            let paragraph = Paragraph::new(msg)
                .style(Style::default().fg(empty_text))
                .block(block);
            frame.render_widget(paragraph, area);
            return;
        }

        let inner = block.inner(area);
        let (visible_range, local_state) =
            crate::components::list_viewport_window(self.rows.len(), inner, &mut self.state);
        let mut visible_lines: Vec<Line<'static>> = self.rows[visible_range]
            .iter()
            .map(|row| self.row_line(row))
            .collect();

        let max_line_width = visible_lines.iter().map(Line::width).max().unwrap_or(0);
        let max_h_scroll = max_line_width
            .saturating_sub(usize::from(inner.width))
            .min(usize::from(u16::MAX)) as u16;
        self.max_h_scroll = max_h_scroll;
        self.h_scroll = self.h_scroll.min(max_h_scroll);
        self.left_arrow = None;
        self.right_arrow = None;

        if max_h_scroll > 0 && area.height >= 2 {
            let bottom_y = area.y + area.height - 1;
            let show_left = self.h_scroll > 0;
            let show_right = self.h_scroll < max_h_scroll;
            let inner_w = area.width.saturating_sub(2);
            let arrow_style = Style::default()
                .fg(border_focused)
                .add_modifier(Modifier::BOLD);
            if show_left && show_right {
                if inner_w >= 6 {
                    block = block
                        .title_bottom(
                            Line::from(Span::styled(" \u{2039} ", arrow_style)).left_aligned(),
                        )
                        .title_bottom(
                            Line::from(Span::styled(" \u{203a} ", arrow_style)).right_aligned(),
                        );
                    self.left_arrow = Some(Rect::new(area.x + 1, bottom_y, 3, 1));
                    self.right_arrow = Some(Rect::new(area.right() - 4, bottom_y, 3, 1));
                }
            } else if show_left && inner_w >= 3 {
                block = block.title_bottom(
                    Line::from(Span::styled(" \u{2039} ", arrow_style)).left_aligned(),
                );
                self.left_arrow = Some(Rect::new(area.x + 1, bottom_y, 3, 1));
            } else if show_right && inner_w >= 3 {
                block = block.title_bottom(
                    Line::from(Span::styled(" \u{203a} ", arrow_style)).right_aligned(),
                );
                self.right_arrow = Some(Rect::new(area.right() - 4, bottom_y, 3, 1));
            }
        }

        let highlight_style = Style::default()
            .bg(selection_bg)
            .add_modifier(Modifier::BOLD);
        let selected_visual_row = local_state
            .selected()
            .filter(|&idx| idx < visible_lines.len());
        if let Some(visual_idx) = selected_visual_row {
            visible_lines[visual_idx] = visible_lines[visual_idx]
                .clone()
                .patch_style(highlight_style);
        }

        let paragraph = Paragraph::new(visible_lines)
            .block(block)
            .scroll((0, self.h_scroll));
        frame.render_widget(paragraph, area);

        if let Some(visual_idx) = selected_visual_row {
            let y = inner.y + visual_idx as u16;
            let buf = frame.buffer_mut();
            for x in inner.x..inner.right() {
                buf[(x, y)].set_bg(selection_bg);
            }
        }
    }

    pub(super) fn draw_detail(&mut self, frame: &mut Frame, area: Rect) {
        self.detail_area = area;
        let f = &self.theme.file_list;
        let g = &self.theme.graph;

        let title = match &self.detail {
            Some(d) => t!("github.detail_title", number = d.number, title = d.title),
            None => t!("github.detail_title_empty").to_string(),
        };
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(f.diff_border));

        if self.detail_loading {
            let paragraph = Paragraph::new(Line::from(Span::styled(
                t!("github.loading"),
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
pub(super) fn format_detail(d: &ItemDetail) -> (String, Vec<DetailLineKind>) {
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
        push(t!("github.files_changed"), DetailLineKind::DiffHeader);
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
pub(super) fn diff_line_style(line: &str, f: &crate::theme::FileListTheme) -> Style {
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

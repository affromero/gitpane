use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::components::scroll_pane::{self, BarColors};
use crate::tasks::TaskDetail;

use super::TasksPanel;

/// Visual category for each flattened line in the task detail pane.
#[derive(Clone, Copy)]
pub(super) enum DetailLineKind {
    Meta,
    SectionHeader,
    Relation,
    Body,
    CommentHeader,
}

impl TasksPanel {
    pub(super) fn draw_detail(&mut self, frame: &mut Frame, area: Rect) {
        self.detail_area = area;
        let f = &self.theme.file_list;
        let g = &self.theme.graph;

        let title = if let Some(d) = &self.detail {
            format!(" {}: {} (Esc to close) ", d.id, d.title)
        } else if let Some(handle) = &self.activity_detail_handle {
            let label = self
                .activities
                .iter()
                .find(|a| a.handle == *handle)
                .map(|a| format!("{} [{}]", a.app, a.state_tag))
                .unwrap_or_else(|| "Activity".to_owned());
            format!(" {label} (G jump \u{00b7} Esc close) ")
        } else {
            " Task detail (Esc to close) ".to_string()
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
        if let Some(error) = &self.detail_error {
            let paragraph = Paragraph::new(Line::from(Span::styled(
                error.as_str(),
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
        let r = &self.theme.repo_list;
        let lines = scroll_pane::window_lines_indexed(
            text,
            rows.index(),
            layout.gauge.offset(),
            usize::from(layout.content.height),
            |line_idx, _line| match kinds.get(line_idx).copied().unwrap_or(DetailLineKind::Body) {
                DetailLineKind::Meta => Style::default().fg(g.time),
                DetailLineKind::SectionHeader => Style::default()
                    .fg(f.diff_border)
                    .add_modifier(Modifier::BOLD),
                DetailLineKind::Relation => Style::default().fg(r.branch),
                DetailLineKind::Body => Style::default().fg(f.regular_path),
                DetailLineKind::CommentHeader => Style::default().fg(g.commit_id),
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

/// Flatten task metadata, dependencies, text sections, and comments once so
/// `scroll_pane` can virtualize and wrap rows deterministically.
pub(super) fn format_detail(detail: &TaskDetail) -> (String, Vec<DetailLineKind>) {
    let mut text = String::new();
    let mut kinds = Vec::new();
    let mut push = |line: &str, kind: DetailLineKind| {
        if !kinds.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
        kinds.push(kind);
    };

    let mut meta = vec![format!(
        "{} {}",
        detail.readiness.glyph(),
        detail.readiness.label()
    )];
    if let Some(priority) = detail.priority {
        meta.push(format!("P{priority}"));
    }
    if let Some(issue_type) = detail.issue_type.as_deref() {
        meta.push(issue_type.to_owned());
    }
    if let Some(assignee) = detail.assignee.as_deref() {
        meta.push(format!("@{assignee}"));
    }
    push(&meta.join(" \u{00b7} "), DetailLineKind::Meta);

    if !detail.labels.is_empty() {
        push(
            &format!("labels: {}", detail.labels.join(", ")),
            DetailLineKind::Meta,
        );
    }

    if !detail.dependencies.is_empty() {
        push("", DetailLineKind::Body);
        push(
            "\u{2500}\u{2500} Depends on \u{2500}\u{2500}",
            DetailLineKind::SectionHeader,
        );
        for dep in &detail.dependencies {
            let title = if dep.title.is_empty() {
                String::new()
            } else {
                format!(" {}", dep.title)
            };
            let status = if dep.status.is_empty() {
                String::new()
            } else {
                format!(" [{}]", dep.status)
            };
            push(
                &format!("  {} ({}){}{}", dep.id, dep.relation_type, status, title),
                DetailLineKind::Relation,
            );
        }
    }

    if !detail.dependents.is_empty() {
        push("", DetailLineKind::Body);
        push(
            "\u{2500}\u{2500} Blocks \u{2500}\u{2500}",
            DetailLineKind::SectionHeader,
        );
        for dep in &detail.dependents {
            let title = if dep.title.is_empty() {
                String::new()
            } else {
                format!(" {}", dep.title)
            };
            let status = if dep.status.is_empty() {
                String::new()
            } else {
                format!(" [{}]", dep.status)
            };
            push(
                &format!("  {} ({}){}{}", dep.id, dep.relation_type, status, title),
                DetailLineKind::Relation,
            );
        }
    }

    for (heading, body) in [
        ("Description", detail.description.as_str()),
        ("Design", detail.design.as_str()),
        ("Acceptance criteria", detail.acceptance_criteria.as_str()),
        ("Notes", detail.notes.as_str()),
        ("Close reason", detail.close_reason.as_str()),
    ] {
        if !body.trim().is_empty() {
            push("", DetailLineKind::Body);
            push(
                &format!("\u{2500}\u{2500} {heading} \u{2500}\u{2500}"),
                DetailLineKind::SectionHeader,
            );
            for line in body.lines() {
                push(line, DetailLineKind::Body);
            }
        }
    }

    if !detail.comments.is_empty() {
        for comment in &detail.comments {
            push("", DetailLineKind::Body);
            let author = if comment.author.is_empty() {
                "unknown"
            } else {
                comment.author.as_str()
            };
            let date = comment
                .created_at
                .get(..10)
                .unwrap_or(comment.created_at.as_str());
            push(
                &format!("\u{2500}\u{2500} @{author} \u{00b7} {date}"),
                DetailLineKind::CommentHeader,
            );
            for line in comment.body.lines() {
                push(line, DetailLineKind::Body);
            }
        }
    }

    if text.ends_with('\n') {
        text.push('\n');
    }
    (text, kinds)
}

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::components::scroll_pane::{self, BarColors};
use crate::i18n::t;
use crate::tasks::{TaskDetail, TaskReadiness};

use super::TasksPanel;

/// Formats a date into a translated label.
type DateLine = fn(String) -> String;

/// Visual category for each flattened line in the task detail pane.
#[derive(Clone, Copy)]
pub(super) enum DetailLineKind {
    Title,
    Meta,
    SectionHeader,
    Relation,
    Body,
    Muted,
    CommentHeader,
}

impl TasksPanel {
    pub(super) fn draw_detail(&mut self, frame: &mut Frame, area: Rect) {
        self.detail_area = area;
        let f = &self.theme.file_list;
        let g = &self.theme.graph;

        let title = if let Some(d) = &self.detail {
            t!("tasks.detail_title", id = d.id)
        } else if let Some(handle) = &self.activity_detail_handle {
            let activity = self.activities.iter().find(|a| a.handle == *handle);
            let label = activity
                .map(|a| format!("{} [{}]", a.app, a.state_tag))
                .unwrap_or_else(|| t!("tasks.activity_fallback").to_owned());
            if activity.is_some_and(|a| !a.can_focus) {
                t!("tasks.thread_detail_title", label = label)
            } else {
                t!("tasks.activity_detail_title", label = label)
            }
        } else {
            t!("tasks.detail_title_empty").to_string()
        };
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(f.diff_border));

        if self.detail_loading {
            let paragraph = Paragraph::new(Line::from(Span::styled(
                t!("tasks.loading"),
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
                DetailLineKind::Title => Style::default()
                    .fg(f.regular_path)
                    .add_modifier(Modifier::BOLD),
                DetailLineKind::Meta => Style::default().fg(g.time),
                DetailLineKind::SectionHeader => Style::default()
                    .fg(f.diff_border)
                    .add_modifier(Modifier::BOLD),
                DetailLineKind::Relation => Style::default().fg(r.branch),
                DetailLineKind::Body => Style::default().fg(f.regular_path),
                DetailLineKind::Muted => Style::default().fg(f.empty_text),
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

/// `TaskReadiness::label` is also a provider value, so the caption is separate.
pub(in crate::components) fn readiness_caption(readiness: TaskReadiness) -> &'static str {
    match readiness {
        TaskReadiness::Ready => t!("tasks.readiness_ready"),
        TaskReadiness::InProgress => t!("tasks.readiness_in_progress"),
        TaskReadiness::Blocked => t!("tasks.readiness_blocked"),
        TaskReadiness::Deferred => t!("tasks.readiness_deferred"),
        TaskReadiness::Closed => t!("tasks.readiness_closed"),
        TaskReadiness::Other => t!("tasks.readiness_open"),
    }
}

fn flatten_inline(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Flatten task title, metadata, dependencies, text sections, and comments once
/// so `scroll_pane` can virtualize and wrap rows deterministically.
pub(super) fn format_detail(
    detail: &TaskDetail,
    linked_branch: Option<&str>,
) -> (String, Vec<DetailLineKind>) {
    let mut text = String::new();
    let mut kinds = Vec::new();
    let mut push = |line: &str, kind: DetailLineKind| {
        if !kinds.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
        kinds.push(kind);
    };

    let clean_title = flatten_inline(&detail.title);
    if !clean_title.is_empty() {
        push(&clean_title, DetailLineKind::Title);
    }

    let mut meta = vec![format!(
        "{} {}",
        detail.readiness.glyph(),
        readiness_caption(detail.readiness)
    )];
    if let Some(priority) = detail.priority {
        meta.push(format!("P{priority}"));
    }
    if let Some(issue_type) = detail.issue_type.as_deref() {
        let clean = flatten_inline(issue_type);
        if !clean.is_empty() {
            meta.push(clean);
        }
    }
    if let Some(assignee) = detail.assignee.as_deref() {
        let clean = flatten_inline(assignee);
        if !clean.is_empty() {
            meta.push(format!("@{clean}"));
        }
    }
    push(&meta.join(" \u{00b7} "), DetailLineKind::Meta);

    if !detail.labels.is_empty() {
        let clean_labels: Vec<String> = detail
            .labels
            .iter()
            .map(|l| flatten_inline(l))
            .filter(|l| !l.is_empty())
            .collect();
        if !clean_labels.is_empty() {
            push(
                &t!("tasks.labels_line", labels = clean_labels.join(", ")),
                DetailLineKind::Meta,
            );
        }
    }

    let mut people = Vec::new();
    if let Some(created_by) = detail.created_by.as_deref() {
        let clean = flatten_inline(created_by);
        let same_as_assignee = detail
            .assignee
            .as_deref()
            .is_some_and(|a| flatten_inline(a).eq_ignore_ascii_case(&clean));
        if !clean.is_empty() && !same_as_assignee {
            people.push(t!("tasks.created_by", name = clean));
        }
    }
    if let Some(owner) = detail.owner.as_deref() {
        let clean = flatten_inline(owner);
        let dup_assignee = detail
            .assignee
            .as_deref()
            .is_some_and(|a| flatten_inline(a).eq_ignore_ascii_case(&clean));
        let dup_creator = detail
            .created_by
            .as_deref()
            .is_some_and(|c| flatten_inline(c).eq_ignore_ascii_case(&clean));
        if !clean.is_empty() && !dup_assignee && !dup_creator {
            people.push(t!("tasks.owner", name = clean));
        }
    }
    if !people.is_empty() {
        push(&people.join(" \u{00b7} "), DetailLineKind::Meta);
    }

    let mut dates = Vec::new();
    let stamps: [(&str, DateLine); 4] = [
        (&detail.created_at, |date| {
            t!("tasks.date_created", date = date)
        }),
        (&detail.started_at, |date| {
            t!("tasks.date_started", date = date)
        }),
        (&detail.updated_at, |date| {
            t!("tasks.date_updated", date = date)
        }),
        (&detail.closed_at, |date| {
            t!("tasks.date_closed", date = date)
        }),
    ];
    for (value, line) in stamps {
        let clean = flatten_inline(value);
        if !clean.is_empty() {
            dates.push(line(clean));
        }
    }
    if !dates.is_empty() {
        push(&dates.join(" \u{00b7} "), DetailLineKind::Meta);
    }

    if let Some(parent) = detail.parent.as_deref() {
        let clean = flatten_inline(parent);
        if !clean.is_empty() {
            push(&t!("tasks.parent_line", id = clean), DetailLineKind::Meta);
        }
    }
    if let Some(ext) = detail.external_ref.as_deref() {
        let clean = flatten_inline(ext);
        if !clean.is_empty() {
            push(
                &t!("tasks.ref_line", reference = clean),
                DetailLineKind::Meta,
            );
        }
    }
    if let Some(branch) = linked_branch {
        let clean = flatten_inline(branch);
        if !clean.is_empty() {
            push(
                &t!("tasks.worktree_line", branch = clean),
                DetailLineKind::Relation,
            );
        }
    }

    let mut has_body_content = false;

    if !detail.dependencies.is_empty() {
        has_body_content = true;
        push("", DetailLineKind::Body);
        push(
            t!("tasks.section_depends_on"),
            DetailLineKind::SectionHeader,
        );
        for dep in &detail.dependencies {
            let title = if dep.title.is_empty() {
                String::new()
            } else {
                format!(" {}", flatten_inline(&dep.title))
            };
            let status = if dep.status.is_empty() {
                String::new()
            } else {
                format!(" [{}]", flatten_inline(&dep.status))
            };
            push(
                &format!(
                    "  {} ({}){}{}",
                    flatten_inline(&dep.id),
                    flatten_inline(&dep.relation_type),
                    status,
                    title
                ),
                DetailLineKind::Relation,
            );
        }
    }

    if !detail.dependents.is_empty() {
        has_body_content = true;
        push("", DetailLineKind::Body);
        push(t!("tasks.section_blocks"), DetailLineKind::SectionHeader);
        for dep in &detail.dependents {
            let title = if dep.title.is_empty() {
                String::new()
            } else {
                format!(" {}", flatten_inline(&dep.title))
            };
            let status = if dep.status.is_empty() {
                String::new()
            } else {
                format!(" [{}]", flatten_inline(&dep.status))
            };
            push(
                &format!(
                    "  {} ({}){}{}",
                    flatten_inline(&dep.id),
                    flatten_inline(&dep.relation_type),
                    status,
                    title
                ),
                DetailLineKind::Relation,
            );
        }
    }

    for (heading, body) in [
        (t!("tasks.heading_description"), detail.description.as_str()),
        (t!("tasks.heading_design"), detail.design.as_str()),
        (
            t!("tasks.heading_acceptance"),
            detail.acceptance_criteria.as_str(),
        ),
        (t!("tasks.heading_notes"), detail.notes.as_str()),
        (
            t!("tasks.heading_close_reason"),
            detail.close_reason.as_str(),
        ),
    ] {
        if !body.trim().is_empty() {
            has_body_content = true;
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
        has_body_content = true;
        for comment in &detail.comments {
            push("", DetailLineKind::Body);
            let author = if comment.author.trim().is_empty() {
                t!("tasks.unknown_author").to_owned()
            } else {
                flatten_inline(&comment.author)
            };
            let date = comment
                .created_at
                .get(..10)
                .unwrap_or(comment.created_at.as_str());
            push(
                &format!(
                    "\u{2500}\u{2500} @{author} \u{00b7} {}",
                    flatten_inline(date)
                ),
                DetailLineKind::CommentHeader,
            );
            for line in comment.body.lines() {
                push(line, DetailLineKind::Body);
            }
        }
    }

    if !has_body_content {
        push("", DetailLineKind::Body);
        push(t!("tasks.no_description"), DetailLineKind::Muted);
    }

    push("", DetailLineKind::Body);
    let hint = if detail.readiness == TaskReadiness::Closed {
        t!("tasks.hint_closed")
    } else {
        t!("tasks.hint_open")
    };
    push(hint, DetailLineKind::CommentHeader);

    if text.ends_with('\n') {
        text.push('\n');
    }
    (text, kinds)
}

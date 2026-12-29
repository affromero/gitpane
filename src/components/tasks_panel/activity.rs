//! Live process / agent activity rendering and detail formatting for the 5th
//! (`Activity & Tasks`) panel.

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::components::repo_list::truncate_graphemes_to_width;
use crate::session::activity::{
    LiveActivity, ThreadLabel, format_ascii_progress, format_vertical_ascii_diagram,
};
use crate::session::backends::AgentState;
use crate::theme::Theme;

use super::detail::DetailLineKind;

/// Logical selectable item in the combined Activity & Tasks panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PanelEntry {
    Activity(usize),
    Task(usize),
}

/// One rendered line in the list viewport with its owning entry (if clickable).
pub(super) struct RenderedRow {
    pub(super) line: Line<'static>,
    pub(super) owner: Option<PanelEntry>,
    pub(super) is_header: bool,
}

fn state_glyph_and_color(state: Option<AgentState>, theme: &Theme) -> (&'static str, Color) {
    let r = &theme.repo_list;
    match state {
        Some(AgentState::Blocked) => ("\u{25b2}", r.agent_blocked), // ▲
        Some(AgentState::Error) => ("\u{2715}", r.agent_error),     // ✕
        Some(AgentState::Working) => ("\u{25d0}", r.agent_working), // ◐
        Some(AgentState::Done) => ("\u{2713}", r.agent_done),       // ✓
        Some(AgentState::Idle) | None => ("\u{25c9}", r.live),      // ◉
    }
}

/// The thread's name shortened to `max_width` terminal columns. The id that
/// tells same-named threads apart is kept.
fn thread_name(thread: &ThreadLabel, max_width: usize) -> String {
    let id = thread.id_tag();
    let room = max_width.saturating_sub(Span::raw(id.as_str()).width());
    let name = thread.name();
    if Span::raw(name).width() <= room {
        return format!("{name}{id}");
    }
    let kept = truncate_graphemes_to_width(name, room.saturating_sub(1));
    format!("{kept}\u{2026}{id}")
}

/// Render one live process/agent card (header, Goal, 1-2 Now lines, and
/// compact ASCII progress diagram) for the combined list viewport.
pub(super) fn render_activity_rows(
    index: usize,
    activity: &LiveActivity,
    max_width: usize,
    compact_now: bool,
    theme: &Theme,
) -> Vec<RenderedRow> {
    let owner = Some(PanelEntry::Activity(index));
    let f = &theme.file_list;
    let g = &theme.graph;
    let r = &theme.repo_list;
    let (glyph, glyph_color) = state_glyph_and_color(activity.state, theme);

    let mut rows = Vec::with_capacity(5);
    rows.push(RenderedRow {
        line: Line::from(vec![
            Span::styled(
                format!("{glyph} "),
                Style::default()
                    .fg(glyph_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                activity.app.clone(),
                Style::default()
                    .fg(f.regular_path)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" [{}]", activity.state_tag),
                Style::default().fg(glyph_color),
            ),
            Span::styled(
                format!(" \u{00b7} {}", activity.location),
                Style::default().fg(g.time),
            ),
        ]),
        owner,
        is_header: true,
    });

    if let Some(thread) = &activity.thread {
        const PREFIX: &str = "  Thread: ";
        let name = thread_name(thread, max_width.saturating_sub(PREFIX.len()));
        rows.push(RenderedRow {
            line: Line::from(vec![
                Span::styled(PREFIX, Style::default().fg(r.branch)),
                Span::styled(name, Style::default().fg(f.regular_path)),
                Span::styled(
                    format!(" \u{00b7} {}", thread.short_project()),
                    Style::default().fg(g.time),
                ),
            ]),
            owner,
            is_header: false,
        });
    }

    if let Some(goal) = activity.goal.as_deref() {
        rows.push(RenderedRow {
            line: Line::from(vec![
                Span::styled("  Goal: ", Style::default().fg(r.branch)),
                Span::styled(goal.to_owned(), Style::default().fg(f.regular_path)),
            ]),
            owner,
            is_header: false,
        });
    }

    let now_limit = if compact_now { 1 } else { 2 };
    for (line_idx, now) in activity.now_lines.iter().take(now_limit).enumerate() {
        let prefix = if line_idx == 0 {
            "  Now:  "
        } else {
            "        "
        };
        rows.push(RenderedRow {
            line: Line::from(vec![
                Span::styled(prefix, Style::default().fg(g.commit_id)),
                Span::styled(now.clone(), Style::default().fg(f.empty_text)),
            ]),
            owner,
            is_header: false,
        });
    }

    if !activity.steps.is_empty() {
        let diagram_width = max_width.saturating_sub(2);
        let diagram = format_ascii_progress(&activity.steps, diagram_width);
        if !diagram.is_empty() {
            rows.push(RenderedRow {
                line: Line::from(vec![
                    Span::raw("  "),
                    Span::styled(diagram, Style::default().fg(r.task_in_progress)),
                ]),
                owner,
                is_header: false,
            });
        }
    }

    rows
}

/// Flatten a live process activity into styled detail lines (metadata, final
/// goal, vertical ASCII flow diagram, and recent live terminal output).
pub(super) fn format_activity_detail(activity: &LiveActivity) -> (String, Vec<DetailLineKind>) {
    let mut text = String::new();
    let mut kinds = Vec::new();
    let mut has_lines = false;
    let mut push = |line: &str, kind: DetailLineKind| {
        if !kinds.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
        kinds.push(kind);
    };

    if let Some(thread) = &activity.thread {
        push(
            &format!("{}{}", thread.name(), thread.id_tag()),
            DetailLineKind::Title,
        );
        has_lines = true;
    }

    if let Some(goal) = activity.goal.as_deref() {
        push(&format!("Goal: {goal}"), DetailLineKind::Body);
        has_lines = true;
    }

    if !activity.steps.is_empty() {
        if has_lines {
            push("", DetailLineKind::Body);
        }
        push(
            "\u{2500}\u{2500} Progress \u{2500}\u{2500}",
            DetailLineKind::SectionHeader,
        );
        for line in format_vertical_ascii_diagram(&activity.steps) {
            push(&line, DetailLineKind::Relation);
        }
        has_lines = true;
    }

    let output_lines = if !activity.recent_tail.is_empty() {
        &activity.recent_tail
    } else {
        &activity.now_lines
    };
    if !output_lines.is_empty() {
        if has_lines {
            push("", DetailLineKind::Body);
        }
        let heading = if activity.can_focus {
            "\u{2500}\u{2500} Live output \u{2500}\u{2500}"
        } else {
            "\u{2500}\u{2500} Reported status \u{2500}\u{2500}"
        };
        push(heading, DetailLineKind::SectionHeader);
        for line in output_lines {
            push(line, DetailLineKind::Body);
        }
        has_lines = true;
    }

    if has_lines {
        push("", DetailLineKind::Body);
    }
    push(
        "\u{2500}\u{2500} Session \u{2500}\u{2500}",
        DetailLineKind::SectionHeader,
    );
    push(
        &format!(
            "{} [{}] \u{00b7} {}",
            activity.app, activity.state_tag, activity.location
        ),
        DetailLineKind::Meta,
    );
    if let Some(thread) = &activity.thread {
        push(&thread.full_project(), DetailLineKind::Meta);
        push(&format!("thread: {}", thread.id), DetailLineKind::Meta);
    }
    push(
        &format!("cwd: {}", activity.cwd.display()),
        DetailLineKind::Meta,
    );
    push(
        if activity.can_focus {
            "Press G to jump to this pane \u{00b7} Esc to close"
        } else {
            "Esc to close"
        },
        DetailLineKind::CommentHeader,
    );

    if text.ends_with('\n') {
        text.push('\n');
    }
    (text, kinds)
}

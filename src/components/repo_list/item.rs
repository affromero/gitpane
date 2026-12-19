use ratatui::{
    style::Style,
    text::{Line, Span},
    widgets::ListItem,
};

use super::layout::*;
use super::*;
use crate::session::backends::{AgentState, LiveSummary};
use crate::theme::RepoListTheme;

/// Single-cell BMP glyph and semantic color for a live-pane summary.
/// Every variant occupies exactly one terminal cell so row-layout math
/// (`u16::from(live)`) remains exact without per-state width branching.
pub(super) fn live_indicator(
    summary: &LiveSummary,
    t: &RepoListTheme,
) -> (&'static str, ratatui::style::Color) {
    match summary.state {
        Some(AgentState::Blocked) => ("\u{25b2}", t.agent_blocked), // ▲
        Some(AgentState::Error) => ("\u{2715}", t.agent_error),     // ✕
        Some(AgentState::Working) => ("\u{25d0}", t.agent_working), // ◐
        Some(AgentState::Done) => ("\u{2713}", t.agent_done),       // ✓
        Some(AgentState::Idle) | None => ("\u{25c9}", t.live),      // ◉
    }
}

impl RepoList {
    pub(super) fn render_repo_item(
        &self,
        repo_idx: usize,
        entry: &RepoEntry,
        layout: &RowLayout,
    ) -> ListItem<'static> {
        let t = &self.theme.repo_list;
        let mut spans = Vec::new();

        if entry.git_op {
            spans.push(Span::styled("~ ", Style::default().fg(t.git_op_marker)));
        } else if entry.status.as_ref().map(|s| s.is_dirty).unwrap_or(false) {
            spans.push(Span::styled("* ", Style::default().fg(t.dirty_marker)));
        } else {
            spans.push(Span::raw("  "));
        }

        let live = crate::session::liveness::live_summary(&entry.path, &self.live_panes);

        // Name column: packed left, ellipsized to the shared width. `x`
        // tracks the current column so the aligned columns can fill up to
        // their rails. Nested submodules draw a dim connector before the
        // name; only the name ellipsizes, so the connector survives narrow
        // panels. The connector width is part of the measured label
        // (`row_label_with_nested` + `row_layout_with_nested`), keeping the
        // rails aligned.
        let (nested, label) = row_label_with_nested(self.is_repo_nested(repo_idx), entry);
        let mut x = 2u16;
        if nested {
            let connector_w = NESTED_CONNECTOR.chars().count() as u16;
            spans.push(Span::styled(
                NESTED_CONNECTOR,
                Style::default().fg(t.worktree_subtree_icon),
            ));
            x += connector_w;
        }
        let budget = (layout.name_col as usize).saturating_sub(if nested {
            NESTED_CONNECTOR.chars().count() + NESTED_BADGE.chars().count()
        } else {
            0
        });
        let name = middle_ellipsize(label, budget);
        x += name.chars().count() as u16;
        let name_color = if nested {
            self.theme.file_list.submodule_path
        } else {
            t.repo_name
        };
        spans.push(Span::styled(name, Style::default().fg(name_color)));
        if nested {
            spans.push(Span::styled(
                NESTED_BADGE,
                Style::default().fg(t.worktree_subtree_icon),
            ));
            x += NESTED_BADGE.chars().count() as u16;
        }

        // Status tail: this row's own indicators, packed tight — attention
        // cells (the same segments `indicator_columns` hit-tests), then the
        // liveness marker and file count. No space is reserved for absent ones.
        let mut tail: Vec<(String, Style)> = Vec::new();
        let count = self.submodule_counts.get(&entry.path).copied().unwrap_or(0);
        let has_dirty_sub = entry
            .status
            .as_ref()
            .is_some_and(|s| s.has_dirty_submodules);

        if let Some(status) = entry.status.as_ref() {
            // Branch column: always shown — a hidden branch reads as missing
            // data — but dimmed on the default branch so only deviations
            // carry color.
            if layout.branch_col > 0 {
                let fill = layout.branch_x().saturating_sub(x);
                spans.push(Span::raw(" ".repeat(fill as usize)));
                let branch = middle_ellipsize(&status.branch, layout.branch_col as usize);
                let color = if is_default_branch(&status.branch) {
                    t.branch_default
                } else {
                    t.branch
                };
                x += fill + branch.chars().count() as u16;
                spans.push(Span::styled(branch, Style::default().fg(color)));
            }

            for (text, kind) in attention_cells(
                status,
                self.stashes_expanded_path(&entry.path),
                self.worktrees_expanded_path(&entry.path),
                count > 0,
            ) {
                let color = match kind {
                    AttentionCell::Stash => t.stash,
                    AttentionCell::Worktree => t.worktree_count,
                    AttentionCell::Ahead => t.ahead,
                    AttentionCell::Behind | AttentionCell::DefaultBranchLag => t.behind,
                    AttentionCell::DirtySub => t.dirty_submodule,
                    AttentionCell::UnpushedSub => t.unpushed_submodule,
                    AttentionCell::FetchWarn => t.fetch_failed,
                };
                tail.push((text, Style::default().fg(color)));
            }
        }
        if count > 0 {
            let mut style = Style::default().fg(t.dirty_submodule);
            if !has_dirty_sub {
                style = style.add_modifier(ratatui::style::Modifier::DIM);
            }
            tail.push((
                hierarchy::disclosure(count, self.submodules_expanded(&entry.path)),
                style,
            ));
        }
        if let Some(summary) = live {
            let (glyph, color) = live_indicator(&summary, t);
            tail.push((glyph.to_string(), Style::default().fg(color)));
        }
        if let Some(status) = entry.status.as_ref()
            && !status.files.is_empty()
        {
            tail.push((
                format!("[{}]", status.files.len()),
                Style::default().fg(t.file_count),
            ));
        }

        if !tail.is_empty() {
            let fill = layout.attention_x().saturating_sub(x).max(1);
            spans.push(Span::raw(" ".repeat(fill as usize)));
            for (i, (text, style)) in tail.into_iter().enumerate() {
                if i > 0 {
                    spans.push(Span::raw(" "));
                }
                spans.push(Span::styled(text, style));
            }
        }

        ListItem::new(Line::from(spans))
    }

    pub(super) fn render_stash_item(
        &self,
        entry: &RepoEntry,
        stash_idx: usize,
    ) -> ListItem<'static> {
        let t = &self.theme.repo_list;
        let stash = &entry.status.as_ref().unwrap().stashes[stash_idx];
        let label = format!("    $ stash@{{{}}} ", stash.index);
        // Default fg, not DarkGray: a hardcoded gray message is
        // indistinguishable from focus-mode's DIM rows, so brightness must
        // come from the row-level dimming alone.
        let spans = vec![
            Span::styled(label, Style::default().fg(t.stash)),
            Span::raw(stash.message.clone()),
        ];
        ListItem::new(Line::from(spans))
    }
}

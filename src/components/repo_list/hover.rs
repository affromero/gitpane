//! Hover hit-testing and symbol explanations for repository list rows.
//!
//! Computes the rendered column ranges of every status glyph on a single row
//! on demand (only when the pointer moves inside the Repos panel), so normal
//! frame rendering pays zero overhead and hit ranges stay aligned with
//! [`super::item`], [`super::hierarchy`], and [`super::layout`].

use ratatui::{style::Color, text::Span};

use crate::git::status::{SubmoduleHead, SubmoduleState};
use crate::session::backends::{AgentState, LiveSummary};
use crate::theme::RepoListTheme;

use super::hierarchy::{
    CHILD_INDENT, WORKTREE_MATCH_PREFIX, WORKTREE_PREFIX, checkout_indent_nested, disclosure,
    ellipsize_to_width,
};
use super::item::live_indicator;
use super::layout::{
    AttentionCell, RowLayout, attention_cells, default_branch_lag_label, row_layout_with_nested,
};
use super::render::repo_attention_start;
use super::{DisplayRow, NESTED_CONNECTOR, RepoList, middle_ellipsize};

/// Symbol explanation displayed in the status bar while hovering a glyph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HoverHint {
    pub(crate) glyph: String,
    pub(crate) color: Color,
    pub(crate) description: String,
}

fn plural(count: usize, singular: &str, plural_word: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural_word}")
    }
}

pub(crate) fn live_hover_hint(summary: &LiveSummary, t: &RepoListTheme) -> HoverHint {
    let (glyph, color) = live_indicator(summary, t);
    let base = match summary.state {
        Some(AgentState::Blocked) => "Agent blocked (waiting for input)",
        Some(AgentState::Error) => "Agent error",
        Some(AgentState::Working) => "Agent working",
        Some(AgentState::Done) => "Agent done",
        Some(AgentState::Idle) | None => "Live session",
    };
    let mut desc = base.to_string();
    if let Some(app) = summary.app.as_deref() {
        desc.push_str(&format!(" ({app})"));
    }
    if let Some(msg) = summary.message.as_deref() {
        desc.push_str(&format!(": {msg}"));
    } else if summary.count > 1 {
        desc.push_str(&format!(" ({} panes)", summary.count));
    }
    desc.push_str(" (G to attach)");
    HoverHint {
        glyph: glyph.to_string(),
        color,
        description: desc,
    }
}

impl RepoList {
    /// Resolve a symbol explanation for the terminal cell at `(col, row)`, or
    /// `None` if the pointer is outside the list content or not over a symbol.
    pub(crate) fn hover_hint_at(&mut self, col: u16, row: u16) -> Option<HoverHint> {
        let content_y = self.render_area.y + 1 + u16::from(!self.missing_roots.is_empty());
        let inner_left = self.render_area.x + 1;
        let inner_right = self.render_area.x + self.render_area.width.saturating_sub(1);
        let inner_bottom = self.render_area.y + self.render_area.height.saturating_sub(1);
        if col < inner_left || col >= inner_right || row < content_y || row >= inner_bottom {
            return None;
        }
        let visual_row = (row - content_y) as usize;
        self.ensure_display_rows();
        let (idx, line) = self.row_at_line(visual_row)?;
        let display_row = self.display_rows.get(idx).copied()?;
        if line > 0 {
            return self.detail_line_hover(display_row);
        }
        let rel_col = col - inner_left;
        let inner_width = self.render_area.width.saturating_sub(2);
        let layout = row_layout_with_nested(
            &self.repos,
            &self.is_nested,
            &self.live_panes,
            inner_width,
            &self.submodule_counts,
        );
        match display_row {
            DisplayRow::Repo(i) => self.repo_row_hover(i, rel_col, &layout),
            DisplayRow::Worktree(i, w) => self.worktree_row_hover(i, w, rel_col, inner_width),
            DisplayRow::Submodule(i, wt, s) => {
                self.submodule_row_hover(i, wt, s, rel_col, &layout, inner_width)
            }
            DisplayRow::Stash(i, s) => self.stash_row_hover(i, s, rel_col),
        }
    }

    /// Explain a detail line under a worktree row.
    fn detail_line_hover(&self, row: DisplayRow) -> Option<HoverHint> {
        let DisplayRow::Worktree(repo, worktree) = row else {
            return None;
        };
        let wt = self
            .repos
            .get(repo)?
            .status
            .as_ref()?
            .worktree_info
            .get(worktree)?;
        let (glyph, description) = self.details.hint(wt);
        Some(HoverHint {
            glyph: glyph.into(),
            color: self.theme.repo_list.worktree_subtree_branch,
            description,
        })
    }

    fn repo_row_hover(
        &self,
        repo_idx: usize,
        rel_col: u16,
        layout: &RowLayout,
    ) -> Option<HoverHint> {
        let entry = self.repos.get(repo_idx)?;
        let t = &self.theme.repo_list;

        // Leading gutter marker (col 0): `~` git op or `*` dirty.
        if rel_col < 2 {
            if entry.git_op {
                return Some(HoverHint {
                    glyph: "~".into(),
                    color: t.git_op_marker,
                    description: "Git operation in progress".into(),
                });
            }
            if entry.status.as_ref().is_some_and(|s| s.is_dirty) {
                return Some(HoverHint {
                    glyph: "*".into(),
                    color: t.dirty_marker,
                    description: "Uncommitted working tree changes".into(),
                });
            }
            return None;
        }

        // Nested submodule connector on pinned submodule rows.
        if self.is_repo_nested(repo_idx) {
            let connector_w = Span::raw(NESTED_CONNECTOR).width() as u16;
            if rel_col >= 2 && rel_col < 2 + connector_w {
                return Some(HoverHint {
                    glyph: NESTED_CONNECTOR.trim().into(),
                    color: t.worktree_subtree_icon,
                    description: "Pinned submodule repository".into(),
                });
            }
        }

        // Packed status tail (mirrors `RepoList::render_repo_item` exactly).
        let mut x = repo_attention_start(self.is_repo_nested(repo_idx), entry, layout);
        let mut segments: Vec<(String, HoverHint)> = Vec::new();

        if let Some(status) = entry.status.as_ref() {
            let lags: Vec<_> = [
                status.default_branch_lag.as_ref(),
                status.base_branch_lag.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect();
            let mut lag_idx = 0usize;
            let stash_expanded = self.stashes_expanded_path(&entry.path);
            let wt_expanded = self.worktrees_expanded_path(&entry.path);
            let sub_count = self.submodule_counts.get(&entry.path).copied().unwrap_or(0);
            for (text, kind) in attention_cells(status, stash_expanded, wt_expanded, sub_count > 0)
            {
                let hint = match kind {
                    AttentionCell::Stash => HoverHint {
                        glyph: text.clone(),
                        color: t.stash,
                        description: format!(
                            "{} (click or S to {})",
                            plural(status.stash_count(), "stash", "stashes"),
                            if stash_expanded { "collapse" } else { "expand" }
                        ),
                    },
                    AttentionCell::Worktree => HoverHint {
                        glyph: text.clone(),
                        color: t.worktree_count,
                        description: format!(
                            "{} (click or w to {})",
                            plural(status.worktree_info.len(), "worktree", "worktrees"),
                            if wt_expanded { "collapse" } else { "expand" }
                        ),
                    },
                    AttentionCell::Ahead => HoverHint {
                        glyph: text.clone(),
                        color: t.ahead,
                        description: format!(
                            "{} ahead of upstream (P to push)",
                            plural(status.ahead, "commit", "commits")
                        ),
                    },
                    AttentionCell::Behind => HoverHint {
                        glyph: text.clone(),
                        color: t.behind,
                        description: format!(
                            "{} behind upstream (p to pull)",
                            plural(status.behind, "commit", "commits")
                        ),
                    },
                    AttentionCell::DefaultBranchLag => {
                        let lag = lags.get(lag_idx);
                        lag_idx += 1;
                        let desc = match lag {
                            Some(lag) => format!(
                                "{} behind {}",
                                plural(lag.behind, "commit", "commits"),
                                lag.branch
                            ),
                            None => "Commits behind base branch".into(),
                        };
                        HoverHint {
                            glyph: text.clone(),
                            color: t.behind,
                            description: desc,
                        }
                    }
                    AttentionCell::DirtySub => HoverHint {
                        glyph: text.clone(),
                        color: t.dirty_submodule,
                        description: "Dirty submodule changes".into(),
                    },
                    AttentionCell::UnpushedSub => HoverHint {
                        glyph: text.clone(),
                        color: t.unpushed_submodule,
                        description: "Unpushed submodule commits".into(),
                    },
                    AttentionCell::FetchWarn => HoverHint {
                        glyph: text.clone(),
                        color: t.fetch_failed,
                        description: "Remote fetch failed (F7 for diagnostics)".into(),
                    },
                };
                segments.push((text, hint));
            }
        }

        let sub_count = self.submodule_counts.get(&entry.path).copied().unwrap_or(0);
        if sub_count > 0 {
            let expanded = self.submodules_expanded(&entry.path);
            let dirty = entry
                .status
                .as_ref()
                .is_some_and(|s| s.has_dirty_submodules);
            let text = disclosure(sub_count, expanded);
            let action = if expanded { "collapse" } else { "expand" };
            let description = if dirty {
                format!(
                    "{} (dirty; click or m to {action})",
                    plural(sub_count, "submodule", "submodules")
                )
            } else {
                format!(
                    "{} (click or m to {action})",
                    plural(sub_count, "submodule", "submodules")
                )
            };
            segments.push((
                text.clone(),
                HoverHint {
                    glyph: text,
                    color: t.dirty_submodule,
                    description,
                },
            ));
        }

        if let Some(summary) = crate::session::liveness::live_summary(&entry.path, &self.live_panes)
        {
            let hint = live_hover_hint(&summary, t);
            segments.push((hint.glyph.clone(), hint));
        }

        if let Some(status) = entry.status.as_ref()
            && !status.files.is_empty()
        {
            let text = format!("[{}]", status.files.len());
            segments.push((
                text.clone(),
                HoverHint {
                    glyph: text,
                    color: t.file_count,
                    description: format!(
                        "{} in working tree",
                        plural(status.files.len(), "changed file", "changed files")
                    ),
                },
            ));
        }

        for (i, (text, hint)) in segments.into_iter().enumerate() {
            if i > 0 {
                x = x.saturating_add(1);
            }
            let w = Span::raw(text.as_str()).width() as u16;
            if rel_col >= x && rel_col < x.saturating_add(w) {
                return Some(hint);
            }
            x = x.saturating_add(w);
        }
        None
    }

    fn worktree_row_hover(
        &self,
        repo_idx: usize,
        wt_idx: usize,
        rel_col: u16,
        width: u16,
    ) -> Option<HoverHint> {
        let entry = self.repos.get(repo_idx)?;
        let wt = entry.status.as_ref()?.worktree_info.get(wt_idx)?;
        let t = &self.theme.repo_list;

        let indent_w =
            Span::raw(checkout_indent_nested(self.is_repo_nested(repo_idx))).width() as u16;
        let matched = self
            .pr_worktree_highlight
            .as_ref()
            .is_some_and(|(path, _)| *path == wt.path);
        let prefix = if matched {
            WORKTREE_MATCH_PREFIX
        } else {
            WORKTREE_PREFIX
        };
        let prefix_w = Span::raw(prefix).width() as u16;
        let mut x = indent_w;

        // Worktree icon prefix (`  ⎇ ` or `› ⎇ `).
        if rel_col >= x && rel_col < x + prefix_w {
            return Some(HoverHint {
                glyph: "\u{2387}".into(),
                color: t.worktree_subtree_branch,
                description: if matched {
                    "Linked worktree matching selected PR".into()
                } else {
                    "Linked worktree".into()
                },
            });
        }
        x += prefix_w;

        // Dirty marker (`* ` or `  `).
        if rel_col >= x && rel_col < x + 2 {
            return wt.is_dirty.then(|| HoverHint {
                glyph: "*".into(),
                color: t.dirty_marker,
                description: "Uncommitted worktree changes".into(),
            });
        }
        x += 2;

        let sub_count = self.submodule_counts.get(&wt.path).copied().unwrap_or(0);
        let expanded = self.submodules_expanded(&wt.path);
        let control_text = (sub_count > 0).then(|| disclosure(sub_count, expanded));
        let base_lags: Vec<_> = [
            wt.default_branch_lag.as_ref(),
            wt.base_branch_lag.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let base_lag_texts: Vec<String> = base_lags
            .iter()
            .map(|lag| format!("{} ", default_branch_lag_label(lag)))
            .collect();

        let branch_budget = if control_text.is_some() || !base_lag_texts.is_empty() {
            let prefix_total = usize::from(x);
            let control_w = control_text
                .as_ref()
                .map_or(0, |text| Span::raw(text.as_str()).width() + 1);
            let status_w = if base_lag_texts.is_empty() {
                0
            } else {
                base_lag_texts
                    .iter()
                    .map(|text| Span::raw(text.as_str()).width())
                    .sum::<usize>()
                    + if wt.ahead > 0 {
                        format!("\u{2191}{} ", wt.ahead).chars().count()
                    } else {
                        0
                    }
                    + if wt.behind > 0 {
                        format!("\u{2193}{} ", wt.behind).chars().count()
                    } else {
                        0
                    }
            };
            usize::from(width).saturating_sub(prefix_total + control_w + status_w + 1)
        } else {
            usize::MAX
        };
        let mut branch = middle_ellipsize(&wt.branch, branch_budget);
        let mut chars = branch.chars().count();
        while Span::raw(branch.as_str()).width() > branch_budget {
            chars -= 1;
            branch = middle_ellipsize(&wt.branch, chars);
        }
        let branch_w = Span::raw(branch.as_str()).width();
        let padding = 12_usize.min(branch_budget).saturating_sub(branch_w) + 1;
        x = x.saturating_add((branch_w + padding) as u16);

        let has_control = control_text.is_some();
        if let Some(text) = control_text {
            let w = Span::raw(text.as_str()).width() as u16;
            if rel_col >= x && rel_col < x + w {
                let action = if expanded { "collapse" } else { "expand" };
                let description = if wt.has_dirty_submodules {
                    format!(
                        "{} (dirty; click or m to {action})",
                        plural(sub_count, "submodule", "submodules")
                    )
                } else {
                    format!(
                        "{} (click or m to {action})",
                        plural(sub_count, "submodule", "submodules")
                    )
                };
                return Some(HoverHint {
                    glyph: text,
                    color: t.dirty_submodule,
                    description,
                });
            }
            x = x.saturating_add(w + 1);
        }

        if wt.ahead > 0 {
            let text = format!("\u{2191}{}", wt.ahead);
            let w = Span::raw(text.as_str()).width() as u16;
            if rel_col >= x && rel_col < x + w {
                return Some(HoverHint {
                    glyph: text,
                    color: t.ahead,
                    description: format!(
                        "{} ahead of upstream (P to push)",
                        plural(wt.ahead, "commit", "commits")
                    ),
                });
            }
            x = x.saturating_add(w + 1);
        }

        if wt.behind > 0 {
            let text = format!("\u{2193}{}", wt.behind);
            let w = Span::raw(text.as_str()).width() as u16;
            if rel_col >= x && rel_col < x + w {
                return Some(HoverHint {
                    glyph: text,
                    color: t.behind,
                    description: format!(
                        "{} behind upstream (p to pull)",
                        plural(wt.behind, "commit", "commits")
                    ),
                });
            }
            x = x.saturating_add(w + 1);
        }

        for (lag, padded) in base_lags.iter().zip(&base_lag_texts) {
            let label = default_branch_lag_label(lag);
            let w = Span::raw(label.as_str()).width() as u16;
            if rel_col >= x && rel_col < x + w {
                return Some(HoverHint {
                    glyph: label,
                    color: t.behind,
                    description: format!(
                        "{} behind {}",
                        plural(lag.behind, "commit", "commits"),
                        lag.branch
                    ),
                });
            }
            x = x.saturating_add(Span::raw(padded.as_str()).width() as u16);
        }

        if wt.has_dirty_submodules && !has_control {
            if rel_col == x {
                return Some(HoverHint {
                    glyph: "\u{25c8}".into(),
                    color: t.dirty_submodule,
                    description: "Dirty submodule changes".into(),
                });
            }
            x = x.saturating_add(2);
        }

        if wt.has_unpushed_submodules {
            if rel_col == x {
                return Some(HoverHint {
                    glyph: "\u{21e1}".into(),
                    color: t.unpushed_submodule,
                    description: "Unpushed submodule commits".into(),
                });
            }
            x = x.saturating_add(2);
        }

        if wt.file_count > 0 {
            let text = format!("[{}]", wt.file_count);
            let w = Span::raw(text.as_str()).width() as u16;
            if rel_col >= x && rel_col < x + w {
                return Some(HoverHint {
                    glyph: text,
                    color: t.file_count,
                    description: format!(
                        "{} in worktree",
                        plural(wt.file_count, "changed file", "changed files")
                    ),
                });
            }
            x = x.saturating_add(w + 1);
        }

        if let Some(summary) = crate::session::liveness::live_summary(&wt.path, &self.live_panes) {
            let hint = live_hover_hint(&summary, t);
            let w = Span::raw(hint.glyph.as_str()).width() as u16;
            if rel_col >= x && rel_col < x + w {
                return Some(hint);
            }
        }
        None
    }

    fn submodule_row_hover(
        &self,
        repo: usize,
        worktree: Option<usize>,
        index: usize,
        rel_col: u16,
        layout: &RowLayout,
        width: u16,
    ) -> Option<HoverHint> {
        let (parent_path, submodule) = self.submodule_at(repo, worktree, index)?;
        let theme = &self.theme.repo_list;
        let indent = checkout_indent_nested(self.is_repo_nested(repo));
        let depth = 1 + usize::from(worktree.is_some());
        let leading = format!("{indent}{}", CHILD_INDENT.repeat(depth));
        let leading_w = Span::raw(leading.as_str()).width();
        let connector = format!("{leading}{NESTED_CONNECTOR}");
        let connector_w = Span::raw(connector.as_str()).width();
        let marker = if submodule.state.is_some() {
            "* "
        } else {
            "  "
        };
        let marker_w = Span::raw(marker).width();

        if usize::from(rel_col) >= leading_w && usize::from(rel_col) < connector_w {
            return Some(HoverHint {
                glyph: NESTED_CONNECTOR.trim().into(),
                color: theme.worktree_subtree_icon,
                description: "Git submodule".into(),
            });
        }

        if usize::from(rel_col) >= connector_w && usize::from(rel_col) < connector_w + marker_w {
            return submodule.state.as_ref().map(|state| {
                let desc = match state {
                    SubmoduleState::Modified => "Submodule commit differs from parent",
                    SubmoduleState::Uninitialized => "Submodule is not initialized",
                    SubmoduleState::Dirty => "Submodule has uncommitted changes",
                };
                HoverHint {
                    glyph: "*".into(),
                    color: theme.dirty_marker,
                    description: desc.into(),
                }
            });
        }

        let mut all_tail: Vec<(String, HoverHint)> = Vec::new();
        if submodule.ahead > 0 {
            let text = format!("\u{2191}{}", submodule.ahead);
            all_tail.push((
                text.clone(),
                HoverHint {
                    glyph: text,
                    color: theme.ahead,
                    description: format!(
                        "{} ahead of upstream",
                        plural(submodule.ahead, "commit", "commits")
                    ),
                },
            ));
        }
        if submodule.behind > 0 {
            let text = format!("\u{2193}{}", submodule.behind);
            all_tail.push((
                text.clone(),
                HoverHint {
                    glyph: text,
                    color: theme.behind,
                    description: format!(
                        "{} behind upstream",
                        plural(submodule.behind, "commit", "commits")
                    ),
                },
            ));
        }
        let child_path = parent_path.join(&submodule.path);
        if let Some(summary) = crate::session::liveness::live_summary(&child_path, &self.live_panes)
        {
            let hint = live_hover_hint(&summary, theme);
            all_tail.push((hint.glyph.clone(), hint));
        }

        let branch_raw = submodule.head.as_ref().map(|head| match head {
            SubmoduleHead::Branch(name) => name.as_str(),
            SubmoduleHead::Unborn => "(no branch)",
            SubmoduleHead::Detached => "HEAD",
        });

        let raw_path = submodule.path.display().to_string();
        let raw_path_w = Span::raw(raw_path.as_str()).width();
        let width_usize = usize::from(width);
        let prefix_w = connector_w + marker_w;

        let (path_text, branch, tail) = if width_usize == 0 {
            (raw_path, branch_raw.map(str::to_string), all_tail)
        } else {
            let min_path = raw_path_w.min(6).min(width_usize.saturating_sub(prefix_w));
            let mut used = prefix_w + min_path;
            let mut tail = Vec::with_capacity(all_tail.len());
            for (text, hint) in all_tail {
                let seg_w = Span::raw(text.as_str()).width();
                if used + 1 + seg_w <= width_usize {
                    used += 1 + seg_w;
                    tail.push((text, hint));
                }
            }
            let branch = branch_raw.and_then(|raw_branch| {
                let avail = width_usize.saturating_sub(used);
                if avail < 2 {
                    return None;
                }
                let cap = (width_usize / 3)
                    .max(usize::from(layout.branch_col))
                    .min(avail - 1);
                let text = ellipsize_to_width(raw_branch, cap);
                let branch_w = Span::raw(text.as_str()).width();
                if branch_w == 0 || used + 1 + branch_w > width_usize {
                    return None;
                }
                used += 1 + branch_w;
                Some(text)
            });
            let path_budget = min_path + width_usize.saturating_sub(used);
            let path_text = ellipsize_to_width(&raw_path, path_budget);
            (path_text, branch, tail)
        };

        let tail_w: usize = tail
            .iter()
            .map(|(text, _)| Span::raw(text.as_str()).width())
            .sum::<usize>()
            + tail.len().saturating_sub(1);
        let tail_reserved = if tail.is_empty() { 0 } else { 1 + tail_w };

        let mut x = prefix_w + Span::raw(path_text.as_str()).width();

        if let Some(branch_text) = branch {
            let branch_w = Span::raw(branch_text.as_str()).width();
            let branch_and_tail_w = branch_w + tail_reserved;
            let max_start = if width_usize > 0 {
                width_usize.saturating_sub(branch_and_tail_w)
            } else {
                usize::MAX
            };
            let start = usize::from(layout.branch_x()).min(max_start).max(x + 1);
            x = start + branch_w;
        }

        if !tail.is_empty() {
            let max_start = if width_usize > 0 {
                width_usize.saturating_sub(tail_w)
            } else {
                usize::MAX
            };
            let mut tx = usize::from(layout.attention_x()).min(max_start).max(x + 1);
            for (i, (text, hint)) in tail.into_iter().enumerate() {
                if i > 0 {
                    tx += 1;
                }
                let seg_w = Span::raw(text.as_str()).width();
                if usize::from(rel_col) >= tx && usize::from(rel_col) < tx + seg_w {
                    return Some(hint);
                }
                tx += seg_w;
            }
        }
        None
    }

    fn stash_row_hover(
        &self,
        repo_idx: usize,
        stash_idx: usize,
        rel_col: u16,
    ) -> Option<HoverHint> {
        let entry = self.repos.get(repo_idx)?;
        let stash = entry.status.as_ref()?.stashes.get(stash_idx)?;
        let label = format!("    $ stash@{{{}}} ", stash.index);
        let start = 4u16;
        let end = Span::raw(label.as_str()).width() as u16;
        (rel_col >= start && rel_col < end).then(|| HoverHint {
            glyph: "$".into(),
            color: self.theme.repo_list.stash,
            description: format!(
                "Stashed changes stash@{{{}}} (click/Enter to preview)",
                stash.index
            ),
        })
    }
}

#[cfg(test)]
mod tests;

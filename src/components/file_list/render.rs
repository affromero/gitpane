use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::components::scroll_pane::BarColors;
use crate::i18n::t;
use crate::text_width::width;

use super::*;

pub(super) const H_SCROLL_STEP: u16 = 4;
pub(super) const H_SCROLL_ARROW_STEP: u16 = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HScrollArrow {
    Left,
    Right,
}

impl FileList {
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
            true
        } else {
            false
        }
    }

    pub(super) fn scroll_right(&mut self, cols: u16) -> bool {
        let next = self.h_scroll.saturating_add(cols).min(self.max_h_scroll);
        if next != self.h_scroll {
            self.h_scroll = next;
            true
        } else {
            false
        }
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

    pub(super) fn draw_file_list(&mut self, frame: &mut Frame, area: Rect) {
        let t = self.theme.file_list.clone();
        let border_color = if self.focused && !self.viewing_diff() {
            t.border_focused
        } else {
            t.border_unfocused
        };

        let mut title = match self.source.as_ref() {
            None => t!("files.changes_title").to_string(),
            Some(FileSource::WorkingTree { name, .. }) => {
                t!("files.changes_repo_title", name = name)
            }
            Some(FileSource::Stash(stash)) => t!("files.stash_title", stash = stash.title()),
        };
        if self.searching || self.filter.is_active() {
            title = format!("{title} /{}▏ ", self.filter.query());
        }

        let mut block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        let recorded = self
            .state
            .selected()
            .and_then(|i| self.files.get(i))
            .and_then(|entry| entry.recorded_commits);
        let mut bottom_left_width: u16 = 0;
        if let Some((old, new)) = recorded {
            let (old, new) = (old.to_string(), new.to_string());
            let common = old.len().min(new.len());
            let length = (7.min(common)..=common)
                .find(|&n| old[..n] != new[..n])
                .unwrap_or(common);
            let pair = format!("{} → {}", &old[..length], &new[..length]);
            let detail = t!("files.recorded_commit", pair = pair);
            let label = if width(&detail) + 2 <= usize::from(area.width) {
                detail
            } else {
                pair
            };
            bottom_left_width =
                u16::try_from(Line::from(label.as_str()).width()).unwrap_or(u16::MAX);
            block = block.title_bottom(label);
        }

        if self.files.is_empty() {
            self.clear_h_scroll();
            let (msg, style) = match &self.content_state {
                ContentState::Loading => (t!("files.loading_stash").to_string(), t.empty_text),
                ContentState::Error(error) => (error.clone(), t.status_deleted),
                ContentState::Ready => match self.source.as_ref() {
                    None => (t!("files.select_repository").to_string(), t.empty_text),
                    Some(FileSource::Stash(_)) => {
                        (t!("files.stash_empty").to_string(), t.empty_text)
                    }
                    Some(FileSource::WorkingTree { .. }) => {
                        (t!("files.no_changes").to_string(), t.empty_text)
                    }
                },
            };
            let paragraph = Paragraph::new(msg)
                .style(Style::default().fg(style))
                .block(block)
                .wrap(ratatui::widgets::Wrap { trim: false });
            frame.render_widget(paragraph, area);
            return;
        }

        let inner = block.inner(area);
        if inner.width == 0 || inner.height == 0 {
            self.clear_h_scroll();
            frame.render_widget(block, area);
            return;
        }

        let has_no_match_footer = self.filter.is_active() && self.filter.count() == 0;
        let total_items = self.files.len() + usize::from(has_no_match_footer);
        let (visible_range, local_state) =
            crate::components::list_viewport_window(total_items, inner, &mut self.state);
        let query_lower = self.filter.query().to_lowercase();
        let file_end = visible_range.end.min(self.files.len());
        let file_start = visible_range.start.min(file_end);

        let mut visible_lines: Vec<Line<'_>> = self.files[file_start..file_end]
            .iter()
            .enumerate()
            .map(|(offset, entry)| {
                let file_index = file_start + offset;
                let mut item_style = Style::default();
                if self.filter.is_active() && self.filter.position_of(file_index).is_some() {
                    item_style = item_style.add_modifier(Modifier::BOLD);
                }
                let color = match entry.status {
                    FileStatus::Modified => t.status_modified,
                    FileStatus::Added => t.status_added,
                    FileStatus::Deleted => t.status_deleted,
                    FileStatus::Renamed => t.status_renamed,
                    FileStatus::Untracked => t.status_untracked,
                    FileStatus::Conflicted => t.status_conflicted,
                };

                let mut spans = vec![Span::styled(
                    format!(" {} ", entry.status.label()),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                )];

                if entry.is_submodule {
                    spans.extend(submodule_tag_spans(
                        &entry.submodule_state,
                        &entry.submodule_head,
                        &entry.submodule_warn,
                        &t,
                    ));
                }

                if let Some(stash_file) = self
                    .stash_files
                    .as_ref()
                    .and_then(|files| files.get(file_index))
                {
                    if stash_file.source == crate::git::stash::StashSource::SavedUntracked {
                        spans.push(Span::styled(
                            t!("files.tag_saved_untracked"),
                            Style::default().fg(t.status_untracked),
                        ));
                    }
                    if stash_file.is_binary {
                        spans.push(Span::styled(
                            t!("files.tag_binary"),
                            Style::default().fg(t.status_modified),
                        ));
                    }
                }

                let path_color = if entry.is_submodule {
                    t.submodule_path
                } else {
                    t.regular_path
                };
                let path_str = &self.path_strings[file_index];
                spans.extend(crate::components::highlight_matches_lower(
                    path_str,
                    &query_lower,
                    Style::default().fg(path_color),
                    Style::default()
                        .fg(t.border_focused)
                        .add_modifier(Modifier::BOLD),
                ));

                Line::from(spans).patch_style(item_style)
            })
            .collect();

        // No-matches note when the filter hides everything (very large lists).
        if has_no_match_footer && visible_range.contains(&self.files.len()) {
            visible_lines.push(Line::from(Span::styled(
                t!("files.no_matching"),
                Style::default().fg(t.empty_text),
            )));
        }

        let max_line_width = visible_lines.iter().map(Line::width).max().unwrap_or(0);
        let max_h_scroll = max_line_width
            .saturating_sub(usize::from(inner.width))
            .min(usize::from(u16::MAX)) as u16;
        self.max_h_scroll = max_h_scroll;
        self.h_scroll = self.h_scroll.min(max_h_scroll);
        self.left_arrow = None;
        self.right_arrow = None;

        let search_input = (recorded.is_none() && (self.searching || self.filter.is_active()))
            .then(|| format!(" /{}▏ ", self.filter.query()));
        if let Some(ref input) = search_input {
            bottom_left_width =
                u16::try_from(Line::from(input.as_str()).width()).unwrap_or(u16::MAX);
        }

        if max_h_scroll > 0 && area.height >= 2 {
            let bottom_y = area.y + area.height - 1;
            let show_left = self.h_scroll > 0;
            let show_right = self.h_scroll < max_h_scroll;
            let inner_w = area.width.saturating_sub(2);
            let arrow_style = Style::default()
                .fg(t.border_focused)
                .add_modifier(Modifier::BOLD);
            if bottom_left_width == 0 {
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
            } else {
                let avail = inner_w.saturating_sub(bottom_left_width);
                if show_left && show_right && avail >= 6 {
                    block = block.title_bottom(
                        Line::from(Span::styled(" \u{2039}  \u{203a} ", arrow_style))
                            .right_aligned(),
                    );
                    self.left_arrow = Some(Rect::new(area.right() - 7, bottom_y, 3, 1));
                    self.right_arrow = Some(Rect::new(area.right() - 4, bottom_y, 3, 1));
                } else if show_left && avail >= 3 {
                    block = block.title_bottom(
                        Line::from(Span::styled(" \u{2039} ", arrow_style)).right_aligned(),
                    );
                    self.left_arrow = Some(Rect::new(area.right() - 4, bottom_y, 3, 1));
                } else if show_right && avail >= 3 {
                    block = block.title_bottom(
                        Line::from(Span::styled(" \u{203a} ", arrow_style)).right_aligned(),
                    );
                    self.right_arrow = Some(Rect::new(area.right() - 4, bottom_y, 3, 1));
                }
            }
        }

        let highlight_style = Style::default()
            .bg(t.selection_bg)
            .add_modifier(Modifier::BOLD);
        let selected_visual_row = local_state
            .selected()
            .filter(|&idx| idx < visible_lines.len());
        if let Some(visual_idx) = selected_visual_row {
            visible_lines[visual_idx] = visible_lines[visual_idx]
                .clone()
                .patch_style(highlight_style);
        }

        let selection_bg = t.selection_bg;
        let border_focused = t.border_focused;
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

        // Bottom input line: makes the typing mode unmistakable even while the
        // query is still empty (it would otherwise look like nothing happened).
        if let Some(input) = search_input {
            let over = Rect::new(
                area.x + 1,
                area.y + area.height.saturating_sub(1),
                (area.width.saturating_sub(2)).min(width(&input) as u16),
                1,
            );
            frame.render_widget(
                Paragraph::new(input).style(Style::default().fg(border_focused).bg(selection_bg)),
                over,
            );
        }
    }
    pub(super) fn draw_diff(&mut self, frame: &mut Frame, area: Rect) {
        // `draw` stored this same rect in `self.diff_area`, so every consumer's
        // cache key stays one width.
        let pane = area;
        if !self.ensure_diff_rows(pane) {
            return;
        }
        let Some(ref content) = self.diff_content else {
            return;
        };
        let Some(layout) = self.diff_scroll_layout_for(pane, self.diff_scroll) else {
            return;
        };
        let Some((_, _, rows)) = self.diff_rows.as_ref() else {
            return;
        };

        let t = &self.theme.file_list;
        let title = match self.source.as_ref() {
            Some(FileSource::Stash(stash)) => t!(
                "files.diff_stash_title",
                repo = stash.repo_name,
                label = stash.label
            ),
            Some(FileSource::WorkingTree { name, .. }) => {
                t!("files.diff_repo_title", name = name)
            }
            None => t!("files.diff_title").to_string(),
        };
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.diff_border));

        // Only the viewport's rows are built and wrapped (the index locates the
        // window by byte range), so a long diff scrolls as fast at the bottom
        // as at the top.
        let lines = scroll_pane::window_lines(
            content,
            rows.index(),
            layout.gauge.offset(),
            usize::from(layout.content.height),
            |line| diff_line_style(line, t),
        );
        let gauge = scroll_pane::render_window_pane(
            frame,
            pane,
            block,
            lines,
            layout,
            BarColors {
                thumb: t.diff_scrollbar_thumb,
                track: t.diff_scrollbar_track,
            },
        );
        self.diff_scroll = gauge.offset();
    }
}

/// The style of one diff line, from its prefix: added, removed, hunk header,
/// file metadata, or context.
fn diff_line_style(line: &str, t: &FileListTheme) -> Style {
    if line.starts_with('+') && !line.starts_with("+++") {
        Style::default().fg(t.diff_added)
    } else if line.starts_with('-') && !line.starts_with("---") {
        Style::default().fg(t.diff_removed)
    } else if line.starts_with("@@") {
        Style::default().fg(t.diff_hunk)
    } else if line.starts_with("diff ") || line.starts_with("index ") {
        Style::default().fg(t.diff_meta)
    } else {
        Style::default().fg(t.diff_context)
    }
}

/// Build the `[sub: …]` tag spans for a submodule file row. `state`, `head`,
/// and `warn` are independent and compose, e.g. `[sub: +commit @feature ↑3 ↛merge]`.
pub(super) fn submodule_tag_spans(
    state: &Option<SubmoduleState>,
    head: &Option<SubmoduleHead>,
    warn: &SubmoduleWarn,
    theme: &FileListTheme,
) -> Vec<Span<'static>> {
    let bracket_style = Style::default().fg(theme.submodule_bracket);
    let branch_style = Style::default().fg(theme.submodule_branch);
    let unpushed_style = Style::default().fg(theme.submodule_unpushed);
    let unreach_style = Style::default().fg(theme.submodule_unreachable);
    let merge_style = Style::default().fg(theme.submodule_needs_merge);

    let mut inner: Vec<Span<'static>> = Vec::new();

    let state_label = match state {
        Some(SubmoduleState::Modified) => Some(t!("files.sub_new_commit")),
        Some(SubmoduleState::Uninitialized) => Some(t!("files.sub_uninit")),
        Some(SubmoduleState::Dirty) => Some(t!("files.sub_dirty")),
        None => None,
    };

    // Uninitialized takes precedence: never compose with branch/warn —
    // `sub.open()` can't introspect the inner repo, so those fields are empty.
    let suppress_warn = matches!(state, Some(SubmoduleState::Uninitialized));

    if let Some(label) = state_label {
        inner.push(Span::styled(label, bracket_style));
    }

    // Push a separating space when the tag already has content.
    fn sep(inner: &mut Vec<Span<'static>>, style: Style) {
        if !inner.is_empty() {
            inner.push(Span::styled(" ", style));
        }
    }

    if !suppress_warn {
        // Branch indicator: `@feature`, `@detached`, or `@(no branch)` for unborn HEAD.
        if let Some(h) = head {
            let label = match h {
                SubmoduleHead::Branch(name) => format!("@{name}"),
                SubmoduleHead::Unborn => t!("files.sub_no_branch").to_string(),
                SubmoduleHead::Detached => t!("files.sub_detached").to_string(),
            };
            sep(&mut inner, bracket_style);
            inner.push(Span::styled(label, branch_style));
        }

        // Push/merge warnings. `⚠unreach` (on no remote) dominates; otherwise
        // `↑N` (ahead of upstream) and `↛merge` (missing from the target branch)
        // compose additively.
        if warn.pointer_unreachable {
            sep(&mut inner, bracket_style);
            inner.push(Span::styled(t!("files.sub_unreachable"), unreach_style));
        } else {
            if warn.unpushed_commits > 0 {
                sep(&mut inner, bracket_style);
                inner.push(Span::styled(
                    format!("\u{2191}{}", warn.unpushed_commits),
                    unpushed_style,
                ));
            }
            if warn.needs_merge_to_default {
                sep(&mut inner, bracket_style);
                inner.push(Span::styled(t!("files.sub_needs_merge"), merge_style));
            }
        }
    }

    if inner.is_empty() {
        // No state and no warn — fall back to a plain "[submodule]" tag
        // (matches the prior behavior for submodules with no signal).
        return vec![Span::styled(t!("files.sub_plain_tag"), bracket_style)];
    }

    let mut out = Vec::with_capacity(inner.len() + 2);
    out.push(Span::styled(t!("files.sub_open"), bracket_style));
    out.extend(inner);
    out.push(Span::styled(t!("files.sub_close"), bracket_style));
    out
}

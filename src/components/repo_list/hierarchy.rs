use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use super::layout::{RowLayout, is_default_branch};
use super::{
    DisplayRow, NESTED_BADGE, NESTED_CONNECTOR, RepoEntry, RepoList, RowId, middle_ellipsize,
};
use crate::git::status::{SubmoduleHead, SubmoduleInfo};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::ListItem,
};
use std::{
    ops::Range,
    path::{Path, PathBuf},
};

pub(super) const CHILD_INDENT: &str = "  ";
pub(super) const WORKTREE_PREFIX: &str = "  ⎇ ";
pub(super) const WORKTREE_MATCH_PREFIX: &str = "› ⎇ ";

pub(super) fn checkout_indent_nested(nested: bool) -> &'static str {
    if nested { CHILD_INDENT } else { "" }
}

fn truncate_graphemes_to_width(text: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for grapheme in Span::raw(text).styled_graphemes(Style::default()) {
        let width = Span::raw(grapheme.symbol).width();
        if used + width > max_width {
            break;
        }
        out.push_str(grapheme.symbol);
        used += width;
    }
    out
}

pub(super) fn ellipsize_to_width(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if Span::raw(text).width() <= max_width {
        return text.to_string();
    }
    let parts: Vec<&str> = text.split(['/', '\\']).collect();
    if parts.len() > 1 {
        let head = parts.first().copied().unwrap_or(text);
        let tail = parts.last().copied().unwrap_or(text);
        let head_tail = format!("{head}/…/{tail}");
        if Span::raw(head_tail.as_str()).width() <= max_width {
            return head_tail;
        }
        let tail_only = format!("…/{tail}");
        if Span::raw(tail_only.as_str()).width() <= max_width {
            return tail_only;
        }
    }
    let prefix = truncate_graphemes_to_width(text, max_width.saturating_sub(1));
    format!("{prefix}…")
}

impl RepoList {
    pub(super) fn is_repo_nested(&self, repo_idx: usize) -> bool {
        self.is_nested.get(repo_idx).copied().unwrap_or(false)
    }

    pub(super) fn compute_rows_signature(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.repos.len().hash(&mut hasher);
        self.expand_worktrees.hash(&mut hasher);
        self.reverse_submodules.hash(&mut hasher);
        for entry in &self.repos {
            entry.path.hash(&mut hasher);
            entry.gitlink.hash(&mut hasher);
            self.worktrees_expanded_path(&entry.path).hash(&mut hasher);
            self.stashes_expanded_path(&entry.path).hash(&mut hasher);
            self.submodules_expanded(&entry.path).hash(&mut hasher);
            match &entry.status {
                Some(status) => {
                    true.hash(&mut hasher);
                    status.stashes.len().hash(&mut hasher);
                    status.checkout_submodules.len().hash(&mut hasher);
                    for sub in &status.checkout_submodules {
                        sub.path.hash(&mut hasher);
                    }
                    status.worktree_info.len().hash(&mut hasher);
                    for wt in &status.worktree_info {
                        wt.path.hash(&mut hasher);
                        self.submodules_expanded(&wt.path).hash(&mut hasher);
                        wt.checkout_submodules.len().hash(&mut hasher);
                        for sub in &wt.checkout_submodules {
                            sub.path.hash(&mut hasher);
                        }
                    }
                }
                None => false.hash(&mut hasher),
            }
        }
        hasher.finish()
    }

    /// Recompute `display_rows` only when the underlying repo/expansion layout
    /// has changed since the last rebuild.
    pub(super) fn ensure_display_rows(&mut self) {
        let sig = self.compute_rows_signature();
        if self.rows_signature != Some(sig) {
            self.rebuild_display_rows_with_signature(sig);
        }
    }

    /// Recompute display_rows from repos + expansion state.
    pub(super) fn rebuild_display_rows(&mut self) {
        let sig = self.compute_rows_signature();
        self.rebuild_display_rows_with_signature(sig);
    }

    fn rebuild_display_rows_with_signature(&mut self, sig: u64) {
        let parents = parents_for(&self.repos);
        self.is_nested = parents.iter().map(Option::is_some).collect();
        self.submodule_counts = child_counts_with_parents(&self.repos, &parents);
        self.display_rows = rows_with_parents(self, &parents);
        self.rows_signature = Some(sig);
    }

    pub(crate) fn forget_submodule_disclosures(&mut self, repo: &Path) {
        self.collapsed_submodules.retain(|_, owner| owner != repo);
    }

    pub(super) fn render_worktree_item(
        &self,
        repo_idx: usize,
        entry: &RepoEntry,
        wt_idx: usize,
        width: u16,
    ) -> (ListItem<'static>, Option<Range<u16>>) {
        let t = &self.theme.repo_list;
        let wt = &entry.status.as_ref().unwrap().worktree_info[wt_idx];
        let matched = self
            .pr_worktree_highlight
            .as_ref()
            .filter(|(path, _)| *path == wt.path);
        let marker = if let Some((_, pulse)) = matched {
            let mut style = Style::default()
                .fg(self.theme.overlay.help_key)
                .add_modifier(Modifier::BOLD);
            if *pulse {
                style = style.add_modifier(Modifier::REVERSED);
            }
            Span::styled(WORKTREE_MATCH_PREFIX, style)
        } else {
            Span::styled(
                WORKTREE_PREFIX,
                Style::default().fg(t.worktree_subtree_branch),
            )
        };
        let mut spans = vec![
            Span::raw(checkout_indent_nested(self.is_repo_nested(repo_idx))),
            marker,
        ];
        if wt.is_dirty {
            spans.push(Span::styled("* ", Style::default().fg(t.dirty_marker)));
        } else {
            spans.push(Span::raw("  "));
        }
        let count = self.submodule_counts.get(&wt.path).copied().unwrap_or(0);
        let control = (count > 0).then(|| {
            let mut style = Style::default().fg(t.dirty_submodule);
            if !wt.has_dirty_submodules {
                style = style.add_modifier(Modifier::DIM);
            }
            Span::styled(disclosure(count, self.submodules_expanded(&wt.path)), style)
        });
        let base_lags = [
            wt.default_branch_lag.as_ref(),
            wt.base_branch_lag.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(|lag| {
            Span::styled(
                format!("{} ", super::layout::default_branch_lag_label(lag)),
                Style::default().fg(t.behind),
            )
        })
        .collect::<Vec<_>>();
        let task_badge = self.worktree_tasks.get(&wt.path);
        let branch_budget = if control.is_some() || !base_lags.is_empty() || task_badge.is_some() {
            let prefix_width: usize = spans.iter().map(Span::width).sum();
            let control_width = control.as_ref().map_or(0, |control| control.width() + 1);
            let mut status_width = if base_lags.is_empty() && task_badge.is_none() {
                0
            } else {
                base_lags.iter().map(Span::width).sum::<usize>()
                    + if wt.ahead > 0 {
                        format!("↑{} ", wt.ahead).chars().count()
                    } else {
                        0
                    }
                    + if wt.behind > 0 {
                        format!("↓{} ", wt.behind).chars().count()
                    } else {
                        0
                    }
            };
            if let Some(badge) = task_badge {
                if wt.file_count > 0 {
                    status_width += format!("[{}] ", wt.file_count).chars().count();
                }
                if crate::session::liveness::live_summary(&wt.path, &self.live_panes).is_some() {
                    status_width += 2;
                }
                status_width += badge.id.chars().count() + 3;
            }
            usize::from(width).saturating_sub(prefix_width + control_width + status_width + 1)
        } else {
            usize::MAX
        };
        let mut branch = middle_ellipsize(&wt.branch, branch_budget);
        let mut chars = branch.chars().count();
        while Span::raw(branch.as_str()).width() > branch_budget {
            chars -= 1;
            branch = middle_ellipsize(&wt.branch, chars);
        }
        let padding = 12_usize
            .min(branch_budget)
            .saturating_sub(Span::raw(branch.as_str()).width())
            + 1;
        spans.push(Span::styled(
            format!("{branch}{:padding$}", ""),
            Style::default().fg(t.worktree_subtree_branch),
        ));
        let disclosure_columns = control.map(|control| {
            let start = spans.iter().map(Span::width).sum::<usize>() as u16;
            let end = start + control.width() as u16;
            spans.push(control);
            spans.push(Span::raw(" "));
            start..end
        });
        if wt.ahead > 0 {
            spans.push(Span::styled(
                format!("\u{2191}{} ", wt.ahead),
                Style::default().fg(t.ahead),
            ));
        }
        if wt.behind > 0 {
            spans.push(Span::styled(
                format!("\u{2193}{} ", wt.behind),
                Style::default().fg(t.behind),
            ));
        }
        spans.extend(base_lags);
        if wt.has_dirty_submodules && disclosure_columns.is_none() {
            spans.push(Span::styled(
                "\u{25c8} ",
                Style::default().fg(t.dirty_submodule),
            ));
        }
        if wt.has_unpushed_submodules {
            spans.push(Span::styled(
                "\u{21e1} ",
                Style::default().fg(t.unpushed_submodule),
            ));
        }
        if wt.file_count > 0 {
            spans.push(Span::styled(
                format!("[{}] ", wt.file_count),
                Style::default().fg(t.file_count),
            ));
        }
        if let Some(summary) = crate::session::liveness::live_summary(&wt.path, &self.live_panes) {
            let (glyph, color) = super::item::live_indicator(&summary, t);
            spans.push(Span::styled(
                format!("{glyph} "),
                Style::default().fg(color),
            ));
        }
        if let Some(badge) = self.worktree_tasks.get(&wt.path) {
            let badge_color = match badge.readiness {
                crate::tasks::TaskReadiness::Ready => t.task_ready,
                crate::tasks::TaskReadiness::InProgress => t.task_in_progress,
                crate::tasks::TaskReadiness::Blocked => t.task_blocked,
                crate::tasks::TaskReadiness::Closed => t.task_closed,
                crate::tasks::TaskReadiness::Deferred | crate::tasks::TaskReadiness::Other => {
                    t.branch_default
                }
            };
            spans.push(Span::styled(
                format!("{} {} ", badge.readiness.glyph(), badge.id),
                Style::default().fg(badge_color),
            ));
        }
        let item = ListItem::new(Line::from(spans));
        let item = if matched.is_some() {
            item.style(
                Style::default()
                    .bg(self.theme.overlay.help_bg)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            item
        };
        (item, disclosure_columns)
    }

    pub(super) fn submodules_expanded(&self, path: &Path) -> bool {
        !self.collapsed_submodules.contains_key(path)
    }

    pub(super) fn toggle_selected_submodules(&mut self) -> bool {
        let Some(row) = self.state.selected().and_then(|i| self.display_rows.get(i)) else {
            return false;
        };
        let owner = match *row {
            DisplayRow::Repo(i) => {
                let own = Parent::Repo(i);
                if self.child_count(own) > 0 {
                    Some(own)
                } else {
                    parent(&self.repos, &self.repos[i])
                }
            }
            DisplayRow::Worktree(i, w) | DisplayRow::Submodule(i, Some(w), _) => {
                Some(Parent::Worktree(i, w))
            }
            DisplayRow::Submodule(i, None, _) | DisplayRow::Stash(i, _) => Some(Parent::Repo(i)),
        };
        owner.is_some_and(|owner| self.toggle_submodules(owner))
    }

    fn child_count(&self, owner: Parent) -> usize {
        let path = match owner {
            Parent::Repo(i) => &self.repos[i].path,
            Parent::Worktree(i, w) => &self.repos[i].status.as_ref().unwrap().worktree_info[w].path,
        };
        self.submodule_counts.get(path).copied().unwrap_or(0)
    }

    pub(super) fn toggle_submodules(&mut self, owner: Parent) -> bool {
        if self.child_count(owner) == 0 {
            return false;
        }
        let (path, repo, owner_row) = match owner {
            Parent::Repo(i) => (
                self.repos[i].path.clone(),
                self.repos[i].path.clone(),
                DisplayRow::Repo(i),
            ),
            Parent::Worktree(i, w) => (
                self.repos[i].status.as_ref().unwrap().worktree_info[w]
                    .path
                    .clone(),
                self.repos[i].path.clone(),
                DisplayRow::Worktree(i, w),
            ),
        };
        let previous = self.selected_row_id();
        let collapsing = !self.collapsed_submodules.contains_key(&path);
        if collapsing {
            self.collapsed_submodules.insert(path.clone(), repo);
        } else {
            self.collapsed_submodules.remove(&path);
        }
        self.resync_rows(previous.clone());
        let changed = self.selected_row_id() != previous;
        if collapsing
            && changed
            && let Some(index) = self.display_rows.iter().position(|row| *row == owner_row)
        {
            self.state.select(Some(index));
        }
        self.selected_row_id() != previous
    }

    /// Identify the selection across sorting and status updates.
    pub fn selected_row_id(&self) -> Option<RowId> {
        let di = self.state.selected()?;
        match self.display_rows.get(di)? {
            DisplayRow::Repo(i) => Some(RowId::Repo(self.repos.get(*i)?.path.clone())),
            DisplayRow::Worktree(ri, wi) => {
                Some(RowId::Worktree(self.repos.get(*ri)?.path.clone(), *wi))
            }
            DisplayRow::Submodule(ri, wi, si) => {
                let (parent, submodule) = self.submodule_at(*ri, *wi, *si)?;
                Some(RowId::Submodule(
                    self.repos.get(*ri)?.path.clone(),
                    parent.join(&submodule.path),
                ))
            }
            DisplayRow::Stash(ri, si) => {
                let entry = self.repos.get(*ri)?;
                let oid = entry.status.as_ref()?.stashes.get(*si)?.oid.clone();
                Some(RowId::Stash(entry.path.clone(), oid))
            }
        }
    }

    pub fn selected_submodule_uninitialized(&self) -> bool {
        let Some(DisplayRow::Submodule(repo, worktree, index)) = self
            .state
            .selected()
            .and_then(|selected| self.display_rows.get(selected))
        else {
            return false;
        };
        self.submodule_at(*repo, *worktree, *index)
            .is_some_and(|(_, submodule)| {
                submodule.state == Some(crate::git::status::SubmoduleState::Uninitialized)
            })
    }

    pub fn selected_submodule_path(&self) -> Option<std::path::PathBuf> {
        let selected = self.state.selected()?;
        let DisplayRow::Submodule(repo, worktree, index) = self.display_rows.get(selected)? else {
            return None;
        };
        let (parent, submodule) = self.submodule_at(*repo, *worktree, *index)?;
        Some(parent.join(&submodule.path))
    }

    pub(super) fn submodule_at(
        &self,
        repo: usize,
        worktree: Option<usize>,
        submodule: usize,
    ) -> Option<(&Path, &SubmoduleInfo)> {
        let entry = self.repos.get(repo)?;
        let status = entry.status.as_ref()?;
        match worktree {
            Some(index) => {
                let worktree = status.worktree_info.get(index)?;
                Some((&worktree.path, worktree.checkout_submodules.get(submodule)?))
            }
            None => Some((&entry.path, status.checkout_submodules.get(submodule)?)),
        }
    }

    pub(super) fn render_submodule_item(
        &self,
        repo: usize,
        worktree: Option<usize>,
        index: usize,
        layout: &RowLayout,
        width: u16,
    ) -> ListItem<'static> {
        let Some((parent_path, submodule)) = self.submodule_at(repo, worktree, index) else {
            return ListItem::new("");
        };
        let theme = &self.theme.repo_list;
        let indent = checkout_indent_nested(self.is_repo_nested(repo));
        let depth = 1 + usize::from(worktree.is_some());
        let connector = format!("{indent}{}{NESTED_CONNECTOR}", CHILD_INDENT.repeat(depth));
        let marker = if submodule.state.is_some() {
            "* "
        } else {
            "  "
        };

        let mut all_tail: Vec<(String, ratatui::style::Color)> = Vec::new();
        if submodule.ahead > 0 {
            all_tail.push((format!("\u{2191}{}", submodule.ahead), theme.ahead));
        }
        if submodule.behind > 0 {
            all_tail.push((format!("\u{2193}{}", submodule.behind), theme.behind));
        }
        let child_path = parent_path.join(&submodule.path);
        if let Some(summary) = crate::session::liveness::live_summary(&child_path, &self.live_panes)
        {
            let (glyph, color) = super::item::live_indicator(&summary, theme);
            all_tail.push((glyph.to_string(), color));
        }

        let branch_raw = submodule.head.as_ref().map(|head| match head {
            SubmoduleHead::Branch(name) => (
                name.as_str(),
                if is_default_branch(name) {
                    theme.branch_default
                } else {
                    theme.branch
                },
            ),
            SubmoduleHead::Unborn => ("(no branch)", theme.branch_default),
            SubmoduleHead::Detached => ("HEAD", theme.branch),
        });

        let raw_path = submodule.path.display().to_string();
        let raw_path_w = Span::raw(raw_path.as_str()).width();
        let width = usize::from(width);
        let prefix_w = Span::raw(connector.as_str()).width() + Span::raw(marker).width();
        let badge_w = Span::raw(NESTED_BADGE).width();

        let (path_text, show_badge, branch, tail) = if width == 0 {
            (
                raw_path,
                true,
                branch_raw.map(|(text, color)| (text.to_string(), color)),
                all_tail,
            )
        } else {
            // Reserve a meaningful path budget first so narrow panels keep
            // child rows distinguishable, then admit optional badge, atomic
            // tail indicators (never half-clipped numbers), and branch.
            let min_path = raw_path_w.min(6).min(width.saturating_sub(prefix_w));
            let mut used = prefix_w + min_path;

            let show_badge = used + badge_w <= width;
            if show_badge {
                used += badge_w;
            }

            let mut tail = Vec::with_capacity(all_tail.len());
            for (text, color) in all_tail {
                let seg_w = Span::raw(text.as_str()).width();
                if used + 1 + seg_w <= width {
                    used += 1 + seg_w;
                    tail.push((text, color));
                }
            }

            let branch = branch_raw.and_then(|(raw_branch, color)| {
                let avail = width.saturating_sub(used);
                if avail < 2 {
                    return None;
                }
                let cap = (width / 3)
                    .max(usize::from(layout.branch_col))
                    .min(avail - 1);
                let text = ellipsize_to_width(raw_branch, cap);
                let branch_w = Span::raw(text.as_str()).width();
                if branch_w == 0 || used + 1 + branch_w > width {
                    return None;
                }
                used += 1 + branch_w;
                Some((text, color))
            });

            let path_budget = min_path + width.saturating_sub(used);
            let path_text = ellipsize_to_width(&raw_path, path_budget);
            (path_text, show_badge, branch, tail)
        };

        let tail_w: usize = tail
            .iter()
            .map(|(text, _)| Span::raw(text.as_str()).width())
            .sum::<usize>()
            + tail.len().saturating_sub(1);
        let tail_reserved = if tail.is_empty() { 0 } else { 1 + tail_w };

        let mut x = prefix_w + Span::raw(path_text.as_str()).width();
        let mut spans = vec![
            Span::styled(connector, Style::default().fg(theme.worktree_subtree_icon)),
            Span::styled(marker, Style::default().fg(theme.dirty_marker)),
            Span::styled(
                path_text,
                Style::default().fg(self.theme.file_list.submodule_path),
            ),
        ];
        if show_badge {
            spans.push(Span::styled(
                NESTED_BADGE,
                Style::default().fg(theme.worktree_subtree_icon),
            ));
            x += badge_w;
        }

        if let Some((branch_text, branch_color)) = branch {
            let branch_w = Span::raw(branch_text.as_str()).width();
            let branch_and_tail_w = branch_w + tail_reserved;
            let max_start = if width > 0 {
                width.saturating_sub(branch_and_tail_w)
            } else {
                usize::MAX
            };
            let start = usize::from(layout.branch_x()).min(max_start).max(x + 1);
            spans.push(Span::raw(" ".repeat(start - x)));
            spans.push(Span::styled(branch_text, Style::default().fg(branch_color)));
            x = start + branch_w;
        }

        if !tail.is_empty() {
            let max_start = if width > 0 {
                width.saturating_sub(tail_w)
            } else {
                usize::MAX
            };
            let start = usize::from(layout.attention_x()).min(max_start).max(x + 1);
            spans.push(Span::raw(" ".repeat(start - x)));
            for (i, (text, color)) in tail.into_iter().enumerate() {
                if i > 0 {
                    spans.push(Span::raw(" "));
                }
                spans.push(Span::styled(text, Style::default().fg(color)));
            }
        }

        ListItem::new(Line::from(spans))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Parent {
    Repo(usize),
    Worktree(usize, usize),
}

pub(super) fn parents_for(repos: &[RepoEntry]) -> Vec<Option<Parent>> {
    if !repos.iter().any(|entry| entry.gitlink) {
        return vec![None; repos.len()];
    }
    let mut parents: Vec<_> = repos.iter().map(|entry| parent(repos, entry)).collect();
    for index in 0..parents.len() {
        if parents[index].is_none() {
            continue;
        }
        let mut seen = HashSet::new();
        let mut current = index;
        while seen.insert(current) {
            current = match parents[current] {
                Some(Parent::Repo(owner) | Parent::Worktree(owner, _)) => owner,
                None => break,
            };
        }
        if parents[current].is_some() && seen.contains(&current) {
            parents[current] = None;
        }
    }
    parents
}

#[cfg(test)]
pub(super) fn child_counts(repos: &[RepoEntry]) -> HashMap<std::path::PathBuf, usize> {
    let parents = parents_for(repos);
    child_counts_with_parents(repos, &parents)
}

pub(super) fn child_counts_with_parents(
    repos: &[RepoEntry],
    parents: &[Option<Parent>],
) -> HashMap<std::path::PathBuf, usize> {
    let mut paths: HashMap<std::path::PathBuf, HashSet<std::path::PathBuf>> = HashMap::new();
    for (index, entry) in repos.iter().enumerate() {
        if let Some(status) = &entry.status {
            for sub in &status.checkout_submodules {
                paths
                    .entry(entry.path.clone())
                    .or_default()
                    .insert(entry.path.join(&sub.path));
            }
            for wt in &status.worktree_info {
                for sub in &wt.checkout_submodules {
                    paths
                        .entry(wt.path.clone())
                        .or_default()
                        .insert(wt.path.join(&sub.path));
                }
            }
        }
        if let Some(owner) = parents.get(index).copied().flatten() {
            let path = match owner {
                Parent::Repo(i) => &repos[i].path,
                Parent::Worktree(i, w) => &repos[i].status.as_ref().unwrap().worktree_info[w].path,
            };
            paths
                .entry(path.clone())
                .or_default()
                .insert(entry.path.clone());
        }
    }
    paths
        .into_iter()
        .map(|(path, children)| (path, children.len()))
        .collect()
}

pub(super) fn disclosure(count: usize, expanded: bool) -> String {
    format!("{}◈{count}", if expanded { '▾' } else { '▸' })
}

/// Attach a pinned checkout to the deepest listed repository or worktree.
pub(super) fn parent(repos: &[RepoEntry], entry: &RepoEntry) -> Option<Parent> {
    if !entry.gitlink {
        return None;
    }
    let mut best = None;
    let mut depth = 0;
    for (i, candidate) in repos.iter().enumerate() {
        if candidate.path != entry.path && entry.path.starts_with(&candidate.path) {
            let current = candidate.path.components().count();
            if current > depth {
                depth = current;
                best = Some(Parent::Repo(i));
            }
        }
        // A worktree nested inside the child cannot own that child. Excluding
        // that case also keeps the resulting hierarchy acyclic.
        if candidate.path.starts_with(&entry.path) {
            continue;
        }
        if let Some(status) = &candidate.status {
            for (j, worktree) in status.worktree_info.iter().enumerate() {
                if worktree.path != entry.path && entry.path.starts_with(&worktree.path) {
                    let current = worktree.path.components().count();
                    if current > depth {
                        depth = current;
                        best = Some(Parent::Worktree(i, j));
                    }
                }
            }
        }
    }
    best
}

pub(super) fn submodule_sort_key(path: &Path) -> (String, PathBuf) {
    let normalized = path.components().collect::<PathBuf>();
    (
        normalized.to_string_lossy().to_lowercase(),
        path.to_path_buf(),
    )
}

pub(super) fn rows_with_parents(list: &RepoList, parents: &[Option<Parent>]) -> Vec<DisplayRow> {
    fn append_children(
        owner: Parent,
        path: &Path,
        submodules: &[SubmoduleInfo],
        list: &RepoList,
        children_by_parent: &HashMap<Parent, Vec<usize>>,
        rows: &mut Vec<DisplayRow>,
    ) {
        if !list.submodules_expanded(path) {
            return;
        }
        let pinned_children = children_by_parent
            .get(&owner)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if pinned_children.is_empty() && submodules.is_empty() {
            return;
        }
        let (index, worktree) = match owner {
            Parent::Repo(index) => (index, None),
            Parent::Worktree(index, worktree) => (index, Some(worktree)),
        };
        let mut pinned = HashSet::with_capacity(pinned_children.len());
        let mut children = Vec::with_capacity(pinned_children.len() + submodules.len());
        for &child in pinned_children {
            let entry = &list.repos[child];
            pinned.insert(entry.path.as_path());
            children.push((entry.path.clone(), DisplayRow::Repo(child)));
        }
        for (sub, info) in submodules.iter().enumerate() {
            let child_path = path.join(&info.path);
            if !pinned.contains(child_path.as_path()) {
                children.push((child_path, DisplayRow::Submodule(index, worktree, sub)));
            }
        }
        children.sort_by_cached_key(|(path, _)| submodule_sort_key(path));
        if list.reverse_submodules {
            children.reverse();
        }
        for (_, row) in children {
            match row {
                DisplayRow::Repo(child) => append(child, list, children_by_parent, rows),
                _ => rows.push(row),
            }
        }
    }

    fn append(
        index: usize,
        list: &RepoList,
        children_by_parent: &HashMap<Parent, Vec<usize>>,
        rows: &mut Vec<DisplayRow>,
    ) {
        rows.push(DisplayRow::Repo(index));
        let entry = &list.repos[index];
        append_children(
            Parent::Repo(index),
            &entry.path,
            entry
                .status
                .as_ref()
                .map_or(&[], |status| status.checkout_submodules.as_slice()),
            list,
            children_by_parent,
            rows,
        );
        let Some(status) = &entry.status else { return };
        if list.worktrees_expanded_path(&entry.path) {
            for (j, worktree) in status.worktree_info.iter().enumerate() {
                rows.push(DisplayRow::Worktree(index, j));
                append_children(
                    Parent::Worktree(index, j),
                    &worktree.path,
                    &worktree.checkout_submodules,
                    list,
                    children_by_parent,
                    rows,
                );
            }
        }
        if list.stashes_expanded_path(&entry.path) {
            for j in 0..status.stashes.len() {
                rows.push(DisplayRow::Stash(index, j));
            }
        }
    }

    let mut children_by_parent: HashMap<Parent, Vec<usize>> = HashMap::new();
    for (child, &owner) in parents.iter().enumerate() {
        if let Some(owner) = owner {
            children_by_parent.entry(owner).or_default().push(child);
        }
    }
    let mut result = Vec::with_capacity(list.repos.len());
    for (index, parent) in parents.iter().enumerate() {
        if parent.is_none() {
            append(index, list, &children_by_parent, &mut result);
        }
    }
    result
}

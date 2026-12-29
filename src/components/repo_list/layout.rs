//! Row-layout math for the repo list's three status zones.
//!
//! Each repo row is `[gutter+name] [branch] [attention…]      [metadata]`:
//! names pack against the left edge, the branch column sits one gap after
//! the widest name (only non-default branches render), the *attention cell*
//! packs each row's actionable git state (toggles, ahead/behind, submodule
//! markers, fetch warning) tight against one shared rail, and passive
//! metadata (liveness dot, file count) forms a right-aligned band whose
//! anchor is capped by the table itself so it never drifts on wide panels.
//! No zone reserves space for indicators a row doesn't have — a clean repo
//! renders as just its name.
//!
//! Both the renderer ([`super::RepoList::render_repo_item`]) and the click
//! hit-test ([`super::render::indicator_columns`]) place the attention cell
//! from [`RowLayout::attention_x`] and [`attention_cells`] — computing them
//! in one place is what keeps the drawn glyphs and the clickable cells in
//! agreement.

use std::path::PathBuf;

use super::RepoEntry;
use crate::git::status::{DefaultBranchLag, RepoStatus};
use ratatui::text::Span;

pub(super) fn default_branch_lag_label(lag: &DefaultBranchLag) -> String {
    format!("↓{} {}", lag.behind, lag.short_branch)
}

/// Which indicator an attention-cell segment renders; the renderer maps this
/// to a theme color and the hit-test picks out the clickable toggles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AttentionCell {
    Stash,
    Worktree,
    Ahead,
    Behind,
    DefaultBranchLag,
    DirtySub,
    UnpushedSub,
    FetchWarn,
}

/// The attention cell for one repo: its actionable git state as packed
/// `(text, kind)` segments in fixed order — toggles first (they are click
/// targets), then sync counts, then warnings. Segments are joined by single
/// spaces; absent state produces no segment at all.
pub(super) fn attention_cells(
    status: &RepoStatus,
    stash_expanded: bool,
    worktree_expanded: bool,
    has_submodule_disclosure: bool,
) -> Vec<(String, AttentionCell)> {
    let mut cells = Vec::new();
    if !status.stashes.is_empty() {
        let icon = if stash_expanded {
            "\u{25bc}"
        } else {
            "\u{25b6}"
        };
        cells.push((
            format!("{icon}${}", status.stash_count()),
            AttentionCell::Stash,
        ));
    }
    if !status.worktree_info.is_empty() {
        let icon = if worktree_expanded {
            "\u{25bc}"
        } else {
            "\u{25b6}"
        };
        cells.push((
            format!("{icon}{}", status.worktree_info.len()),
            AttentionCell::Worktree,
        ));
    }
    if status.ahead > 0 {
        cells.push((format!("\u{2191}{}", status.ahead), AttentionCell::Ahead));
    }
    if status.behind > 0 {
        cells.push((format!("\u{2193}{}", status.behind), AttentionCell::Behind));
    }
    for lag in [
        status.default_branch_lag.as_ref(),
        status.base_branch_lag.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        cells.push((
            default_branch_lag_label(lag),
            AttentionCell::DefaultBranchLag,
        ));
    }
    if status.has_dirty_submodules && !has_submodule_disclosure {
        cells.push(("\u{25c8}".to_string(), AttentionCell::DirtySub));
    }
    if status.has_unpushed_submodules {
        cells.push(("\u{21e1}".to_string(), AttentionCell::UnpushedSub));
    }
    if status.fetch_failed {
        cells.push(("\u{26a0}".to_string(), AttentionCell::FetchWarn));
    }
    cells
}

/// Width of packed segments joined by single spaces.
pub(super) fn packed_width(cells: &[(String, AttentionCell)]) -> u16 {
    let glyphs: u16 = cells
        .iter()
        .map(|(text, _)| Span::raw(text.as_str()).width() as u16)
        .sum();
    glyphs + cells.len().saturating_sub(1) as u16
}

pub(super) fn decimal_digits(n: usize) -> u16 {
    if n == 0 { 1 } else { (n.ilog10() + 1) as u16 }
}

/// Allocation-free display width of `packed_width(&attention_cells(status, _, _, has_submodule_disclosure))`.
pub(super) fn attention_packed_width(status: &RepoStatus, has_submodule_disclosure: bool) -> u16 {
    let mut width: u16 = 0;
    let mut count: u16 = 0;
    let mut add = |w: u16| {
        width += w;
        count += 1;
    };
    if !status.stashes.is_empty() {
        add(2 + decimal_digits(status.stash_count()));
    }
    if !status.worktree_info.is_empty() {
        add(1 + decimal_digits(status.worktree_info.len()));
    }
    if status.ahead > 0 {
        add(1 + decimal_digits(status.ahead));
    }
    if status.behind > 0 {
        add(1 + decimal_digits(status.behind));
    }
    for lag in [
        status.default_branch_lag.as_ref(),
        status.base_branch_lag.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let branch_w = Span::raw(lag.short_branch.as_str()).width() as u16;
        add(2 + decimal_digits(lag.behind) + branch_w);
    }
    if status.has_dirty_submodules && !has_submodule_disclosure {
        add(1);
    }
    if status.has_unpushed_submodules {
        add(1);
    }
    if status.fetch_failed {
        add(1);
    }
    width + count.saturating_sub(1)
}

/// A repo sitting on its default branch is the quiet state: the branch still
/// renders (hiding it read as missing data) but in the dimmed
/// `branch_default` color, so only deviations carry color.
// ponytail: literal default-branch names; `git::status::default_branch_name`
// already resolves origin/HEAD — plumb it through `RepoStatus` if a workspace
// ever defaults elsewhere.
pub(super) fn is_default_branch(branch: &str) -> bool {
    branch == "main" || branch == "master"
}

/// Per-frame column widths shared by every repo row. Only the name and
/// branch columns align; everything after the branch packs tight per row.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RowLayout {
    /// Name column: the widest display name, capped so the branch column and
    /// the busiest tail still fit the panel. Longer names are ellipsized.
    pub(super) name_col: u16,
    /// Branch column: widest branch, capped to a third of the panel so one
    /// outlier branch can't squeeze every name. 0 only when no repo has
    /// status yet.
    pub(super) branch_col: u16,
}

impl RowLayout {
    /// First column of the branch zone: marker (2) + name column + one gap.
    pub(super) fn branch_x(&self) -> u16 {
        2 + self.name_col + 1
    }

    /// First column of the packed status tail: one gap after the branch
    /// column (directly after the name while no repo has status).
    pub(super) fn attention_x(&self) -> u16 {
        self.branch_x()
            + if self.branch_col > 0 {
                self.branch_col + 1
            } else {
                0
            }
    }
}

/// Compute the shared column widths for the current frame.
#[cfg(test)]
pub(super) fn row_layout(
    repos: &[RepoEntry],
    live_panes: &[crate::session::backends::LivePane],
    inner_width: u16,
    submodule_counts: &std::collections::HashMap<PathBuf, usize>,
) -> RowLayout {
    let is_nested: Vec<bool> = super::hierarchy::parents_for(repos)
        .into_iter()
        .map(|p| p.is_some())
        .collect();
    row_layout_with_nested(
        repos,
        &is_nested,
        |path| crate::session::liveness::is_live(path, live_panes),
        inner_width,
        submodule_counts,
    )
}

/// Compute the shared column widths using precomputed nesting flags.
pub(super) fn row_layout_with_nested(
    repos: &[RepoEntry],
    is_nested: &[bool],
    is_live_at: impl Fn(&std::path::Path) -> bool,
    inner_width: u16,
    submodule_counts: &std::collections::HashMap<PathBuf, usize>,
) -> RowLayout {
    let mut l = RowLayout::default();
    let nested_dressing = crate::text_width::cells(super::NESTED_CONNECTOR);
    let widest_name = repos
        .iter()
        .enumerate()
        .map(|(index, r)| {
            let nested = is_nested.get(index).copied().unwrap_or(false);
            let (_, label) = super::row_label_with_nested(nested, r);
            let dressing = if nested { nested_dressing } else { 0 };
            dressing.saturating_add(crate::text_width::cells(label))
        })
        .max()
        .unwrap_or(0);
    // Widest packed tail (attention cells + liveness dot + file count) —
    // only used to budget the name column below.
    let mut tail_max: u16 = 0;
    for entry in repos {
        let live = is_live_at(&entry.path);
        let mut tail = u16::from(live);
        let sub_count = submodule_counts.get(&entry.path).copied().unwrap_or(0);
        if let Some(status) = entry.status.as_ref() {
            l.branch_col = l.branch_col.max(crate::text_width::cells(&status.branch));
            let attention = attention_packed_width(status, sub_count > 0);
            if attention > 0 {
                tail += attention + u16::from(tail > 0);
            }
            if !status.files.is_empty() {
                let count = 2 + decimal_digits(status.files.len());
                tail += count + u16::from(tail > 0);
            }
        }
        if sub_count > 0 {
            tail += (2 + decimal_digits(sub_count)) + u16::from(tail > 0);
        }
        tail_max = tail_max.max(tail);
    }
    l.branch_col = l.branch_col.min(inner_width / 3);
    // Cap the name column so the busiest row still fits; the gap budget
    // mirrors branch_x/attention_x above.
    let reserved = if l.branch_col > 0 {
        l.branch_col + 1
    } else {
        0
    } + tail_max;
    // A nested row always draws its connector, even if no name fits.
    let min_name = if is_nested.contains(&true) {
        nested_dressing
    } else {
        1
    };
    l.name_col = widest_name
        .min(inner_width.saturating_sub(2 + 1 + reserved))
        .max(min_name);
    l
}

#[cfg(test)]
mod layout_width_tests {
    use super::*;
    use crate::git::status::{RefsFingerprint, StashEntry, WorktreeEntry};

    #[test]
    fn attention_packed_width_matches_rendered_attention_cells() {
        let mut status = RepoStatus {
            branch: "feat".into(),
            head_oid: None,
            files: Vec::new(),
            file_count_lower_bound: 0,
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
            is_dirty: false,
            worktree_info: Vec::new(),
            has_submodules: false,
            submodules: Vec::new(),
            checkout_submodules: Vec::new(),
            has_dirty_submodules: false,
            has_unpushed_submodules: false,
            fetch_failed: false,
            stashes: Vec::new(),
            refs: RefsFingerprint::default(),
        };
        assert_eq!(
            attention_packed_width(&status, false),
            packed_width(&attention_cells(&status, false, false, false))
        );

        status.ahead = 12;
        status.behind = 345;
        status.has_dirty_submodules = true;
        status.has_unpushed_submodules = true;
        status.fetch_failed = true;
        status.default_branch_lag = Some(DefaultBranchLag {
            behind: 9,
            branch: "main".into(),
            short_branch: "main".into(),
        });
        status.base_branch_lag = Some(Box::new(DefaultBranchLag {
            behind: 42,
            branch: "release/中".into(),
            short_branch: "release/中".into(),
        }));
        status.stashes.push(StashEntry {
            index: 0,
            oid: "a".repeat(40),
            message: "wip".into(),
        });
        status.worktree_info.push(WorktreeEntry {
            name: "wt".into(),
            admin_dir: Default::default(),
            creation: Default::default(),
            path: PathBuf::from("/tmp/wt"),
            branch: "feat".into(),
            is_dirty: false,
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
            bound_task_id: None,
            has_dirty_submodules: false,
            has_unpushed_submodules: false,
            file_count: 0,
            checkout_submodules: Vec::new(),
        });
        assert_eq!(
            attention_packed_width(&status, false),
            packed_width(&attention_cells(&status, false, false, false))
        );
        assert_eq!(
            attention_packed_width(&status, true),
            packed_width(&attention_cells(&status, false, false, true))
        );
        assert_eq!(
            attention_packed_width(&status, false),
            packed_width(&attention_cells(&status, true, true, false))
        );
        // When the row already shows a submodule disclosure badge (`▾◈N`), the
        // redundant standalone `◈` cell is omitted.
        assert!(
            !attention_cells(&status, false, false, true)
                .iter()
                .any(|(_, k)| *k == AttentionCell::DirtySub)
        );
        assert!(
            attention_cells(&status, false, false, false)
                .iter()
                .any(|(_, k)| *k == AttentionCell::DirtySub)
        );
    }
}

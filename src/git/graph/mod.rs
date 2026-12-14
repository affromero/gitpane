use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use crate::config::BranchFilter;
use crate::git::{ObjectId, RepoHandle, open_gix, open_gix_for_graph};

mod refs;
mod segments;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_filters;
#[cfg(test)]
mod tests_segments;

use refs::{merge_stash_labels, resolve_refs};

pub(crate) use segments::{BranchSegment, compute_branch_segments, project_branch_collapses};

pub(crate) const MAX_COMMITS: usize = 200;
const PALETTE_SIZE: usize = 6;

#[derive(Clone, Debug)]
pub(crate) struct BranchLabel {
    pub name: String,
    /// Name shown in the branch filter picker. A local branch and the
    /// remote-tracking branch it tracks (its upstream) share one catalog name,
    /// so they collapse to a single filter entry and selecting it walks from
    /// both tips. Most labels use their own `name` as the catalog name.
    ///
    /// Catalog identity is a plain string, so a local branch literally named
    /// like a remote shorthand (a local `origin/topic` next to an untracked
    /// remote `origin/topic`) shares one entry and selecting it walks both
    /// tips. This predates the upstream collapse (filter matching was always
    /// string-based); the upgrade path is ref-qualified identities
    /// (`refs/heads/...` vs `refs/remotes/...`) with separate display names.
    pub catalog_name: String,
    pub is_head: bool,
    pub is_remote: bool,
    pub is_worktree: bool,
    pub is_tag: bool,
    /// Label points at a commit that is the parent of a stash entry
    /// (`stash@{n}`). Rendered with the stash theme color.
    pub is_stash: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct GraphOptions {
    pub branch_filter: BranchFilter,
    pub label_max_len: usize,
    pub first_parent: bool,
    pub show_stats: bool,
    pub filters: GraphFilters,
}

impl Default for GraphOptions {
    fn default() -> Self {
        Self {
            branch_filter: BranchFilter::All,
            label_max_len: 24,
            first_parent: false,
            show_stats: true,
            filters: GraphFilters::default(),
        }
    }
}

/// Optional include lists for the graph. `None` means every value in the
/// category is included; an empty set deliberately produces an empty graph.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct GraphFilters {
    pub branches: Option<BTreeSet<String>>,
    pub authors: Option<BTreeSet<String>>,
    pub refs: GraphRefFilters,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GraphRefFilters {
    pub local: bool,
    pub remote: bool,
    pub tags: bool,
    pub stashes: bool,
}

impl Default for GraphRefFilters {
    fn default() -> Self {
        Self {
            local: true,
            remote: true,
            tags: true,
            stashes: true,
        }
    }
}

impl GraphRefFilters {
    fn includes(&self, label: &BranchLabel) -> bool {
        if label.is_stash {
            self.stashes
        } else if label.is_tag {
            self.tags
        } else if label.is_remote {
            self.remote
        } else {
            self.local
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DiffStat {
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct GraphRow {
    #[allow(
        dead_code,
        reason = "Graph layout tests verify the selected commit lane"
    )]
    pub commit_col: usize,
    pub lanes: Vec<LaneSegment>,
    pub oid: ObjectId,
    pub short_id: String,
    pub message: String,
    pub author: String,
    pub time: i64,
    pub labels: Vec<BranchLabel>,
    pub is_merge: bool,
    pub horizontal_spans: Vec<(usize, usize, usize)>,
    pub parent_oids: Vec<ObjectId>,
    pub diff_stat: Option<DiffStat>,
    /// If set, this row is a collapsed-branch placeholder: (branch_name, hidden_count).
    pub collapsed: Option<(String, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LaneSegment {
    Empty,
    Straight,
    Commit,
    MergeLeft,
    MergeRight,
    ForkLeft,
    ForkRight,
    Horizontal,
    CrossHorizontal,
    RightTee,
    LeftTee,
}

#[derive(Clone, Debug)]
pub(crate) struct GraphBuilder {
    active_lanes: Vec<Option<ObjectId>>,
}

impl GraphBuilder {
    pub fn new() -> Self {
        Self {
            active_lanes: Vec::new(),
        }
    }

    /// Fingerprint the graph's complete scoped input, without walking commits.
    pub(crate) fn revision_scoped(
        path: &Path,
        branch_filter: &BranchFilter,
        allow_worktree: &dyn Fn(&Path) -> bool,
    ) -> color_eyre::Result<String> {
        fn update_bytes(hasher: &mut Sha256, bytes: &[u8]) {
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
        fn update_opt_bytes(hasher: &mut Sha256, opt: Option<&[u8]>) {
            match opt {
                Some(bytes) => {
                    hasher.update([1]);
                    update_bytes(hasher, bytes);
                }
                None => hasher.update([0]),
            }
        }

        let repo = open_gix(path)?;
        let head = crate::git::head::read_head_gix(&repo)?;
        let symbolic = head.symbolic_target_bytes().map(|value| value.to_vec());
        let direct = head.direct_oid();
        let resolved = head.target_oid();

        let mut refs = resolve_refs(&repo, branch_filter, Some(allow_worktree), true)?;
        merge_stash_labels(&repo, &mut refs, true)?;
        let mut entries: Vec<(ObjectId, String, String, u8)> = Vec::new();
        for (oid, labels) in refs {
            for label in labels {
                let flags = u8::from(label.is_head)
                    | (u8::from(label.is_remote) << 1)
                    | (u8::from(label.is_worktree) << 2)
                    | (u8::from(label.is_tag) << 3)
                    | (u8::from(label.is_stash) << 4);
                entries.push((oid, label.name, label.catalog_name, flags));
            }
        }
        entries.sort_unstable();
        let shallow = match std::fs::read(repo.common_dir().join("shallow")) {
            Ok(boundary) => boundary,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };

        let mut hasher = Sha256::new();
        let filter_tag: u8 = match branch_filter {
            BranchFilter::All => 0,
            BranchFilter::Local => 1,
            BranchFilter::Remote => 2,
            BranchFilter::None => 3,
        };
        hasher.update([filter_tag]);
        update_opt_bytes(&mut hasher, symbolic.as_deref());
        update_opt_bytes(&mut hasher, direct.as_ref().map(ObjectId::as_bytes));
        update_opt_bytes(&mut hasher, resolved.as_ref().map(ObjectId::as_bytes));
        hasher.update((entries.len() as u64).to_le_bytes());
        for (oid, name, catalog_name, flags) in &entries {
            hasher.update(oid.as_bytes());
            update_bytes(&mut hasher, name.as_bytes());
            update_bytes(&mut hasher, catalog_name.as_bytes());
            hasher.update([*flags]);
        }
        update_bytes(&mut hasher, &shallow);
        Ok(crate::hash::hex(hasher.finalize().as_ref()))
    }

    #[cfg(test)]
    pub fn build(self, path: &Path, options: &GraphOptions) -> color_eyre::Result<Vec<GraphRow>> {
        self.build_inner(path, options, None)
            .map(|(_, _, rows)| rows)
    }

    /// Build a graph and return the open repository plus available branch names
    /// derived from the same ref scan so callers can reuse both for diff stats.
    pub fn build_with_repo_and_branches(
        self,
        path: &Path,
        options: &GraphOptions,
    ) -> color_eyre::Result<(RepoHandle, Vec<String>, Vec<GraphRow>)> {
        self.build_inner(path, options, None)
    }

    /// Build a graph without opening linked worktrees outside the caller's scope,
    /// returning the open repository and branch catalog from the same ref scan.
    pub fn build_scoped_with_repo_and_branches(
        self,
        path: &Path,
        options: &GraphOptions,
        allow_worktree: &dyn Fn(&Path) -> bool,
    ) -> color_eyre::Result<(RepoHandle, Vec<String>, Vec<GraphRow>)> {
        self.build_inner(path, options, Some(allow_worktree))
    }

    fn build_inner(
        mut self,
        path: &Path,
        options: &GraphOptions,
        allow_worktree: Option<&dyn Fn(&Path) -> bool>,
    ) -> color_eyre::Result<(RepoHandle, Vec<String>, Vec<GraphRow>)> {
        let repo = open_gix_for_graph(path)?;
        let mut ref_map = resolve_refs(&repo, &options.branch_filter, allow_worktree, false)?;
        let branch_names: Vec<String> = ref_map
            .values()
            .flat_map(|labels| labels.iter())
            .filter(|label| !label.is_tag && !label.is_stash)
            .map(|label| label.catalog_name.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        merge_stash_labels(&repo, &mut ref_map, false)?;

        // A branch selection is the graph's root set. Keep this separate from
        // label visibility: tags/stashes may decorate selected commits, but
        // must not keep an otherwise empty branch selection alive.
        let selected_branch_oids = options.filters.branches.as_ref().map(|branches| {
            ref_map
                .iter()
                .filter(|(_, labels)| {
                    labels.iter().any(|label| {
                        !label.is_tag
                            && !label.is_stash
                            && options.filters.refs.includes(label)
                            && branches.contains(&label.catalog_name)
                    })
                })
                .map(|(oid, _)| *oid)
                .collect::<HashSet<_>>()
        });
        if selected_branch_oids.as_ref().is_some_and(HashSet::is_empty) {
            return Ok((RepoHandle::from_gix(repo), branch_names, Vec::new()));
        }

        for labels in ref_map.values_mut() {
            labels.retain(|label| options.filters.refs.includes(label));
        }
        ref_map.retain(|_, labels| !labels.is_empty());

        if let Some(branches) = &options.filters.branches {
            for labels in ref_map.values_mut() {
                labels.retain(|label| {
                    label.is_tag || label.is_stash || branches.contains(&label.catalog_name)
                });
            }
            ref_map.retain(|_, labels| !labels.is_empty());
        }

        let mut seen_tips: HashSet<gix::ObjectId> = HashSet::new();
        let mut tips: Vec<gix::ObjectId> = Vec::new();
        let mut push_commit_tip = |oid: gix::ObjectId| {
            if seen_tips.insert(oid)
                && repo
                    .find_header(oid)
                    .ok()
                    .is_some_and(|header| header.kind() == gix::object::Kind::Commit)
            {
                tips.push(oid);
            }
        };

        // An explicit branch selection owns the walk roots. Otherwise retain
        // the usual HEAD root so detached HEAD and unborn repositories behave
        // exactly as before.
        if options.filters.branches.is_none()
            && options.filters.refs.local
            && let Ok(head_id) = repo.head_id()
        {
            push_commit_tip(head_id.detach());
        }
        if let Some(oids) = &selected_branch_oids {
            for &oid in oids {
                push_commit_tip(oid.to_gix());
            }
        } else {
            for &oid in ref_map.keys() {
                push_commit_tip(oid.to_gix());
            }
        }

        if tips.is_empty() {
            return Ok((RepoHandle::from_gix(repo), branch_names, Vec::new()));
        }

        let mut walk = repo
            .rev_walk(tips)
            .sorting(gix::revision::walk::Sorting::DateOrder);
        if options.first_parent {
            walk = walk.first_parent_only();
        }

        let mut rows = Vec::new();

        for info_result in walk.all()?.take(MAX_COMMITS) {
            let info = info_result?;
            let commit = info.object()?;
            let oid = ObjectId::from(info.id);
            let parent_oids: Vec<ObjectId> = commit
                .parent_ids()
                .map(|id| ObjectId::from(id.detach()))
                .collect();
            let is_merge = parent_oids.len() > 1;
            let labels = ref_map.remove(&oid).unwrap_or_default();
            let (commit_col, lanes, horizontal_spans) = self.process_commit(oid, &parent_oids);

            let bytes = oid.as_bytes();
            let short_id = format!(
                "{:02x}{:02x}{:02x}{:x}",
                bytes[0],
                bytes[1],
                bytes[2],
                bytes[3] >> 4
            );
            let message = commit
                .message()
                .ok()
                .and_then(|msg| {
                    std::str::from_utf8(msg.summary().as_ref())
                        .ok()
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            let author = commit
                .author()
                .ok()
                .and_then(|sig| {
                    std::str::from_utf8(sig.name.as_ref())
                        .ok()
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            let time = commit.time().map(|t| t.seconds).unwrap_or(0);

            // Still process excluded commits above so the lane state for later
            // visible commits remains consistent with the repository DAG.
            if options
                .filters
                .authors
                .as_ref()
                .is_some_and(|authors| !authors.contains(&author))
            {
                continue;
            }

            rows.push(GraphRow {
                commit_col,
                lanes,
                oid,
                short_id,
                message,
                author,
                time,
                labels,
                is_merge,
                horizontal_spans,
                parent_oids,
                diff_stat: None,
                collapsed: None,
            });
        }

        Ok((RepoHandle::from_gix(repo), branch_names, rows))
    }

    /// Branch names available to the filter picker, independent of the active
    /// graph filters. A filtered walk must not make deselected branches vanish
    /// from the picker.
    #[cfg(test)]
    pub fn branch_names(
        path: &Path,
        branch_filter: &BranchFilter,
    ) -> color_eyre::Result<Vec<String>> {
        let repo = open_gix(path)?;
        let refs = resolve_refs(&repo, branch_filter, None, false)?;
        let names = refs
            .values()
            .flat_map(|labels| labels.iter())
            .filter(|label| !label.is_tag && !label.is_stash)
            .map(|label| label.catalog_name.clone())
            .collect::<BTreeSet<_>>();
        Ok(names.into_iter().collect())
    }

    fn process_commit(
        &mut self,
        oid: ObjectId,
        parent_oids: &[ObjectId],
    ) -> (usize, Vec<LaneSegment>, Vec<(usize, usize, usize)>) {
        // Find which lane this commit occupies
        let commit_col = self
            .active_lanes
            .iter()
            .position(|lane| *lane == Some(oid))
            .unwrap_or_else(|| {
                // Allocate a new lane
                let col = self.find_free_lane();
                if col < self.active_lanes.len() {
                    self.active_lanes[col] = Some(oid);
                } else {
                    self.active_lanes.push(Some(oid));
                }
                col
            });

        // Build lane segments for this row
        let lane_count = self.active_lanes.len().max(commit_col + 1);
        let mut lanes = vec![LaneSegment::Empty; lane_count];

        // Mark continuing lanes
        for (i, lane) in self.active_lanes.iter().enumerate() {
            if i < lanes.len() && lane.is_some() && i != commit_col {
                lanes[i] = LaneSegment::Straight;
            }
        }

        // Mark commit position
        lanes[commit_col] = LaneSegment::Commit;

        // Process parents
        // Clear this commit's lane first
        self.active_lanes[commit_col] = None;
        let mut spans: Vec<(usize, usize, usize)> = Vec::new();

        if !parent_oids.is_empty() {
            // First parent continues in same lane
            let first_parent = parent_oids[0];

            // Check if first parent is already in another lane
            let existing_lane = self
                .active_lanes
                .iter()
                .position(|lane| *lane == Some(first_parent));

            if let Some(existing) = existing_lane {
                // First parent already has a lane — merge to it
                if existing < commit_col {
                    lanes[commit_col] = LaneSegment::MergeLeft;
                    spans.push((existing, commit_col, lane_color(commit_col)));
                } else if existing > commit_col {
                    lanes[commit_col] = LaneSegment::MergeRight;
                    spans.push((commit_col, existing, lane_color(commit_col)));
                }
                // Don't re-assign; lane stays as is
            } else {
                // First parent takes over this lane
                self.active_lanes[commit_col] = Some(first_parent);
            }

            // Additional parents fork into new lanes (or connect horizontally
            // to an existing lane already expecting that parent).
            for &parent_oid in &parent_oids[1..] {
                let existing = self
                    .active_lanes
                    .iter()
                    .position(|lane| *lane == Some(parent_oid));

                if let Some(existing_col) = existing {
                    if existing_col > commit_col {
                        spans.push((commit_col, existing_col, lane_color(existing_col)));
                    } else if existing_col < commit_col {
                        spans.push((existing_col, commit_col, lane_color(existing_col)));
                    }
                } else {
                    let new_col = self.find_free_lane();
                    if new_col < self.active_lanes.len() {
                        self.active_lanes[new_col] = Some(parent_oid);
                    } else {
                        self.active_lanes.push(Some(parent_oid));
                    }
                    // Extend lanes if needed
                    while lanes.len() <= new_col {
                        lanes.push(LaneSegment::Empty);
                    }
                    if new_col > commit_col {
                        lanes[new_col] = LaneSegment::ForkRight;
                        spans.push((commit_col, new_col, lane_color(new_col)));
                    } else {
                        lanes[new_col] = LaneSegment::ForkLeft;
                        spans.push((new_col, commit_col, lane_color(new_col)));
                    }
                }
            }
        }

        // Horizontal fill: connect merge/fork endpoints with ─ and ┼
        for &(left, right, _) in &spans {
            if lanes[left] == LaneSegment::Straight {
                lanes[left] = LaneSegment::RightTee;
            }
            if right < lanes.len() && lanes[right] == LaneSegment::Straight {
                lanes[right] = LaneSegment::LeftTee;
            }
            for col in (left + 1)..right {
                if col < lanes.len() {
                    if lanes[col] == LaneSegment::Straight {
                        lanes[col] = LaneSegment::CrossHorizontal;
                    } else if lanes[col] == LaneSegment::Empty {
                        lanes[col] = LaneSegment::Horizontal;
                    }
                }
            }
        }

        // Compact: remove trailing empty lanes
        while self.active_lanes.last() == Some(&None) {
            self.active_lanes.pop();
        }

        (commit_col, lanes, spans)
    }

    fn find_free_lane(&self) -> usize {
        self.active_lanes
            .iter()
            .position(|lane| lane.is_none())
            .unwrap_or(self.active_lanes.len())
    }
}

/// Assign a color index (0..PALETTE_SIZE) for a given lane column.
/// Adjacent lanes get different colors.
pub(crate) fn lane_color(col: usize) -> usize {
    col % PALETTE_SIZE
}

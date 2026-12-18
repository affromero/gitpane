use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::action::Action;
use crate::git::status::{SubmoduleInfo, SubmoduleState};

use super::hierarchy::{Parent, parents_for, submodule_sort_key};
use super::{DisplayRow, RepoList};

#[derive(Clone, Copy)]
enum AttentionTarget {
    Visible(DisplayRow),
    CollapsedWorktree(usize, usize),
    CollapsedSubmodule(usize, Option<usize>, usize),
    CollapsedPinnedRepo(usize),
}

struct AttentionWalker<'a> {
    list: &'a RepoList,
    children_by_parent: HashMap<Parent, Vec<usize>>,
    visible_pos: HashMap<DisplayRow, usize>,
    cursor: (usize, usize),
    candidates: Vec<((usize, usize), AttentionTarget)>,
}

impl<'a> AttentionWalker<'a> {
    fn new(list: &'a RepoList, parents: &[Option<Parent>]) -> Self {
        let mut children_by_parent: HashMap<Parent, Vec<usize>> = HashMap::new();
        for (child, &owner) in parents.iter().enumerate() {
            if let Some(owner) = owner {
                children_by_parent.entry(owner).or_default().push(child);
            }
        }
        let visible_pos = list
            .display_rows
            .iter()
            .enumerate()
            .map(|(di, row)| (*row, di))
            .collect();
        Self {
            list,
            children_by_parent,
            visible_pos,
            cursor: (0, 0),
            candidates: Vec::new(),
        }
    }

    fn needs_attention(&self, path: &Path) -> bool {
        crate::session::liveness::live_summary(path, &self.list.live_panes)
            .is_some_and(|summary| summary.needs_attention())
    }

    fn needs_worktree_attention(&self, path: &Path) -> bool {
        self.needs_attention(path)
            || self
                .list
                .worktree_tasks
                .get(path)
                .is_some_and(|badge| badge.readiness == crate::tasks::TaskReadiness::Closed)
    }

    fn next_pos(&mut self, row: &DisplayRow, visible: bool) -> ((usize, usize), bool) {
        if visible && let Some(&di) = self.visible_pos.get(row) {
            self.cursor = (di, 0);
            ((di, 0), true)
        } else {
            self.cursor.1 += 1;
            (self.cursor, false)
        }
    }

    fn visit_children(
        &mut self,
        owner: Parent,
        owner_path: &Path,
        submodules: &[SubmoduleInfo],
        owner_visible: bool,
    ) {
        let expanded = owner_visible && self.list.submodules_expanded(owner_path);
        let pinned_children = self
            .children_by_parent
            .get(&owner)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if pinned_children.is_empty() && submodules.is_empty() {
            return;
        }
        let (ri, wi) = match owner {
            Parent::Repo(index) => (index, None),
            Parent::Worktree(index, worktree) => (index, Some(worktree)),
        };
        let mut pinned_paths = HashSet::with_capacity(pinned_children.len());
        let mut entries: Vec<(PathBuf, bool, usize)> =
            Vec::with_capacity(pinned_children.len() + submodules.len());
        for &child in pinned_children {
            let path = self.list.repos[child].path.clone();
            pinned_paths.insert(path.clone());
            entries.push((path, true, child));
        }
        for (si, sub) in submodules.iter().enumerate() {
            let child_path = owner_path.join(&sub.path);
            if !pinned_paths.contains(&child_path) {
                entries.push((child_path, false, si));
            }
        }
        entries.sort_by_cached_key(|(path, _, _)| submodule_sort_key(path));
        if self.list.reverse_submodules {
            entries.reverse();
        }
        for (child_path, is_pinned, idx) in entries {
            if is_pinned {
                self.visit_repo(idx, expanded);
            } else {
                let row = DisplayRow::Submodule(ri, wi, idx);
                let (pos, is_visible) = self.next_pos(&row, expanded);
                if submodules[idx].state == Some(SubmoduleState::Uninitialized) {
                    continue;
                }
                if self.needs_attention(&child_path) {
                    let target = if is_visible {
                        AttentionTarget::Visible(row)
                    } else {
                        AttentionTarget::CollapsedSubmodule(ri, wi, idx)
                    };
                    self.candidates.push((pos, target));
                }
            }
        }
    }

    fn visit_repo(&mut self, ri: usize, visible: bool) {
        let entry = &self.list.repos[ri];
        let row = DisplayRow::Repo(ri);
        let (pos, is_visible) = self.next_pos(&row, visible);
        if self.needs_attention(&entry.path) {
            let target = if is_visible {
                AttentionTarget::Visible(row)
            } else {
                AttentionTarget::CollapsedPinnedRepo(ri)
            };
            self.candidates.push((pos, target));
        }
        let repo_subs = entry
            .status
            .as_ref()
            .map_or(&[][..], |status| status.checkout_submodules.as_slice());
        self.visit_children(Parent::Repo(ri), &entry.path, repo_subs, visible);
        let Some(status) = &entry.status else {
            return;
        };
        let wt_visible = visible && self.list.worktrees_expanded_path(&entry.path);
        for (wi, wt) in status.worktree_info.iter().enumerate() {
            let wt_row = DisplayRow::Worktree(ri, wi);
            let (wt_pos, is_wt_visible) = self.next_pos(&wt_row, wt_visible);
            if self.needs_worktree_attention(&wt.path) {
                let target = if is_wt_visible {
                    AttentionTarget::Visible(wt_row)
                } else {
                    AttentionTarget::CollapsedWorktree(ri, wi)
                };
                self.candidates.push((wt_pos, target));
            }
            self.visit_children(
                Parent::Worktree(ri, wi),
                &wt.path,
                &wt.checkout_submodules,
                wt_visible,
            );
        }
    }
}

impl RepoList {
    /// Move selection to the next repository, worktree, or initialized
    /// submodule whose live session reports an attention state (`Blocked`,
    /// `Error`, or `Done`), wrapping around the list and expanding collapsed
    /// worktrees or submodules when needed.
    pub fn jump_next_attention(&mut self) -> Option<Action> {
        self.ensure_display_rows();
        let parents = parents_for(&self.repos);
        let mut walker = AttentionWalker::new(self, &parents);
        for (ri, parent) in parents.iter().enumerate() {
            if parent.is_none() {
                walker.visit_repo(ri, true);
            }
        }
        let candidates = walker.candidates;
        if candidates.is_empty() {
            return None;
        }
        let target = match self.state.selected() {
            Some(current) => candidates
                .iter()
                .find(|(pos, _)| *pos > (current, 0))
                .map(|(_, target)| *target)
                .unwrap_or(candidates[0].1),
            None => candidates[0].1,
        };
        let row_to_select = match target {
            AttentionTarget::Visible(row) => row,
            AttentionTarget::CollapsedWorktree(ri, wi) => {
                self.expand_ancestors_of_repo(ri, &parents);
                let repo_path = self.repos[ri].path.clone();
                self.expand_repo(&repo_path);
                self.rebuild_display_rows();
                DisplayRow::Worktree(ri, wi)
            }
            AttentionTarget::CollapsedSubmodule(ri, wi, si) => {
                self.expand_ancestors_of_repo(ri, &parents);
                let repo_path = self.repos[ri].path.clone();
                if wi.is_some() && !self.worktrees_expanded_path(&repo_path) {
                    self.expand_repo(&repo_path);
                }
                let owner_path = match wi {
                    Some(w) => self.repos[ri]
                        .status
                        .as_ref()?
                        .worktree_info
                        .get(w)?
                        .path
                        .clone(),
                    None => repo_path,
                };
                self.collapsed_submodules.remove(&owner_path);
                self.rebuild_display_rows();
                DisplayRow::Submodule(ri, wi, si)
            }
            AttentionTarget::CollapsedPinnedRepo(ri) => {
                self.expand_ancestors_of_repo(ri, &parents);
                self.rebuild_display_rows();
                DisplayRow::Repo(ri)
            }
        };
        let di = self
            .display_rows
            .iter()
            .position(|row| *row == row_to_select)?;
        self.manual_viewport = false;
        self.state.select(Some(di));
        self.emit_selection_action()
    }

    fn expand_ancestors_of_repo(&mut self, mut repo_idx: usize, parents: &[Option<Parent>]) {
        let mut seen = HashSet::new();
        while seen.insert(repo_idx) {
            let Some(owner) = parents.get(repo_idx).copied().flatten() else {
                break;
            };
            match owner {
                Parent::Repo(parent_ri) => {
                    let owner_path = self.repos[parent_ri].path.clone();
                    self.collapsed_submodules.remove(&owner_path);
                    repo_idx = parent_ri;
                }
                Parent::Worktree(parent_ri, wi) => {
                    let repo_path = self.repos[parent_ri].path.clone();
                    if !self.worktrees_expanded_path(&repo_path) {
                        self.expand_repo(&repo_path);
                    }
                    if let Some(wt_path) = self.repos[parent_ri]
                        .status
                        .as_ref()
                        .and_then(|s| s.worktree_info.get(wi))
                        .map(|wt| wt.path.clone())
                    {
                        self.collapsed_submodules.remove(&wt_path);
                    }
                    repo_idx = parent_ri;
                }
            }
        }
    }
}

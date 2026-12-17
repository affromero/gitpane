//! Worktree ↔ Task binding resolution.
//!
//! Primary binding: `branch.<name>.gitpaneBead` stored in local Git config and
//! read via `gix` without spawning any extra subprocesses.
//! Fallback binding: whole-token match of a known task ID in the worktree's
//! branch name (e.g. `bd-a1b2-streaming-parser` or `feat/bd-a1b2`).

use crate::git::status::WorktreeEntry;
use crate::tasks::{TaskItem, TaskReadiness};

/// Local Git branch config key storing the bound task ID
/// (`branch.<name>.gitpaneBead`), matching `branch.<name>.gitpaneBase`.
pub(crate) const GIT_CONFIG_TASK_KEY: &str = "gitpaneBead";

/// Compact task badge rendered on a worktree row and inspected by attention
/// triage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorktreeTaskBadge {
    pub id: String,
    pub readiness: TaskReadiness,
}

/// Resolve the task badge for one worktree from its local Git config binding
/// (preferred) or branch-name fallback against known tasks.
pub(crate) fn resolve_worktree_task(
    branch: &str,
    configured_id: Option<&str>,
    tasks: &[TaskItem],
) -> Option<WorktreeTaskBadge> {
    if let Some(id) = configured_id.map(str::trim).filter(|id| !id.is_empty()) {
        if let Some(task) = tasks.iter().find(|t| t.id.eq_ignore_ascii_case(id)) {
            return Some(WorktreeTaskBadge {
                id: task.id.clone(),
                readiness: task.readiness,
            });
        }
        return Some(WorktreeTaskBadge {
            id: id.to_owned(),
            readiness: TaskReadiness::Other,
        });
    }

    // Fallback: match the longest known task ID appearing as a bounded token
    // in the branch name so `demo-1` cannot falsely match `demo-10`.
    let matched = tasks
        .iter()
        .filter(|task| !task.id.is_empty() && branch_contains_task_id(branch, &task.id))
        .max_by_key(|task| task.id.len())?;

    Some(WorktreeTaskBadge {
        id: matched.id.clone(),
        readiness: matched.readiness,
    })
}

/// Find the linked worktree currently bound to `task_id` (by local Git config
/// first, then branch-name fallback).
pub(crate) fn worktree_for_task<'a>(
    worktrees: &'a [WorktreeEntry],
    task_id: &str,
) -> Option<&'a WorktreeEntry> {
    let target = task_id.trim();
    if target.is_empty() {
        return None;
    }
    worktrees
        .iter()
        .find(|wt| {
            wt.bound_task_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(target))
        })
        .or_else(|| {
            worktrees
                .iter()
                .find(|wt| branch_contains_task_id(&wt.branch, target))
        })
}

/// True when `task_id` appears in `branch` bounded on both sides by start/end
/// or a separator (`/`, `-`, `_`, `.`).
pub(crate) fn branch_contains_task_id(branch: &str, task_id: &str) -> bool {
    if task_id.is_empty() || branch.len() < task_id.len() {
        return false;
    }
    let branch_lower = branch.to_ascii_lowercase();
    let needle = task_id.to_ascii_lowercase();
    let bytes = branch_lower.as_bytes();
    let mut start = 0;
    while let Some(rel) = branch_lower[start..].find(&needle) {
        let idx = start + rel;
        let end = idx + needle.len();
        let left_ok = idx == 0 || is_token_boundary(bytes[idx - 1]);
        let right_ok = end == bytes.len() || is_token_boundary(bytes[end]);
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn is_token_boundary(byte: u8) -> bool {
    matches!(byte, b'/' | b'-' | b'_' | b'.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn task(id: &str, readiness: TaskReadiness) -> TaskItem {
        TaskItem {
            id: id.into(),
            title: format!("Title for {id}"),
            status: readiness.label().into(),
            readiness,
            priority: Some(1),
            issue_type: None,
            assignee: None,
            updated_at: String::new(),
            blocked_by: Vec::new(),
            dependency_count: 0,
            dependent_count: 0,
            comment_count: 0,
        }
    }

    fn wt(branch: &str, bound_task_id: Option<&str>) -> WorktreeEntry {
        WorktreeEntry {
            name: branch.into(),
            path: PathBuf::from(format!("/tmp/{branch}")),
            branch: branch.into(),
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
            bound_task_id: bound_task_id.map(str::to_owned),
            is_dirty: false,
            file_count: 0,
            has_dirty_submodules: false,
            has_unpushed_submodules: false,
            checkout_submodules: Vec::new(),
        }
    }

    #[test]
    fn configured_binding_takes_precedence_and_preserves_unknown_id() {
        let tasks = vec![
            task("bd-a1b2", TaskReadiness::InProgress),
            task("bd-c3d4", TaskReadiness::Closed),
        ];
        // Branch name mentions bd-a1b2, but explicit git config binds bd-c3d4.
        let badge = resolve_worktree_task("bd-a1b2-renamed", Some("bd-c3d4"), &tasks).unwrap();
        assert_eq!(badge.id, "bd-c3d4");
        assert_eq!(badge.readiness, TaskReadiness::Closed);

        // Before tasks load, configured ID still surfaces cleanly.
        let offline = resolve_worktree_task("custom-branch", Some("bd-999"), &[]).unwrap();
        assert_eq!(offline.id, "bd-999");
        assert_eq!(offline.readiness, TaskReadiness::Other);
    }

    #[test]
    fn branch_fallback_requires_token_boundaries_and_prefers_longest_id() {
        let tasks = vec![
            task("demo-1", TaskReadiness::Ready),
            task("demo-10", TaskReadiness::InProgress),
        ];
        // demo-1 must not match demo-10-fix.
        let badge = resolve_worktree_task("feat/demo-10-fix", None, &tasks).unwrap();
        assert_eq!(badge.id, "demo-10");
        assert_eq!(badge.readiness, TaskReadiness::InProgress);

        // No false match on prefix-only overlap.
        assert_eq!(
            resolve_worktree_task(
                "feat/demo-100",
                None,
                &[task("demo-10", TaskReadiness::Ready)]
            ),
            None
        );
    }

    #[test]
    fn worktree_for_task_checks_config_before_branch_fallback() {
        let wts = vec![
            wt("demo-1-branch-only", None),
            wt("custom-name", Some("demo-1")),
        ];
        let found = worktree_for_task(&wts, "demo-1").unwrap();
        assert_eq!(found.branch, "custom-name");
    }
}

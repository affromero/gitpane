//! Worktree ↔ Task binding resolution.
//!
//! Primary binding: `branch.<name>.gitpaneTask` stored in local Git config and
//! read via `gix` without spawning any extra subprocesses (with automatic read
//! fallback to the legacy `branch.<name>.gitpaneBead` key).
//! Fallback binding: whole-token match of a known task ID in the worktree's
//! branch name (e.g. `bd-a1b2-streaming-parser` or `feat/bd-a1b2`).

use std::path::Path;

use crate::git::status::WorktreeEntry;
use crate::tasks::{TaskItem, TaskReadiness};

/// Local Git branch config key storing the bound task ID
/// (`branch.<name>.gitpaneTask`), matching `branch.<name>.gitpaneBase`.
pub(crate) const GIT_CONFIG_TASK_KEY: &str = "gitpaneTask";

/// Legacy Git branch config key read as a fallback when `gitpaneTask` is unset.
pub(crate) const LEGACY_GIT_CONFIG_TASK_KEY: &str = "gitpaneBead";

const MAX_BRANCH_LEN: usize = 48;

/// Derive a deterministic, git-safe branch name (`<task-id>-<slug>`) for a
/// task so instant worktree launch needs zero manual typing.
pub(crate) fn task_branch_name(id: &str, title: &str) -> String {
    let clean_id = slugify(id, 24);
    let prefix = if clean_id.is_empty() {
        "task".to_owned()
    } else if id.trim_start().starts_with('#') {
        format!("issue-{clean_id}")
    } else {
        clean_id
    };
    let remaining = MAX_BRANCH_LEN.saturating_sub(prefix.len() + 1);
    let slug = slugify(title, remaining);
    if slug.is_empty() {
        prefix
    } else {
        format!("{prefix}-{slug}")
    }
}

fn slugify(input: &str, max_len: usize) -> String {
    if max_len == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut prev_dash = true;
    for ch in input.chars() {
        if out.len() >= max_len {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && out.len() + 1 < max_len {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_owned()
}

/// Persist `branch.<branch>.gitpaneTask = <task_id>` in `repo_path`'s local Git
/// config so GitPane (and `git branch -m`) preserve the task link.
pub(crate) fn set_branch_task_id(
    repo_path: &Path,
    branch: &str,
    task_id: &str,
) -> Result<(), String> {
    let key = format!("branch.{branch}.{GIT_CONFIG_TASK_KEY}");
    let args = vec![
        "config".to_owned(),
        "--local".to_owned(),
        key,
        task_id.to_owned(),
    ];
    let output = crate::git::process::run_git_op_capturing(repo_path, &args)
        .map_err(|error| format!("git config failed: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let line = stderr
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("git config failed")
            .trim();
        Err(format!("could not bind task to branch: {line}"))
    }
}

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
            admin_dir: Default::default(),
            creation: Default::default(),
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

    #[test]
    fn task_branch_name_produces_bounded_git_safe_slugs() {
        assert_eq!(
            task_branch_name("bd-e5f6", "Add streaming parser for JSONL logs!"),
            "bd-e5f6-add-streaming-parser-for-jsonl-logs"
        );
        let long = task_branch_name(
            "demo-0mz",
            "This is an extraordinarily long task title that should truncate cleanly without trailing dashes",
        );
        assert!(long.starts_with("demo-0mz-"), "{long}");
        assert!(long.len() <= MAX_BRANCH_LEN, "{long}");
        assert!(!long.ends_with('-'), "{long}");
        assert_eq!(task_branch_name("bd-1", "!!!"), "bd-1");
        assert_eq!(
            task_branch_name("#42", "Fix auth timeout"),
            "issue-42-fix-auth-timeout"
        );
    }
}

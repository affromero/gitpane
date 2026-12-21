//! Pluggable task-tracker integration for agentic AI workflows.
//!
//! Each backend implements [`TaskProvider`] and is detected per repository
//! with cheap filesystem checks so repositories without a task store pay zero
//! subprocess cost. Built-in backends: Beads (`bd`, `.beads/`), Markdown
//! (`TASKS.md` / `.tasks/TASKS.md`), GitHub Issues (`gh`), and a custom JSON
//! command adapter.

pub(crate) mod beads;
pub(crate) mod binding;
pub(crate) mod custom;
pub(crate) mod freshness;
pub(crate) mod github;
pub(crate) mod markdown;
pub(crate) mod process;

use std::path::Path;

use crate::config::TasksConfig;

/// Filter applied to the repository's task list. Cycled with `c` in the Tasks
/// panel and reset on navigation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum TaskFilter {
    /// Open, in-progress, and blocked tasks (excludes closed).
    #[default]
    Active,
    /// Open tasks with no active blockers.
    Ready,
    /// Every task, including closed and deferred items.
    All,
    /// Closed tasks only.
    Closed,
}

impl TaskFilter {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Active => Self::Ready,
            Self::Ready => Self::All,
            Self::All => Self::Closed,
            Self::Closed => Self::Active,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Ready => "ready",
            Self::All => "all",
            Self::Closed => "closed",
        }
    }
}

/// Normalized execution readiness derived from provider status + dependency graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TaskReadiness {
    Ready,
    InProgress,
    Blocked,
    Deferred,
    Closed,
    Other,
}

impl TaskReadiness {
    pub(crate) fn glyph(self) -> &'static str {
        match self {
            Self::Ready => "\u{25cf}",      // ●
            Self::InProgress => "\u{25d0}", // ◐
            Self::Blocked => "\u{2298}",    // ⊘
            Self::Deferred => "\u{25cc}",   // ◌
            Self::Closed => "\u{2713}",     // ✓
            Self::Other => "\u{00b7}",      // ·
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Deferred => "deferred",
            Self::Closed => "closed",
            Self::Other => "open",
        }
    }

    pub(crate) fn sort_rank(self) -> u8 {
        match self {
            Self::Ready => 0,
            Self::InProgress => 1,
            Self::Blocked => 2,
            Self::Deferred => 3,
            Self::Other => 4,
            Self::Closed => 5,
        }
    }
}

/// One task row returned by a [`TaskProvider`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskItem {
    pub id: String,
    pub title: String,
    pub status: String,
    pub readiness: TaskReadiness,
    pub priority: Option<i32>,
    pub issue_type: Option<String>,
    pub assignee: Option<String>,
    pub updated_at: String,
    pub blocked_by: Vec<String>,
    pub dependency_count: usize,
    pub dependent_count: usize,
    pub comment_count: usize,
}

/// Snapshot of tasks for one repository and filter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TaskList {
    pub provider: String,
    pub items: Vec<TaskItem>,
}

/// Related dependency or dependent edge shown in the task detail pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskRelation {
    pub id: String,
    pub title: String,
    pub status: String,
    pub relation_type: String,
}

/// Comment attached to a task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskComment {
    pub author: String,
    pub body: String,
    pub created_at: String,
}

/// Full detail record fetched on demand when opening a task preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskDetail {
    pub id: String,
    pub title: String,
    pub status: String,
    pub readiness: TaskReadiness,
    pub priority: Option<i32>,
    pub issue_type: Option<String>,
    pub assignee: Option<String>,
    pub created_by: Option<String>,
    pub owner: Option<String>,
    pub created_at: String,
    pub started_at: String,
    pub updated_at: String,
    pub closed_at: String,
    pub external_ref: Option<String>,
    pub parent: Option<String>,
    pub labels: Vec<String>,
    pub description: String,
    pub design: String,
    pub acceptance_criteria: String,
    pub notes: String,
    pub close_reason: String,
    pub dependencies: Vec<TaskRelation>,
    pub dependents: Vec<TaskRelation>,
    pub comments: Vec<TaskComment>,
}

/// Lightweight filesystem fingerprint for detecting local task-store mutations
/// without spawning provider subprocesses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StoreStamp {
    File {
        path: std::path::PathBuf,
        modified: Option<std::time::SystemTime>,
        len: u64,
    },
    Dir {
        modified: Option<std::time::SystemTime>,
    },
}

/// Provider abstraction for local or external task trackers.
pub(crate) trait TaskProvider: Send + Sync {
    /// Short provider identifier (e.g. `"beads"`).
    fn name(&self) -> &'static str;

    /// Cheap, subprocess-free check for whether `repo_path` uses this provider.
    fn detect(&self, repo_path: &Path) -> bool;

    /// Cheap, subprocess-free fingerprint of the task store's current state.
    /// Returns `None` for providers without a local file to stat (e.g. GitHub
    /// or custom commands), which fall back to periodic reconciliation.
    fn stamp(&self, _repo_path: &Path) -> Option<StoreStamp> {
        None
    }

    /// Fetch tasks for `repo_path` matching `filter`.
    fn list(&self, repo_path: &Path, filter: TaskFilter) -> Result<TaskList, String>;

    /// Fetch the full detail view for one task ID.
    fn detail(&self, repo_path: &Path, id: &str) -> Result<TaskDetail, String>;

    /// Atomically claim a task (transitioning it to `in_progress`).
    fn claim(&self, repo_path: &Path, id: &str) -> Result<TaskItem, String>;
}

/// Resolve the active [`TaskProvider`] for `repo_path` according to `[tasks]`.
/// Returns `None` when disabled or when no supported task store exists in the repo.
pub(crate) fn resolve_provider(
    repo_path: &Path,
    config: &TasksConfig,
) -> Option<Box<dyn TaskProvider>> {
    if !config.enabled {
        return None;
    }
    let kind = config.provider.trim().to_ascii_lowercase();
    match kind.as_str() {
        "none" => None,
        "auto" => {
            let beads = beads::BeadsProvider::default();
            if beads.detect(repo_path) {
                return Some(Box::new(beads));
            }
            let md = markdown::MarkdownProvider;
            if md.detect(repo_path) {
                return Some(Box::new(md));
            }
            None
        }
        "beads" => {
            let provider = beads::BeadsProvider::default();
            provider
                .detect(repo_path)
                .then(|| Box::new(provider) as Box<dyn TaskProvider>)
        }
        "markdown" => {
            let provider = markdown::MarkdownProvider;
            provider
                .detect(repo_path)
                .then(|| Box::new(provider) as Box<dyn TaskProvider>)
        }
        "github" => {
            let provider = github::GithubTasksProvider::default();
            provider
                .detect(repo_path)
                .then(|| Box::new(provider) as Box<dyn TaskProvider>)
        }
        "custom" => {
            let provider = custom::CustomProvider::from_config(config)?;
            provider
                .detect(repo_path)
                .then(|| Box::new(provider) as Box<dyn TaskProvider>)
        }
        _ => None,
    }
}

/// Detect provider errors caused by a missing CLI executable on PATH.
pub(crate) fn is_missing_binary_error(message: &str) -> bool {
    message.contains("not installed or not on PATH")
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn auto_provider_prefers_beads_over_markdown_and_respects_explicit_selection() {
        let tmp = TempDir::new().unwrap();
        let cfg = TasksConfig::default();
        assert!(resolve_provider(tmp.path(), &cfg).is_none());

        std::fs::write(tmp.path().join("TASKS.md"), "- [ ] [T-1] Hello\n").unwrap();
        assert_eq!(
            resolve_provider(tmp.path(), &cfg).map(|p| p.name()),
            Some("markdown")
        );

        std::fs::create_dir(tmp.path().join(".beads")).unwrap();
        assert_eq!(
            resolve_provider(tmp.path(), &cfg).map(|p| p.name()),
            Some("beads")
        );

        let md_only = TasksConfig {
            provider: "markdown".into(),
            ..Default::default()
        };
        assert_eq!(
            resolve_provider(tmp.path(), &md_only).map(|p| p.name()),
            Some("markdown")
        );

        let custom_cfg = TasksConfig {
            provider: "custom".into(),
            list_command: Some("echo '[]'".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve_provider(tmp.path(), &custom_cfg).map(|p| p.name()),
            Some("custom")
        );

        let disabled = TasksConfig {
            enabled: false,
            ..Default::default()
        };
        assert!(resolve_provider(tmp.path(), &disabled).is_none());
    }
}

//! GitHub Issues task backend via the `gh` CLI.
//!
//! Activated explicitly via `[tasks] provider = "github"` on repositories with
//! a github.com remote. Inherits `gh`'s own authentication and host config.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::tasks::process::{DEFAULT_MAX_STDOUT, DEFAULT_TIMEOUT, run_command_checked};
use crate::tasks::{
    TaskComment, TaskDetail, TaskFilter, TaskItem, TaskList, TaskProvider, TaskReadiness,
};

const LIST_LIMIT: &str = "100";
const LIST_FIELDS: &str = "number,title,state,assignees,labels,updatedAt,comments";
const DETAIL_FIELDS: &str =
    "number,title,state,body,author,assignees,labels,createdAt,updatedAt,closedAt,url,comments";

/// Built-in GitHub Issues (`gh`) task provider.
#[derive(Clone, Debug)]
pub(crate) struct GithubTasksProvider {
    binary: PathBuf,
}

impl Default for GithubTasksProvider {
    fn default() -> Self {
        Self {
            binary: PathBuf::from("gh"),
        }
    }
}

impl GithubTasksProvider {
    #[cfg(test)]
    pub(crate) fn with_binary(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
        }
    }

    fn repo_slug(repo_path: &Path) -> Result<String, String> {
        let (owner, repo) = crate::git::github::github_owner_repo(repo_path)
            .ok_or_else(|| "repository has no github.com remote".to_owned())?;
        if !crate::git::github::safe_repository_pair(&owner, &repo) {
            return Err("invalid GitHub repository slug".to_owned());
        }
        Ok(format!("{owner}/{repo}"))
    }

    fn run_gh(&self, cwd: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
        let mut command = Command::new(&self.binary);
        command
            .current_dir(cwd)
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_PAGER", "cat");
        run_command_checked(
            &mut command,
            "gh",
            DEFAULT_TIMEOUT,
            DEFAULT_MAX_STDOUT,
            None,
        )
    }
}

impl TaskProvider for GithubTasksProvider {
    fn name(&self) -> &'static str {
        "github"
    }

    fn detect(&self, repo_path: &Path) -> bool {
        crate::git::github::github_owner_repo(repo_path)
            .is_some_and(|(owner, repo)| crate::git::github::safe_repository_pair(&owner, &repo))
    }

    fn list(&self, repo_path: &Path, filter: TaskFilter) -> Result<TaskList, String> {
        let slug = Self::repo_slug(repo_path)?;
        let state = match filter {
            TaskFilter::Active | TaskFilter::Ready => "open",
            TaskFilter::All => "all",
            TaskFilter::Closed => "closed",
        };
        let bytes = self.run_gh(
            repo_path,
            &[
                "issue",
                "list",
                "--repo",
                &slug,
                "--state",
                state,
                "--limit",
                LIST_LIMIT,
                "--json",
                LIST_FIELDS,
            ],
        )?;
        let mut items = parse_issue_list(&bytes)?;
        if filter == TaskFilter::Ready {
            items.retain(|item| item.readiness == TaskReadiness::Ready);
        }
        items.sort_by_key(|item| (item.readiness.sort_rank(), item.priority.unwrap_or(99)));
        Ok(TaskList {
            provider: self.name().to_owned(),
            items,
        })
    }

    fn detail(&self, repo_path: &Path, id: &str) -> Result<TaskDetail, String> {
        let slug = Self::repo_slug(repo_path)?;
        let number = parse_issue_number(id)?;
        let number_str = number.to_string();
        let bytes = self.run_gh(
            repo_path,
            &[
                "issue",
                "view",
                &number_str,
                "--repo",
                &slug,
                "--json",
                DETAIL_FIELDS,
            ],
        )?;
        parse_issue_detail(&bytes)
    }

    fn claim(&self, repo_path: &Path, id: &str) -> Result<TaskItem, String> {
        let slug = Self::repo_slug(repo_path)?;
        let number = parse_issue_number(id)?;
        let number_str = number.to_string();
        self.run_gh(
            repo_path,
            &[
                "issue",
                "edit",
                &number_str,
                "--repo",
                &slug,
                "--add-assignee",
                "@me",
            ],
        )?;
        let bytes = self.run_gh(
            repo_path,
            &[
                "issue",
                "view",
                &number_str,
                "--repo",
                &slug,
                "--json",
                LIST_FIELDS,
            ],
        )?;
        let mut item = parse_single_issue(&bytes)?;
        if item.readiness != TaskReadiness::Closed {
            item.status = "in_progress".to_owned();
            item.readiness = TaskReadiness::InProgress;
        }
        Ok(item)
    }
}

fn parse_issue_number(id: &str) -> Result<u64, String> {
    let trimmed = id.trim();
    let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid GitHub issue id: {id}"));
    }
    let number: u64 = digits
        .parse()
        .map_err(|_| format!("invalid GitHub issue id: {id}"))?;
    if number == 0 {
        return Err(format!("invalid GitHub issue id: {id}"));
    }
    Ok(number)
}

#[derive(Deserialize)]
struct RawLogin {
    #[serde(default)]
    login: String,
}

#[derive(Deserialize)]
struct RawLabel {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct RawComment {
    #[serde(default)]
    author: Option<RawLogin>,
    #[serde(default)]
    body: String,
    #[serde(default, rename = "createdAt")]
    created_at: String,
}

#[derive(Deserialize)]
struct RawIssue {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    author: Option<RawLogin>,
    #[serde(default)]
    assignees: Vec<RawLogin>,
    #[serde(default)]
    labels: Vec<RawLabel>,
    #[serde(default, rename = "createdAt")]
    created_at: Option<String>,
    #[serde(default, rename = "updatedAt")]
    updated_at: String,
    #[serde(default, rename = "closedAt")]
    closed_at: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    comments: Vec<RawComment>,
}

fn parse_issue_list(bytes: &[u8]) -> Result<Vec<TaskItem>, String> {
    let raw: Vec<RawIssue> =
        serde_json::from_slice(bytes).map_err(|err| format!("invalid gh JSON: {err}"))?;
    Ok(raw.into_iter().map(into_task_item).collect())
}

fn parse_single_issue(bytes: &[u8]) -> Result<TaskItem, String> {
    let raw: RawIssue =
        serde_json::from_slice(bytes).map_err(|err| format!("invalid gh JSON: {err}"))?;
    Ok(into_task_item(raw))
}

fn parse_issue_detail(bytes: &[u8]) -> Result<TaskDetail, String> {
    let raw: RawIssue =
        serde_json::from_slice(bytes).map_err(|err| format!("invalid gh JSON: {err}"))?;
    let item = into_task_item_ref(&raw);
    let labels = raw.labels.into_iter().map(|l| l.name).collect();
    let comments = raw
        .comments
        .into_iter()
        .map(|c| TaskComment {
            author: c.author.map(|a| a.login).unwrap_or_default(),
            body: c.body,
            created_at: short_date(&c.created_at),
        })
        .collect();
    let created_by = raw.author.map(|a| a.login).filter(|s| !s.trim().is_empty());
    let created_at = raw
        .created_at
        .as_deref()
        .map(short_date)
        .unwrap_or_default();
    let closed_at = raw.closed_at.as_deref().map(short_date).unwrap_or_default();
    let external_ref = raw.url.filter(|s| !s.trim().is_empty());
    Ok(TaskDetail {
        id: item.id,
        title: item.title,
        status: item.status,
        readiness: item.readiness,
        priority: item.priority,
        issue_type: item.issue_type,
        assignee: item.assignee,
        created_by,
        owner: None,
        created_at,
        started_at: String::new(),
        updated_at: item.updated_at,
        closed_at,
        external_ref,
        parent: None,
        labels,
        description: raw.body,
        design: String::new(),
        acceptance_criteria: String::new(),
        notes: String::new(),
        close_reason: String::new(),
        dependencies: Vec::new(),
        dependents: Vec::new(),
        comments,
    })
}

fn into_task_item(raw: RawIssue) -> TaskItem {
    into_task_item_ref(&raw)
}

fn into_task_item_ref(raw: &RawIssue) -> TaskItem {
    let readiness = classify_readiness(&raw.state, &raw.labels, &raw.assignees);
    let priority = extract_priority_from_labels(&raw.labels);
    let assignee = raw
        .assignees
        .first()
        .map(|a| a.login.clone())
        .filter(|s| !s.is_empty());
    let status = match readiness {
        TaskReadiness::Closed => "closed",
        TaskReadiness::Blocked => "blocked",
        TaskReadiness::InProgress => "in_progress",
        _ => "open",
    };
    TaskItem {
        id: format!("#{}", raw.number),
        title: raw.title.clone(),
        status: status.to_owned(),
        readiness,
        priority,
        issue_type: Some("issue".to_owned()),
        assignee,
        updated_at: short_date(&raw.updated_at),
        blocked_by: Vec::new(),
        dependency_count: 0,
        dependent_count: 0,
        comment_count: raw.comments.len(),
    }
}

fn classify_readiness(state: &str, labels: &[RawLabel], assignees: &[RawLogin]) -> TaskReadiness {
    if state.eq_ignore_ascii_case("closed") {
        return TaskReadiness::Closed;
    }
    let has_blocked = labels
        .iter()
        .any(|l| l.name.to_ascii_lowercase().contains("blocked"));
    if has_blocked {
        return TaskReadiness::Blocked;
    }
    let has_wip = labels.iter().any(|l| {
        let lower = l.name.to_ascii_lowercase();
        lower.contains("in-progress") || lower.contains("in progress") || lower == "wip"
    });
    if has_wip || !assignees.is_empty() {
        return TaskReadiness::InProgress;
    }
    TaskReadiness::Ready
}

fn extract_priority_from_labels(labels: &[RawLabel]) -> Option<i32> {
    for label in labels {
        let lower = label.name.trim().to_ascii_lowercase();
        let digit = lower
            .strip_prefix("priority:")
            .or_else(|| lower.strip_prefix("priority/"))
            .or_else(|| lower.strip_prefix('p'))
            .map(str::trim);
        if let Some(d) = digit
            && d.len() == 1
            && let Some(b) = d.as_bytes().first()
            && matches!(b, b'0'..=b'4')
        {
            return Some(i32::from(b - b'0'));
        }
    }
    None
}

fn short_date(raw: &str) -> String {
    raw.get(..10).unwrap_or(raw).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_issues_into_task_readiness_and_priority() {
        let payload = br#"[
            {
                "number": 42,
                "title": "Unassigned ready issue",
                "state": "OPEN",
                "assignees": [],
                "labels": [{"name": "P1"}, {"name": "bug"}],
                "updatedAt": "2026-12-17T10:00:00Z",
                "comments": [{"author": {"login": "alice"}, "body": "repro", "createdAt": "2026-12-17T10:00:00Z"}]
            },
            {
                "number": 43,
                "title": "Blocked issue",
                "state": "OPEN",
                "assignees": [{"login": "bob"}],
                "labels": [{"name": "blocked"}, {"name": "priority:0"}],
                "updatedAt": "2026-12-17T11:00:00Z",
                "comments": []
            },
            {
                "number": 44,
                "title": "Assigned active issue",
                "state": "OPEN",
                "assignees": [{"login": "andres"}],
                "labels": [],
                "updatedAt": "2026-12-17T12:00:00Z",
                "comments": []
            },
            {
                "number": 45,
                "title": "Closed issue",
                "state": "CLOSED",
                "assignees": [],
                "labels": [],
                "updatedAt": "2026-12-17T13:00:00Z",
                "comments": []
            }
        ]"#;
        let items = parse_issue_list(payload).unwrap();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].id, "#42");
        assert_eq!(items[0].readiness, TaskReadiness::Ready);
        assert_eq!(items[0].priority, Some(1));
        assert_eq!(items[0].comment_count, 1);
        assert_eq!(items[1].readiness, TaskReadiness::Blocked);
        assert_eq!(items[1].priority, Some(0));
        assert_eq!(items[2].readiness, TaskReadiness::InProgress);
        assert_eq!(items[2].assignee.as_deref(), Some("andres"));
        assert_eq!(items[3].readiness, TaskReadiness::Closed);
    }

    #[test]
    fn parse_issue_number_rejects_flags_and_non_digits() {
        assert_eq!(parse_issue_number("#42").unwrap(), 42);
        assert_eq!(parse_issue_number("42").unwrap(), 42);
        assert!(parse_issue_number("--help").is_err());
        assert!(parse_issue_number("#0").is_err());
        assert!(parse_issue_number("42;rm").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn fake_gh_roundtrip_for_list_detail_and_claim() {
        use std::os::unix::fs::PermissionsExt;

        if !crate::git::git_test_available() {
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let repo_dir = tmp.path().join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let init = crate::git::process::git_command(&repo_dir)
            .args(["init", "-q", "-b", "main"])
            .status()
            .unwrap();
        assert!(init.success());
        let remote = crate::git::process::git_command(&repo_dir)
            .args([
                "remote",
                "add",
                "origin",
                "https://github.com/affromero/gitpane.git",
            ])
            .status()
            .unwrap();
        assert!(remote.success());

        let fake_gh = tmp.path().join("fake-gh");
        std::fs::write(
            &fake_gh,
            r#"#!/bin/sh
case "$2" in
  list)
    printf '[{"number":7,"title":"Ship task bed","state":"OPEN","assignees":[],"labels":[{"name":"P1"}],"updatedAt":"2026-12-17T00:00:00Z","comments":[]}]'
    ;;
  edit)
    exit 0
    ;;
  view)
    printf '{"number":7,"title":"Ship task bed","state":"OPEN","body":"Full issue body","author":{"login":"octocat"},"assignees":[{"login":"me"}],"labels":[{"name":"P1"}],"createdAt":"2026-12-15T00:00:00Z","updatedAt":"2026-12-17T00:00:00Z","closedAt":null,"url":"https://github.com/affromero/gitpane/issues/7","comments":[]}'
    ;;
  *)
    echo "unexpected args: $@" >&2
    exit 1
    ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&fake_gh, std::fs::Permissions::from_mode(0o755)).unwrap();

        let provider = GithubTasksProvider::with_binary(&fake_gh);
        assert!(provider.detect(&repo_dir));

        let list = provider.list(&repo_dir, TaskFilter::Ready).unwrap();
        assert_eq!(list.provider, "github");
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].id, "#7");

        let detail = provider.detail(&repo_dir, "#7").unwrap();
        assert_eq!(detail.description, "Full issue body");
        assert_eq!(detail.created_by.as_deref(), Some("octocat"));
        assert_eq!(detail.created_at, "2026-12-15");
        assert_eq!(detail.updated_at, "2026-12-17");
        assert_eq!(detail.closed_at, "");
        assert_eq!(
            detail.external_ref.as_deref(),
            Some("https://github.com/affromero/gitpane/issues/7")
        );

        let claimed = provider.claim(&repo_dir, "#7").unwrap();
        assert_eq!(claimed.id, "#7");
        assert_eq!(claimed.readiness, TaskReadiness::InProgress);
    }
}

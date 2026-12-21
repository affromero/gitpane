use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::Config;
use crate::git::worktree_ops;
use crate::tasks::binding::{set_branch_task_id, task_branch_name};
use crate::tasks::{self, TaskDetail, TaskFilter, TaskItem, TaskProvider};

use super::{
    BridgeError,
    mutation::{validate_worktree_branch, validate_worktree_destination},
    scope::Scope,
};

const MAX_RESPONSE: usize = 900 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListRequest {
    repo: PathBuf,
    #[serde(default = "default_filter")]
    filter: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DetailRequest {
    repo: PathBuf,
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkStartRequest {
    repo: PathBuf,
    id: String,
    title: String,
    #[serde(default)]
    readiness: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    path: Option<PathBuf>,
}

fn default_filter() -> String {
    "active".to_owned()
}

fn parse_filter(raw: &str) -> Result<TaskFilter, BridgeError> {
    match raw {
        "active" => Ok(TaskFilter::Active),
        "ready" => Ok(TaskFilter::Ready),
        "all" => Ok(TaskFilter::All),
        "closed" => Ok(TaskFilter::Closed),
        _ => Err(BridgeError::new(
            "invalid_request",
            "invalid tasks filter (expected active, ready, all, or closed)",
        )),
    }
}

fn validate_task_id(id: &str) -> Result<&str, BridgeError> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.starts_with('-')
        || trimmed.chars().any(char::is_control)
    {
        return Err(BridgeError::new("invalid_request", "invalid task id"));
    }
    Ok(trimmed)
}

fn bounded(value: Value) -> Result<Value, BridgeError> {
    let size = serde_json::to_vec(&value)
        .map_err(|err| BridgeError::new("tasks_error", err.to_string()))?
        .len();
    if size > MAX_RESPONSE {
        return Err(BridgeError::new(
            "response_too_large",
            "tasks response exceeds the size limit",
        ));
    }
    Ok(value)
}

fn resolve_repo_provider(
    scope: &Scope,
    repo: &Path,
) -> Result<(PathBuf, Config, Box<dyn TaskProvider>), BridgeError> {
    let repo = scope.repository(repo)?;
    let config = Config::load().unwrap_or_default();
    if !config.tasks.enabled {
        return Err(BridgeError::new(
            "tasks_disabled",
            "tasks integration is disabled in gitpane config",
        ));
    }
    let provider = tasks::resolve_provider(&repo, &config.tasks).ok_or_else(|| {
        BridgeError::new(
            "no_task_store",
            "repository has no supported task store (.beads/ or TASKS.md)",
        )
    })?;
    Ok((repo, config, provider))
}

fn revalidate(scope: &Scope, repo: &Path) -> Result<(), BridgeError> {
    let current = scope.repository(repo)?;
    if current != repo {
        return Err(BridgeError::new(
            "repository_changed",
            "repository changed; refresh and try again",
        ));
    }
    Ok(())
}

fn item_json(item: TaskItem) -> Value {
    json!({
        "id": item.id,
        "title": item.title,
        "status": item.status,
        "readiness": item.readiness.label(),
        "priority": item.priority,
        "issue_type": item.issue_type,
        "assignee": item.assignee,
        "updated_at": item.updated_at,
        "blocked_by": item.blocked_by,
        "dependency_count": item.dependency_count,
        "dependent_count": item.dependent_count,
        "comment_count": item.comment_count,
    })
}

fn detail_json(provider: &str, detail: TaskDetail) -> Value {
    json!({
        "provider": provider,
        "id": detail.id,
        "title": detail.title,
        "status": detail.status,
        "readiness": detail.readiness.label(),
        "priority": detail.priority,
        "issue_type": detail.issue_type,
        "assignee": detail.assignee,
        "created_by": detail.created_by,
        "owner": detail.owner,
        "created_at": detail.created_at,
        "started_at": detail.started_at,
        "updated_at": detail.updated_at,
        "closed_at": detail.closed_at,
        "external_ref": detail.external_ref,
        "parent": detail.parent,
        "labels": detail.labels,
        "description": detail.description,
        "design": detail.design,
        "acceptance_criteria": detail.acceptance_criteria,
        "notes": detail.notes,
        "close_reason": detail.close_reason,
        "dependencies": detail.dependencies.into_iter().map(|rel| json!({
            "id": rel.id,
            "title": rel.title,
            "status": rel.status,
            "relation_type": rel.relation_type,
        })).collect::<Vec<_>>(),
        "dependents": detail.dependents.into_iter().map(|rel| json!({
            "id": rel.id,
            "title": rel.title,
            "status": rel.status,
            "relation_type": rel.relation_type,
        })).collect::<Vec<_>>(),
        "comments": detail.comments.into_iter().map(|comment| json!({
            "author": comment.author,
            "body": comment.body,
            "created_at": comment.created_at,
        })).collect::<Vec<_>>(),
    })
}

pub(super) fn list(scope: &Scope, input: ListRequest) -> Result<Value, BridgeError> {
    let filter = parse_filter(&input.filter)?;
    let (repo, _config, provider) = resolve_repo_provider(scope, &input.repo)?;
    let list = provider
        .list(&repo, filter)
        .map_err(|error| BridgeError::new("tasks_error", error))?;
    revalidate(scope, &repo)?;
    bounded(json!({
        "provider": list.provider,
        "filter": filter.label(),
        "items": list.items.into_iter().map(item_json).collect::<Vec<_>>(),
    }))
}

pub(super) fn detail(scope: &Scope, input: DetailRequest) -> Result<Value, BridgeError> {
    let id = validate_task_id(&input.id)?;
    let (repo, _config, provider) = resolve_repo_provider(scope, &input.repo)?;
    let detail = provider
        .detail(&repo, id)
        .map_err(|error| BridgeError::new("tasks_error", error))?;
    revalidate(scope, &repo)?;
    bounded(detail_json(provider.name(), detail))
}

pub(super) fn work_start(scope: &Scope, input: WorkStartRequest) -> Result<Value, BridgeError> {
    let id = validate_task_id(&input.id)?;
    if input
        .readiness
        .as_deref()
        .is_some_and(|r| r.eq_ignore_ascii_case("closed"))
    {
        return Err(BridgeError::new(
            "invalid_request",
            format!("task {id} is already closed"),
        ));
    }
    let (repo, config, provider) = resolve_repo_provider(scope, &input.repo)?;
    let branch = match input.branch.as_deref().map(str::trim) {
        Some(b) if !b.is_empty() => b.to_owned(),
        _ => task_branch_name(id, &input.title),
    };
    validate_worktree_branch(&branch)?;
    let raw_target = match input.path {
        Some(path) => path,
        None => crate::config::worktree_path(&config.worktree, &repo, &branch),
    };
    let target = validate_worktree_destination(scope, &raw_target)?;
    revalidate(scope, &repo)?;

    let should_claim = !input
        .readiness
        .as_deref()
        .is_some_and(|r| r.eq_ignore_ascii_case("in_progress"));
    if should_claim {
        provider
            .claim(&repo, id)
            .map_err(|error| BridgeError::new("tasks_error", error))?;
    }

    let mut args = vec!["-c".to_owned(), "submodule.recurse=false".to_owned()];
    args.extend(worktree_ops::create_arguments(&branch, &target));
    let output = crate::git::process::run_git_op_capturing(&repo, &args).map_err(|error| {
        BridgeError::new("git_error", format!("git worktree add failed: {error}"))
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let first = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("git worktree add failed")
            .trim();
        return Err(BridgeError::new("git_error", first));
    }

    set_branch_task_id(&repo, &branch, id).map_err(|error| BridgeError::new("git_error", error))?;

    let path_str = target
        .to_str()
        .ok_or_else(|| BridgeError::new("repository_error", "non-UTF-8 worktree path"))?;
    Ok(json!({
        "provider": provider.name(),
        "task_id": id,
        "branch": branch,
        "path": path_str,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_filter_and_validate_task_id_enforce_bounds() {
        assert_eq!(parse_filter("active").unwrap(), TaskFilter::Active);
        assert_eq!(parse_filter("ready").unwrap(), TaskFilter::Ready);
        assert_eq!(parse_filter("all").unwrap(), TaskFilter::All);
        assert_eq!(parse_filter("closed").unwrap(), TaskFilter::Closed);
        assert!(parse_filter("bogus").is_err());

        assert_eq!(validate_task_id("bd-a1b2").unwrap(), "bd-a1b2");
        assert!(validate_task_id("").is_err());
        assert!(validate_task_id("--flag").is_err());
        assert!(validate_task_id("bad\nid").is_err());
    }
}

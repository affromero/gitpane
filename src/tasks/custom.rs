//! User-configured custom JSON task provider (`[tasks] provider = "custom"`).
//!
//! Lets any external tracker (Linear, Jira, Taskwarrior, Shortcut, Plane, or an
//! internal script) plug into GitPane's Tasks panel and worktree launchpad via
//! TOML commands that emit JSON on stdout.
//!
//! Dynamic arguments (`filter`, `id`, `repo_path`) are passed strictly through
//! environment variables (`GITPANE_TASK_FILTER`, `GITPANE_TASK_ID`,
//! `GITPANE_REPO_PATH`) and are never interpolated into shell text.

use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Deserializer};

fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

use crate::config::TasksConfig;
use crate::tasks::process::{DEFAULT_MAX_STDOUT, DEFAULT_TIMEOUT, run_command_checked};
use crate::tasks::{
    TaskComment, TaskDetail, TaskFilter, TaskItem, TaskList, TaskProvider, TaskReadiness,
    TaskRelation,
};

/// Built-in adapter executing user-configured JSON commands from `[tasks]`.
#[derive(Clone, Debug)]
pub(crate) struct CustomProvider {
    list_command: String,
    detail_command: Option<String>,
    claim_command: Option<String>,
}

impl CustomProvider {
    pub(crate) fn from_config(config: &TasksConfig) -> Option<Self> {
        let list_command = config
            .list_command
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())?
            .to_owned();
        let detail_command = config
            .detail_command
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
            .map(str::to_owned);
        let claim_command = config
            .claim_command
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
            .map(str::to_owned);
        Some(Self {
            list_command,
            detail_command,
            claim_command,
        })
    }

    fn run_shell(
        &self,
        cwd: &Path,
        script: &str,
        envs: &[(&str, &str)],
    ) -> Result<Vec<u8>, String> {
        let mut command = shell_command(script);
        command
            .current_dir(cwd)
            .env("GITPANE_REPO_PATH", cwd.as_os_str());
        for (key, value) in envs {
            command.env(key, value);
        }
        run_command_checked(
            &mut command,
            "tasks command",
            DEFAULT_TIMEOUT,
            DEFAULT_MAX_STDOUT,
            None,
        )
    }
}

#[cfg(unix)]
fn shell_command(script: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", script]);
    cmd
}

#[cfg(windows)]
fn shell_command(script: &str) -> Command {
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", script]);
    cmd
}

fn validate_id(id: &str) -> Result<&str, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err("invalid task id".to_owned());
    }
    Ok(trimmed)
}

impl TaskProvider for CustomProvider {
    fn name(&self) -> &'static str {
        "custom"
    }

    fn detect(&self, repo_path: &Path) -> bool {
        repo_path.is_dir()
    }

    fn list(&self, repo_path: &Path, filter: TaskFilter) -> Result<TaskList, String> {
        let bytes = self.run_shell(
            repo_path,
            &self.list_command,
            &[("GITPANE_TASK_FILTER", filter.label())],
        )?;
        let mut items = parse_list_json(&bytes)?;
        items.sort_by_key(|item| (item.readiness.sort_rank(), item.priority.unwrap_or(99)));
        Ok(TaskList {
            provider: self.name().to_owned(),
            items,
        })
    }

    fn detail(&self, repo_path: &Path, id: &str) -> Result<TaskDetail, String> {
        let id = validate_id(id)?;
        if let Some(detail_cmd) = self.detail_command.as_deref() {
            let bytes = self.run_shell(repo_path, detail_cmd, &[("GITPANE_TASK_ID", id)])?;
            return parse_detail_json(&bytes);
        }
        // Fallback when only list_command is configured: synthesize detail from
        // the matching task item in the list.
        let list = self.list(repo_path, TaskFilter::All)?;
        let item = list
            .items
            .into_iter()
            .find(|item| item.id.eq_ignore_ascii_case(id))
            .ok_or_else(|| format!("task {id} not found"))?;
        Ok(TaskDetail {
            id: item.id,
            title: item.title,
            status: item.status,
            readiness: item.readiness,
            priority: item.priority,
            issue_type: item.issue_type,
            assignee: item.assignee,
            created_by: None,
            owner: None,
            created_at: String::new(),
            started_at: String::new(),
            updated_at: item.updated_at,
            closed_at: String::new(),
            external_ref: None,
            parent: None,
            labels: Vec::new(),
            description: String::new(),
            design: String::new(),
            acceptance_criteria: String::new(),
            notes: String::new(),
            close_reason: String::new(),
            dependencies: Vec::new(),
            dependents: Vec::new(),
            comments: Vec::new(),
        })
    }

    fn claim(&self, repo_path: &Path, id: &str) -> Result<TaskItem, String> {
        let id = validate_id(id)?;
        let claim_cmd = self
            .claim_command
            .as_deref()
            .ok_or_else(|| "custom tasks provider has no claim_command configured".to_owned())?;
        let bytes = self.run_shell(repo_path, claim_cmd, &[("GITPANE_TASK_ID", id)])?;
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(TaskItem {
                id: id.to_owned(),
                title: id.to_owned(),
                status: "in_progress".to_owned(),
                readiness: TaskReadiness::InProgress,
                priority: None,
                issue_type: None,
                assignee: None,
                updated_at: String::new(),
                blocked_by: Vec::new(),
                dependency_count: 0,
                dependent_count: 0,
                comment_count: 0,
            });
        }
        let mut item = parse_single_item_json(&bytes)?;
        if item.readiness != TaskReadiness::Closed {
            item.readiness = TaskReadiness::InProgress;
            item.status = "in_progress".to_owned();
        }
        Ok(item)
    }
}

#[derive(Deserialize)]
struct RawListEnvelope {
    items: Vec<RawItem>,
}

#[derive(Deserialize)]
struct RawItem {
    id: String,
    title: String,
    #[serde(default = "default_status")]
    status: String,
    #[serde(default)]
    readiness: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    issue_type: Option<String>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    blocked_by: Vec<String>,
    #[serde(default)]
    dependency_count: Option<usize>,
    #[serde(default)]
    dependent_count: usize,
    #[serde(default)]
    comment_count: usize,
}

#[derive(Deserialize)]
struct RawRelation {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    status: String,
    #[serde(default = "default_relation_type")]
    relation_type: String,
}

#[derive(Deserialize)]
struct RawComment {
    #[serde(default)]
    author: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
}

#[derive(Deserialize)]
struct RawDetail {
    id: String,
    title: String,
    #[serde(default = "default_status")]
    status: String,
    #[serde(default)]
    readiness: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    issue_type: Option<String>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    created_by: Option<String>,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    created_at: String,
    #[serde(default, deserialize_with = "null_default")]
    started_at: String,
    #[serde(default, deserialize_with = "null_default")]
    updated_at: String,
    #[serde(default, deserialize_with = "null_default")]
    closed_at: String,
    #[serde(default)]
    external_ref: Option<String>,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    labels: Vec<String>,
    #[serde(default, deserialize_with = "null_default")]
    description: String,
    #[serde(default, deserialize_with = "null_default")]
    design: String,
    #[serde(default, deserialize_with = "null_default")]
    acceptance_criteria: String,
    #[serde(default, deserialize_with = "null_default")]
    notes: String,
    #[serde(default, deserialize_with = "null_default")]
    close_reason: String,
    #[serde(default, deserialize_with = "null_default")]
    dependencies: Vec<RawRelation>,
    #[serde(default, deserialize_with = "null_default")]
    dependents: Vec<RawRelation>,
    #[serde(default, deserialize_with = "null_default")]
    comments: Vec<RawComment>,
}

fn default_status() -> String {
    "open".to_owned()
}

fn default_relation_type() -> String {
    "blocks".to_owned()
}

fn parse_readiness(explicit: Option<&str>, status: &str, blocked_by: &[String]) -> TaskReadiness {
    if let Some(raw) = explicit {
        return match raw.trim().to_ascii_lowercase().as_str() {
            "ready" => TaskReadiness::Ready,
            "in_progress" | "in-progress" | "started" | "wip" => TaskReadiness::InProgress,
            "blocked" => TaskReadiness::Blocked,
            "deferred" | "backlog" => TaskReadiness::Deferred,
            "closed" | "done" | "completed" => TaskReadiness::Closed,
            _ => TaskReadiness::Other,
        };
    }
    match status.trim().to_ascii_lowercase().as_str() {
        "closed" | "done" | "completed" => TaskReadiness::Closed,
        "in_progress" | "in-progress" | "started" | "wip" => TaskReadiness::InProgress,
        "blocked" => TaskReadiness::Blocked,
        "deferred" | "backlog" => TaskReadiness::Deferred,
        "open" | "ready" | "todo" => {
            if blocked_by.is_empty() {
                TaskReadiness::Ready
            } else {
                TaskReadiness::Blocked
            }
        }
        _ => TaskReadiness::Other,
    }
}

fn into_task_item(raw: RawItem) -> TaskItem {
    let readiness = parse_readiness(raw.readiness.as_deref(), &raw.status, &raw.blocked_by);
    let dependency_count = raw.dependency_count.unwrap_or(raw.blocked_by.len());
    let updated_at = raw
        .updated_at
        .get(..10)
        .unwrap_or(&raw.updated_at)
        .to_owned();
    TaskItem {
        id: raw.id,
        title: raw.title,
        status: raw.status,
        readiness,
        priority: raw.priority,
        issue_type: raw.issue_type,
        assignee: raw.assignee,
        updated_at,
        blocked_by: raw.blocked_by,
        dependency_count,
        dependent_count: raw.dependent_count,
        comment_count: raw.comment_count,
    }
}

fn parse_list_json(bytes: &[u8]) -> Result<Vec<TaskItem>, String> {
    if let Ok(items) = serde_json::from_slice::<Vec<RawItem>>(bytes) {
        return Ok(items.into_iter().map(into_task_item).collect());
    }
    let env: RawListEnvelope = serde_json::from_slice(bytes)
        .map_err(|err| format!("invalid custom tasks JSON (expected array or {{items}}): {err}"))?;
    Ok(env.items.into_iter().map(into_task_item).collect())
}

fn parse_single_item_json(bytes: &[u8]) -> Result<TaskItem, String> {
    if let Ok(item) = serde_json::from_slice::<RawItem>(bytes) {
        return Ok(into_task_item(item));
    }
    let mut items = parse_list_json(bytes)?;
    items
        .drain(..)
        .next()
        .ok_or_else(|| "custom claim command returned empty task list".to_owned())
}

fn short_date(raw: &str) -> String {
    raw.split('T')
        .next()
        .map(|s| s.get(..10).unwrap_or(s))
        .unwrap_or(raw)
        .to_owned()
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty())
}

fn parse_detail_json(bytes: &[u8]) -> Result<TaskDetail, String> {
    let raw: RawDetail = serde_json::from_slice(bytes)
        .map_err(|err| format!("invalid custom task detail JSON: {err}"))?;
    let readiness = parse_readiness(raw.readiness.as_deref(), &raw.status, &[]);
    Ok(TaskDetail {
        id: raw.id,
        title: raw.title,
        status: raw.status,
        readiness,
        priority: raw.priority,
        issue_type: non_empty(raw.issue_type),
        assignee: non_empty(raw.assignee),
        created_by: non_empty(raw.created_by),
        owner: non_empty(raw.owner),
        created_at: short_date(&raw.created_at),
        started_at: short_date(&raw.started_at),
        updated_at: short_date(&raw.updated_at),
        closed_at: short_date(&raw.closed_at),
        external_ref: non_empty(raw.external_ref),
        parent: non_empty(raw.parent),
        labels: raw.labels,
        description: raw.description,
        design: raw.design,
        acceptance_criteria: raw.acceptance_criteria,
        notes: raw.notes,
        close_reason: raw.close_reason,
        dependencies: raw
            .dependencies
            .into_iter()
            .map(|d| TaskRelation {
                id: d.id,
                title: d.title,
                status: d.status,
                relation_type: d.relation_type,
            })
            .collect(),
        dependents: raw
            .dependents
            .into_iter()
            .map(|d| TaskRelation {
                id: d.id,
                title: d.title,
                status: d.status,
                relation_type: d.relation_type,
            })
            .collect(),
        comments: raw
            .comments
            .into_iter()
            .map(|c| TaskComment {
                author: c.author,
                body: c.body,
                created_at: short_date(&c.created_at),
            })
            .collect(),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn custom_provider_runs_list_detail_claim_and_passes_ids_via_env() {
        let tmp = TempDir::new().unwrap();
        let cfg = TasksConfig {
            enabled: true,
            provider: "custom".into(),
            list_command: Some(
                r#"printf '{"items":[{"id":"LIN-42","title":"Filter=%s","status":"open","priority":1}]}' "$GITPANE_TASK_FILTER""#
                    .into(),
            ),
            detail_command: Some(
                r#"printf '{"id":"%s","title":"Detail","description":"Repo=%s"}' "$GITPANE_TASK_ID" "$GITPANE_REPO_PATH""#
                    .into(),
            ),
            claim_command: Some(
                r#"printf '{"id":"%s","title":"Claimed"}' "$GITPANE_TASK_ID""#.into(),
            ),
            ..Default::default()
        };
        let provider = CustomProvider::from_config(&cfg).unwrap();
        assert!(provider.detect(tmp.path()));

        let list = provider.list(tmp.path(), TaskFilter::Ready).unwrap();
        assert_eq!(list.provider, "custom");
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].id, "LIN-42");
        assert_eq!(list.items[0].title, "Filter=ready");
        assert_eq!(list.items[0].readiness, TaskReadiness::Ready);

        // Passing shell metacharacters in task ID must never execute them.
        let evil_id = "LIN-$(touch /tmp/gitpane-custom-inject)";
        let detail = provider.detail(tmp.path(), evil_id).unwrap();
        assert_eq!(detail.id, evil_id);
        assert!(detail.description.contains(tmp.path().to_str().unwrap()));

        let claimed = provider.claim(tmp.path(), evil_id).unwrap();
        assert_eq!(claimed.id, evil_id);
        assert_eq!(claimed.readiness, TaskReadiness::InProgress);
    }

    #[test]
    fn detail_falls_back_to_list_and_missing_claim_command_errors_cleanly() {
        let tmp = TempDir::new().unwrap();
        let cfg = TasksConfig {
            enabled: true,
            provider: "custom".into(),
            list_command: Some(r#"printf '[{"id":"JIRA-7","title":"Fix sync"}]'"#.into()),
            detail_command: None,
            claim_command: None,
            ..Default::default()
        };
        let provider = CustomProvider::from_config(&cfg).unwrap();

        let detail = provider.detail(tmp.path(), "JIRA-7").unwrap();
        assert_eq!(detail.title, "Fix sync");

        let err = provider.claim(tmp.path(), "JIRA-7").unwrap_err();
        assert!(err.contains("no claim_command configured"), "{err}");
    }
}

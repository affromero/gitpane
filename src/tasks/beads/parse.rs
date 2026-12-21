use std::collections::HashSet;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::tasks::{TaskComment, TaskDetail, TaskItem, TaskReadiness, TaskRelation};

fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct RawListDependency {
    #[serde(default)]
    depends_on_id: String,
    #[serde(default, rename = "type")]
    dep_type: String,
}

#[derive(Deserialize)]
struct RawListItem {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    issue_type: Option<String>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    dependencies: Vec<RawListDependency>,
    #[serde(default)]
    dependency_count: usize,
    #[serde(default)]
    dependent_count: usize,
    #[serde(default)]
    comment_count: usize,
}

#[derive(Deserialize)]
struct RawReadyItem {
    id: String,
}

#[derive(Deserialize)]
struct RawRelation {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    dependency_type: String,
    #[serde(default, rename = "type")]
    edge_type: String,
    #[serde(default)]
    depends_on_id: String,
}

#[derive(Deserialize)]
struct RawComment {
    #[serde(default)]
    author: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
}

#[derive(Deserialize)]
struct RawDetail {
    id: String,
    #[serde(default, deserialize_with = "null_default")]
    title: String,
    #[serde(default, deserialize_with = "null_default")]
    status: String,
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

/// Unwrap either a bare JSON payload (bd v1.x) or a `{ "data": ... }` envelope
/// (bd v2.0 opt-in via `BD_JSON_ENVELOPE=1`).
fn unwrap_envelope(bytes: &[u8]) -> Result<Value, String> {
    let trimmed = std::str::from_utf8(bytes)
        .map_err(|error| format!("bd output was not valid UTF-8: {error}"))?
        .trim();
    if trimmed.is_empty() {
        return Ok(Value::Array(Vec::new()));
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|error| format!("invalid bd JSON: {error}"))?;
    if let Value::Object(mut map) = value {
        if let Some(data) = map.remove("data") {
            return Ok(data);
        }
        return Ok(Value::Object(map));
    }
    Ok(value)
}

fn value_as_array(value: Value) -> Result<Vec<Value>, String> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => Ok(items),
        Value::Object(_) => Ok(vec![value]),
        other => Err(format!("expected bd JSON list, got {other}")),
    }
}

pub(super) fn parse_ready_ids(bytes: &[u8]) -> Result<HashSet<String>, String> {
    let value = unwrap_envelope(bytes)?;
    let items = value_as_array(value)?;
    let mut ids = HashSet::with_capacity(items.len());
    for entry in items {
        let parsed: RawReadyItem = serde_json::from_value(entry)
            .map_err(|error| format!("invalid bd ready item: {error}"))?;
        ids.insert(parsed.id);
    }
    Ok(ids)
}

pub(super) fn parse_list(
    bytes: &[u8],
    ready_ids: Option<&HashSet<String>>,
    force_ready: bool,
) -> Result<Vec<TaskItem>, String> {
    let value = unwrap_envelope(bytes)?;
    let raw_items = value_as_array(value)?;
    let mut items = Vec::with_capacity(raw_items.len());
    for entry in raw_items {
        let raw: RawListItem = serde_json::from_value(entry)
            .map_err(|error| format!("invalid bd list item: {error}"))?;
        let blocked_by: Vec<String> = raw
            .dependencies
            .into_iter()
            .filter(|dep| is_blocking_dep(&dep.dep_type) && !dep.depends_on_id.is_empty())
            .map(|dep| dep.depends_on_id)
            .collect();
        let readiness = if force_ready {
            TaskReadiness::Ready
        } else {
            classify_readiness(
                &raw.status,
                ready_ids.is_some_and(|set| set.contains(&raw.id)),
                !blocked_by.is_empty() || raw.dependency_count > 0,
            )
        };
        items.push(TaskItem {
            id: raw.id,
            title: raw.title,
            status: raw.status,
            readiness,
            priority: raw.priority,
            issue_type: non_empty(raw.issue_type),
            assignee: non_empty(raw.assignee),
            updated_at: short_date(&raw.updated_at),
            blocked_by,
            dependency_count: raw.dependency_count,
            dependent_count: raw.dependent_count,
            comment_count: raw.comment_count,
        });
    }
    items.sort_by(|a, b| {
        a.readiness
            .sort_rank()
            .cmp(&b.readiness.sort_rank())
            .then_with(|| a.priority.unwrap_or(99).cmp(&b.priority.unwrap_or(99)))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(items)
}

pub(super) fn parse_detail(bytes: &[u8]) -> Result<TaskDetail, String> {
    let value = unwrap_envelope(bytes)?;
    let mut items = value_as_array(value)?;
    let first = items
        .drain(..)
        .next()
        .ok_or_else(|| "bd show returned no issue details".to_owned())?;
    let raw: RawDetail =
        serde_json::from_value(first).map_err(|error| format!("invalid bd show item: {error}"))?;
    let has_open_blocker = raw.dependencies.iter().any(|dep| {
        let kind = relation_kind(dep);
        is_blocking_dep(kind) && !dep.status.eq_ignore_ascii_case("closed")
    });
    let readiness = classify_readiness(&raw.status, !has_open_blocker, has_open_blocker);
    let dependencies = raw
        .dependencies
        .into_iter()
        .map(convert_relation)
        .filter(|rel| !rel.id.is_empty())
        .collect();
    let dependents = raw
        .dependents
        .into_iter()
        .map(convert_relation)
        .filter(|rel| !rel.id.is_empty())
        .collect();
    let comments = raw
        .comments
        .into_iter()
        .map(|comment| TaskComment {
            author: comment.author,
            body: if !comment.text.is_empty() {
                comment.text
            } else {
                comment.body
            },
            created_at: short_date(&comment.created_at),
        })
        .collect();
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
        dependencies,
        dependents,
        comments,
    })
}

fn convert_relation(raw: RawRelation) -> TaskRelation {
    let relation_type = relation_kind(&raw).to_owned();
    let id = if !raw.id.is_empty() {
        raw.id
    } else {
        raw.depends_on_id
    };
    TaskRelation {
        id,
        title: raw.title,
        status: raw.status,
        relation_type,
    }
}

fn relation_kind(raw: &RawRelation) -> &str {
    if !raw.dependency_type.is_empty() {
        &raw.dependency_type
    } else if !raw.edge_type.is_empty() {
        &raw.edge_type
    } else {
        "blocks"
    }
}

fn is_blocking_dep(dep_type: &str) -> bool {
    matches!(
        dep_type.to_ascii_lowercase().as_str(),
        "" | "blocks" | "conditional-blocks" | "waits-for"
    )
}

fn classify_readiness(status: &str, is_ready: bool, has_blockers: bool) -> TaskReadiness {
    match status.to_ascii_lowercase().as_str() {
        "closed" => TaskReadiness::Closed,
        "in_progress" | "hooked" => TaskReadiness::InProgress,
        "blocked" => TaskReadiness::Blocked,
        "deferred" => TaskReadiness::Deferred,
        "open" | "" => {
            if is_ready {
                TaskReadiness::Ready
            } else if has_blockers {
                TaskReadiness::Blocked
            } else {
                TaskReadiness::Other
            }
        }
        _ => TaskReadiness::Other,
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty())
}

fn short_date(timestamp: &str) -> String {
    timestamp.split('T').next().unwrap_or(timestamp).to_owned()
}

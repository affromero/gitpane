use std::collections::HashSet;

use tempfile::TempDir;

use super::BeadsProvider;
use super::parse::{parse_detail, parse_list, parse_ready_ids};
use crate::tasks::{TaskFilter, TaskProvider, TaskReadiness};

#[test]
fn detect_requires_beads_directory() {
    let tmp = TempDir::new().unwrap();
    let provider = BeadsProvider::default();
    assert!(!provider.detect(tmp.path()));

    std::fs::write(tmp.path().join(".beads"), "not a dir").unwrap();
    assert!(!provider.detect(tmp.path()));

    std::fs::remove_file(tmp.path().join(".beads")).unwrap();
    std::fs::create_dir(tmp.path().join(".beads")).unwrap();
    assert!(provider.detect(tmp.path()));
}

#[test]
fn parse_list_merges_ready_in_progress_blocked_and_closed_in_priority_order() {
    let list_json = br#"[
        {
            "id": "demo-3",
            "title": "Already landed",
            "status": "closed",
            "priority": 0,
            "updated_at": "2026-12-17T22:06:09Z"
        },
        {
            "id": "demo-2",
            "title": "Wire parser into UI",
            "status": "open",
            "priority": 2,
            "issue_type": "task",
            "updated_at": "2026-12-17T22:06:09Z",
            "dependencies": [
                { "issue_id": "demo-2", "depends_on_id": "demo-1", "type": "blocks" }
            ],
            "dependency_count": 1,
            "dependent_count": 0,
            "comment_count": 2
        },
        {
            "id": "demo-4",
            "title": "Active agent task",
            "status": "in_progress",
            "priority": 1,
            "assignee": "claude",
            "updated_at": "2026-12-17T22:06:10Z"
        },
        {
            "id": "demo-1",
            "title": "Add streaming parser",
            "status": "open",
            "priority": 1,
            "issue_type": "feature",
            "updated_at": "2026-12-17T22:06:08Z",
            "dependency_count": 0,
            "dependent_count": 1
        }
    ]"#;
    let ready_json = br#"[{"id": "demo-1"}]"#;
    let ready_ids = parse_ready_ids(ready_json).unwrap();
    assert_eq!(ready_ids, HashSet::from(["demo-1".to_owned()]));

    let items = parse_list(list_json, Some(&ready_ids), false).unwrap();
    let order: Vec<(&str, TaskReadiness)> = items
        .iter()
        .map(|item| (item.id.as_str(), item.readiness))
        .collect();
    assert_eq!(
        order,
        vec![
            ("demo-1", TaskReadiness::Ready),
            ("demo-4", TaskReadiness::InProgress),
            ("demo-2", TaskReadiness::Blocked),
            ("demo-3", TaskReadiness::Closed),
        ]
    );
    assert_eq!(items[0].updated_at, "2026-12-17");
    assert_eq!(items[2].blocked_by, vec!["demo-1"]);
    assert_eq!(items[2].comment_count, 2);
}

#[test]
fn parse_supports_bd_v2_envelope_format() {
    let envelope = br#"{"schema_version": 2, "data": [{"id": "bd-9", "title": "Envelope task", "status": "open", "priority": 0}]}"#;
    let items = parse_list(envelope, None, true).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "bd-9");
    assert_eq!(items[0].readiness, TaskReadiness::Ready);
}

#[test]
fn parse_detail_reads_hydrated_dependencies_and_comments() {
    let show_json = br#"[{
        "id": "demo-2",
        "title": "Wire parser into UI",
        "status": "open",
        "priority": 2,
        "issue_type": "task",
        "assignee": "andres",
        "created_by": "alice",
        "owner": "alice@example.com",
        "created_at": "2026-12-16T09:00:00Z",
        "started_at": "2026-12-17T10:00:00Z",
        "updated_at": "2026-12-17T22:10:00Z",
        "closed_at": null,
        "external_ref": "gh-12",
        "parent": "demo-epic",
        "labels": ["tui", "agentic"],
        "description": "Connect streaming parser output to panel rows.",
        "design": "Use bounded channel.",
        "acceptance_criteria": "Renders without stutter.",
        "notes": "Keep under 1000 lines.",
        "dependencies": [
            {"id": "demo-1", "title": "Add streaming parser", "status": "open", "dependency_type": "blocks"}
        ],
        "dependents": [
            {"id": "demo-5", "title": "Record demo GIF", "status": "open", "dependency_type": "blocks"}
        ],
        "comments": [
            {"id": "c1", "author": "alice", "text": "Looks solid", "created_at": "2026-12-17T22:10:00Z"}
        ]
    }]"#;
    let detail = parse_detail(show_json).unwrap();
    assert_eq!(detail.id, "demo-2");
    assert_eq!(detail.readiness, TaskReadiness::Blocked);
    assert_eq!(detail.created_by.as_deref(), Some("alice"));
    assert_eq!(detail.owner.as_deref(), Some("alice@example.com"));
    assert_eq!(detail.created_at, "2026-12-16");
    assert_eq!(detail.started_at, "2026-12-17");
    assert_eq!(detail.updated_at, "2026-12-17");
    assert_eq!(detail.closed_at, "");
    assert_eq!(detail.external_ref.as_deref(), Some("gh-12"));
    assert_eq!(detail.parent.as_deref(), Some("demo-epic"));
    assert_eq!(detail.labels, vec!["tui", "agentic"]);
    assert_eq!(detail.dependencies.len(), 1);
    assert_eq!(detail.dependencies[0].id, "demo-1");
    assert_eq!(detail.dependents.len(), 1);
    assert_eq!(detail.dependents[0].id, "demo-5");
    assert_eq!(detail.comments.len(), 1);
    assert_eq!(detail.comments[0].body, "Looks solid");
    assert_eq!(detail.comments[0].created_at, "2026-12-17");
}

#[test]
fn parse_detail_tolerates_null_optional_fields() {
    let show_json = br#"[{
        "id": "demo-9",
        "title": "Minimal bead",
        "status": "in_progress",
        "description": null,
        "labels": null,
        "dependencies": null,
        "dependents": null,
        "comments": null
    }]"#;
    let detail = parse_detail(show_json).unwrap();
    assert_eq!(detail.id, "demo-9");
    assert_eq!(detail.description, "");
    assert!(detail.labels.is_empty());
    assert!(detail.comments.is_empty());
}

#[cfg(unix)]
#[test]
fn provider_runs_bd_subprocess_and_skips_stderr_migration_note() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join(".beads")).unwrap();
    let script = tmp.path().join("fake-bd");
    std::fs::write(
        &script,
        r#"#!/bin/sh
echo "NOTE: bd --json output format will change in v2.0." >&2
case "$1" in
  ready)
    printf '[{"id":"t-1","title":"Ready work","status":"open","priority":1}]\n'
    ;;
  list)
    printf '[{"id":"t-1","title":"Ready work","status":"open","priority":1},{"id":"t-2","title":"Blocked work","status":"open","priority":2,"dependencies":[{"depends_on_id":"t-1","type":"blocks"}],"dependency_count":1}]\n'
    ;;
  show)
    printf '[{"id":"%s","title":"Detail title","status":"open","priority":1,"description":"Full body"}]\n' "$2"
    ;;
  update)
    printf '[{"id":"%s","title":"Ready work","status":"in_progress","priority":1,"assignee":"agent"}]\n' "$2"
    ;;
  *)
    echo "boom: unexpected command $1" >&2
    exit 1
    ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let provider = BeadsProvider::with_binary(&script);
    assert!(provider.detect(tmp.path()));

    let active = provider.list(tmp.path(), TaskFilter::Active).unwrap();
    assert_eq!(active.provider, "beads");
    assert_eq!(active.items.len(), 2);
    assert_eq!(active.items[0].readiness, TaskReadiness::Ready);
    assert_eq!(active.items[1].readiness, TaskReadiness::Blocked);

    let detail = provider.detail(tmp.path(), "t-1").unwrap();
    assert_eq!(detail.description, "Full body");

    let claimed = provider.claim(tmp.path(), "t-1").unwrap();
    assert_eq!(claimed.id, "t-1");
    assert_eq!(claimed.readiness, TaskReadiness::InProgress);
    assert_eq!(claimed.assignee.as_deref(), Some("agent"));

    let rejected = provider.detail(tmp.path(), "--bad").unwrap_err();
    assert!(rejected.contains("invalid task id"));
    let rejected_claim = provider.claim(tmp.path(), "--bad").unwrap_err();
    assert!(rejected_claim.contains("invalid task id"));
}

#[test]
fn missing_binary_reports_clear_error() {
    let tmp = TempDir::new().unwrap();
    let provider = BeadsProvider::with_binary(tmp.path().join("definitely-missing-bd"));
    let err = provider.list(tmp.path(), TaskFilter::Ready).unwrap_err();
    assert!(
        crate::tasks::is_missing_binary_error(&err),
        "unexpected error: {err}"
    );
}

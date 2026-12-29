use std::io::Cursor;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::serve;
use crate::config::Config;
use crate::git::process::git_command;

fn git(path: &Path, args: &[&str]) {
    let output = git_command(path)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// `workspace/repo` with a linked worktree outside the workspace.
fn fixture(temp: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let base = temp.canonicalize().unwrap();
    let workspace = base.join("workspace");
    let repo = workspace.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("file"), "content").unwrap();
    git(&repo, &["add", "file"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let linked = base.join("linked");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "topic",
            linked.to_str().unwrap(),
        ],
    );
    (workspace, repo, linked)
}

fn initialize(workspace: &Path) -> Value {
    json!({"id": 1, "method": "initialize",
        "params": {"version": 1, "workspace_roots": [workspace]}})
}

fn usage_request(repo: &Path, worktree: &Path) -> Value {
    json!({"id": 2, "method": "worktree_usage",
        "params": {"repo": repo, "worktree": worktree}})
}

fn exchange(requests: &[Value], config: &Config) -> Vec<Value> {
    let input: String = requests
        .iter()
        .map(|request| format!("{request}\n"))
        .collect();
    let mut output = Vec::new();
    serve(&mut Cursor::new(input), &mut output, config, false).unwrap();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn measures_one_registered_worktree_then_exits() {
    if !crate::git::git_test_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (workspace, repo, linked) = fixture(temp.path());
    std::fs::write(linked.join("untracked"), vec![7u8; 1 << 20]).unwrap();
    let request = usage_request(&repo, &linked);

    let replies = exchange(
        &[initialize(&workspace), request.clone(), request],
        &Config::default(),
    );

    assert_eq!(replies.len(), 2, "one measurement per process: {replies:?}");
    assert_eq!(
        replies[0]["result"]["limits"],
        json!({"time_budget_ms": 300_000, "response_grace_ms": 5_000})
    );
    let result = &replies[1]["result"];
    assert_eq!(result["state"], "measured", "{result}");
    assert_eq!(result["partial"], false);
    assert!(result["working_bytes"].as_u64().unwrap() >= 1 << 20);
    assert!(result["admin_bytes"].as_u64().unwrap() > 0);
    assert!(result["measured_at"].as_i64().unwrap() > 0);

    #[cfg(unix)]
    {
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&linked, &alias).unwrap();
        let replies = exchange(
            &[initialize(&workspace), usage_request(&repo, &alias)],
            &Config::default(),
        );
        assert_eq!(
            replies[1]["result"]["working_bytes"],
            result["working_bytes"]
        );
    }
}

#[test]
fn only_linked_worktrees_of_a_workspace_repository_are_measured() {
    if !crate::git::git_test_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (workspace, repo, linked) = fixture(temp.path());
    let cases = [
        ("unregistered directory", usage_request(&repo, temp.path())),
        ("main checkout", usage_request(&repo, &repo)),
        // The anchor itself has to be inside the workspace.
        ("anchor outside", usage_request(&linked, &linked)),
        (
            "other method",
            json!({"id": 2, "method": "status", "params": {"repo": repo}}),
        ),
    ];
    for (name, request) in cases {
        let replies = exchange(&[initialize(&workspace), request], &Config::default());
        assert!(replies[1]["error"].is_object(), "{name}: {replies:?}");
    }
    std::fs::rename(&linked, temp.path().join("moved")).unwrap();
    std::fs::create_dir(&linked).unwrap();
    let replies = exchange(
        &[initialize(&workspace), usage_request(&repo, &linked)],
        &Config::default(),
    );
    assert_eq!(replies[1]["error"]["code"], "stale_target", "{replies:?}");
}

#[test]
fn a_limit_of_zero_is_named_instead_of_measured() {
    if !crate::git::git_test_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (workspace, repo, linked) = fixture(temp.path());
    let mut config = Config::default();
    config.disk_usage.max_entries = 0;

    let replies = exchange(
        &[initialize(&workspace), usage_request(&repo, &linked)],
        &config,
    );

    assert_eq!(replies[1]["result"]["state"], "unavailable");
    assert_eq!(replies[1]["result"]["key"], "disk_usage.max_entries");
}

#[test]
fn status_carries_creation_and_the_main_bridge_never_measures() {
    if !crate::git::git_test_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (workspace, repo, linked) = fixture(temp.path());
    let status = json!({"id": 2, "method": "status",
        "params": {"repo": repo, "include_external_worktrees": true}});
    let requests = [
        initialize(&workspace),
        usage_request(&repo, &linked),
        status,
    ];
    let input: String = requests
        .iter()
        .map(|request| format!("{request}\n"))
        .collect();
    let mut output = Vec::new();
    crate::bridge::serve(
        &mut Cursor::new(input),
        &mut output,
        &Default::default(),
        &Default::default(),
        &Default::default(),
        None,
        false,
    )
    .unwrap();
    let replies: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();

    assert_eq!(
        replies[1]["error"]["message"], "unknown bridge method",
        "{replies:?}"
    );
    let external = replies[2]["result"]["external_worktrees"]
        .as_array()
        .unwrap();
    assert_eq!(external.len(), 1, "{external:?}");
    let created = &external[0]["created"];
    assert!(
        matches!(created["state"].as_str(), Some("recorded" | "estimated")),
        "{created}"
    );
    assert!(created["at"].as_i64().unwrap() > 0, "{created}");
}

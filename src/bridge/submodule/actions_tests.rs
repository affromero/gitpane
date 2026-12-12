use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gix::index::entry::Mode;
use serde_json::json;

use super::{Request, execute};
use crate::bridge::scope::Scope;
use crate::git::ObjectId;
use crate::git::test_fixture::{TestRepo, remove_config_file, set_config_file};

fn commit_file(repo: &TestRepo, name: &str, contents: &str) -> ObjectId {
    repo.commit_file(name, contents, "fixture")
}

fn fixture(names: &[&str]) -> (tempfile::TempDir, PathBuf, Vec<ObjectId>, Scope) {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = temporary.path().join("workspace");
    let parent_path = workspace.join("parent");
    std::fs::create_dir_all(&parent_path).unwrap();
    let parent = TestRepo::init(&parent_path);
    commit_file(&parent, "parent.txt", "parent");
    let mut old = Vec::new();
    for name in names {
        let source_path = temporary.path().join(format!("source-{name}"));
        std::fs::create_dir(&source_path).unwrap();
        let source = TestRepo::init(&source_path);
        old.push(commit_file(&source, "file.txt", "old"));
        commit_file(&source, "file.txt", "new");
        parent.add_submodule(&source_path, name);
    }
    commit_file(&parent, "parent.txt", "parent");
    let scope = Scope::new(vec![workspace]).unwrap();
    (temporary, parent_path, old, scope)
}

fn request(
    parent: &Path,
    scope: &Scope,
    operation: &str,
) -> Result<serde_json::Value, crate::bridge::BridgeError> {
    let repo = TestRepo::open(parent);
    execute(
        scope,
        Request {
            repo: parent.to_path_buf(),
            operation: operation.into(),
            expected_branch: Some(repo.head_branch().unwrap()),
            expected_head: repo.head_oid().unwrap().to_string(),
        },
    )
}

fn point_index_at(parent: &Path, names: &[&str], oids: &[ObjectId]) {
    let repo = TestRepo::open(parent);
    for (name, oid) in names.iter().zip(oids) {
        assert!(repo.index_entry_oid(name, 0).is_some());
        repo.stage_entry(name, Mode::COMMIT, *oid, 0);
    }
}

fn head_symbolic_target(repo: &TestRepo) -> Option<String> {
    crate::git::head::read_head_gix(repo.gix())
        .unwrap()
        .symbolic_target_bytes()
        .map(|bytes| std::str::from_utf8(bytes).unwrap().to_owned())
}

struct ReleaseOnDrop(PathBuf);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.0, "release");
    }
}

fn shell_path(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}

fn delayed_batch_preserves_changed_child(change_branch: Option<bool>) {
    use std::os::unix::fs::PermissionsExt;
    let (temporary, parent, old, scope) = fixture(&["a", "b"]);
    point_index_at(&parent, &["a", "b"], &old);
    if change_branch.is_none() {
        TestRepo::open(&parent).set_config("submodule", Some("b"), "update", "none");
    }
    let hooks = temporary.path().join("hooks");
    let started = temporary.path().join("checkout-started");
    let release = temporary.path().join("checkout-release");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    let script = format!(
        "#!/bin/sh\n: > {}\nwhile [ ! -e {} ]; do /bin/sleep 0.02; done\n",
        shell_path(&started),
        shell_path(&release)
    );
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    TestRepo::open(&parent.join("a")).set_config(
        "core",
        None,
        "hooksPath",
        hooks.to_str().unwrap(),
    );

    std::thread::scope(|threads| {
        let release_on_drop = ReleaseOnDrop(release.clone());
        let pending = threads.spawn(|| request(&parent, &scope, "update"));
        let deadline = Instant::now() + Duration::from_secs(15);
        while !started.exists() {
            assert!(
                Instant::now() < deadline,
                "first real Git checkout did not reach the hook"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        let second = TestRepo::open(&parent.join("b"));
        let original = second.head_oid().unwrap();
        if change_branch == Some(true) {
            second.create_branch("switched-during-batch", original);
            second.set_head_symbolic("refs/heads/switched-during-batch");
            assert_eq!(second.head_oid(), Some(original));
        } else if change_branch == Some(false) {
            let tree_id = second.head_tree_id().unwrap();
            let new = second.commit_tree(Some("HEAD"), "concurrent commit", tree_id, &[original]);
            assert_ne!(new, original);
        } else {
            TestRepo::open(&parent).remove_config("submodule", Some("b"), "update");
        }
        let expected_head = second.head_oid().unwrap();
        let expected_ref = head_symbolic_target(&second);
        drop(release_on_drop);
        let result = pending.join().unwrap().unwrap_err();
        assert_eq!(result.code, "partial_failure", "{}", result.message);
        assert!(
            result.message.contains("branch or HEAD changed"),
            "{}",
            result.message
        );
        assert_eq!(
            std::fs::read_to_string(parent.join("a/file.txt")).unwrap(),
            "old"
        );
        assert_eq!(
            std::fs::read_to_string(parent.join("b/file.txt")).unwrap(),
            "new"
        );
        assert_eq!(second.head_oid().unwrap(), expected_head);
        assert_eq!(head_symbolic_target(&second), expected_ref);
    });
}

#[test]
fn update_rejects_child_branch_or_head_changed_during_an_earlier_checkout() {
    if !crate::git::git_test_available() {
        return;
    }
    delayed_batch_preserves_changed_child(Some(true));
    delayed_batch_preserves_changed_child(Some(false));
    delayed_batch_preserves_changed_child(None);
}

#[test]
fn direct_update_initializes_a_deinitialized_submodule_and_sync_reports_skips() {
    if !crate::git::git_test_available() {
        return;
    }
    let (_temp, parent, _old, scope) = fixture(&["child"]);
    let output = crate::git::process::git_command(&parent)
        .args(["submodule", "deinit", "-f", "--", "child"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        request(&parent, &scope, "sync").unwrap(),
        json!({"completed": [], "skipped": ["child"]})
    );
    assert_eq!(
        request(&parent, &scope, "update").unwrap(),
        json!({"completed": ["child"], "skipped": []})
    );
    assert!(parent.join("child/file.txt").exists());
}

#[test]
fn direct_sync_updates_initialized_submodule_url_without_network() {
    if !crate::git::git_test_available() {
        return;
    }
    let (_temporary, parent, _old, scope) = fixture(&["child"]);
    let new_url = "https://example.invalid/updated.git";
    set_config_file(
        &parent.join(".gitmodules"),
        "submodule",
        Some("child"),
        "url",
        new_url,
    );
    assert_eq!(
        request(&parent, &scope, "sync").unwrap(),
        json!({"completed": ["child"], "skipped": []})
    );
    let parent_repo = TestRepo::open(&parent);
    let parent_config = parent_repo.gix().config_snapshot();
    assert_eq!(
        std::str::from_utf8(
            parent_config
                .string_by("submodule", Some("child".into()), "url")
                .unwrap()
                .as_ref(),
        )
        .unwrap(),
        new_url
    );
    let child_repo = TestRepo::open(&parent.join("child"));
    let child_config = child_repo.gix().config_snapshot();
    assert_eq!(
        std::str::from_utf8(
            child_config
                .string_by("remote", Some("origin".into()), "url")
                .unwrap()
                .as_ref(),
        )
        .unwrap(),
        new_url
    );
}

#[test]
fn recursive_update_initializes_newly_discovered_nested_submodule() {
    if !crate::git::git_test_available() {
        return;
    }
    let (temporary, parent, _, scope) = fixture(&["child"]);
    let nested_source = temporary.path().join("nested-source");
    std::fs::create_dir(&nested_source).unwrap();
    let nested = TestRepo::init(&nested_source);
    commit_file(&nested, "nested.txt", "nested content");
    let child_path = parent.join("child");
    let child = TestRepo::open(&child_path);
    child.add_submodule(&nested_source, "nested");
    let child_head = commit_file(&child, "file.txt", "new");
    point_index_at(&parent, &["child"], &[child_head]);
    let output = crate::git::process::git_command(&child_path)
        .args(["submodule", "deinit", "-f", "--", "nested"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let gitmodules = child_path.join(".gitmodules");
    set_config_file(
        &gitmodules,
        "submodule",
        Some("nested"),
        "update",
        "!unsafe-command",
    );
    let problem = request(&parent, &scope, "update").unwrap_err();
    assert_eq!(problem.code, "repository_error", "{}", problem.message);
    assert!(
        problem.message.contains("submodule 'update'"),
        "{}",
        problem.message
    );
    assert_eq!(child.head_oid().unwrap(), child_head);
    assert!(!child_path.join("nested/nested.txt").exists());
    remove_config_file(&gitmodules, "submodule", Some("nested"), "update");
    let result = request(&parent, &scope, "update").unwrap();
    assert_eq!(
        result,
        json!({"completed": ["child", "child/nested"], "skipped": []})
    );
    assert_eq!(
        std::fs::read_to_string(child_path.join("nested/nested.txt")).unwrap(),
        "nested content"
    );
}

#[test]
fn pull_latest_updates_initialized_direct_child_using_its_remote() {
    if !crate::git::git_test_available() {
        return;
    }
    let (temporary, parent, _, scope) = fixture(&["child"]);
    let child = TestRepo::open(&parent.join("child"));
    let current = child.head_oid().unwrap();
    child.create_branch("local", current);
    child.set_head_symbolic("refs/heads/local");
    let source = TestRepo::open(&temporary.path().join("source-child"));
    commit_file(&source, "file.txt", "remote update");
    let result = request(&parent, &scope, "pull_latest").unwrap();
    assert_eq!(result, json!({"completed": ["child"], "skipped": []}));
    assert_eq!(
        std::fs::read_to_string(parent.join("child/file.txt")).unwrap(),
        "remote update"
    );
}

fn publish_parent_submodule_update(
    parent: &Path,
    temporary: &tempfile::TempDir,
    old: ObjectId,
) -> ObjectId {
    let bare = temporary.path().join("parent-remote.git");
    let output = crate::git::process::git_command(parent)
        .args([
            "clone",
            "--bare",
            parent.to_str().unwrap(),
            bare.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let source_path = temporary.path().join("parent-source");
    let source = TestRepo::clone_local(&bare, &source_path);
    point_index_at(&source_path, &["a"], &[old]);
    let new_head = commit_file(&source, "parent.txt", "remote parent");
    let output = crate::git::process::git_command(&source_path)
        .args(["push", "origin", "HEAD"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let repo = TestRepo::open(parent);
    repo.add_remote("origin", bare.to_str().unwrap());
    let branch = repo.head_branch().unwrap();
    repo.set_branch_upstream(&branch, "origin", &format!("refs/heads/{branch}"));
    new_head
}

#[test]
fn pull_with_submodules_updates_initialized_children_only() {
    if !crate::git::git_test_available() {
        return;
    }
    let (temporary, parent, old, scope) = fixture(&["a", "b"]);
    let remote_head = publish_parent_submodule_update(&parent, &temporary, old[0]);
    let deinit = crate::git::process::git_command(&parent)
        .args(["submodule", "deinit", "-f", "--", "b"])
        .output()
        .unwrap();
    assert!(
        deinit.status.success(),
        "{}",
        String::from_utf8_lossy(&deinit.stderr)
    );
    let result = request(&parent, &scope, "pull_with_submodules").unwrap();
    assert_eq!(
        result,
        json!({"parent_pulled": true, "completed": ["a"], "skipped": ["b"]})
    );
    assert_eq!(TestRepo::open(&parent).head_oid(), Some(remote_head));
    assert_eq!(
        std::fs::read_to_string(parent.join("a/file.txt")).unwrap(),
        "old"
    );
    assert!(!parent.join("b/file.txt").exists());
}

#[test]
fn pull_with_submodules_reports_parent_success_when_child_checkout_fails() {
    if !crate::git::git_test_available() {
        return;
    }
    let (temporary, parent, old, scope) = fixture(&["a"]);
    let remote_head = publish_parent_submodule_update(&parent, &temporary, old[0]);
    std::fs::write(parent.join("a/file.txt"), "unsaved child").unwrap();
    let problem = request(&parent, &scope, "pull_with_submodules").unwrap_err();
    assert_eq!(problem.code, "partial_failure", "{}", problem.message);
    assert!(
        problem.message.contains("Parent pull completed"),
        "{}",
        problem.message
    );
    assert_eq!(TestRepo::open(&parent).head_oid(), Some(remote_head));
    assert_eq!(
        std::fs::read_to_string(parent.join("a/file.txt")).unwrap(),
        "unsaved child"
    );
}

#[test]
fn pull_with_submodules_reports_removed_children_without_touching_them() {
    if !crate::git::git_test_available() {
        return;
    }
    let (temporary, parent, old, scope) = fixture(&["a"]);
    publish_parent_submodule_update(&parent, &temporary, old[0]);
    let source_path = temporary.path().join("parent-source");
    let output = crate::git::process::git_command(&source_path)
        .args(["rm", "-f", "--", "a"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let source = TestRepo::open(&source_path);
    let head = commit_file(&source, "parent.txt", "remote removes submodule");
    let output = crate::git::process::git_command(&source_path)
        .args(["push", "origin", "HEAD"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result = request(&parent, &scope, "pull_with_submodules").unwrap();
    assert_eq!(
        result,
        json!({"parent_pulled": true, "completed": [], "skipped": ["a"]})
    );
    assert_eq!(TestRepo::open(&parent).head_oid(), Some(head));
    assert_eq!(
        std::fs::read_to_string(parent.join("a/file.txt")).unwrap(),
        "new"
    );
}

#[test]
fn pull_with_submodules_updates_an_initialized_nested_descendant() {
    if !crate::git::git_test_available() {
        return;
    }
    let (temporary, parent, _, scope) = fixture(&["a"]);
    let nested_path = temporary.path().join("nested-remote");
    std::fs::create_dir(&nested_path).unwrap();
    let nested = TestRepo::init(&nested_path);
    let old = commit_file(&nested, "nested.txt", "old nested");
    commit_file(&nested, "nested.txt", "new nested");
    let child_path = parent.join("a");
    let child = TestRepo::open(&child_path);
    child.add_submodule(&nested_path, "nested");
    point_index_at(&child_path, &["nested"], &[old]);
    let child_head = commit_file(&child, "file.txt", "new");
    publish_parent_submodule_update(&parent, &temporary, child_head);
    let result = request(&parent, &scope, "pull_with_submodules").unwrap();
    assert_eq!(
        result,
        json!({"parent_pulled": true, "completed": ["a", "a/nested"], "skipped": []})
    );
    assert_eq!(
        std::fs::read_to_string(child_path.join("nested/nested.txt")).unwrap(),
        "old nested"
    );
}

fn delayed_pull_rejects_changed_settings(change_remote: bool) {
    use std::os::unix::fs::PermissionsExt;
    if !crate::git::git_test_available() {
        return;
    }
    let (temporary, parent, _, scope) = fixture(&["a", "b"]);
    for name in ["a", "b"] {
        let child = TestRepo::open(&parent.join(name));
        // The later policy update must change a value, regardless of user config.
        child.set_config_bool("pull", None, "rebase", false);
        let head = child.head_oid().unwrap();
        child.create_branch("local", head);
        child.set_head_symbolic("refs/heads/local");
    }
    let source = TestRepo::open(&temporary.path().join("source-a"));
    commit_file(&source, "file.txt", "new remote content");
    let hooks = temporary.path().join("pull-hooks");
    let started = temporary.path().join("pull-started");
    let release = temporary.path().join("pull-release");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("post-merge");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\n: > {}\nwhile [ ! -e {} ]; do /bin/sleep 0.02; done\n",
            shell_path(&started),
            shell_path(&release)
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    TestRepo::open(&parent.join("a")).set_config(
        "core",
        None,
        "hooksPath",
        hooks.to_str().unwrap(),
    );
    std::thread::scope(|threads| {
        let release_on_drop = ReleaseOnDrop(release.clone());
        let pending = threads.spawn(|| request(&parent, &scope, "pull_latest"));
        let deadline = Instant::now() + Duration::from_secs(15);
        while !started.exists() {
            assert!(
                Instant::now() < deadline,
                "first pull did not reach its hook"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let child = TestRepo::open(&parent.join("b"));
        if change_remote {
            child.set_remote_url("origin", "https://example.invalid/changed.git");
        } else {
            child.set_config("pull", None, "rebase", "true");
        }
        drop(release_on_drop);
        let problem = pending.join().unwrap().unwrap_err();
        assert_eq!(problem.code, "partial_failure", "{}", problem.message);
        assert!(problem.message.contains("remote"), "{}", problem.message);
        assert_eq!(
            std::fs::read_to_string(parent.join("b/file.txt")).unwrap(),
            "new"
        );
    });
}

#[test]
fn pull_latest_rejects_remote_or_pull_policy_changed_during_an_earlier_pull() {
    delayed_pull_rejects_changed_settings(true);
    delayed_pull_rejects_changed_settings(false);
}

#[test]
fn custom_update_is_rejected_before_git_runs() {
    if !crate::git::git_test_available() {
        return;
    }
    let (temporary, parent, _old, scope) = fixture(&["child"]);
    let marker = temporary.path().join("marker");
    TestRepo::open(&parent).set_config(
        "submodule",
        Some("child"),
        "update",
        &format!("!touch {}", marker.display()),
    );
    let result = request(&parent, &scope, "update");
    assert!(result.is_err());
    assert!(
        result
            .unwrap_err()
            .message
            .contains("custom submodule update")
    );
    assert!(!marker.exists());
}

#[test]
fn direct_update_reports_partial_failure_and_keeps_remaining_dirty_worktree() {
    if !crate::git::git_test_available() {
        return;
    }
    let (_temporary, parent, old, scope) = fixture(&["a", "b"]);
    point_index_at(&parent, &["a", "b"], &old);
    std::fs::write(parent.join("b/file.txt"), "unsaved").unwrap();
    let result = request(&parent, &scope, "update").unwrap_err();
    assert_eq!(result.code, "partial_failure", "{}", result.message);
    assert!(result.message.contains("a"));
    assert_eq!(
        std::fs::read_to_string(parent.join("a/file.txt")).unwrap(),
        "old"
    );
    assert_eq!(
        std::fs::read_to_string(parent.join("b/file.txt")).unwrap(),
        "unsaved"
    );
}

#[test]
fn outside_symlink_and_stale_head_are_rejected_before_changes() {
    if !crate::git::git_test_available() {
        return;
    }
    let (temporary, parent, _old, scope) = fixture(&["child"]);
    let saved = temporary.path().join("outside");
    std::fs::rename(parent.join("child"), &saved).unwrap();
    std::os::unix::fs::symlink(&saved, parent.join("child")).unwrap();
    assert_eq!(
        request(&parent, &scope, "update").unwrap_err().code,
        "outside_workspace"
    );
    assert_eq!(
        std::fs::read_to_string(saved.join("file.txt")).unwrap(),
        "new"
    );
    let repo = TestRepo::open(&parent);
    let stale = execute(
        &scope,
        Request {
            repo: parent,
            operation: "sync".into(),
            expected_branch: Some(repo.head_branch().unwrap()),
            expected_head: "0".repeat(40),
        },
    )
    .unwrap_err();
    assert_eq!(stale.code, "stale_target");
}

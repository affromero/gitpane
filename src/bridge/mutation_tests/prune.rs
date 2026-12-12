use super::{mutation, repo_with_files};
use crate::bridge::changes::RepositoryIdentity;
use serde_json::json;
use std::path::Path;
use tempfile::TempDir;

fn git(repo: &Path, args: &[&str]) {
    let output = crate::git::process::git_command(repo)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn worktree_prune_removes_only_target_missing_registration_including_submodules() {
    if !crate::git::git_test_available() {
        return;
    }
    let temporary = TempDir::new().unwrap();
    let root =
        crate::repo_id::boundary_path(&temporary.path().canonicalize().unwrap()).into_owned();
    let workspace = root.join("workspace");
    let lib_src = root.join("lib-src");
    repo_with_files(&lib_src);

    let super_repo = workspace.join("super");
    repo_with_files(&super_repo);
    git(
        &super_repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            lib_src.to_str().unwrap(),
            "deps/lib",
        ],
    );
    git(&super_repo, &["commit", "-q", "-m", "add lib"]);
    let sub_repo = super_repo.join("deps/lib");

    let stale_one = root.join("wt-stale-one");
    let stale_two = root.join("wt-stale-two");
    let locked_stale = root.join("wt-locked-stale");
    let live_wt = root.join("wt-live");

    git(
        &sub_repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "stale-1",
            stale_one.to_str().unwrap(),
        ],
    );
    git(
        &sub_repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "stale-2",
            stale_two.to_str().unwrap(),
        ],
    );
    git(
        &sub_repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "locked-1",
            locked_stale.to_str().unwrap(),
        ],
    );
    git(
        &sub_repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "live-1",
            live_wt.to_str().unwrap(),
        ],
    );
    git(
        &sub_repo,
        &["worktree", "lock", locked_stale.to_str().unwrap()],
    );
    std::fs::remove_dir_all(&stale_one).unwrap();
    std::fs::remove_dir_all(&stale_two).unwrap();
    std::fs::remove_dir_all(&locked_stale).unwrap();

    let repo_identity = RepositoryIdentity::read(&sub_repo)
        .unwrap()
        .fingerprint()
        .unwrap();

    // Reject stale repo identity.
    let stale_id = mutation(
        &workspace,
        "worktree_prune",
        json!({
            "repo": sub_repo,
            "path": stale_one,
            "expected_repo_identity": "0".repeat(64),
        }),
    );
    assert_eq!(stale_id["error"]["code"], "stale_target");

    // Reject existing live worktree.
    let live_err = mutation(
        &workspace,
        "worktree_prune",
        json!({
            "repo": sub_repo,
            "path": live_wt,
            "expected_repo_identity": repo_identity,
        }),
    );
    assert_eq!(live_err["error"]["code"], "stale_target");
    assert!(live_wt.exists());

    // Reject locked missing worktree.
    let locked_err = mutation(
        &workspace,
        "worktree_prune",
        json!({
            "repo": sub_repo,
            "path": locked_stale,
            "expected_repo_identity": repo_identity,
        }),
    );
    assert_eq!(locked_err["error"]["code"], "invalid_request");

    // Prune ONLY stale_one; stale_two, locked_stale, and live_wt stay registered.
    let pruned = mutation(
        &workspace,
        "worktree_prune",
        json!({
            "repo": sub_repo,
            "path": stale_one,
            "expected_repo_identity": repo_identity,
        }),
    );
    assert_eq!(pruned["result"], json!({}));

    let opened = crate::git::open_gix(&sub_repo).unwrap();
    let names: Vec<String> = opened
        .worktrees()
        .unwrap()
        .into_iter()
        .map(|worktree| {
            let id = worktree.id().unwrap();
            std::str::from_utf8(id.as_ref()).unwrap().to_owned()
        })
        .collect();
    assert!(!names.iter().any(|name| name.contains("stale-one")));
    assert!(names.iter().any(|name| name.contains("stale-two")));
    assert!(names.iter().any(|name| name.contains("locked-stale")));
    assert!(names.iter().any(|name| name.contains("live")));

    // Second prune for the already-pruned registration reports stale_target.
    let repeated = mutation(
        &workspace,
        "worktree_prune",
        json!({
            "repo": sub_repo,
            "path": stale_one,
            "expected_repo_identity": repo_identity,
        }),
    );
    assert_eq!(repeated["error"]["code"], "stale_target");
}

#[test]
fn worktree_prune_rejects_tampered_commondir_and_symlinks_without_deleting_outside_dirs() {
    if !crate::git::git_test_available() {
        return;
    }
    let temporary = TempDir::new().unwrap();
    let root =
        crate::repo_id::boundary_path(&temporary.path().canonicalize().unwrap()).into_owned();
    let workspace = root.join("workspace");
    let repo_path = workspace.join("repo");
    repo_with_files(&repo_path);

    let wt_path = root.join("wt-tamper");
    git(
        &repo_path,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "tamper",
            wt_path.to_str().unwrap(),
        ],
    );
    std::fs::remove_dir_all(&wt_path).unwrap();

    let repo_identity = RepositoryIdentity::read(&repo_path)
        .unwrap()
        .fingerprint()
        .unwrap();

    // Tamper .git/worktrees/<name>/commondir to point at an outside victim directory.
    let victim_root = root.join("victim");
    let victim_target = victim_root.join("worktrees/wt-tamper");
    std::fs::create_dir_all(&victim_target).unwrap();
    let sentinel = victim_target.join("keep.txt");
    std::fs::write(&sentinel, "important").unwrap();

    let commondir_file = repo_path.join(".git/worktrees/wt-tamper/commondir");
    let original_commondir = std::fs::read_to_string(&commondir_file).unwrap();
    std::fs::write(&commondir_file, format!("{}\n", victim_root.display())).unwrap();

    let tampered = mutation(
        &workspace,
        "worktree_prune",
        json!({
            "repo": repo_path,
            "path": wt_path,
            "expected_repo_identity": repo_identity,
        }),
    );
    assert_eq!(tampered["error"]["code"], "outside_workspace");
    assert!(
        sentinel.exists(),
        "tampered commondir must not delete outside files"
    );

    // Restore valid commondir.
    std::fs::write(&commondir_file, original_commondir).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        // Dangling symlink at the worktree path must be rejected.
        symlink(root.join("nowhere"), &wt_path).unwrap();
        let dangling = mutation(
            &workspace,
            "worktree_prune",
            json!({
                "repo": repo_path,
                "path": wt_path,
                "expected_repo_identity": repo_identity,
            }),
        );
        assert_eq!(dangling["error"]["code"], "stale_target");
        std::fs::remove_file(&wt_path).unwrap();

        // Symlinked .git/worktrees/<name> pointing outside must be rejected.
        let entry_dir = repo_path.join(".git/worktrees/wt-tamper");
        let saved_entry = root.join("saved-entry");
        std::fs::rename(&entry_dir, &saved_entry).unwrap();
        symlink(&saved_entry, &entry_dir).unwrap();
        let symlinked_entry = mutation(
            &workspace,
            "worktree_prune",
            json!({
                "repo": repo_path,
                "path": wt_path,
                "expected_repo_identity": repo_identity,
            }),
        );
        assert_eq!(symlinked_entry["error"]["code"], "invalid_request");
        assert!(saved_entry.exists());
        std::fs::remove_file(&entry_dir).unwrap();
        std::fs::rename(&saved_entry, &entry_dir).unwrap();
    }
}

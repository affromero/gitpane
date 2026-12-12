use super::super::*;
use super::test_support::*;
use std::{fs, path::Path};
use tempfile::TempDir;

#[test]
fn test_ahead_count_when_no_upstream_with_remote_ref() {
    let (tmp, repo) = init_temp_repo();
    let a = repo.head_oid().unwrap();
    repo.set_ref("refs/remotes/origin/main", a);
    add_commit_on_head(&repo, "b.txt", "b");
    add_commit_on_head(&repo, "c.txt", "c");

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.ahead, 2);
    assert_eq!(status.behind, 0);
}

#[test]
fn test_no_remotes_keeps_zero_ahead() {
    let (tmp, repo) = init_temp_repo();
    add_commit_on_head(&repo, "b.txt", "b");
    add_commit_on_head(&repo, "c.txt", "c");

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.ahead, 0);
    assert_eq!(status.behind, 0);
}

#[test]
fn test_stash_count_zero_when_no_stash() {
    let (tmp, _repo) = init_temp_repo();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.stashes.is_empty());
    assert_eq!(status.stash_count(), 0);
}

#[test]
fn test_stash_count_reflects_stash_save() {
    let (tmp, repo) = init_temp_repo();
    add_commit_on_head(&repo, "tracked.txt", "v1");

    fs::write(tmp.path().join("tracked.txt"), "first stash contents").unwrap();
    let first = repo.save_stash("first", false);

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.stash_count(), 1);
    assert!(!status.stashes[0].oid.is_empty());

    fs::write(
        tmp.path().join("tracked.txt"),
        "second stash contents are longer",
    )
    .unwrap();
    let second = repo.save_stash("second", false);

    let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
    let stashed_content = |oid: crate::git::ObjectId| {
        let entry = gix_repo
            .find_commit(oid.to_gix())
            .unwrap()
            .tree()
            .unwrap()
            .lookup_entry_by_path("tracked.txt")
            .unwrap()
            .unwrap();
        gix_repo
            .find_blob(entry.id().detach())
            .unwrap()
            .data
            .clone()
    };
    assert_eq!(stashed_content(first), b"first stash contents");
    assert_eq!(stashed_content(second), b"second stash contents are longer");

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.stash_count(), 2);
    assert!(status.stashes.iter().any(|s| s.index == 0));
    assert!(status.stashes.iter().any(|s| s.index == 1));
}

#[test]
fn test_ahead_count_when_head_shares_only_root_with_unrelated_remote() {
    let (tmp, repo) = init_temp_repo();
    let a = repo.head_oid().unwrap();

    let d_blob = repo.write_blob(b"d");
    let d_tree = repo.write_tree(&[("d.txt", gix::objs::tree::EntryKind::Blob, d_blob)]);
    let d = repo.commit_tree(None, "D", d_tree, &[a]);

    repo.set_ref("refs/remotes/origin/other", d);

    add_commit_on_head(&repo, "b.txt", "b");
    add_commit_on_head(&repo, "c.txt", "c");

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.ahead, 2);
    assert_eq!(status.behind, 0);
}

#[test]
fn fingerprint_changes_when_other_branch_moves() {
    let (_tmp, repo) = init_temp_repo();
    let base = repo.head_oid().unwrap();
    let base_tree = repo.head_tree_id().unwrap();
    repo.create_branch("feature", base);

    let gix_repo = crate::git::open_gix(_tmp.path()).unwrap();
    let before = graph_refs_fingerprint(&gix_repo);
    let head_before = repo.head_oid();

    let moved = repo.commit_tree(None, "on feature", base_tree, &[base]);
    repo.set_ref("refs/heads/feature", moved);

    let after = graph_refs_fingerprint(&gix_repo);

    assert_ne!(
        before.local, after.local,
        "a moved local branch must change the local refs fingerprint"
    );
    assert_eq!(
        repo.head_oid(),
        head_before,
        "the checked-out HEAD must be untouched by the other-branch commit"
    );
}

#[test]
fn fingerprint_changes_when_branch_added_at_existing_commit() {
    let (_tmp, repo) = init_temp_repo();
    let base = repo.head_oid().unwrap();

    let gix_repo = crate::git::open_gix(_tmp.path()).unwrap();
    let before = graph_refs_fingerprint(&gix_repo);
    repo.create_branch("feature", base);
    let after = graph_refs_fingerprint(&gix_repo);

    assert_ne!(before.local, after.local);
}

#[test]
fn fingerprint_buckets_remote_separately_from_local() {
    let (_tmp, repo) = init_temp_repo();
    let base = repo.head_oid().unwrap();

    let gix_repo = crate::git::open_gix(_tmp.path()).unwrap();
    let before = graph_refs_fingerprint(&gix_repo);
    repo.set_ref("refs/remotes/origin/feature", base);
    let after = graph_refs_fingerprint(&gix_repo);

    assert_eq!(
        before.local, after.local,
        "remote move must not touch local"
    );
    assert_ne!(before.remote, after.remote, "remote bucket must change");
}

#[test]
fn query_status_detects_commit_in_linked_worktree() {
    if !crate::git::git_test_available() {
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let wt = tmp.path().join("wt-feature");
    fs::create_dir_all(&root).unwrap();

    let git = |args: &[&str], cwd: &Path| -> bool {
        let mut cmd = crate::git::process::git_command(cwd);
        cmd.args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "t@t");
        cmd.status().map(|s| s.success()).unwrap_or(false)
    };

    assert!(git(&["init", "-q"], &root), "git init failed");
    assert!(git(&["commit", "-q", "--allow-empty", "-m", "init"], &root));
    assert!(git(
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().unwrap(),
            "-b",
            "feature"
        ],
        &root,
    ));

    let before = query_status(&root, &SubmoduleConfig::default()).unwrap();

    assert!(git(
        &["commit", "-q", "--allow-empty", "-m", "in worktree"],
        &wt,
    ));

    let after = query_status(&root, &SubmoduleConfig::default()).unwrap();

    assert_eq!(
        before.head_oid, after.head_oid,
        "root checked-out HEAD must be unchanged by the worktree commit"
    );
    assert_ne!(
        before.refs.local, after.refs.local,
        "worktree commit moved a shared branch tip; the local refs \
         fingerprint must change so the graph reloads"
    );
}

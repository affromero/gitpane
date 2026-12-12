//! Follow-up coverage for the merged local/upstream branch filter entry:
//! traversal modes (upstream-only refs, first-parent) and multi-remote
//! collapse resolution. See the base cases in `tests.rs`.

use super::tests::{create_commit, create_commit_no_ref};
use super::*;
use crate::git::ObjectId;
use crate::git::test_fixture::TestRepo;
use tempfile::TempDir;

/// Init a repo where local `main` and `origin/main` diverge off `root`:
/// `local-new` is only on the local branch, `remote-new` only on the
/// remote-tracking ref, and `main` tracks `origin/main`.
fn diverged_tracked_repo(tmp: &TempDir) -> (TestRepo, ObjectId) {
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    let local_oid = create_commit_no_ref(&repo, "local-new", &[root_oid]);
    repo.set_ref("refs/heads/main", local_oid);
    let remote_oid = create_commit_no_ref(&repo, "remote-new", &[root_oid]);
    repo.set_ref("refs/remotes/origin/main", remote_oid);
    repo.add_remote("origin", "https://example.com/repo.git");
    repo.set_branch_upstream("main", "origin", "refs/heads/main");
    (repo, root_oid)
}

fn select_main(refs: GraphRefFilters, first_parent: bool) -> GraphOptions {
    GraphOptions {
        filters: GraphFilters {
            branches: Some(["main".to_string()].into_iter().collect()),
            authors: None,
            refs,
        },
        first_parent,
        ..GraphOptions::default()
    }
}

#[test]
fn merged_selection_with_local_refs_disabled_walks_only_the_upstream() {
    let tmp = TempDir::new().unwrap();
    diverged_tracked_repo(&tmp);

    let refs = GraphRefFilters {
        local: false,
        ..GraphRefFilters::default()
    };
    let rows = GraphBuilder::new()
        .build(tmp.path(), &select_main(refs, false))
        .unwrap();

    let messages: Vec<&str> = rows.iter().map(|r| r.message.as_str()).collect();
    assert!(
        messages.contains(&"remote-new"),
        "upstream tip must still be walked; got: {messages:?}"
    );
    assert!(
        !messages.contains(&"local-new"),
        "local tip must be dropped when refs.local is off; got: {messages:?}"
    );
}

#[test]
fn merged_selection_under_first_parent_keeps_both_tips_as_roots() {
    let tmp = TempDir::new().unwrap();
    let (repo, root_oid) = diverged_tracked_repo(&tmp);

    // Merge a side commit into local `main` so first-parent simplification has
    // a second-parent chain to drop.
    let side_oid = create_commit_no_ref(&repo, "side-branch", &[root_oid]);
    let local_tip = repo.ref_oid("refs/heads/main").unwrap();
    let merge_oid = create_commit_no_ref(&repo, "merge-side", &[local_tip, side_oid]);
    repo.set_ref("refs/heads/main", merge_oid);

    let rows = GraphBuilder::new()
        .build(tmp.path(), &select_main(GraphRefFilters::default(), true))
        .unwrap();

    let messages: Vec<&str> = rows.iter().map(|r| r.message.as_str()).collect();
    assert!(
        messages.contains(&"merge-side") && messages.contains(&"local-new"),
        "local first-parent chain must be walked; got: {messages:?}"
    );
    assert!(
        messages.contains(&"remote-new"),
        "upstream tip must stay a root under first-parent; got: {messages:?}"
    );
    assert!(
        !messages.contains(&"side-branch"),
        "second-parent chain must be simplified away; got: {messages:?}"
    );
}

#[test]
fn same_leaf_name_on_two_remotes_collapses_each_into_its_own_local() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    repo.create_branch("main", root_oid);
    repo.create_branch("mirror", root_oid);

    repo.set_ref("refs/remotes/origin/main", root_oid);
    repo.set_ref("refs/remotes/backup/main", root_oid);
    repo.add_remote("origin", "https://example.com/repo.git");
    repo.add_remote("backup", "https://example.com/backup.git");
    repo.set_branch_upstream("main", "origin", "refs/heads/main");
    repo.set_branch_upstream("mirror", "backup", "refs/heads/main");

    let names = GraphBuilder::branch_names(tmp.path(), &crate::config::BranchFilter::All).unwrap();
    assert!(names.iter().any(|n| n == "main"), "got: {names:?}");
    assert!(names.iter().any(|n| n == "mirror"), "got: {names:?}");
    assert!(
        !names
            .iter()
            .any(|n| n == "origin/main" || n == "backup/main"),
        "each tracked upstream must collapse into its own local; got: {names:?}"
    );
}

fn revision(path: &std::path::Path, filter: BranchFilter) -> String {
    GraphBuilder::revision_scoped(path, &filter, &|_| true).unwrap()
}

#[test]
fn graph_revision_follows_refs_catalog_head_and_stashes() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());
    let unborn = revision(tmp.path(), BranchFilter::All);
    let oid = create_commit(&repo, "root", &[]);
    let initial = revision(tmp.path(), BranchFilter::All);
    assert_ne!(unborn, initial);
    assert_eq!(initial, revision(tmp.path(), BranchFilter::All));

    repo.create_branch("feature", oid);
    let branch = revision(tmp.path(), BranchFilter::All);
    assert_ne!(initial, branch);
    let second = create_commit_no_ref(&repo, "feature commit", &[oid]);
    repo.set_ref("refs/heads/feature", second);
    let before_tag = revision(tmp.path(), BranchFilter::All);
    assert_ne!(branch, before_tag);
    repo.set_ref("refs/tags/v1", oid);
    let tag = revision(tmp.path(), BranchFilter::All);
    assert_ne!(before_tag, tag);

    repo.set_ref("refs/remotes/origin/feature", oid);
    repo.add_remote("origin", "https://example.com/repo.git");
    let separate = revision(tmp.path(), BranchFilter::All);
    repo.set_branch_upstream("feature", "origin", "refs/heads/feature");
    let tracking = revision(tmp.path(), BranchFilter::All);
    assert_ne!(separate, tracking);
    let local_only = revision(tmp.path(), BranchFilter::Local);
    repo.set_ref("refs/remotes/origin/other", oid);
    assert_eq!(local_only, revision(tmp.path(), BranchFilter::Local));
    assert_ne!(tracking, revision(tmp.path(), BranchFilter::All));

    let attached = revision(tmp.path(), BranchFilter::All);
    repo.set_head_detached(oid);
    let detached = revision(tmp.path(), BranchFilter::All);
    assert_ne!(detached, attached);
    repo.set_head_symbolic("refs/heads/feature");
    assert_ne!(detached, revision(tmp.path(), BranchFilter::All));

    std::fs::write(tmp.path().join("stash.txt"), "stashed\n").unwrap();
    repo.stage_path(std::path::Path::new("stash.txt"));
    let before_stash = revision(tmp.path(), BranchFilter::All);
    repo.save_stash("test stash", false);
    assert_ne!(before_stash, revision(tmp.path(), BranchFilter::All));
}

#[test]
fn deepening_history_changes_the_revision_with_stationary_refs() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());
    let root = create_commit(&repo, "root", &[]);
    let tip = create_commit(&repo, "tip", &[root]);
    let shallow = repo.common_dir().join("shallow");
    std::fs::write(&shallow, format!("{tip}\n")).unwrap();
    let previous = revision(tmp.path(), BranchFilter::All);
    std::fs::remove_file(shallow).unwrap();
    assert_ne!(previous, revision(tmp.path(), BranchFilter::All));
}

#[test]
fn graph_revision_accepts_noncommit_tags_and_rejects_missing_objects() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());
    create_commit(&repo, "root", &[]);
    let blob_id = repo.write_blob(b"tagged content");
    repo.set_ref("refs/tags/blob", blob_id);
    repo.create_annotated_tag("annotated-blob", blob_id, gix::object::Kind::Blob, "test");
    revision(tmp.path(), BranchFilter::All);

    let bad_ref = tmp.path().join(".git/refs/tags/missing");
    std::fs::write(bad_ref, "1111111111111111111111111111111111111111\n").unwrap();
    let error =
        GraphBuilder::revision_scoped(tmp.path(), &BranchFilter::All, &|_| true).unwrap_err();
    assert!(!error.to_string().is_empty());
}

#[test]
fn graph_revision_respects_worktree_scope() {
    let tmp = TempDir::new().unwrap();
    let repo_path = tmp.path().join("repo");
    std::fs::create_dir(&repo_path).unwrap();
    let repo = TestRepo::init(&repo_path);
    let oid = create_commit(&repo, "root", &[]);
    repo.create_branch("feature", oid);
    let included =
        || GraphBuilder::revision_scoped(&repo_path, &BranchFilter::All, &|_| true).unwrap();
    let excluded =
        || GraphBuilder::revision_scoped(&repo_path, &BranchFilter::All, &|_| false).unwrap();
    let before_included = included();
    let before_excluded = excluded();
    repo.add_worktree(
        "linked",
        &tmp.path().join("linked"),
        Some("refs/heads/feature"),
    );
    assert_ne!(before_included, included());
    assert_eq!(before_excluded, excluded());
}

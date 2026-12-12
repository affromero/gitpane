use super::*;
use crate::git::ObjectId as Oid;
use crate::git::test_fixture::TestRepo;
use std::str::FromStr;
use tempfile::TempDir;

pub(super) fn create_commit(repo: &TestRepo, message: &str, parents: &[Oid]) -> Oid {
    create_commit_as(repo, message, "Test", parents)
}

fn create_commit_as(repo: &TestRepo, message: &str, author: &str, parents: &[Oid]) -> Oid {
    let tree_id = repo.write_tree_from_index();
    let sig = (author, "test@test.com", 1_700_000_000, 0);
    repo.commit_with_time(Some("HEAD"), sig, sig, message, tree_id, parents)
}

/// Create a commit object without updating any ref, so two divergent children
/// of the same parent can be built without first-parent/HEAD fast-forward
/// conflicts. The caller points refs at the returned oid explicitly.
pub(super) fn create_commit_no_ref(repo: &TestRepo, message: &str, parents: &[Oid]) -> Oid {
    let tree_id = repo.write_tree_from_index();
    repo.commit_tree(None, message, tree_id, parents)
}

#[test]
fn branch_filter_walks_from_the_selected_branch() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    repo.create_branch("feature", root_oid);
    create_commit(&repo, "main-only", &[root_oid]);

    let options = GraphOptions {
        filters: GraphFilters {
            branches: Some(["feature".to_string()].into_iter().collect()),
            authors: None,
            refs: GraphRefFilters::default(),
        },
        ..GraphOptions::default()
    };
    let rows = GraphBuilder::new().build(tmp.path(), &options).unwrap();

    assert_eq!(
        rows.iter().map(|row| &row.message).collect::<Vec<_>>(),
        ["root"]
    );
}

#[test]
fn branch_catalog_includes_refs_outside_the_active_walk() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    repo.create_branch("feature", root_oid);
    create_commit(&repo, "main-only", &[root_oid]);

    let names = GraphBuilder::branch_names(tmp.path(), &crate::config::BranchFilter::All).unwrap();

    assert!(names.iter().any(|name| name == "feature"));
}

#[test]
fn branch_filter_hides_unselected_labels_at_a_shared_tip() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    repo.create_branch("feature", root_oid);

    let head_name = repo.head_branch().unwrap();
    let options = GraphOptions {
        filters: GraphFilters {
            branches: Some([head_name].into_iter().collect()),
            authors: None,
            refs: GraphRefFilters::default(),
        },
        ..GraphOptions::default()
    };
    let rows = GraphBuilder::new().build(tmp.path(), &options).unwrap();

    assert_eq!(rows.len(), 1);
    assert!(rows[0].labels.iter().all(|label| label.name != "feature"));

    let options = GraphOptions {
        filters: GraphFilters {
            branches: Some(["feature".to_string()].into_iter().collect()),
            authors: None,
            refs: GraphRefFilters::default(),
        },
        ..GraphOptions::default()
    };
    let rows = GraphBuilder::new().build(tmp.path(), &options).unwrap();
    assert!(rows[0].labels.iter().any(|label| label.name == "feature"));
}

#[test]
fn empty_branch_selection_hides_history_even_when_tags_are_enabled() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    repo.set_ref("refs/tags/v1.0.0", root_oid);

    let options = GraphOptions {
        filters: GraphFilters {
            branches: Some(Default::default()),
            authors: None,
            refs: GraphRefFilters::default(),
        },
        ..GraphOptions::default()
    };

    assert!(
        GraphBuilder::new()
            .build(tmp.path(), &options)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn author_filter_only_returns_selected_authors() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit_as(&repo, "keep", "Alice", &[]);
    create_commit_as(&repo, "skip", "Bob", &[root_oid]);

    let options = GraphOptions {
        filters: GraphFilters {
            branches: None,
            authors: Some(["Alice".to_string()].into_iter().collect()),
            refs: GraphRefFilters::default(),
        },
        ..GraphOptions::default()
    };
    let rows = GraphBuilder::new().build(tmp.path(), &options).unwrap();

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].message, "keep");
}

#[test]
fn test_linear_history_single_lane() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let oid1 = create_commit(&repo, "first", &[]);
    let _oid2 = create_commit(&repo, "second", &[oid1]);

    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &GraphOptions::default()).unwrap();

    assert_eq!(rows.len(), 2);
    for row in &rows {
        assert_eq!(row.commit_col, 0);
    }
}

fn diamond_history() -> (TempDir, [Oid; 4]) {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());
    let root_oid = create_commit(&repo, "root", &[]);
    let left_oid = create_commit_no_ref(&repo, "left", &[root_oid]);
    let right_oid = create_commit_no_ref(&repo, "right", &[root_oid]);
    let merge = create_commit_no_ref(&repo, "merge", &[left_oid, right_oid]);
    repo.set_head_detached(merge);
    (tmp, [merge, left_oid, right_oid, root_oid])
}

#[test]
fn test_merge_creates_two_lanes() {
    let (tmp, expected) = diamond_history();
    let rows = GraphBuilder::new()
        .build(tmp.path(), &GraphOptions::default())
        .unwrap();
    assert_eq!(
        rows.iter().map(|r| r.oid).collect::<HashSet<_>>(),
        expected.into_iter().collect()
    );
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].oid, expected[0]);
    assert_eq!(
        rows[0].lanes,
        vec![LaneSegment::Commit, LaneSegment::ForkRight]
    );
}

#[test]
fn test_root_commit_closes_lane() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let _oid1 = create_commit(&repo, "only", &[]);

    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &GraphOptions::default()).unwrap();

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].commit_col, 0);
    assert_eq!(rows[0].lanes[0], LaneSegment::Commit);
}

#[test]
fn test_multiple_branches_assign_different_columns() {
    let (tmp, [_, left, right, _]) = diamond_history();
    let rows = GraphBuilder::new()
        .build(tmp.path(), &GraphOptions::default())
        .unwrap();
    let left_row = rows.iter().find(|r| r.oid == left).unwrap();
    let right_row = rows.iter().find(|r| r.oid == right).unwrap();
    assert_ne!(left_row.commit_col, right_row.commit_col);
}

#[test]
fn test_graph_rows_carry_labels() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let oid1 = create_commit(&repo, "first", &[]);
    let _oid2 = create_commit(&repo, "second", &[oid1]);

    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &GraphOptions::default()).unwrap();

    let tip = &rows[0];
    assert!(
        !tip.labels.is_empty(),
        "tip commit should have at least one branch label"
    );
}

#[test]
fn test_head_marked() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let _oid1 = create_commit(&repo, "init", &[]);

    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &GraphOptions::default()).unwrap();

    let head_labels: Vec<_> = rows[0].labels.iter().filter(|l| l.is_head).collect();
    assert_eq!(head_labels.len(), 1, "exactly one label should be HEAD");
}

#[test]
fn test_merge_is_merge_true() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let oid1 = create_commit(&repo, "root", &[]);
    let oid2 = create_commit_no_ref(&repo, "branch-a", &[oid1]);
    let oid3 = create_commit_no_ref(&repo, "branch-b", &[oid1]);
    let merge_oid = create_commit_no_ref(&repo, "merge", &[oid2, oid3]);
    repo.set_head_detached(merge_oid);

    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &GraphOptions::default()).unwrap();

    assert!(rows[0].is_merge, "first row should be a merge commit");
    assert!(
        !rows[1].is_merge,
        "non-merge commit should have is_merge=false"
    );
}

#[test]
fn test_merge_left_horizontal_fill() {
    let mut builder = GraphBuilder::new();
    let oid_target = Oid::from_str("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let oid_b = Oid::from_str("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").unwrap();
    let oid_c = Oid::from_str("cccccccccccccccccccccccccccccccccccccccc").unwrap();
    let oid_commit = Oid::from_str("dddddddddddddddddddddddddddddddddddddddd").unwrap();

    builder.active_lanes = vec![Some(oid_target), Some(oid_b), Some(oid_c), Some(oid_commit)];

    let (col, lanes, spans) = builder.process_commit(oid_commit, &[oid_target]);

    assert_eq!(col, 3);
    assert_eq!(lanes[0], LaneSegment::RightTee);
    assert_eq!(lanes[1], LaneSegment::CrossHorizontal);
    assert_eq!(lanes[2], LaneSegment::CrossHorizontal);
    assert_eq!(lanes[3], LaneSegment::MergeLeft);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0], (0, 3, lane_color(3)));
}

#[test]
fn test_fork_right_horizontal_fill() {
    let mut builder = GraphBuilder::new();
    let oid_commit = Oid::from_str("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let oid_active = Oid::from_str("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").unwrap();
    let oid_parent1 = Oid::from_str("cccccccccccccccccccccccccccccccccccccccc").unwrap();
    let oid_parent2 = Oid::from_str("dddddddddddddddddddddddddddddddddddddddd").unwrap();

    builder.active_lanes = vec![Some(oid_commit), Some(oid_active), None];

    let (col, lanes, spans) = builder.process_commit(oid_commit, &[oid_parent1, oid_parent2]);

    assert_eq!(col, 0);
    assert_eq!(lanes[0], LaneSegment::Commit);
    assert_eq!(lanes[1], LaneSegment::CrossHorizontal);
    assert_eq!(lanes[2], LaneSegment::ForkRight);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0], (0, 2, lane_color(2)));
}

#[test]
fn test_adjacent_merge_no_intermediate() {
    let mut builder = GraphBuilder::new();
    let oid_target = Oid::from_str("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let oid_commit = Oid::from_str("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").unwrap();

    builder.active_lanes = vec![Some(oid_target), Some(oid_commit)];

    let (col, lanes, spans) = builder.process_commit(oid_commit, &[oid_target]);

    assert_eq!(col, 1);
    assert_eq!(lanes[0], LaneSegment::RightTee);
    assert_eq!(lanes[1], LaneSegment::MergeLeft);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0], (0, 1, lane_color(1)));
}

#[test]
fn test_merge_right_horizontal_fill() {
    let mut builder = GraphBuilder::new();
    let oid_commit = Oid::from_str("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let oid_b = Oid::from_str("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").unwrap();
    let oid_target = Oid::from_str("cccccccccccccccccccccccccccccccccccccccc").unwrap();

    // Commit at col 0, first parent already in col 2 -> MergeRight
    builder.active_lanes = vec![Some(oid_commit), Some(oid_b), Some(oid_target)];

    let (col, lanes, spans) = builder.process_commit(oid_commit, &[oid_target]);

    assert_eq!(col, 0);
    assert_eq!(lanes[0], LaneSegment::MergeRight);
    assert_eq!(lanes[1], LaneSegment::CrossHorizontal);
    assert_eq!(lanes[2], LaneSegment::LeftTee);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0], (0, 2, lane_color(0)));
}

#[test]
fn test_first_parent_simplifies_graph() {
    let (tmp, [merge, first, second, root]) = diamond_history();
    let options = GraphOptions {
        first_parent: true,
        ..Default::default()
    };
    let rows = GraphBuilder::new().build(tmp.path(), &options).unwrap();
    let oids = rows.iter().map(|r| r.oid).collect::<Vec<_>>();
    assert_eq!(oids, vec![merge, first, root]);
    assert!(!oids.contains(&second));
}

#[test]
fn test_tag_labels_appear_on_tagged_commit() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let oid = create_commit(&repo, "tagged commit", &[]);
    repo.set_ref("refs/tags/v1.0.0", oid);

    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &GraphOptions::default()).unwrap();

    let tagged_row = rows.iter().find(|r| r.oid == oid).unwrap();
    let tag_labels: Vec<_> = tagged_row.labels.iter().filter(|l| l.is_tag).collect();
    assert_eq!(tag_labels.len(), 1);
    assert_eq!(tag_labels[0].name, "v1.0.0");
}

#[test]
fn test_stash_label_visible_when_parent_unreachable_from_head() {
    use std::fs;
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let oid_a = create_commit(&repo, "A", &[]);

    let file = tmp.path().join("b.txt");
    fs::write(&file, "b").unwrap();
    repo.stage_path(std::path::Path::new("b.txt"));
    let oid_b = create_commit(&repo, "B", &[oid_a]);

    fs::write(&file, "uncommitted").unwrap();
    repo.stage_path(std::path::Path::new("b.txt"));
    repo.save_stash("orphan-stash", false);

    repo.reset_hard(oid_a);

    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &GraphOptions::default()).unwrap();

    let b_row = rows
        .iter()
        .find(|r| r.oid == oid_b)
        .expect("orphaned stash parent commit should still be walked");
    let stash_labels: Vec<_> = b_row.labels.iter().filter(|l| l.is_stash).collect();
    assert_eq!(stash_labels.len(), 1);
    assert_eq!(stash_labels[0].name, "stash@{0}");
}

#[test]
fn test_stash_label_attaches_to_parent_commit() {
    use std::fs;
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let initial_oid = create_commit(&repo, "init", &[]);

    let file = tmp.path().join("scratch.txt");
    fs::write(&file, "uncommitted change").unwrap();
    repo.stage_path(std::path::Path::new("scratch.txt"));

    repo.save_stash("first stash", false);

    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &GraphOptions::default()).unwrap();

    let parent_row = rows
        .iter()
        .find(|r| r.oid == initial_oid)
        .expect("initial commit row");
    let stash_labels: Vec<_> = parent_row.labels.iter().filter(|l| l.is_stash).collect();
    assert_eq!(stash_labels.len(), 1, "expected one stash label");
    assert_eq!(stash_labels[0].name, "stash@{0}");
}

#[test]
fn test_tags_sort_after_branches() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let oid = create_commit(&repo, "init", &[]);
    repo.set_ref("refs/tags/v0.1", oid);

    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &GraphOptions::default()).unwrap();

    let row = &rows[0];
    assert!(row.labels.len() >= 2);
    let branch_idx = row.labels.iter().position(|l| !l.is_tag).unwrap();
    let tag_idx = row.labels.iter().position(|l| l.is_tag).unwrap();
    assert!(
        branch_idx < tag_idx,
        "branch ({branch_idx}) should sort before tag ({tag_idx})"
    );
}

#[test]
fn test_filter_none_yields_no_labels() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let _oid1 = create_commit(&repo, "init", &[]);

    let options = GraphOptions {
        branch_filter: BranchFilter::None,
        ..Default::default()
    };
    let builder = GraphBuilder::new();
    let rows = builder.build(tmp.path(), &options).unwrap();

    for row in &rows {
        assert!(
            row.labels.is_empty(),
            "filter=None should produce no labels"
        );
    }
}

#[test]
fn merged_catalog_collapses_tracked_upstream_into_local_name() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    repo.create_branch("main", root_oid);

    let remote_oid = create_commit_no_ref(&repo, "remote-new", &[root_oid]);
    repo.set_ref("refs/remotes/origin/main", remote_oid);
    repo.add_remote("origin", "https://example.com/repo.git");
    repo.set_branch_upstream("main", "origin", "refs/heads/main");

    let names = GraphBuilder::branch_names(tmp.path(), &crate::config::BranchFilter::All).unwrap();
    assert!(names.iter().any(|n| n == "main"), "got: {names:?}");
    assert!(
        !names.iter().any(|n| n == "origin/main"),
        "tracked upstream must collapse into its local name; got: {names:?}"
    );
}

#[test]
fn selecting_merged_branch_walks_from_both_local_and_upstream_tips() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    let local_oid = create_commit_no_ref(&repo, "local-new", &[root_oid]);
    repo.set_ref("refs/heads/main", local_oid);
    let remote_oid = create_commit_no_ref(&repo, "remote-new", &[root_oid]);
    repo.set_ref("refs/remotes/origin/main", remote_oid);
    repo.add_remote("origin", "https://example.com/repo.git");
    repo.set_branch_upstream("main", "origin", "refs/heads/main");

    let options = GraphOptions {
        filters: GraphFilters {
            branches: Some(["main".to_string()].into_iter().collect()),
            authors: None,
            refs: GraphRefFilters::default(),
        },
        ..GraphOptions::default()
    };
    let rows = GraphBuilder::new().build(tmp.path(), &options).unwrap();

    let messages: Vec<&str> = rows.iter().map(|r| r.message.as_str()).collect();
    assert!(
        messages.contains(&"local-new"),
        "local tip must be a walk root (commit only on the local branch); got: {messages:?}"
    );
    assert!(
        messages.contains(&"remote-new"),
        "upstream tip must be a walk root (commit only on the remote); got: {messages:?}"
    );
}

#[test]
fn remote_filter_keeps_an_upstream_branch_distinct() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    repo.create_branch("main", root_oid);

    let remote_oid = create_commit_no_ref(&repo, "remote-new", &[root_oid]);
    repo.set_ref("refs/remotes/origin/main", remote_oid);
    repo.add_remote("origin", "https://example.com/repo.git");
    repo.set_branch_upstream("main", "origin", "refs/heads/main");

    let names =
        GraphBuilder::branch_names(tmp.path(), &crate::config::BranchFilter::Remote).unwrap();
    assert!(
        names.iter().any(|n| n == "origin/main"),
        "remote branch must stay distinct in Remote-only mode; got: {names:?}"
    );
    assert!(
        !names.iter().any(|n| n == "main"),
        "local branches are not collected in Remote-only mode; got: {names:?}"
    );
}

#[test]
fn untracked_remote_branch_stays_distinct_from_any_local() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    repo.create_branch("main", root_oid);

    let tracked_oid = create_commit_no_ref(&repo, "tracked-tip", &[root_oid]);
    repo.set_ref("refs/remotes/origin/main", tracked_oid);
    let other_oid = create_commit_no_ref(&repo, "other-remote-tip", &[root_oid]);
    repo.set_ref("refs/remotes/origin/other", other_oid);
    repo.add_remote("origin", "https://example.com/repo.git");
    repo.set_branch_upstream("main", "origin", "refs/heads/main");

    let names = GraphBuilder::branch_names(tmp.path(), &crate::config::BranchFilter::All).unwrap();
    assert!(
        names.iter().any(|n| n == "origin/other"),
        "untracked remote must stay distinct; got: {names:?}"
    );
    assert!(names.iter().any(|n| n == "main"), "got: {names:?}");
    assert!(
        !names.iter().any(|n| n == "origin/main"),
        "tracked upstream must collapse into main; got: {names:?}"
    );
}

#[test]
fn merged_selection_respects_disabled_remote_refs() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    let local_oid = create_commit_no_ref(&repo, "local-new", &[root_oid]);
    repo.set_ref("refs/heads/main", local_oid);
    let remote_oid = create_commit_no_ref(&repo, "remote-new", &[root_oid]);
    repo.set_ref("refs/remotes/origin/main", remote_oid);
    repo.add_remote("origin", "https://example.com/repo.git");
    repo.set_branch_upstream("main", "origin", "refs/heads/main");

    let refs = GraphRefFilters {
        remote: false,
        ..GraphRefFilters::default()
    };
    let options = GraphOptions {
        filters: GraphFilters {
            branches: Some(["main".to_string()].into_iter().collect()),
            authors: None,
            refs,
        },
        ..GraphOptions::default()
    };
    let rows = GraphBuilder::new().build(tmp.path(), &options).unwrap();
    let messages: Vec<&str> = rows.iter().map(|r| r.message.as_str()).collect();
    assert!(
        messages.contains(&"local-new"),
        "local tip must be walked; got: {messages:?}"
    );
    assert!(
        !messages.contains(&"remote-new"),
        "remote tip must be dropped when refs.remote is off; got: {messages:?}"
    );
}

#[test]
fn ambiguous_shared_upstream_keeps_remote_distinct() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    let root_oid = create_commit(&repo, "root", &[]);
    repo.create_branch("main", root_oid);
    repo.create_branch("dev", root_oid);

    let remote_oid = create_commit_no_ref(&repo, "remote-tip", &[root_oid]);
    repo.set_ref("refs/remotes/origin/main", remote_oid);
    repo.add_remote("origin", "https://example.com/repo.git");
    repo.set_branch_upstream("main", "origin", "refs/heads/main");
    repo.set_branch_upstream("dev", "origin", "refs/heads/main");

    let names = GraphBuilder::branch_names(tmp.path(), &crate::config::BranchFilter::All).unwrap();
    assert!(
        names.iter().any(|n| n == "origin/main"),
        "ambiguous shared upstream must stay distinct; got: {names:?}"
    );
    assert!(names.iter().any(|n| n == "main"), "got: {names:?}");
    assert!(names.iter().any(|n| n == "dev"), "got: {names:?}");
}

#[test]
fn additional_parent_in_existing_lane_emits_horizontal_connector() {
    let mut builder = GraphBuilder::new();
    let commit = Oid::from_str("1111111111111111111111111111111111111111").unwrap();
    let parent_a = Oid::from_str("2222222222222222222222222222222222222222").unwrap();
    let parent_b = Oid::from_str("3333333333333333333333333333333333333333").unwrap();
    let other = Oid::from_str("4444444444444444444444444444444444444444").unwrap();
    builder.active_lanes = vec![Some(commit), Some(other), Some(parent_b)];

    let (commit_col, lanes, spans) = builder.process_commit(commit, &[parent_a, parent_b]);
    assert_eq!(commit_col, 0);
    assert_eq!(spans, vec![(0, 2, lane_color(2))]);
    assert_eq!(lanes[0], LaneSegment::Commit);
    assert_eq!(lanes[1], LaneSegment::CrossHorizontal);
    assert_eq!(lanes[2], LaneSegment::LeftTee);
}

#[test]
fn nested_slash_tags_resolve_via_tag_glob() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());
    let root = create_commit(&repo, "root", &[]);
    repo.set_ref("refs/tags/releases/v1.0", root);

    let rows = GraphBuilder::new()
        .build(tmp.path(), &GraphOptions::default())
        .unwrap();
    assert!(
        rows[0]
            .labels
            .iter()
            .any(|l| l.is_tag && l.name == "releases/v1.0"),
        "expected nested tag label, got {:?}",
        rows[0].labels
    );
}

#[test]
fn revision_scoped_handles_placeholder_head_on_repo_and_linked_worktree() {
    let tmp = TempDir::new().unwrap();
    let main_dir = tmp.path().join("main");
    let wt_dir = tmp.path().join("wt");
    let repo = TestRepo::init(&main_dir);
    let root_oid = create_commit(&repo, "root", &[]);
    repo.create_branch("wt", root_oid);
    repo.add_worktree("wt", &wt_dir, Some("refs/heads/wt"));

    let wt_head = repo.common_dir().join("worktrees").join("wt").join("HEAD");
    std::fs::write(&wt_head, "ref: refs/heads/.invalid\n").unwrap();

    let main_rev_placeholder =
        GraphBuilder::revision_scoped(&main_dir, &crate::config::BranchFilter::All, &|_| true)
            .unwrap();
    let wt_rev_placeholder =
        GraphBuilder::revision_scoped(&wt_dir, &crate::config::BranchFilter::All, &|_| true)
            .unwrap();

    // Once Git finishes checkout and updates HEAD, the revision fingerprint changes.
    std::fs::write(&wt_head, "ref: refs/heads/wt\n").unwrap();
    let main_rev_ready =
        GraphBuilder::revision_scoped(&main_dir, &crate::config::BranchFilter::All, &|_| true)
            .unwrap();
    let wt_rev_ready =
        GraphBuilder::revision_scoped(&wt_dir, &crate::config::BranchFilter::All, &|_| true)
            .unwrap();
    assert_ne!(main_rev_placeholder, main_rev_ready);
    assert_ne!(wt_rev_placeholder, wt_rev_ready);
}

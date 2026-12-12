//! End-to-end reads against SHA-256 repositories. libgit2 could not open
//! these at all, so each test covers a path that previously failed.

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::config::SubmoduleConfig;
use crate::git::ObjectId;
use crate::git::commit_files::{batch_diff_stats, commit_file_diff, list_commit_files};
use crate::git::graph::{GraphBuilder, GraphOptions};
use crate::git::stash::{StashSource, list_stash_files, stash_file_content};
use crate::git::status::{FileStatus, collect_changes, query_status};

use super::TestRepo;

fn sha256_repo() -> (TempDir, TestRepo, ObjectId, ObjectId) {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init_sha256(tmp.path());
    assert_eq!(repo.object_hash(), gix::hash::Kind::Sha256);
    let first = repo.commit_file("file.txt", "one\n", "first");
    let second = repo.commit_file("file.txt", "one\ntwo\nthree\n", "second");
    (tmp, repo, first, second)
}

fn assert_sha256(oid: ObjectId) {
    assert!(matches!(oid, ObjectId::Sha256(_)), "{oid}");
    assert_eq!(oid.to_string().len(), 64);
}

#[test]
fn status_and_changes_read_sha256_repositories() {
    let (tmp, repo, _, second) = sha256_repo();
    assert_sha256(second);
    fs::write(tmp.path().join("file.txt"), "edited\n").unwrap();
    fs::write(tmp.path().join("new.txt"), "untracked\n").unwrap();
    fs::write(tmp.path().join("staged.txt"), "staged\n").unwrap();
    repo.stage_path(Path::new("staged.txt"));

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.head_oid, Some(second.to_string()));
    assert!(status.is_dirty);
    let find = |name: &str| {
        status
            .files
            .iter()
            .find(|file| file.path == Path::new(name))
            .unwrap_or_else(|| panic!("{name} missing from {:?}", status.files))
    };
    assert_eq!(find("file.txt").status, FileStatus::Modified);
    assert_eq!(find("new.txt").status, FileStatus::Untracked);
    assert_eq!(find("staged.txt").status, FileStatus::Added);

    let records = collect_changes(repo.gix(), &SubmoduleConfig::default(), 100).unwrap();
    for (path, group) in [
        ("file.txt", "working"),
        ("new.txt", "untracked"),
        ("staged.txt", "index"),
    ] {
        assert!(
            records.iter().any(|record| record.matches(path, group)),
            "{path} {group}"
        );
    }
}

#[test]
fn graph_commit_files_and_stats_read_sha256_history() {
    let (tmp, _repo, first, second) = sha256_repo();

    let rows = GraphBuilder::new()
        .build(tmp.path(), &GraphOptions::default())
        .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.oid).collect::<Vec<_>>(),
        vec![second, first]
    );
    assert!(rows[0].labels.iter().any(|label| label.is_head));

    let (message, files) = list_commit_files(tmp.path(), &second.to_string()).unwrap();
    assert_eq!(message, "second");
    assert_eq!(files, vec![("M".to_string(), "file.txt".to_string())]);

    let stats = batch_diff_stats(tmp.path(), &[second, first]).unwrap();
    assert_eq!(stats.len(), 2);
    assert_eq!(stats[0].0, second);
    assert_eq!((stats[0].1.additions, stats[0].1.deletions), (2, 0));
    assert_eq!((stats[1].1.additions, stats[1].1.deletions), (1, 0));

    let diff = commit_file_diff(tmp.path(), &second.to_string(), "file.txt").unwrap();
    assert!(diff.contains("+two\n"), "{diff}");
    assert!(diff.contains("+three\n"), "{diff}");
}

#[test]
fn stash_listing_and_content_read_sha256_stashes() {
    let (tmp, repo, _, second) = sha256_repo();
    fs::write(tmp.path().join("file.txt"), "stashed change\n").unwrap();
    let stash = repo.save_stash("work in progress", false);
    assert_sha256(stash);

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.stash_count(), 1);
    assert_eq!(status.stashes[0].oid, stash.to_string());

    let listing = list_stash_files(tmp.path(), &stash.to_string()).unwrap();
    assert_eq!(listing.parent_oid, second.to_string());
    assert_eq!(listing.files.len(), 1);
    let content = stash_file_content(
        tmp.path(),
        &stash.to_string(),
        StashSource::Tracked,
        "file.txt",
    )
    .unwrap();
    assert_eq!(content.old.text.as_deref(), Some("one\ntwo\nthree\n"));
    assert_eq!(content.new.text.as_deref(), Some("stashed change\n"));
}

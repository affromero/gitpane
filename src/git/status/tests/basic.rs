use super::super::*;
use super::test_support::*;
use crate::git::test_fixture::TestRepo;
use std::{fs, path::Path};
use tempfile::TempDir;

#[test]
fn test_clean_repo_reports_no_changes() {
    let (tmp, _repo) = init_temp_repo();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(!status.is_dirty);
    assert!(status.files.is_empty());
}

#[test]
fn test_modified_file_detected() {
    let (tmp, repo) = init_temp_repo();

    repo.commit_file("test.txt", "hello", "Add file");
    fs::write(tmp.path().join("test.txt"), "world").unwrap();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.is_dirty);
    assert!(
        status
            .files
            .iter()
            .any(|f| f.status == FileStatus::Modified)
    );
}

#[test]
fn test_untracked_file_detected() {
    let (tmp, _repo) = init_temp_repo();
    fs::write(tmp.path().join("new.txt"), "new").unwrap();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.is_dirty);
    assert!(
        status
            .files
            .iter()
            .any(|f| f.status == FileStatus::Untracked)
    );
}

#[test]
fn test_status_queries_keep_untracked_dirs_compact() {
    let (tmp, _repo) = init_temp_repo();
    fs::create_dir_all(tmp.path().join("nested")).unwrap();
    fs::write(tmp.path().join("nested/file.txt"), "new").unwrap();
    fs::write(tmp.path().join("nested/another.txt"), "new").unwrap();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.is_dirty);
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].path, Path::new("nested"));
    assert_eq!(status.files[0].status, FileStatus::Untracked);

    let fetched = query_status_with_fetch(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(fetched.files, status.files);
}

#[test]
fn test_default_branch_name_resolves_origin_main() {
    let (_tmp, repo) = init_temp_repo();
    let oid = repo.head_oid().unwrap();
    repo.set_ref("refs/remotes/origin/main", oid);
    assert_eq!(
        default_branch_name_at_path(repo.workdir()).as_deref(),
        Some("origin/main")
    );
}

#[test]
fn test_default_branch_name_follows_symbolic_head() {
    let (_tmp, repo) = init_temp_repo();
    let oid = repo.head_oid().unwrap();
    repo.set_ref("refs/remotes/origin/master", oid);
    repo.set_symbolic_ref("refs/remotes/origin/HEAD", "refs/remotes/origin/master");
    assert_eq!(
        default_branch_name_at_path(repo.workdir()).as_deref(),
        Some("origin/master")
    );
}

#[test]
fn test_default_branch_name_none_without_remote() {
    let (_tmp, repo) = init_temp_repo();
    assert_eq!(default_branch_name_at_path(repo.workdir()), None);
}

#[test]
fn test_worktree_info_empty_for_plain_repo() {
    let (tmp, _repo) = init_temp_repo();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.worktree_info.is_empty());
}

#[test]
fn test_worktree_info_reflects_linked_worktrees() {
    let (tmp, repo) = init_temp_repo();
    let head = repo.head_oid().unwrap();
    repo.create_branch("wt-branch", head);

    let wt_tmp = TempDir::new().unwrap();
    let wt_dir = wt_tmp.path().join("wt1");
    repo.add_worktree("wt1", &wt_dir, Some("refs/heads/wt-branch"));

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.worktree_info.len(), 1);
    assert_eq!(status.worktree_info[0].branch, "wt-branch");
    assert_eq!(status.worktree_info[0].name, "wt1");
    assert!(!status.worktree_info[0].is_dirty);
    assert_eq!(status.worktree_info[0].file_count, 0);
    assert!(!status.worktree_info[0].has_dirty_submodules);
    assert!(!status.worktree_info[0].has_unpushed_submodules);
}

#[test]
fn linked_worktree_reports_base_and_default_lag_separately_from_upstream() {
    let (tmp, repo) = init_temp_repo();
    let head = repo.head_oid().unwrap();
    repo.add_remote("origin", "unused");
    for name in ["main", "topic"] {
        repo.set_ref(&format!("refs/remotes/origin/{name}"), head);
    }
    let wt_tmp = TempDir::new().unwrap();
    for (name, upstream) in [
        ("topic", Some("refs/heads/topic")),
        ("untracked", None),
        ("tracks-main", Some("refs/heads/main")),
        ("detached", None),
    ] {
        repo.create_branch(name, head);
        if let Some(merge_ref) = upstream {
            repo.set_branch_upstream(name, "origin", merge_ref);
        }
        let path = wt_tmp.path().join(name);
        let wt = repo.add_worktree(name, &path, Some(&format!("refs/heads/{name}")));
        if name == "detached" {
            wt.set_head_detached(head);
        }
    }
    let cfg = SubmoduleConfig::default();
    assert!(
        query_status(tmp.path(), &cfg)
            .unwrap()
            .worktree_info
            .iter()
            .all(|worktree| worktree.default_branch_lag.is_none())
    );

    let head_tree = repo.head_tree_id().unwrap();
    let advanced = repo.commit_tree(None, "merged work", head_tree, &[head]);
    repo.set_ref("refs/remotes/origin/development/project", advanced);
    for (name, base) in [
        ("topic", "refs/remotes/origin/development/project"),
        ("untracked", "refs/remotes/origin/main"),
        ("tracks-main", "refs/remotes/origin/missing"),
        ("detached", "refs/remotes/origin/development/project"),
    ] {
        repo.set_config("branch", Some(name), "gitpaneBase", base);
    }

    let status = query_status(tmp.path(), &cfg).unwrap();
    let topic = status
        .worktree_info
        .iter()
        .find(|wt| wt.name == "topic")
        .unwrap();
    assert_eq!(
        topic.base_branch_lag.as_deref().map(|lag| lag.behind),
        Some(1)
    );
    assert!(topic.default_branch_lag.is_none());
    assert_eq!(topic.behind, 0);

    repo.set_ref("refs/remotes/origin/main", advanced);
    let status = query_status(tmp.path(), &cfg).unwrap();
    assert!(status.default_branch_lag.is_none());
    for worktree in status.worktree_info {
        let (behind, lag) = match worktree.name.as_str() {
            "topic" | "untracked" => (0, Some(("origin/main", 1))),
            "tracks-main" => (1, None),
            "detached" => (0, None),
            name => panic!("Unexpected worktree {name}"),
        };
        let pinned = query_status(&worktree.path, &cfg).unwrap();
        assert_eq!(worktree.behind, behind);
        assert_eq!(pinned.behind, behind);
        for actual in [&worktree.default_branch_lag, &pinned.default_branch_lag] {
            assert_eq!(
                actual.as_ref().map(|lag| (lag.branch.as_str(), lag.behind)),
                lag
            );
        }
        for actual in [&worktree.base_branch_lag, &pinned.base_branch_lag] {
            assert_eq!(
                actual.as_ref().map(|lag| (lag.branch.as_str(), lag.behind)),
                (worktree.name == "topic").then_some(("origin/development/project", 1))
            );
        }
    }
}

#[test]
fn test_worktree_info_reflects_dirty_linked_worktree() {
    let (tmp, repo) = init_temp_repo();
    let head = repo.head_oid().unwrap();
    repo.create_branch("wt-dirty", head);

    let wt_tmp = TempDir::new().unwrap();
    let wt_dir = wt_tmp.path().join("wt-dirty");
    repo.add_worktree("wt-dirty", &wt_dir, Some("refs/heads/wt-dirty"));
    fs::write(wt_dir.join("new.txt"), "new").unwrap();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let wt = status
        .worktree_info
        .iter()
        .find(|wt| wt.name == "wt-dirty")
        .unwrap();

    assert!(wt.is_dirty);
    assert_eq!(wt.file_count, 1);
    assert!(!wt.has_dirty_submodules);
    assert!(!wt.has_unpushed_submodules);
}

#[test]
fn test_worktree_info_reflects_submodule_signals() {
    let (tmp, sub_source, _sub_repo) = init_repo_with_submodule();
    let repo = TestRepo::open(tmp.path());
    let head = repo.head_oid().unwrap();
    repo.create_branch("wt-submodule", head);

    let wt_tmp = TempDir::new().unwrap();
    let wt_dir = wt_tmp.path().join("wt-submodule");
    repo.add_worktree("wt-submodule", &wt_dir, Some("refs/heads/wt-submodule"));

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let wt = status
        .worktree_info
        .iter()
        .find(|wt| wt.name == "wt-submodule")
        .unwrap();

    assert!(wt.is_dirty);
    assert!(wt.file_count > 0);
    assert!(wt.has_dirty_submodules);
    assert!(
        wt.checkout_submodules
            .iter()
            .any(|sub| sub.path == Path::new("my-sub")
                && sub.state == Some(SubmoduleState::Uninitialized))
    );

    fs::remove_dir_all(wt_dir.join("my-sub")).unwrap();
    TestRepo::clone_local(sub_source.path(), &wt_dir.join("my-sub"));
    let clean = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let wt = clean
        .worktree_info
        .iter()
        .find(|wt| wt.name == "wt-submodule")
        .unwrap();
    assert!(
        wt.checkout_submodules
            .iter()
            .any(|sub| sub.path == Path::new("my-sub") && sub.state.is_none())
    );
    assert!(
        clean
            .checkout_submodules
            .iter()
            .any(|sub| sub.path == Path::new("my-sub") && sub.state.is_none())
    );
    fs::write(wt_dir.join("my-sub/lib.rs"), "worktree-only edit").unwrap();
    let refreshed = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let wt = refreshed
        .worktree_info
        .iter()
        .find(|wt| wt.name == "wt-submodule")
        .unwrap();
    assert!(
        wt.checkout_submodules
            .iter()
            .any(|sub| sub.path == Path::new("my-sub") && sub.state == Some(SubmoduleState::Dirty))
    );
    assert!(
        refreshed.submodules.is_empty(),
        "the main checkout stays clean"
    );
}

#[test]
fn test_clean_repo_no_dirty_submodules() {
    let (tmp, _repo) = init_temp_repo();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(!status.has_dirty_submodules);
    assert!(status.submodules.is_empty());
}

#[test]
fn test_status_maps_correctly() {
    assert_eq!(FileStatus::Modified.label(), "M");
    assert_eq!(FileStatus::Added.label(), "A");
    assert_eq!(FileStatus::Deleted.label(), "D");
    assert_eq!(FileStatus::Renamed.label(), "R");
    assert_eq!(FileStatus::Untracked.label(), "?");
    assert_eq!(FileStatus::Conflicted.label(), "C");
}

#[test]
fn test_file_entry_submodule_fields() {
    let (tmp, _source, _repo) = init_repo_with_submodule();
    let inner = TestRepo::open(&tmp.path().join("my-sub"));
    let head = inner.head_oid().unwrap();
    inner.create_branch("feature", head);
    inner.set_head_symbolic("refs/heads/feature");
    fs::write(tmp.path().join("my-sub/lib.rs"), "changed").unwrap();
    fs::write(tmp.path().join("plain.txt"), "ordinary file").unwrap();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let entry = status
        .files
        .iter()
        .find(|f| f.path == Path::new("my-sub"))
        .unwrap();
    assert!(entry.is_submodule);
    assert_eq!(entry.submodule_state, Some(SubmoduleState::Dirty));
    assert!(entry.submodule_warn.is_clean());
    assert_eq!(
        entry.submodule_head,
        Some(SubmoduleHead::Branch("feature".to_string()))
    );

    let plain = status
        .files
        .iter()
        .find(|f| f.path == Path::new("plain.txt"))
        .unwrap();
    assert!(!plain.is_submodule);
    assert_eq!(plain.submodule_state, None);
    assert_eq!(plain.submodule_head, None);
    assert!(plain.submodule_warn.is_clean());
}

#[test]
fn test_staged_and_unstaged_flags_distinguished() {
    let (tmp, repo) = init_temp_repo();

    repo.commit_file("test.txt", "one", "Add file");

    let file_path = tmp.path().join("test.txt");
    fs::write(&file_path, "two").unwrap();
    repo.stage_path(Path::new("test.txt"));
    fs::write(&file_path, "three").unwrap();

    fs::write(tmp.path().join("new.txt"), "new").unwrap();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();

    let tracked = status
        .files
        .iter()
        .find(|f| f.path == Path::new("test.txt"))
        .expect("tracked file present");
    assert!(tracked.staged && tracked.unstaged);

    let untracked = status
        .files
        .iter()
        .find(|f| f.path == Path::new("new.txt"))
        .expect("untracked file present");
    assert_eq!(untracked.status, FileStatus::Untracked);
    assert!(untracked.unstaged && !untracked.staged);
}

#[test]
fn test_ignore_dirty_subs_on_clean_repo() {
    let (tmp, _repo) = init_temp_repo();
    let status = query_status(
        tmp.path(),
        &SubmoduleConfig {
            ignore_dirty: true,
            warn_unpushed: false,
        },
    )
    .unwrap();
    assert!(!status.is_dirty);
    assert!(status.files.is_empty());
    assert!(status.submodules.is_empty());
    assert!(!status.has_dirty_submodules);
}

#[test]
fn test_ignore_dirty_subs_still_detects_regular_changes() {
    let (tmp, _repo) = init_temp_repo();
    fs::write(tmp.path().join("new.txt"), "new").unwrap();

    let status = query_status(
        tmp.path(),
        &SubmoduleConfig {
            ignore_dirty: true,
            warn_unpushed: false,
        },
    )
    .unwrap();
    assert!(status.is_dirty);
    assert!(
        status
            .files
            .iter()
            .any(|f| f.status == FileStatus::Untracked)
    );
    assert!(status.submodules.is_empty());
    assert!(!status.has_dirty_submodules);
}

#[test]
fn test_uninitialized_submodule_with_staged_pointer_has_no_head_or_push_warning() {
    let (tmp, _source, _repo) = init_repo_with_submodule();
    add_unpushed_commit_in_sub(tmp.path(), "my-sub");
    stage_submodule_pointer(tmp.path(), "my-sub");
    fs::remove_dir_all(tmp.path().join("my-sub")).unwrap();
    // A deinitialized submodule leaves an empty directory.
    fs::create_dir(tmp.path().join("my-sub")).unwrap();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let sub = status
        .submodules
        .iter()
        .find(|s| s.path == Path::new("my-sub"))
        .unwrap();
    assert_eq!(sub.state, Some(SubmoduleState::Uninitialized));
    assert!(sub.warn.is_clean());
    assert_eq!(sub.head, None);
}

#[test]
fn test_submodule_state_priority_dirty_over_modified() {
    let (tmp, _source, _repo) = init_repo_with_submodule();
    add_unpushed_commit_in_sub(tmp.path(), "my-sub");
    fs::write(tmp.path().join("my-sub/lib.rs"), "dirty content").unwrap();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let sub = status
        .submodules
        .iter()
        .find(|s| s.path == Path::new("my-sub"))
        .unwrap();
    assert!(sub.head_oid.is_some());
    assert!(sub.workdir_oid.is_some());
    assert_ne!(sub.head_oid, sub.workdir_oid);
    assert_eq!(sub.state, Some(SubmoduleState::Dirty));
}

#[test]
fn test_default_branch_name_uses_non_origin_remote() {
    let (_tmp, repo) = init_temp_repo();
    repo.add_remote("gerrit", "https://example.com/repo.git");
    let oid = repo.head_oid().unwrap();
    repo.set_ref("refs/remotes/gerrit/main", oid);
    assert_eq!(
        default_branch_name_at_path(repo.workdir()).as_deref(),
        Some("gerrit/main")
    );
}

#[test]
fn test_submodule_needs_merge_uses_non_origin_remote_default() {
    let (tmp, _source, _repo) = init_repo_with_submodule();
    let sub_repo = TestRepo::open(&tmp.path().join("my-sub"));
    sub_repo.rename_remote("origin", "gerrit");
    let base_oid = sub_repo.head_oid().unwrap();
    sub_repo.set_ref("refs/remotes/gerrit/main", base_oid);
    let feature_oid = add_unpushed_commit_in_sub(tmp.path(), "my-sub");
    sub_repo.set_ref("refs/remotes/gerrit/feature", feature_oid);
    stage_submodule_pointer(tmp.path(), "my-sub");
    let parent = TestRepo::open(tmp.path());
    commit_index(&parent, "Pin feature submodule commit");

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let sub = status
        .submodules
        .iter()
        .find(|s| s.path == Path::new("my-sub"))
        .unwrap();
    assert!(!sub.warn.pointer_unreachable);
    assert!(sub.warn.needs_merge_to_default);
}

#[test]
fn test_clean_linked_worktree_with_warning_only_submodule_reports_zero_file_count() {
    let (tmp, _source, _sub) = init_repo_with_submodule();
    let parent = TestRepo::open(tmp.path());
    let wt_tmp = TempDir::new().unwrap();
    let wt_dir = wt_tmp.path().join("linked-wt-warn");
    parent.add_worktree("linked-wt-warn", &wt_dir, None);
    let recorded = parent.index_entry_oid("my-sub", 0).unwrap();
    let wt_sub_dir = wt_dir.join("my-sub");
    fs::remove_dir_all(&wt_sub_dir).unwrap();
    let cloned = TestRepo::clone_local(&tmp.path().join("my-sub"), &wt_sub_dir);
    cloned.set_head_detached(recorded);
    cloned.checkout_head_force();
    let remotes_dir = cloned.common_dir().join("refs/remotes");
    if remotes_dir.exists() {
        fs::remove_dir_all(&remotes_dir).unwrap();
    }

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let wt = status
        .worktree_info
        .iter()
        .find(|w| w.name == "linked-wt-warn")
        .unwrap();
    assert!(wt.has_unpushed_submodules);
    assert!(!wt.is_dirty);
    assert_eq!(wt.file_count, 0);
}

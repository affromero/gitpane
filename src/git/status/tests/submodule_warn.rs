use super::super::*;
use super::test_support::*;
use crate::git::test_fixture::{TestRepo, set_config_file};
use gix::index::entry::Mode;
use gix::objs::tree::EntryKind;
use std::{fs, path::Path};

#[test]
fn test_ignore_dirty_subs_hides_submodule_state() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    fs::write(tmp.path().join("my-sub/lib.rs"), "fn changed() {}").unwrap();

    let status = query_status(
        tmp.path(),
        &SubmoduleConfig {
            ignore_dirty: true,
            warn_unpushed: false,
        },
    )
    .unwrap();
    assert!(status.has_submodules);
    assert!(!status.has_dirty_submodules);
    assert!(status.submodules.is_empty());
    assert!(!status.files.iter().any(|f| f.is_submodule));
}

#[test]
fn test_submodule_modified_pointer() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    add_unpushed_commit_in_sub(tmp.path(), "my-sub");

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_submodules);
    assert!(status.has_dirty_submodules);
    assert!(!status.submodules.is_empty());

    let sub_info = &status.submodules[0];
    assert_eq!(sub_info.path, Path::new("my-sub"));
    assert!(
        sub_info.state == Some(SubmoduleState::Modified)
            || sub_info.state == Some(SubmoduleState::Dirty),
        "expected Modified or Dirty, got {:?}",
        sub_info.state
    );

    assert!(sub_info.head_oid.is_some());
    assert!(sub_info.workdir_oid.is_some());
    assert_ne!(sub_info.head_oid, sub_info.workdir_oid);
}

#[test]
fn test_clean_submodule_not_reported() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_submodules);
    assert!(!status.has_dirty_submodules);
    assert!(status.submodules.is_empty());
    assert!(!status.files.iter().any(|f| f.is_submodule));
}

#[test]
fn test_dirty_submodule_makes_repo_dirty() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(!status.is_dirty);

    fs::write(tmp.path().join("my-sub/lib.rs"), "dirty").unwrap();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.is_dirty);
}

#[test]
fn test_submodule_warn_default_is_clean() {
    let warn = SubmoduleWarn::default();
    assert!(warn.is_clean());
    assert_eq!(warn.unpushed_commits, 0);
    assert!(!warn.pointer_unreachable);
}

#[test]
fn test_submodule_warn_is_clean_predicate() {
    assert!(SubmoduleWarn::default().is_clean());
    assert!(
        !SubmoduleWarn {
            unpushed_commits: 1,
            pointer_unreachable: false,
            needs_merge_to_default: false,
        }
        .is_clean()
    );
    assert!(
        !SubmoduleWarn {
            unpushed_commits: 0,
            pointer_unreachable: true,
            needs_merge_to_default: false,
        }
        .is_clean()
    );
    assert!(
        !SubmoduleWarn {
            unpushed_commits: 0,
            pointer_unreachable: false,
            needs_merge_to_default: true,
        }
        .is_clean()
    );
}

#[test]
fn test_clean_submodule_warn_fields_clean() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(!status.has_unpushed_submodules);
}

#[test]
fn test_dirty_submodule_warn_fields_stay_clean() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    fs::write(tmp.path().join("my-sub/lib.rs"), "dirty").unwrap();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_dirty_submodules);
    assert!(!status.has_unpushed_submodules);
    let sub_info = &status.submodules[0];
    assert!(sub_info.warn.is_clean());

    let file_entry = status
        .files
        .iter()
        .find(|f| f.path == Path::new("my-sub"))
        .unwrap();
    assert!(file_entry.submodule_warn.is_clean());
}

#[test]
fn test_warn_unpushed_false_zeros_warn_fields_even_when_dirty() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    fs::write(tmp.path().join("my-sub/lib.rs"), "dirty").unwrap();

    let cfg = SubmoduleConfig {
        ignore_dirty: false,
        warn_unpushed: false,
    };
    let status = query_status(tmp.path(), &cfg).unwrap();
    assert!(status.has_dirty_submodules);
    assert!(!status.has_unpushed_submodules);
    assert!(status.submodules[0].warn.is_clean());
}

#[test]
fn test_ignore_dirty_with_warn_unpushed_iterates_subs() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    add_unpushed_commit_in_sub(tmp.path(), "my-sub");
    stage_submodule_pointer(tmp.path(), "my-sub");
    fs::write(tmp.path().join("my-sub/lib.rs"), "dirty").unwrap();

    let cfg = SubmoduleConfig {
        ignore_dirty: true,
        warn_unpushed: true,
    };
    let status = query_status(tmp.path(), &cfg).unwrap();
    assert!(!status.has_dirty_submodules);
    assert!(status.has_unpushed_submodules);
    assert_eq!(status.file_count_lower_bound, 0);
    let sub = status
        .submodules
        .iter()
        .find(|s| s.path == Path::new("my-sub"))
        .unwrap();
    assert_eq!(sub.state, None);
    assert!(sub.warn.pointer_unreachable);
    let file = status
        .files
        .iter()
        .find(|f| f.path == Path::new("my-sub"))
        .unwrap();
    assert_eq!(file.submodule_state, None);
    assert!(file.submodule_warn.pointer_unreachable);
}

#[test]
fn test_both_flags_off_skips_submodule_loop_entirely() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    fs::write(tmp.path().join("my-sub/lib.rs"), "dirty").unwrap();

    let cfg = SubmoduleConfig {
        ignore_dirty: true,
        warn_unpushed: false,
    };
    let status = query_status(tmp.path(), &cfg).unwrap();
    assert!(status.has_submodules);
    assert!(!status.has_dirty_submodules);
    assert!(!status.has_unpushed_submodules);
    assert!(status.submodules.is_empty());
}

#[test]
fn missing_submodule_worktree_has_no_push_warning() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    fs::remove_dir_all(tmp.path().join("my-sub")).unwrap();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_submodules);
    assert!(!status.has_unpushed_submodules);
    let cfg = SubmoduleConfig {
        ignore_dirty: true,
        warn_unpushed: true,
    };
    let status = query_status(tmp.path(), &cfg).unwrap();
    assert!(
        status
            .checkout_submodules
            .iter()
            .any(|sub| sub.path == Path::new("my-sub")
                && sub.state == Some(SubmoduleState::Uninitialized))
    );
}

#[test]
fn test_parent_pinning_unpushed_oid_marks_pointer_unreachable() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    let unpushed = add_unpushed_commit_in_sub(tmp.path(), "my-sub");
    stage_submodule_pointer(tmp.path(), "my-sub");

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_unpushed_submodules);

    let sub_info = status
        .submodules
        .iter()
        .find(|s| s.path == Path::new("my-sub"))
        .expect("submodule entry should exist with warn signal");
    assert!(
        sub_info.warn.pointer_unreachable,
        "expected pointer_unreachable=true for staged oid {}, got {:?}",
        unpushed, sub_info.warn
    );

    let file_entry = status
        .files
        .iter()
        .find(|f| f.path == Path::new("my-sub"))
        .expect("file entry for my-sub");
    assert!(file_entry.is_submodule);
    assert!(file_entry.submodule_warn.pointer_unreachable);
}

#[test]
fn test_warn_unpushed_false_zeros_unreachable_pointer() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    add_unpushed_commit_in_sub(tmp.path(), "my-sub");
    stage_submodule_pointer(tmp.path(), "my-sub");

    let cfg = SubmoduleConfig {
        ignore_dirty: false,
        warn_unpushed: false,
    };
    let status = query_status(tmp.path(), &cfg).unwrap();
    assert!(!status.has_unpushed_submodules);
    for sub in &status.submodules {
        assert!(
            sub.warn.is_clean(),
            "warn fields must be zero when warn_unpushed=false, got {:?}",
            sub.warn
        );
    }
}

#[test]
fn test_unpushed_commits_count_when_branch_ahead_of_upstream() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    let sub_dir = tmp.path().join("my-sub");
    let inner = TestRepo::open(&sub_dir);
    let branch = inner
        .head_branch()
        .expect("submodule should have a local branch");
    let remote_oid = inner
        .ref_oid(&format!("refs/remotes/origin/{branch}"))
        .expect("submodule should have an origin/<branch> ref");
    inner.create_branch(&branch, remote_oid);
    inner.set_branch_upstream(&branch, "origin", &format!("refs/heads/{branch}"));
    inner.set_head_symbolic(&format!("refs/heads/{branch}"));
    inner.checkout_head_force();

    add_unpushed_commit_in_sub(tmp.path(), "my-sub");

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_unpushed_submodules);

    let sub_info = status
        .submodules
        .iter()
        .find(|s| s.path == Path::new("my-sub"))
        .expect("submodule entry expected");
    assert_eq!(
        sub_info.warn.unpushed_commits, 1,
        "expected 1 unpushed commit, got {:?}",
        sub_info.warn
    );
    assert!(
        !sub_info.warn.pointer_unreachable,
        "parent's pointer is unchanged and on origin; should be reachable"
    );
}

#[test]
fn test_detached_head_at_remote_oid_no_warn() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    let inner = TestRepo::open(&tmp.path().join("my-sub"));
    let oid = inner.head_oid().unwrap();
    inner.set_head_detached(oid);
    fs::write(tmp.path().join("my-sub/lib.rs"), "dirty").unwrap();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(!status.has_unpushed_submodules);
    let sub = status
        .submodules
        .iter()
        .find(|s| s.path == Path::new("my-sub"))
        .unwrap();
    assert_eq!(sub.head, Some(SubmoduleHead::Detached));
    assert!(sub.warn.is_clean());
    let file = status
        .files
        .iter()
        .find(|f| f.path == Path::new("my-sub"))
        .unwrap();
    assert_eq!(file.submodule_head, Some(SubmoduleHead::Detached));
}

#[test]
fn test_pinned_submodule_merge_warning_uses_declared_branch() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    let sub_dir = tmp.path().join("my-sub");
    let inner = TestRepo::open(&sub_dir);

    let a = inner.head_oid().unwrap();
    inner.set_ref("refs/remotes/origin/main", a);
    inner.set_symbolic_ref("refs/remotes/origin/HEAD", "refs/remotes/origin/main");

    let b = add_commit_on_head(&inner, "feature.rs", "fn f() {}");
    inner.set_head_detached(b);
    inner.set_ref("refs/remotes/origin/feature", b);

    stage_submodule_pointer(tmp.path(), "my-sub");

    let modules_path = tmp.path().join(".gitmodules");
    let parent = TestRepo::open(tmp.path());
    parent.set_ref("refs/heads/feature", parent.head_oid().unwrap());
    parent.set_head_symbolic("refs/heads/feature");
    for (branch, needs_merge) in [
        (None, true),
        (Some("feature"), false),
        (Some("."), false),
        (Some("main"), true),
        (Some("missing"), false),
    ] {
        if let Some(branch) = branch {
            set_config_file(&modules_path, "submodule", Some("my-sub"), "branch", branch);
        }
        let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
        assert_eq!(
            status.checkout_submodules[0].warn.needs_merge_to_default, needs_merge,
            "branch {branch:?}"
        );
        assert!(!status.checkout_submodules[0].warn.pointer_unreachable);
        assert_eq!(
            status.has_unpushed_submodules, needs_merge,
            "branch {branch:?}"
        );
    }

    inner.delete_ref("refs/remotes/origin/feature");
    set_config_file(
        &modules_path,
        "submodule",
        Some("my-sub"),
        "branch",
        "feature",
    );
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let sub = &status.checkout_submodules[0];
    assert!(sub.warn.pointer_unreachable);
    assert!(!sub.warn.needs_merge_to_default);
}

/// A pinned commit that IS on the default branch must not warn.
#[test]
fn test_no_merge_warning_when_pinned_on_default_branch() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    let sub_dir = tmp.path().join("my-sub");
    let inner = TestRepo::open(&sub_dir);
    let a = inner.head_oid().unwrap();
    inner.set_ref("refs/remotes/origin/main", a);

    fs::write(sub_dir.join("lib.rs"), "dirty").unwrap();
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let sub = status
        .submodules
        .iter()
        .find(|s| s.path == Path::new("my-sub"))
        .unwrap();
    assert!(!sub.warn.needs_merge_to_default);
    assert!(sub.warn.is_clean());
    assert!(!status.has_unpushed_submodules);
}

#[test]
fn recorded_gitlinks_detected_across_ignore_all_and_replaced_directory() {
    let (_tmp, repo) = init_temp_repo();
    let pointer = repo.head_oid().unwrap();
    let dir_oid = repo.write_tree(&[("sub", EntryKind::Commit, pointer)]);
    let tree_oid = repo.write_tree(&[
        ("top", EntryKind::Commit, pointer),
        ("dir", EntryKind::Tree, dir_oid),
    ]);
    repo.commit_tree(Some("HEAD"), "gitlinks", tree_oid, &[pointer]);

    repo.set_config("diff", None, "ignoreSubmodules", "all");
    let blob = repo.write_blob(b"file replacing dir");
    repo.clear_index();
    repo.stage_entry("dir", Mode::FILE, blob, 0);

    let gix_repo = crate::git::open_gix(_tmp.path()).unwrap();
    let regs = submodule_registrations(&gix_repo).unwrap();
    let paths: Vec<PathBuf> = regs.into_iter().map(|r| r.path).collect();
    assert!(paths.contains(&PathBuf::from("top")), "got: {paths:?}");
    assert!(paths.contains(&PathBuf::from("dir/sub")), "got: {paths:?}");
}

#[test]
fn clean_submodule_reports_branch_and_ahead_behind_even_without_warn_unpushed() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    let sub_dir = tmp.path().join("my-sub");
    let inner = TestRepo::open(&sub_dir);
    let base = inner.head_oid().unwrap();

    // Advance origin/main by 2 commits ahead of the submodule's local main.
    let tree = inner.head_tree_id().unwrap();
    let remote_one = inner.commit_tree(None, "remote 1", tree, &[base]);
    let remote_two = inner.commit_tree(None, "remote 2", tree, &[remote_one]);
    inner.set_ref("refs/remotes/origin/main", remote_two);
    inner.set_ref("refs/heads/main", base);
    inner.set_head_symbolic("refs/heads/main");
    inner.set_config("branch", Some("main"), "remote", "origin");
    inner.set_config("branch", Some("main"), "merge", "refs/heads/main");

    // Clean submodule with warn_unpushed disabled still reports branch and behind.
    let status = query_status(
        tmp.path(),
        &SubmoduleConfig {
            ignore_dirty: false,
            warn_unpushed: false,
        },
    )
    .unwrap();
    assert!(status.submodules.is_empty());
    assert_eq!(status.checkout_submodules.len(), 1);
    let sub = &status.checkout_submodules[0];
    assert_eq!(sub.head, Some(SubmoduleHead::Branch("main".into())));
    assert_eq!(sub.ahead, 0);
    assert_eq!(sub.behind, 2);
    assert!(sub.warn.is_clean());

    // Add 1 local commit on main so it is both ahead (1) and behind (2).
    let _local = add_commit_on_head(&inner, "local.rs", "fn local() {}");
    let status_no_warn = query_status(
        tmp.path(),
        &SubmoduleConfig {
            ignore_dirty: false,
            warn_unpushed: false,
        },
    )
    .unwrap();
    let sub = &status_no_warn.checkout_submodules[0];
    assert_eq!(sub.head, Some(SubmoduleHead::Branch("main".into())));
    assert_eq!(sub.ahead, 1);
    assert_eq!(sub.behind, 2);
    assert!(sub.warn.is_clean());
    assert!(!status_no_warn.has_unpushed_submodules);

    // With warnings enabled, unpushed_commits reuses the same ahead count.
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    let sub = &status.checkout_submodules[0];
    assert_eq!(sub.head, Some(SubmoduleHead::Branch("main".into())));
    assert_eq!(sub.ahead, 1);
    assert_eq!(sub.behind, 2);
    assert_eq!(sub.warn.unpushed_commits, 1);

    // Strict scoped status (bridge path) avoids checkout sync walks when
    // warn_unpushed is false.
    let canonical = tmp.path().canonicalize().unwrap();
    let scoped = query_status_scoped(
        &canonical,
        &SubmoduleConfig {
            ignore_dirty: false,
            warn_unpushed: false,
        },
        &|_| true,
        false,
    )
    .unwrap();
    assert_eq!(scoped.checkout_submodules[0].ahead, 0);
    assert_eq!(scoped.checkout_submodules[0].behind, 0);

    // Detached HEAD reports Detached with (0, 0).
    inner.set_head_detached(base);
    let status = query_status(
        tmp.path(),
        &SubmoduleConfig {
            ignore_dirty: false,
            warn_unpushed: false,
        },
    )
    .unwrap();
    let sub = &status.checkout_submodules[0];
    assert_eq!(sub.head, Some(SubmoduleHead::Detached));
    assert_eq!(sub.ahead, 0);
    assert_eq!(sub.behind, 0);

    // Unborn branch (including Git's transient `.invalid` placeholder) reports
    // Unborn rather than Detached.
    for unborn_ref in ["refs/heads/orphan", "refs/heads/.invalid"] {
        inner.set_head_symbolic(unborn_ref);
        let status = query_status(
            tmp.path(),
            &SubmoduleConfig {
                ignore_dirty: false,
                warn_unpushed: false,
            },
        )
        .unwrap();
        let sub = &status.checkout_submodules[0];
        assert_eq!(sub.head, Some(SubmoduleHead::Unborn), "ref {unborn_ref}");
        assert_eq!(sub.ahead, 0);
        assert_eq!(sub.behind, 0);
    }
}

#[test]
fn worktree_submodule_reports_branch_and_behind_count() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    let main_sub = TestRepo::open(&tmp.path().join("my-sub"));
    let main_base = main_sub.head_oid().unwrap();
    let main_tree = main_sub.head_tree_id().unwrap();
    let main_r1 = main_sub.commit_tree(None, "main remote 1", main_tree, &[main_base]);
    let main_r2 = main_sub.commit_tree(None, "main remote 2", main_tree, &[main_r1]);
    main_sub.set_ref("refs/remotes/origin/main", main_r2);
    main_sub.set_ref("refs/heads/main", main_base);
    main_sub.set_head_symbolic("refs/heads/main");
    main_sub.set_config("branch", Some("main"), "remote", "origin");
    main_sub.set_config("branch", Some("main"), "merge", "refs/heads/main");

    let parent = TestRepo::open(tmp.path());
    let wt_dir = tempfile::tempdir().unwrap();
    let wt_path = wt_dir.path().join("feature-wt");
    parent.add_worktree("feature-wt", &wt_path, None);

    // Initialize the submodule checkout inside the linked worktree with
    // distinct branch and sync counts from the main checkout.
    let wt_sub_path = wt_path.join("my-sub");
    fs::create_dir_all(&wt_sub_path).unwrap();
    let wt_sub = TestRepo::init(&wt_sub_path);
    let tree = wt_sub.write_tree(&[(
        "lib.rs",
        EntryKind::Blob,
        wt_sub.write_blob(b"pub fn init() {}"),
    )]);
    let c0 = wt_sub.commit_tree(Some("refs/heads/feature"), "init", tree, &[]);
    let c1 = wt_sub.commit_tree(None, "upstream", tree, &[c0]);
    wt_sub.set_config(
        "remote",
        Some("origin"),
        "url",
        "https://example.com/sub.git",
    );
    wt_sub.set_config(
        "remote",
        Some("origin"),
        "fetch",
        "+refs/heads/*:refs/remotes/origin/*",
    );
    wt_sub.set_ref("refs/remotes/origin/feature", c1);
    wt_sub.set_head_symbolic("refs/heads/feature");
    wt_sub.set_config("branch", Some("feature"), "remote", "origin");
    wt_sub.set_config("branch", Some("feature"), "merge", "refs/heads/feature");

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.checkout_submodules.len(), 1);
    assert_eq!(
        status.checkout_submodules[0].head,
        Some(SubmoduleHead::Branch("main".into()))
    );
    assert_eq!(status.checkout_submodules[0].ahead, 0);
    assert_eq!(status.checkout_submodules[0].behind, 2);

    assert_eq!(status.worktree_info.len(), 1);
    let sub = &status.worktree_info[0].checkout_submodules[0];
    assert_eq!(sub.head, Some(SubmoduleHead::Branch("feature".into())));
    assert_eq!(sub.ahead, 0);
    assert_eq!(sub.behind, 1);
}

#[test]
fn ignore_all_submodule_keeps_branch_and_sync_while_suppressing_dirty_state() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    let sub_dir = tmp.path().join("my-sub");
    let inner = TestRepo::open(&sub_dir);
    let base = inner.head_oid().unwrap();
    let tree = inner.head_tree_id().unwrap();
    let remote_tip = inner.commit_tree(None, "remote tip", tree, &[base]);
    inner.set_ref("refs/remotes/origin/main", remote_tip);
    inner.set_ref("refs/heads/main", base);
    inner.set_head_symbolic("refs/heads/main");
    inner.set_config("branch", Some("main"), "remote", "origin");
    inner.set_config("branch", Some("main"), "merge", "refs/heads/main");

    // Dirty the submodule and configure ignore = all with warn_unpushed = false.
    fs::write(sub_dir.join("lib.rs"), "dirty content").unwrap();
    set_config_file(
        &tmp.path().join(".gitmodules"),
        "submodule",
        Some("my-sub"),
        "ignore",
        "all",
    );

    let status = query_status(
        tmp.path(),
        &SubmoduleConfig {
            ignore_dirty: false,
            warn_unpushed: false,
        },
    )
    .unwrap();
    assert!(!status.has_dirty_submodules);
    assert!(status.submodules.is_empty());
    assert_eq!(status.checkout_submodules.len(), 1);
    let sub = &status.checkout_submodules[0];
    assert_eq!(sub.state, None);
    assert_eq!(sub.head, Some(SubmoduleHead::Branch("main".into())));
    assert_eq!(sub.ahead, 0);
    assert_eq!(sub.behind, 1);
}

#[test]
fn malformed_submodule_head_degrades_in_tui_but_errors_in_strict_scope() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    let inner = TestRepo::open(&tmp.path().join("my-sub"));
    fs::write(inner.git_dir().join("HEAD"), b"ref: refs/heads/..bad\n").unwrap();

    // Non-strict TUI query preserves parent status, leaves an otherwise clean
    // parent clean, and omits the child's head.
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(!status.is_dirty);
    assert!(!status.has_dirty_submodules);
    assert_eq!(status.checkout_submodules.len(), 1);
    let sub = &status.checkout_submodules[0];
    assert_eq!(sub.state, None);
    assert_eq!(sub.head, None);
    assert_eq!(sub.ahead, 0);
    assert_eq!(sub.behind, 0);

    // Strict bridge scope continues to report malformed HEAD as an error.
    let canonical = tmp.path().canonicalize().unwrap();
    let err =
        query_status_scoped(&canonical, &SubmoduleConfig::default(), &|_| true, false).unwrap_err();
    assert!(
        !err.to_string().is_empty(),
        "strict query must propagate malformed HEAD error"
    );
}

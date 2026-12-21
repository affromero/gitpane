use std::fs;
use std::path::Path;
use std::str::FromStr;

use gix::index::entry::Mode;
use tempfile::TempDir;

use crate::git::ObjectId;
use crate::git::test_fixture::TestRepo;

use super::{
    FileStatusFlags, GixHead, INVALID_HEAD_PLACEHOLDER, StatusFileError, WorktreeScanOptions,
    collect_index_changes_gix, collect_worktree_changes_gix, index_matches_head_tree_fast,
    raw_head_is_invalid_placeholder, read_head_gix, status_file_gix,
};

fn init_repo() -> (TempDir, TestRepo) {
    let dir = TempDir::new().unwrap();
    let repo = TestRepo::init(dir.path());
    (dir, repo)
}

fn write_head(repo: &TestRepo, content: &str) {
    fs::write(repo.git_dir().join("HEAD"), content).unwrap();
}

#[test]
fn placeholder_head_is_treated_as_unborn_while_other_invalid_specs_fail() {
    let (dir, repo) = init_repo();
    let gix_repo = crate::git::open_gix(dir.path()).unwrap();
    assert!(!raw_head_is_invalid_placeholder(&gix_repo));
    assert!(matches!(
        read_head_gix(&gix_repo).unwrap(),
        GixHead::Unborn { .. }
    ));

    for raw in ["ref: refs/heads/.invalid\n", "ref: refs/heads/.invalid\r\n"] {
        write_head(&repo, raw);
        assert!(raw_head_is_invalid_placeholder(&gix_repo));
        assert_eq!(
            read_head_gix(&gix_repo).unwrap(),
            GixHead::Unborn {
                ref_name: INVALID_HEAD_PLACEHOLDER.to_vec(),
            }
        );
    }

    write_head(&repo, "ref: refs/heads/..bad\n");
    assert!(!raw_head_is_invalid_placeholder(&gix_repo));
    assert!(read_head_gix(&gix_repo).is_err());
}

#[test]
fn unborn_paired_status_excludes_pure_gitlinks_but_keeps_typechange() {
    let (dir, repo) = init_repo();
    let root = dir.path();
    let gitlink_oid = ObjectId::from_str("1111111111111111111111111111111111111111").unwrap();
    repo.stage_entry("sub", Mode::COMMIT, gitlink_oid, 0);
    write_head(&repo, "ref: refs/heads/.invalid\n");

    let collect = |exclude_submodules: bool| {
        let gix_repo = crate::git::open_gix(root).unwrap();
        let gix_index = crate::git::open_index_or_empty(&gix_repo).unwrap();
        let idx = collect_index_changes_gix(&gix_repo, &gix_index, &[], false).unwrap();
        let wt = collect_worktree_changes_gix(
            &gix_repo,
            &gix_index,
            &[],
            WorktreeScanOptions {
                include_untracked: true,
                recurse_untracked_dirs: true,
                include_ignored: false,
                recurse_ignored_dirs: false,
                emit_tracked: false,
                exclude_submodules,
                thread_limit: Some(1),
            },
        )
        .unwrap();
        let mut out = Vec::new();
        for change in &idx {
            let wt_entry = wt.iter().find(|entry| entry.path == change.path);
            let pure_gitlink =
                change.is_pure_gitlink && wt_entry.is_none_or(|entry| entry.is_pure_gitlink);
            if exclude_submodules && pure_gitlink {
                continue;
            }
            let mut flags = change.flags;
            if let Some(entry) = wt_entry {
                flags |= entry.flags;
            }
            out.push((change.path.clone(), flags));
        }
        for entry in &wt {
            if idx.iter().any(|change| change.path == entry.path) {
                continue;
            }
            if exclude_submodules && entry.is_pure_gitlink {
                continue;
            }
            out.push((entry.path.clone(), entry.flags));
        }
        out
    };

    // Pure staged gitlink with missing workdir is excluded when exclude_submodules=true.
    assert!(collect(true).is_empty());
    let included = collect(false);
    assert_eq!(included.len(), 1);
    assert_eq!(included[0].0, b"sub");
    assert!(included[0].1.contains(FileStatusFlags::INDEX_NEW));

    // Replacing the gitlink with a regular file is a typechange and stays visible,
    // including when core.filemode is false (Windows default).
    fs::write(root.join("sub"), "regular file\n").unwrap();
    for filemode in [true, false] {
        repo.set_config_bool("core", None, "filemode", filemode);
        let typechanged = collect(true);
        assert_eq!(typechanged.len(), 1);
        assert_eq!(typechanged[0].0, b"sub");
        assert!(typechanged[0].1.contains(FileStatusFlags::INDEX_NEW));
        assert!(typechanged[0].1.contains(FileStatusFlags::WT_TYPECHANGE));
    }
}

#[test]
fn repeated_index_status_reflects_each_stage_commit_and_unstage() {
    let (dir, repo) = init_repo();
    let root = dir.path();
    repo.commit_file("tracked.txt", "one\n", "initial");
    let staged = || {
        let gix_repo = crate::git::open_gix(root).unwrap();
        let index = crate::git::open_index_or_empty(&gix_repo).unwrap();
        let mut paths: Vec<_> = collect_index_changes_gix(&gix_repo, &index, &[], true)
            .unwrap()
            .into_iter()
            .map(|change| (String::from_utf8(change.path).unwrap(), change.flags))
            .collect();
        paths.sort_by(|a, b| a.0.cmp(&b.0));
        paths
    };

    assert!(staged().is_empty());
    assert!(staged().is_empty());
    fs::write(root.join("tracked.txt"), "two\n").unwrap();
    repo.stage_path(Path::new("tracked.txt"));
    assert_eq!(
        staged(),
        vec![("tracked.txt".to_owned(), FileStatusFlags::INDEX_MODIFIED)]
    );
    fs::write(root.join("new.txt"), "new\n").unwrap();
    repo.stage_path(Path::new("new.txt"));
    assert_eq!(
        staged(),
        vec![
            ("new.txt".to_owned(), FileStatusFlags::INDEX_NEW),
            ("tracked.txt".to_owned(), FileStatusFlags::INDEX_MODIFIED),
        ]
    );
    repo.commit_index("second");
    assert!(staged().is_empty());
    repo.remove_from_index("new.txt");
    assert_eq!(
        staged(),
        vec![("new.txt".to_owned(), FileStatusFlags::INDEX_DELETED)]
    );
}

#[test]
fn status_file_gix_matches_unborn_placeholder_and_error_contracts() {
    let (dir, repo) = init_repo();
    let root = dir.path();

    fs::write(root.join(".gitignore"), "ignored.log\nign/\n").unwrap();
    fs::write(root.join("untracked.txt"), "u\n").unwrap();
    fs::create_dir_all(root.join("dir")).unwrap();
    fs::write(root.join("dir/nested.txt"), "n\n").unwrap();
    fs::write(root.join("ignored.log"), "i\n").unwrap();
    fs::create_dir_all(root.join("ign")).unwrap();
    fs::write(root.join("ign/hidden.txt"), "h\n").unwrap();
    fs::write(root.join("staged.txt"), "s\n").unwrap();
    fs::write(root.join("staged_mod.txt"), "s1\n").unwrap();
    fs::write(root.join("staged_del.txt"), "s1\n").unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/file[1].txt"), "glob\n").unwrap();

    repo.stage_paths(&[
        "staged.txt",
        "staged_mod.txt",
        "staged_del.txt",
        "docs/file[1].txt",
    ]);
    fs::write(root.join("staged_mod.txt"), "s2\n").unwrap();
    fs::remove_file(root.join("staged_del.txt")).unwrap();

    let expected = [
        ("untracked.txt", FileStatusFlags::WT_NEW),
        ("dir/nested.txt", FileStatusFlags::WT_NEW),
        ("ignored.log", FileStatusFlags::IGNORED),
        ("ign/hidden.txt", FileStatusFlags::IGNORED),
        ("staged.txt", FileStatusFlags::INDEX_NEW),
        (
            "staged_mod.txt",
            FileStatusFlags::INDEX_NEW | FileStatusFlags::WT_MODIFIED,
        ),
        (
            "staged_del.txt",
            FileStatusFlags::INDEX_NEW | FileStatusFlags::WT_DELETED,
        ),
        ("docs/file[1].txt", FileStatusFlags::INDEX_NEW),
    ];

    for head_raw in [None, Some("ref: refs/heads/.invalid\n")] {
        if let Some(raw) = head_raw {
            write_head(&repo, raw);
        }
        let gix_repo = crate::git::open_gix(root).unwrap();
        for (path, want) in expected {
            assert_eq!(
                status_file_gix(&gix_repo, Path::new(path)).unwrap(),
                want,
                "gix mismatch for {path} (head={head_raw:?})"
            );
        }
        assert!(matches!(
            status_file_gix(&gix_repo, Path::new("absent.txt")),
            Err(StatusFileError::NotFound(_))
        ));
        assert!(matches!(
            status_file_gix(&gix_repo, Path::new("dir")),
            Err(StatusFileError::Ambiguous(_))
        ));
    }

    // Refreshing the index from disk must reflect changes made by another handle.
    let gix_repo = crate::git::open_gix(root).unwrap();
    fs::write(root.join("later.txt"), "later\n").unwrap();
    assert_eq!(
        status_file_gix(&gix_repo, Path::new("later.txt")).unwrap(),
        FileStatusFlags::WT_NEW
    );
    let second = TestRepo::open(root);
    second.stage_path(Path::new("later.txt"));
    assert_eq!(
        status_file_gix(&gix_repo, Path::new("later.txt")).unwrap(),
        FileStatusFlags::INDEX_NEW
    );

    // Genuinely malformed HEAD must still fail.
    write_head(&repo, "ref: refs/heads/..bad\n");
    assert!(matches!(
        status_file_gix(&gix_repo, Path::new("staged.txt")),
        Err(StatusFileError::Other(_))
    ));
}

#[test]
fn cache_tree_fast_path_matches_git_index_and_invalidates_on_staging() {
    if !crate::git::git_test_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run_git = |args: &[&str]| {
        let out = crate::git::process::git_command(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&["init"]);
    run_git(&["config", "user.name", "Test"]);
    run_git(&["config", "user.email", "test@example.com"]);
    fs::write(root.join("a.txt"), "initial\n").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-m", "initial"]);

    let repo = crate::git::open_gix(root).unwrap();
    let head_tree_id = super::status::head_tree_id_gix(&repo).unwrap();
    let clean_index = crate::git::open_index_or_empty(&repo).unwrap();
    assert!(
        index_matches_head_tree_fast(&clean_index, &head_tree_id),
        "clean git commit should populate a valid TREE extension matching HEAD"
    );
    assert!(
        collect_index_changes_gix(&repo, &clean_index, &[], true)
            .unwrap()
            .is_empty()
    );

    // Intent-to-add must invalidate the fast path.
    fs::write(root.join("ita.txt"), "new\n").unwrap();
    run_git(&["add", "-N", "ita.txt"]);
    let ita_index = crate::git::open_index_or_empty(&repo).unwrap();
    assert!(!index_matches_head_tree_fast(&ita_index, &head_tree_id));

    // Staging a modification must invalidate the fast path and report INDEX_MODIFIED.
    run_git(&["rm", "--cached", "-f", "ita.txt"]);
    fs::remove_file(root.join("ita.txt")).unwrap();
    fs::write(root.join("a.txt"), "edited\n").unwrap();
    run_git(&["add", "a.txt"]);
    let mod_index = crate::git::open_index_or_empty(&repo).unwrap();
    assert!(!index_matches_head_tree_fast(&mod_index, &head_tree_id));
    let changes = collect_index_changes_gix(&repo, &mod_index, &[], true).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, b"a.txt");
    assert!(changes[0].flags.is_index_modified());
}

#[test]
fn collapsed_untracked_dirs_skip_directories_with_only_ignored_and_empty_entries() {
    let (dir, repo) = init_repo();
    let root = dir.path();

    fs::write(
        root.join(".gitignore"),
        "*.log\nxcuserdata/\nprojects/**\n!projects/*/\n!projects/*/memory/\n!projects/*/memory/**\n",
    )
    .unwrap();
    repo.stage_path(Path::new(".gitignore"));
    repo.commit_index("add gitignore");

    // 1. Allowlist-style directory holding only an ignored file and an empty subdir.
    fs::create_dir_all(root.join("projects/tmp-run/memory")).unwrap();
    fs::write(root.join("projects/tmp-run/session.jsonl"), "{}\n").unwrap();

    // 2. Workspace-style directory holding an ignored subdir and an empty nested subdir.
    fs::create_dir_all(root.join("apps/ios/Demo.xcodeproj/project.xcworkspace/xcuserdata/user"))
        .unwrap();
    fs::write(
        root.join("apps/ios/Demo.xcodeproj/project.xcworkspace/xcuserdata/user/state.xcuserstate"),
        "state\n",
    )
    .unwrap();
    fs::create_dir_all(
        root.join("apps/ios/Demo.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/configuration"),
    )
    .unwrap();

    // 3. Nested directories containing only ignored files and empty subdirectories.
    fs::create_dir_all(root.join("outer/inner/empty")).unwrap();
    fs::write(root.join("outer/inner/debug.log"), "ignored\n").unwrap();
    fs::write(root.join("outer/top.log"), "ignored\n").unwrap();

    // 4. Directory with ignored + empty entries AND a real untracked file must stay visible.
    fs::create_dir_all(root.join("mixed/empty")).unwrap();
    fs::write(root.join("mixed/noise.log"), "ignored\n").unwrap();
    fs::write(root.join("mixed/keep.txt"), "real\n").unwrap();

    // 5. Deeply nested real untracked file must still collapse to its top-level dir.
    fs::create_dir_all(root.join("deep/a/b")).unwrap();
    fs::write(root.join("deep/a/b/new.txt"), "deep\n").unwrap();

    // 6. Tracked parent directory with a subdirectory holding only ignored + empty entries.
    fs::create_dir_all(root.join("tracked-parent/sub/empty")).unwrap();
    fs::write(root.join("tracked-parent/kept.txt"), "tracked\n").unwrap();
    repo.stage_path(Path::new("tracked-parent/kept.txt"));
    repo.commit_index("add tracked parent");
    fs::write(root.join("tracked-parent/sub/noise.log"), "ignored\n").unwrap();

    // 7. Nested git repository must stay visible as untracked.
    let nested_repo_root = root.join("nested-repo");
    fs::create_dir_all(&nested_repo_root).unwrap();
    let _nested = TestRepo::init(&nested_repo_root);

    let gix_repo = crate::git::open_gix(root).unwrap();
    let gix_index = crate::git::open_index_or_empty(&gix_repo).unwrap();
    let collapsed = collect_worktree_changes_gix(
        &gix_repo,
        &gix_index,
        &[],
        WorktreeScanOptions {
            include_untracked: true,
            recurse_untracked_dirs: false,
            include_ignored: false,
            recurse_ignored_dirs: false,
            emit_tracked: false,
            exclude_submodules: false,
            thread_limit: None,
        },
    )
    .unwrap();

    let mut untracked: Vec<String> = collapsed
        .into_iter()
        .filter(|c| c.flags.is_wt_new())
        .map(|c| String::from_utf8(c.path).unwrap())
        .collect();
    untracked.sort();
    assert_eq!(untracked, vec!["deep", "mixed", "nested-repo"]);

    if crate::git::git_test_available() {
        let out = crate::git::process::git_command(root)
            .args(["status", "--porcelain=v1", "--untracked-files=normal"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let mut git_untracked: Vec<String> = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("?? "))
            .map(|p| p.trim_end_matches('/').to_owned())
            .collect();
        git_untracked.sort();
        assert_eq!(untracked, git_untracked);
    }
}

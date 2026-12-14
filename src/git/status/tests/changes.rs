use std::str::FromStr;

use gix::index::entry::Mode;

use super::super::*;
use super::test_support::{
    add_commit_on_head, commit_index, init_repo_with_submodule, init_temp_repo,
    stage_submodule_pointer,
};
use crate::git::ObjectId;
use crate::git::test_fixture::{TestRepo, set_config_file};

#[test]
fn staged_and_working_gitlink_changes_are_independent() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    let repo = TestRepo::open(tmp.path());
    let committed = repo.index_entry_oid("my-sub", 0).unwrap();
    let staged = super::test_support::add_unpushed_commit_in_sub(tmp.path(), "my-sub");
    assert_ne!(staged, committed);
    stage_submodule_pointer(tmp.path(), "my-sub");
    let record_kinds = || {
        let summary = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
        let pointer = summary
            .files
            .iter()
            .find(|entry| entry.path == Path::new("my-sub"))
            .unwrap();
        assert_eq!(pointer.recorded_commits, Some((committed, staged)));
        let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
        let records = collect_changes(&gix_repo, &SubmoduleConfig::default(), 100).unwrap();
        let records = serde_json::to_value(records).unwrap();
        records
            .as_array()
            .unwrap()
            .iter()
            .filter(|record| record["path"] == "my-sub")
            .map(|record| {
                (
                    record["group"].as_str().unwrap().to_owned(),
                    record["kind"].as_str().unwrap().to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        record_kinds(),
        vec![("index".to_owned(), "index_modified".to_owned())]
    );
    let child = TestRepo::open(&tmp.path().join("my-sub"));
    let working = add_commit_on_head(&child, "next.rs", "next change");
    assert_ne!(working, staged);
    assert_eq!(repo.index_entry_oid("my-sub", 0), Some(staged));
    assert_eq!(
        record_kinds(),
        vec![
            ("index".to_owned(), "index_modified".to_owned()),
            ("working".to_owned(), "working_modified".to_owned()),
        ]
    );
}

#[test]
fn nested_child_observations_preserve_git_ignore_and_state_rules() {
    use super::super::submodule::{SubmoduleIgnore, SubmoduleStatusFlags as F};

    for (nested_ignore, diff_ignore) in [
        ("none", None),
        ("untracked", None),
        ("dirty", None),
        ("all", None),
        ("none", Some("untracked")),
        ("none", Some("dirty")),
        ("none", Some("all")),
    ] {
        let effective = diff_ignore.unwrap_or(nested_ignore);
        for scenario in [
            "untracked",
            "working",
            "staged",
            "pointer",
            "missing",
            "uninitialized",
            "removed-from-index",
        ] {
            let (tmp, _source, _repo) = init_repo_with_submodule();
            let parent = TestRepo::open(tmp.path());
            let child = TestRepo::open(&tmp.path().join("my-sub"));
            if let Some(value) = diff_ignore {
                child.set_config("diff", None, "ignoreSubmodules", value);
            }
            let (source, nested) = init_temp_repo();
            add_commit_on_head(&nested, "nested.txt", "initial");
            child.add_submodule(source.path(), "nested");
            set_config_file(
                &tmp.path().join("my-sub/.gitmodules"),
                "submodule",
                Some("nested"),
                "ignore",
                nested_ignore,
            );
            child.stage_path(Path::new(".gitmodules"));
            commit_index(&child, "Add nested submodule");
            stage_submodule_pointer(tmp.path(), "my-sub");
            commit_index(&parent, "Record nested child");
            let recorded = parent.index_entry_oid("my-sub", 0).unwrap();
            let nested_path = tmp.path().join("my-sub/nested");
            match scenario {
                "untracked" => std::fs::write(nested_path.join("new.txt"), "new").unwrap(),
                "working" | "staged" => {
                    std::fs::write(nested_path.join("nested.txt"), "changed").unwrap();
                    if scenario == "staged" {
                        let inner = TestRepo::open(&nested_path);
                        inner.stage_path(Path::new("nested.txt"));
                    }
                }
                "pointer" => {
                    add_commit_on_head(&TestRepo::open(&nested_path), "new.txt", "new");
                }
                "removed-from-index" => {
                    child.remove_from_index("nested");
                }
                "missing" | "uninitialized" => {
                    std::fs::remove_dir_all(&nested_path).unwrap();
                    if scenario == "uninitialized" {
                        std::fs::create_dir(&nested_path).unwrap();
                    }
                }
                _ => unreachable!(),
            }
            for gix_ignore in [
                SubmoduleIgnore::None,
                SubmoduleIgnore::Untracked,
                SubmoduleIgnore::Dirty,
                SubmoduleIgnore::All,
            ] {
                let expected =
                    if matches!(gix_ignore, SubmoduleIgnore::Dirty | SubmoduleIgnore::All) {
                        F::empty()
                    } else {
                        match scenario {
                            "removed-from-index" => {
                                if gix_ignore == SubmoduleIgnore::None {
                                    F::WD_INDEX_MODIFIED | F::WD_UNTRACKED
                                } else {
                                    F::WD_INDEX_MODIFIED
                                }
                            }
                            "missing" => F::WD_WD_MODIFIED,
                            "uninitialized" => F::empty(),
                            "untracked" => {
                                if effective == "none" {
                                    F::WD_WD_MODIFIED
                                } else {
                                    F::empty()
                                }
                            }
                            "working" | "staged" => {
                                if matches!(effective, "none" | "untracked") {
                                    F::WD_WD_MODIFIED
                                } else {
                                    F::empty()
                                }
                            }
                            "pointer" => {
                                if effective != "all" {
                                    F::WD_WD_MODIFIED
                                } else {
                                    F::empty()
                                }
                            }
                            _ => unreachable!(),
                        }
                    };
                let gix_child = crate::git::open_gix(&tmp.path().join("my-sub")).unwrap();
                let observed =
                    super::super::submodule::observe_child(&gix_child, Some(recorded), gix_ignore)
                        .unwrap();
                assert_eq!(
                    observed.status, expected,
                    "{scenario} {gix_ignore:?} nested={nested_ignore} diff={diff_ignore:?}"
                );
            }
        }
    }
}

#[test]
fn working_submodule_records_follow_repository_diff_ignore_configuration() {
    for registration_ignore in ["none", "untracked", "dirty", "all"] {
        for ignore in ["none", "untracked", "dirty", "all", "invalid", "valueless"] {
            let effective = match ignore {
                "valueless" => "all",
                "invalid" => "none",
                other => other,
            };
            for scenario in ["working", "untracked", "pointer"] {
                let (tmp, _source, _child) = init_repo_with_submodule();
                let repo = TestRepo::open(tmp.path());
                set_config_file(
                    &tmp.path().join(".gitmodules"),
                    "submodule",
                    Some("my-sub"),
                    "ignore",
                    registration_ignore,
                );
                if ignore == "valueless" {
                    let config = repo.git_dir().join("config");
                    let original = std::fs::read_to_string(&config).unwrap();
                    std::fs::write(config, format!("{original}\n[diff]\nignoreSubmodules\n"))
                        .unwrap();
                } else {
                    repo.set_config("diff", None, "ignoreSubmodules", ignore);
                }
                match scenario {
                    "working" => {
                        std::fs::write(tmp.path().join("my-sub/lib.rs"), "changed").unwrap()
                    }
                    "untracked" => std::fs::write(tmp.path().join("my-sub/new.rs"), "new").unwrap(),
                    "pointer" => {
                        add_commit_on_head(
                            &TestRepo::open(&tmp.path().join("my-sub")),
                            "new.rs",
                            "new",
                        );
                    }
                    _ => unreachable!(),
                }
                let config = SubmoduleConfig {
                    ignore_dirty: false,
                    warn_unpushed: false,
                };
                let expected = match scenario {
                    "untracked" => effective == "none",
                    "working" => matches!(effective, "none" | "untracked"),
                    "pointer" => effective != "all",
                    _ => unreachable!(),
                };
                let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
                let records =
                    serde_json::to_value(collect_changes(&gix_repo, &config, 100).unwrap())
                        .unwrap();
                let actual = records
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|record| record["path"] == "my-sub" && record["group"] == "working");
                assert_eq!(
                    actual, expected,
                    "registration={registration_ignore} ignore={ignore} scenario={scenario}: {records}"
                );
            }
        }
    }
}

#[test]
fn compact_gitlink_changes_match_git_after_removal_from_index_or_config() {
    for remove_config in [false, true] {
        for checkout in ["initialized", "missing", "uninitialized", "file"] {
            let (tmp, _source, _child) = init_repo_with_submodule();
            let repo = TestRepo::open(tmp.path());
            repo.remove_from_index("my-sub");
            if remove_config {
                std::fs::remove_file(tmp.path().join(".gitmodules")).unwrap();
            }
            if checkout != "initialized" {
                std::fs::remove_dir_all(tmp.path().join("my-sub")).unwrap();
                if checkout == "uninitialized" {
                    std::fs::create_dir(tmp.path().join("my-sub")).unwrap();
                }
                if checkout == "file" {
                    std::fs::write(tmp.path().join("my-sub"), "replacement").unwrap();
                }
            }
            let config = SubmoduleConfig {
                ignore_dirty: false,
                warn_unpushed: false,
            };
            let mut expected = Vec::new();
            if remove_config {
                expected.push((
                    PathBuf::from(".gitmodules"),
                    FileStatus::Deleted,
                    false,
                    true,
                ));
            }
            match checkout {
                "initialized" => {
                    expected.push((PathBuf::from("my-sub"), FileStatus::Deleted, true, false));
                    expected.push((PathBuf::from("my-sub/"), FileStatus::Untracked, false, true));
                }
                "missing" | "uninitialized" => {
                    expected.push((PathBuf::from("my-sub"), FileStatus::Deleted, true, false));
                }
                "file" => {
                    expected.push((PathBuf::from("my-sub"), FileStatus::Untracked, true, true));
                }
                _ => unreachable!(),
            }
            let actual = query_status(tmp.path(), &config).unwrap();
            let mut actual: Vec<_> = actual
                .files
                .into_iter()
                .map(|file| (file.path, file.status, file.staged, file.unstaged))
                .collect();
            actual.sort_by(|a, b| a.0.cmp(&b.0));
            expected.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!(
                actual, expected,
                "remove_config={remove_config} checkout={checkout}"
            );
        }
    }
}

#[test]
fn staged_rename_keeps_its_working_edit_or_deletion_as_a_separate_change() {
    for deleted in [false, true] {
        let (tmp, repo) = init_temp_repo();
        repo.commit_file("old", "original\n", "Original file");
        std::fs::rename(tmp.path().join("old"), tmp.path().join("new")).unwrap();
        repo.remove_from_index("old");
        repo.stage_path(Path::new("new"));
        if deleted {
            std::fs::remove_file(tmp.path().join("new")).unwrap();
        } else {
            std::fs::write(tmp.path().join("new"), "working edit\n").unwrap();
        }
        let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
        let records = serde_json::to_value(
            collect_changes(&gix_repo, &SubmoduleConfig::default(), 100).unwrap(),
        )
        .unwrap();
        let records = records.as_array().unwrap();
        assert_eq!(records.len(), 2);
        let staged = records
            .iter()
            .find(|record| record["group"] == "index")
            .unwrap();
        assert_eq!(staged["path"], "new");
        assert_eq!(staged["kind"], "index_renamed");
        assert_eq!(staged["original_path"], "old");
        let working = records
            .iter()
            .find(|record| record["group"] == "working")
            .unwrap();
        assert_eq!(working["path"], "new");
        assert_eq!(
            working["kind"],
            if deleted {
                "working_deleted"
            } else {
                "working_modified"
            }
        );
    }
}

#[test]
fn bare_repository_reports_head_without_worktree_changes() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::init_bare(tmp.path());
    let oid = commit_index(&repo, "bare commit");
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.head_oid, Some(oid.to_string()));
    assert!(!status.is_dirty);
    assert!(status.files.is_empty());
}

#[cfg(unix)]
#[test]
fn file_type_changes_remain_visible_before_and_after_staging() {
    let (tmp, repo) = init_temp_repo();
    repo.commit_file("file", "original", "regular file");
    std::fs::remove_file(tmp.path().join("file")).unwrap();
    std::os::unix::fs::symlink("target", tmp.path().join("file")).unwrap();
    for staged in [false, true] {
        if staged {
            repo.stage_path(Path::new("file"));
        }
        let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
        assert!(status.is_dirty);
        assert_eq!(status.files.len(), 1);
        assert_eq!(status.files[0].status, FileStatus::Modified);
        assert_eq!(status.files[0].staged, staged);
        assert_eq!(status.files[0].unstaged, !staged);
    }
}

#[test]
fn staged_rename_displays_its_current_path() {
    let (tmp, repo) = init_temp_repo();
    repo.commit_file("old", "original", "original");
    std::fs::rename(tmp.path().join("old"), tmp.path().join("new")).unwrap();
    repo.remove_from_index("old");
    repo.stage_path(Path::new("new"));
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].path, Path::new("new"));
    assert_eq!(status.files[0].status, FileStatus::Renamed);
}

#[test]
fn placeholder_head_collects_summary_and_changes_including_ignore_dirty_submodules() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());
    std::fs::write(tmp.path().join("staged.txt"), "staged\n").unwrap();
    std::fs::write(tmp.path().join("untracked.txt"), "new\n").unwrap();
    repo.stage_path(Path::new("staged.txt"));
    let gitlink_oid = ObjectId::from_str("1111111111111111111111111111111111111111").unwrap();
    repo.stage_entry("pure-sub", Mode::COMMIT, gitlink_oid, 0);
    repo.stage_entry("replaced-sub", Mode::COMMIT, gitlink_oid, 0);
    std::fs::write(tmp.path().join("replaced-sub"), "now a regular file\n").unwrap();
    std::fs::write(repo.git_dir().join("HEAD"), "ref: refs/heads/.invalid\n").unwrap();

    let default_cfg = SubmoduleConfig::default();
    let default_status = query_status(tmp.path(), &default_cfg).unwrap();
    assert_eq!(default_status.branch, "(no branch)");
    assert!(default_status.head_oid.is_none());
    assert!(
        default_status
            .files
            .iter()
            .any(|f| f.path == Path::new("pure-sub"))
    );

    let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
    let default_changes = collect_changes(&gix_repo, &default_cfg, 100).unwrap();
    assert!(
        default_changes
            .iter()
            .any(|c| c.matches("staged.txt", "index"))
    );
    assert!(
        default_changes
            .iter()
            .any(|c| c.matches("untracked.txt", "untracked"))
    );
    assert!(
        default_changes
            .iter()
            .any(|c| c.matches("pure-sub", "index"))
    );

    let ignored_cfg = SubmoduleConfig {
        ignore_dirty: true,
        warn_unpushed: false,
    };
    for filemode in [true, false] {
        repo.set_config_bool("core", None, "filemode", filemode);
        let ignored_status = query_status(tmp.path(), &ignored_cfg).unwrap();
        assert!(
            !ignored_status
                .files
                .iter()
                .any(|f| f.path == Path::new("pure-sub"))
        );
        assert!(
            ignored_status
                .files
                .iter()
                .any(|f| f.path == Path::new("replaced-sub"))
        );

        let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
        let ignored_changes = collect_changes(&gix_repo, &ignored_cfg, 100).unwrap();
        assert!(
            !ignored_changes
                .iter()
                .any(|c| c.matches("pure-sub", "index"))
        );
        assert!(
            ignored_changes
                .iter()
                .any(|c| c.matches("replaced-sub", "index"))
        );
        assert!(
            ignored_changes
                .iter()
                .any(|c| c.matches("replaced-sub", "working"))
        );
    }
}

#[test]
fn non_cone_sparse_checkout_with_regular_index_ignores_excluded_files() {
    if !crate::git::git_test_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let output = crate::git::process::git_command(root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };

    git(&["init", "-b", "main"]);
    std::fs::create_dir_all(root.join("included")).unwrap();
    std::fs::create_dir_all(root.join("omitted")).unwrap();
    std::fs::write(root.join("included/file"), "keep\n").unwrap();
    std::fs::write(root.join("omitted/file"), "skip\n").unwrap();
    std::fs::write(root.join("README.md"), "root\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "fixture"]);
    git(&["sparse-checkout", "set", "--no-cone", "/included/"]);

    // Non-cone sparse checkout keeps a regular (non-sparse) index with
    // SKIP_WORKTREE set on excluded entries, so status stays on the in-process
    // gix path instead of falling back to the git CLI.
    let gix_repo = crate::git::open_gix(root).unwrap();
    let index = crate::git::open_index_or_empty(&gix_repo).unwrap();
    assert!(!index.is_sparse());
    assert_eq!(
        crate::git::cli_status::fallback_reason(&gix_repo, Some(&index)),
        None
    );
    assert!(!root.join("README.md").exists());
    assert!(!root.join("omitted/file").exists());
    for excluded in ["README.md", "omitted/file"] {
        let entry = index
            .entry_by_path_and_stage(excluded.into(), gix::index::entry::Stage::Unconflicted)
            .expect("excluded entry should stay tracked in regular index");
        assert!(
            entry
                .flags
                .contains(gix::index::entry::Flags::SKIP_WORKTREE),
            "{excluded} should carry SKIP_WORKTREE"
        );
        let flags = status_file_gix(&gix_repo, Path::new(excluded)).unwrap();
        assert_eq!(flags, crate::git::head::FileStatusFlags::CURRENT);
    }

    let cfg = SubmoduleConfig::default();
    let clean_status = query_status(root, &cfg).unwrap();
    assert!(!clean_status.is_dirty);
    assert_eq!(clean_status.file_count_lower_bound, 0);
    assert!(clean_status.files.is_empty());
    let clean_changes = collect_changes(&gix_repo, &cfg, 100).unwrap();
    assert!(clean_changes.is_empty());

    // Editing an included file reports only that modification.
    std::fs::write(root.join("included/file"), "keep\nmore\n").unwrap();
    let edited_status = query_status(root, &cfg).unwrap();
    assert!(edited_status.is_dirty);
    assert_eq!(edited_status.file_count_lower_bound, 1);
    assert_eq!(edited_status.files.len(), 1);
    assert_eq!(edited_status.files[0].path, Path::new("included/file"));
    assert_eq!(edited_status.files[0].status, FileStatus::Modified);
    assert!(edited_status.files[0].unstaged && !edited_status.files[0].staged);
    let edited_repo = crate::git::open_gix(root).unwrap();
    let edited_changes = collect_changes(&edited_repo, &cfg, 100).unwrap();
    assert_eq!(edited_changes.len(), 1);
    assert!(edited_changes[0].matches("included/file", "working"));

    // Staging the included edit reports only the staged modification.
    git(&["add", "included/file"]);
    let staged_status = query_status(root, &cfg).unwrap();
    assert!(staged_status.is_dirty);
    assert_eq!(staged_status.file_count_lower_bound, 1);
    assert_eq!(staged_status.files.len(), 1);
    assert_eq!(staged_status.files[0].path, Path::new("included/file"));
    assert_eq!(staged_status.files[0].status, FileStatus::Modified);
    assert!(staged_status.files[0].staged && !staged_status.files[0].unstaged);
    let staged_repo = crate::git::open_gix(root).unwrap();
    let staged_changes = collect_changes(&staged_repo, &cfg, 100).unwrap();
    assert_eq!(staged_changes.len(), 1);
    assert!(staged_changes[0].matches("included/file", "index"));
}

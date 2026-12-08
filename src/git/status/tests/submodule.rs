use super::super::*;
use super::test_support::*;
use git2::Repository;
use std::{fs, path::Path};

#[test]
fn relative_dot_submodule_paths_remain_readable() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    let mut modules = git2::Config::open(&tmp.path().join(".gitmodules")).unwrap();
    modules
        .set_str("submodule.my-sub.path", "./my-sub")
        .unwrap();
    let repo = Repository::open(tmp.path()).unwrap();
    assert!(repo.statuses(None).is_ok());
    query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
}

#[test]
fn metadata_registrations_keep_head_index_and_conflict_stages_distinct() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    let repo = Repository::open(tmp.path()).unwrap();
    let original = repo
        .index()
        .unwrap()
        .get_path(Path::new("my-sub"), 0)
        .unwrap()
        .id;
    let staged = add_unpushed_commit_in_sub(tmp.path(), "my-sub");
    stage_submodule_pointer(tmp.path(), "my-sub");
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    let mut link = index.get_path(Path::new("my-sub"), 0).unwrap();
    link.path = b"index-only".to_vec();
    index.add(&link).unwrap();
    index.write().unwrap();
    let registrations = super::submodule::submodule_registrations(&repo).unwrap();
    let module = registrations
        .iter()
        .find(|module| module.path == Path::new("my-sub"))
        .unwrap();
    assert_eq!(module.head_oid, Some(original));
    assert_eq!(module.index_oid, Some(staged));
    index.remove_path(Path::new("my-sub")).unwrap();
    link.path = b"conflict-only".to_vec();
    for stage in [1, 2, 3] {
        link.flags = (link.flags & !0x3000) | (stage << 12);
        index.add(&link).unwrap();
    }
    index.write().unwrap();
    let fresh = Repository::open(tmp.path()).unwrap();
    let registrations = super::submodule::submodule_registrations(&fresh).unwrap();
    assert!(
        !registrations
            .iter()
            .any(|module| module.path == Path::new("conflict-only"))
    );
    assert!(
        !fresh
            .submodules()
            .unwrap()
            .iter()
            .any(|module| module.path() == Path::new("conflict-only"))
    );
    let head_only = registrations
        .iter()
        .find(|module| module.path == Path::new("my-sub"))
        .unwrap();
    assert_eq!(head_only.head_oid, Some(original));
    assert_eq!(head_only.index_oid, None);
    let index_only = registrations
        .iter()
        .find(|module| module.path == Path::new("index-only"))
        .unwrap();
    assert_eq!(index_only.head_oid, None);
    assert_eq!(index_only.index_oid, Some(staged));
}

#[test]
fn invalid_or_unregistered_submodule_settings_remain_errors() {
    for config in [
        "[submodule \"a\"]\npath = my-sub\n[submodule \"b\"]\npath = my-sub\n",
        "[submodule \"my-sub\"]\nignore = invalid\n",
        "[submodule \"my-sub\"]\nupdate = invalid\n",
        "[submodule \"my-sub\"]\nfetchRecurseSubmodules = invalid\n",
        "[submodule \"unregistered\"]\nunknown = value\n",
        "[submodule \"unregistered\"]\nurl = -option\n",
    ] {
        let (tmp, _source, _child) = init_repo_with_submodule();
        fs::write(tmp.path().join(".gitmodules"), config).unwrap();
        let repo = Repository::open(tmp.path()).unwrap();
        assert!(repo.submodules().is_err(), "{config}");
        assert!(
            super::submodule::submodule_registrations(&repo).is_err(),
            "{config}"
        );
    }
}

#[test]
fn metadata_registrations_match_libgit2_without_inspecting_checkouts() {
    for ignore_case in [false, true] {
        for config in [
            None,
            Some(""),
            Some("[submodule \"my-sub\"]\nurl = source\n"),
            Some("[submodule \"alias.with.dots\"]\npath = my-sub\nignore = untracked\n"),
            Some("[submodule \"my-sub\"]\npath = -option\nunknown = value\n"),
            Some("[submodule \"url-only\"]\nurl = source\n"),
            Some("[submodule \"case-alias\"]\npath = MY-SUB\n"),
            Some("[submodule \"my-sub\"]\npath = ./my-sub\n"),
            Some("[submodule \"first\"]\npath = my-sub\n[submodule \"second\"]\npath = my-sub/\n"),
            Some("[include]\npath = included.config\n"),
            Some("[submodule \"alias\"]\npath = my-sub\npath = -option\n"),
            Some(
                "[submodule \"my-sub\"]\nignore = invalid\nignore = dirty\nupdate = invalid\nupdate = checkout\nfetchRecurseSubmodules = invalid\nfetchRecurseSubmodules = on-demand\n",
            ),
            Some("[submodule \"my-sub\"]\nignore\nupdate\nfetchRecurseSubmodules\n"),
            Some(
                "[submodule \"my-sub\"]\nignore = true\nupdate = merge\nfetchRecurseSubmodules = on-demand\n",
            ),
        ] {
            let (tmp, _source, _child) = init_repo_with_submodule();
            match config {
                Some(text) => fs::write(tmp.path().join(".gitmodules"), text).unwrap(),
                None => fs::remove_file(tmp.path().join(".gitmodules")).unwrap(),
            }
            fs::write(
                tmp.path().join("included.config"),
                "[submodule \"included\"]\npath = my-sub\nignore = false\n",
            )
            .unwrap();
            let repo = Repository::open(tmp.path()).unwrap();
            repo.config()
                .unwrap()
                .set_bool("core.ignorecase", ignore_case)
                .unwrap();
            let mut expected = repo
                .submodules()
                .unwrap()
                .iter()
                .map(|module| {
                    (
                        module.name_bytes().to_vec(),
                        module.path().to_path_buf(),
                        module.ignore_rule(),
                        module.head_id(),
                        module.index_id(),
                    )
                })
                .collect::<Vec<_>>();
            let mut observed = super::submodule::submodule_registrations(&repo)
                .unwrap()
                .into_iter()
                .map(|module| {
                    (
                        module.name,
                        module.path,
                        module.ignore,
                        module.head_oid,
                        module.index_oid,
                    )
                })
                .collect::<Vec<_>>();
            expected.sort_by(|a, b| a.0.cmp(&b.0));
            observed.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!(observed, expected, "{config:?}, ignorecase={ignore_case}");
        }
    }
}

#[test]
fn corrupt_child_index_is_reported_instead_of_a_clean_child_observation() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    let child = Repository::open(tmp.path().join("my-sub")).unwrap();
    fs::write(child.path().join("index"), b"not a Git index").unwrap();
    drop(child);
    let error = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap_err();
    assert!(error.to_string().to_lowercase().contains("index"));
}

#[test]
fn direct_child_observations_match_git_submodule_ignore_modes() {
    use git2::{SubmoduleIgnore, SubmoduleStatus};
    let mask = SubmoduleStatus::WD_ADDED
        | SubmoduleStatus::WD_DELETED
        | SubmoduleStatus::WD_MODIFIED
        | SubmoduleStatus::WD_INDEX_MODIFIED
        | SubmoduleStatus::WD_WD_MODIFIED
        | SubmoduleStatus::WD_UNTRACKED;
    for scenario in [
        "clean",
        "untracked",
        "working",
        "staged",
        "pointer",
        "mixed",
    ] {
        let (tmp, _source, _child) = init_repo_with_submodule();
        let parent = Repository::open(tmp.path()).unwrap();
        let child = Repository::open(tmp.path().join("my-sub")).unwrap();
        let recorded = parent
            .index()
            .unwrap()
            .get_path(Path::new("my-sub"), 0)
            .unwrap()
            .id;
        if matches!(scenario, "pointer" | "mixed") {
            add_commit_on_head(&child, "committed.rs", "committed change");
        }
        if scenario == "untracked" {
            fs::write(tmp.path().join("my-sub/new.rs"), "untracked").unwrap();
        }
        if matches!(scenario, "working" | "staged" | "mixed") {
            fs::write(tmp.path().join("my-sub/lib.rs"), "changed").unwrap();
            if matches!(scenario, "staged" | "mixed") {
                let mut index = child.index().unwrap();
                index.add_path(Path::new("lib.rs")).unwrap();
                index.write().unwrap();
            }
        }
        for ignore in [
            SubmoduleIgnore::None,
            SubmoduleIgnore::Untracked,
            SubmoduleIgnore::Dirty,
            SubmoduleIgnore::All,
        ] {
            let expected = parent.submodule_status("my-sub", ignore).unwrap();
            let observed =
                super::super::submodule::observe_child(&child, Some(recorded), ignore).unwrap();
            assert_eq!(
                observed.status & mask,
                expected & mask,
                "{scenario} {ignore:?}"
            );
            assert_eq!(observed.head_oid, child.head().unwrap().target());
        }
    }
}

#[test]
fn ignored_submodule_addition_keeps_staged_and_working_type_change() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    let repo = Repository::open(tmp.path()).unwrap();
    let mut index = repo.index().unwrap();
    let mut link = index.get_path(Path::new("my-sub"), 0).unwrap();
    link.path = b"new-sub".to_vec();
    index.add(&link).unwrap();
    index.write().unwrap();
    fs::write(tmp.path().join("new-sub"), "replacement file").unwrap();
    let config = SubmoduleConfig {
        ignore_dirty: true,
        warn_unpushed: false,
    };
    let records = serde_json::to_value(collect_changes(&repo, &config, 100).unwrap()).unwrap();
    let records = records.as_array().unwrap();
    assert!(
        records
            .iter()
            .any(|record| record["path"] == "new-sub" && record["kind"] == "index_added")
    );
    assert!(
        records
            .iter()
            .any(|record| record["path"] == "new-sub" && record["kind"] == "type_changed")
    );
}

#[test]
fn submodule_candidates_preserve_config_paths_includes_and_recorded_links() {
    for (config, extra) in [
        ("[submodule \"my-sub\"]\nurl = source\n", None),
        (
            "[submodule \"alias.with.dots\"]\npath = my-sub\nurl = source\n",
            None,
        ),
        (
            "[submodule \"my-sub\"]\npath = -invalid\nurl = source\n",
            None,
        ),
        ("[submodule \"other\"]\nurl = source\n", Some("other")),
        ("[include]\npath = modules.config\n", None),
    ] {
        let (tmp, _source, _child) = init_repo_with_submodule();
        fs::write(tmp.path().join(".gitmodules"), config).unwrap();
        fs::write(
            tmp.path().join("modules.config"),
            "[submodule \"included\"]\npath = my-sub\nurl = source\n",
        )
        .unwrap();
        let repo = Repository::open(tmp.path()).unwrap();
        let candidates = submodule_candidate_paths(&repo).unwrap();
        assert!(candidates.contains(&Path::new("my-sub").to_path_buf()));
        if let Some(extra) = extra {
            assert!(candidates.contains(&Path::new(extra).to_path_buf()));
        }
        for module in repo.submodules().unwrap() {
            assert!(
                candidates.contains(&module.path().to_path_buf()),
                "{config}"
            );
        }
        fs::remove_file(tmp.path().join(".gitmodules")).unwrap();
        assert!(
            submodule_candidate_paths(&repo)
                .unwrap()
                .contains(&Path::new("my-sub").to_path_buf())
        );
    }
    let (tmp, _source, _child) = init_repo_with_submodule();
    fs::write(
        tmp.path().join(".gitmodules"),
        "[submodule \"my-sub\"]\npath\n",
    )
    .unwrap();
    let repo = Repository::open(tmp.path()).unwrap();
    let error = submodule_candidate_paths(&repo).unwrap_err();
    assert!(error.message().contains("no value"));
}

#[cfg(unix)]
#[test]
fn submodule_candidates_preserve_native_paths_and_unrelated_tree_names() {
    use std::os::unix::ffi::OsStrExt;
    let (tmp, _source, _child) = init_repo_with_submodule();
    let repo = Repository::open(tmp.path()).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let original = parent.tree().unwrap();
    let mut directory = repo.treebuilder(None).unwrap();
    directory
        .insert("file", repo.blob(b"ordinary file").unwrap(), 0o100644)
        .unwrap();
    let mut root = repo.treebuilder(Some(&original)).unwrap();
    root.insert(
        b"directory-\xff".as_slice(),
        directory.write().unwrap(),
        0o040000,
    )
    .unwrap();
    root.insert(
        b"module-\xfe".as_slice(),
        original.get_name("my-sub").unwrap().id(),
        0o160000,
    )
    .unwrap();
    let tree = repo.find_tree(root.write().unwrap()).unwrap();
    let signature = git2::Signature::now("Test", "test@test.com").unwrap();
    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "Native paths",
        &tree,
        &[&parent],
    )
    .unwrap();
    let mut config = fs::read(tmp.path().join(".gitmodules")).unwrap();
    config.extend_from_slice(b"\n[submodule \"native\"]\npath = configured-\xfd\n");
    fs::write(tmp.path().join(".gitmodules"), config).unwrap();
    let paths = submodule_candidate_paths(&repo).unwrap();
    for expected in [b"my-sub".as_slice(), b"module-\xfe", b"configured-\xfd"] {
        assert!(paths.contains(&Path::new(std::ffi::OsStr::from_bytes(expected)).to_path_buf()));
    }
}

#[cfg(unix)]
#[test]
fn submodule_candidate_paths_remain_available_when_checkout_is_a_symlink() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    let outside = tempfile::TempDir::new().unwrap();
    fs::write(outside.path().join(".git"), "invalid Git directory file\n").unwrap();
    fs::remove_dir_all(tmp.path().join("my-sub")).unwrap();
    std::os::unix::fs::symlink(outside.path(), tmp.path().join("my-sub")).unwrap();
    let repo = Repository::open(tmp.path()).unwrap();
    assert_eq!(
        submodule_candidate_paths(&repo).unwrap(),
        vec![Path::new("my-sub").to_path_buf()]
    );
    let registrations = super::submodule::submodule_registrations(&repo).unwrap();
    assert_eq!(registrations.len(), 1);
    assert_eq!(registrations[0].path, Path::new("my-sub"));
    assert_eq!(registrations[0].head_oid, registrations[0].index_oid);
    assert!(registrations[0].head_oid.is_some());
}

#[cfg(unix)]
#[test]
fn replaced_submodule_symlinks_leave_unrelated_changes_visible() {
    for (dangling, ignore_all) in [(false, false), (true, false), (false, true), (true, true)] {
        let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
        let outside = tempfile::TempDir::new().unwrap();
        let destination = if dangling {
            outside.path().join("missing")
        } else {
            outside.path().to_path_buf()
        };
        let parent = Repository::open(tmp.path()).unwrap();
        fs::write(tmp.path().join("other.txt"), "original\n").unwrap();
        let mut index = parent.index().unwrap();
        index.add_path(Path::new("other.txt")).unwrap();
        index.write().unwrap();
        commit_index(&parent, "Track unrelated file");
        fs::write(tmp.path().join("other.txt"), "changed\n").unwrap();
        fs::remove_dir_all(tmp.path().join("my-sub")).unwrap();
        std::os::unix::fs::symlink(&destination, tmp.path().join("my-sub")).unwrap();
        if ignore_all {
            let mut config = git2::Config::open(&tmp.path().join(".gitmodules")).unwrap();
            config.set_str("submodule.my-sub.ignore", "all").unwrap();
        }

        let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
        let file = status
            .files
            .iter()
            .find(|entry| entry.path == Path::new("other.txt"))
            .expect("unrelated changes must remain visible when a submodule is replaced");
        assert_eq!(file.status, FileStatus::Modified);
        assert!(file.unstaged);
        assert!(!file.staged);
        assert!(status.is_dirty);
        if ignore_all {
            assert!(!status.has_dirty_submodules);
        }
    }
}

#[test]
fn test_dirty_submodule_with_real_git_submodule() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    // Verify: clean state should show has_submodules but no dirty submodules
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_submodules);
    assert!(!status.has_dirty_submodules);
    assert!(status.submodules.is_empty());

    // Now make the submodule dirty by modifying a file inside it
    let sub_workdir = tmp.path().join("my-sub");
    fs::write(sub_workdir.join("lib.rs"), "fn hello() { /* changed */ }").unwrap();

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_submodules);
    assert!(status.has_dirty_submodules);
    assert_eq!(status.file_count_lower_bound, 1);
    assert!(!status.submodules.is_empty());

    let sub_info = &status.submodules[0];
    assert_eq!(sub_info.path, Path::new("my-sub"));
    assert_eq!(sub_info.state, Some(SubmoduleState::Dirty));

    // Verify the file entry is annotated
    let file_entry = status.files.iter().find(|f| f.path == Path::new("my-sub"));
    assert!(file_entry.is_some());
    let file_entry = file_entry.unwrap();
    assert!(file_entry.is_submodule);
    assert_eq!(file_entry.submodule_state, Some(SubmoduleState::Dirty));
}

#[test]
fn test_ignore_dirty_subs_hides_submodule_state() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    // Make the submodule dirty
    fs::write(tmp.path().join("my-sub/lib.rs"), "fn changed() {}").unwrap();

    // With ignore_dirty_subs = true, submodule state should be hidden
    let status = query_status(
        tmp.path(),
        &SubmoduleConfig {
            ignore_dirty: true,
            warn_unpushed: false,
        },
    )
    .unwrap();
    assert!(status.has_submodules); // .gitmodules still exists
    assert!(!status.has_dirty_submodules);
    assert!(status.submodules.is_empty());
    // No submodule-annotated entries
    assert!(!status.files.iter().any(|f| f.is_submodule));
}

#[test]
fn test_submodule_modified_pointer() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    add_unpushed_commit_in_sub(tmp.path(), "my-sub");

    // Now the submodule pointer has changed (HEAD in submodule != recorded in parent)
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_submodules);
    assert!(status.has_dirty_submodules);
    assert!(!status.submodules.is_empty());

    let sub_info = &status.submodules[0];
    assert_eq!(sub_info.path, Path::new("my-sub"));
    // Could be Modified or Dirty depending on exact git state
    assert!(
        sub_info.state == Some(SubmoduleState::Modified)
            || sub_info.state == Some(SubmoduleState::Dirty),
        "expected Modified or Dirty, got {:?}",
        sub_info.state
    );

    // Verify OIDs are populated
    assert!(sub_info.head_oid.is_some());
    assert!(sub_info.workdir_oid.is_some());
    assert_ne!(sub_info.head_oid, sub_info.workdir_oid);
}

#[test]
fn test_clean_submodule_not_reported() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    // Without any modifications, the submodule should be clean
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_submodules);
    assert!(!status.has_dirty_submodules);
    assert!(status.submodules.is_empty());
    assert!(!status.files.iter().any(|f| f.is_submodule));
}

#[test]
fn test_dirty_submodule_makes_repo_dirty() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    // Start clean
    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(!status.is_dirty);

    // Make submodule dirty
    fs::write(tmp.path().join("my-sub/lib.rs"), "dirty").unwrap();

    // Now repo should be dirty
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
    // Freshly cloned via `git submodule add` — recorded oid is on origin.
    assert!(!status.has_unpushed_submodules);
}

#[test]
fn test_dirty_submodule_warn_fields_stay_clean() {
    // A workdir-dirty submodule should not trigger warn fields — only
    // pointer changes / unpushed commits matter for "you owe a push".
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
    // With warn_unpushed=false, dirty subs still surface but warn fields stay zero.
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
    // When both flags are off, the loop body is skipped — fast path.
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    fs::write(tmp.path().join("my-sub/lib.rs"), "dirty").unwrap();

    let cfg = SubmoduleConfig {
        ignore_dirty: true,
        warn_unpushed: false,
    };
    let status = query_status(tmp.path(), &cfg).unwrap();
    assert!(status.has_submodules); // .gitmodules still exists
    assert!(!status.has_dirty_submodules);
    assert!(!status.has_unpushed_submodules);
    assert!(status.submodules.is_empty());
}

#[test]
fn missing_submodule_worktree_has_no_push_warning() {
    // A missing checkout is deleted rather than uninitialized in libgit2.
    // Status queries must still succeed without inventing a push warning.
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
    // Reproduce the footgun: commit in submodule (not on remote), then
    // `git add my-sub` in parent — staging an oid that no remote can resolve.
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    let unpushed = add_unpushed_commit_in_sub(tmp.path(), "my-sub");

    // Stage the new submodule pointer in the parent's index.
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

    // The file row should also surface the warn fields.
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
    // Same setup as the previous test, but with warn_unpushed=false the
    // warn fields must stay zero even though the pointer is unreachable.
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
    // The submodule's local branch advances past its upstream remote ref;
    // the parent's recorded oid is unchanged (still reachable on origin),
    // so unpushed_commits>0 with pointer_unreachable=false.
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();

    // Find the cloned submodule's default remote branch name. After
    // `git submodule add`, the inner repo has a `refs/remotes/origin/<branch>`
    // ref. Use it to set up a local tracking branch.
    let sub_dir = tmp.path().join("my-sub");
    let inner = Repository::open(&sub_dir).unwrap();
    let mut remote_branch: Option<String> = None;
    if let Ok(branches) = inner.branches(Some(git2::BranchType::Remote)) {
        for (b, _) in branches.flatten() {
            if let Ok(Some(name)) = b.name()
                && let Some(stripped) = name.strip_prefix("origin/")
                && stripped != "HEAD"
            {
                remote_branch = Some(stripped.to_string());
                break;
            }
        }
    }
    let branch = remote_branch.expect("submodule should have an origin/<branch> ref");

    // Create a local tracking branch pointing at HEAD and set its upstream.
    let remote_ref = inner
        .find_reference(&format!("refs/remotes/origin/{}", branch))
        .unwrap();
    let remote_oid = remote_ref.target().unwrap();
    let remote_commit = inner.find_commit(remote_oid).unwrap();
    let mut local_branch = inner
        .find_branch(&branch, git2::BranchType::Local)
        .or_else(|_| inner.branch(&branch, &remote_commit, false))
        .unwrap();
    local_branch
        .set_upstream(Some(&format!("origin/{}", branch)))
        .unwrap();
    inner.set_head(&format!("refs/heads/{}", branch)).unwrap();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    inner.checkout_head(Some(&mut checkout)).unwrap();

    // Add an unpushed commit (local branch advances past origin/<branch>).
    add_unpushed_commit_in_sub(tmp.path(), "my-sub");

    // The parent has not staged a new pointer, so its recorded oid is
    // still the prior commit — present on origin.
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
        "parent's pointer is unchanged and on origin — should be reachable"
    );
}

#[test]
fn test_detached_head_at_remote_oid_no_warn() {
    let (tmp, _sub_source, _sub_repo) = init_repo_with_submodule();
    let inner = Repository::open(tmp.path().join("my-sub")).unwrap();
    let oid = inner.head().unwrap().target().unwrap();
    inner.set_head_detached(oid).unwrap();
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
    let inner = Repository::open(&sub_dir).unwrap();

    let a = inner.head().unwrap().peel_to_commit().unwrap().id();
    inner
        .reference("refs/remotes/origin/main", a, true, "test setup")
        .unwrap();
    inner
        .reference_symbolic(
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
            true,
            "test setup",
        )
        .unwrap();

    let b = add_commit_on_head(&inner, "feature.rs", "fn f() {}");
    inner.set_head_detached(b).unwrap();
    inner
        .reference("refs/remotes/origin/feature", b, true, "test setup")
        .unwrap();

    // Stage the parent's pointer at B (the submodule's current HEAD).
    stage_submodule_pointer(tmp.path(), "my-sub");

    // A declared target replaces the default even when the target is missing.
    let mut modules = git2::Config::open(&tmp.path().join(".gitmodules")).unwrap();
    let parent = Repository::open(tmp.path()).unwrap();
    parent
        .reference(
            "refs/heads/feature",
            parent.head().unwrap().target().unwrap(),
            true,
            "test setup",
        )
        .unwrap();
    parent.set_head("refs/heads/feature").unwrap();
    for (branch, needs_merge) in [
        (None, true),
        (Some("feature"), false),
        (Some("."), false),
        (Some("main"), true),
        (Some("missing"), false),
    ] {
        if let Some(branch) = branch {
            modules.set_str("submodule.my-sub.branch", branch).unwrap();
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

    inner
        .find_reference("refs/remotes/origin/feature")
        .unwrap()
        .delete()
        .unwrap();
    modules
        .set_str("submodule.my-sub.branch", "feature")
        .unwrap();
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
    let inner = Repository::open(&sub_dir).unwrap();
    let a = inner.head().unwrap().peel_to_commit().unwrap().id();
    // Default branch points at the very commit the parent pins.
    inner
        .reference("refs/remotes/origin/main", a, true, "test setup")
        .unwrap();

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
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    let pointer = head.id();
    let mut sub_tree = repo.treebuilder(None).unwrap();
    sub_tree.insert("sub", pointer, 0o160000).unwrap();
    let dir_oid = sub_tree.write().unwrap();
    let mut root_tree = repo.treebuilder(None).unwrap();
    root_tree.insert("top", pointer, 0o160000).unwrap();
    root_tree.insert("dir", dir_oid, 0o040000).unwrap();
    let tree = repo.find_tree(root_tree.write().unwrap()).unwrap();
    let sig = git2::Signature::now("Test", "test@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "gitlinks", &tree, &[&head])
        .unwrap();

    // Configure diff.ignoreSubmodules=all, delete `top`, and replace `dir` with a file.
    repo.config()
        .unwrap()
        .set_str("diff.ignoreSubmodules", "all")
        .unwrap();
    let blob = repo.blob(b"file replacing dir").unwrap();
    let mut index = repo.index().unwrap();
    index.clear().unwrap();
    index
        .add(&git2::IndexEntry {
            ctime: git2::IndexTime::new(0, 0),
            mtime: git2::IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: 0o100644,
            uid: 0,
            gid: 0,
            file_size: 18,
            id: blob,
            flags: 0,
            flags_extended: 0,
            path: b"dir".to_vec(),
        })
        .unwrap();
    index.write().unwrap();

    let regs = submodule_registrations(&repo).unwrap();
    let paths: Vec<PathBuf> = regs.into_iter().map(|r| r.path).collect();
    assert!(paths.contains(&PathBuf::from("top")), "got: {paths:?}");
    assert!(paths.contains(&PathBuf::from("dir/sub")), "got: {paths:?}");
}

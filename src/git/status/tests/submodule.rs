use super::super::*;
use super::test_support::*;
use crate::git::ObjectId;
use crate::git::test_fixture::{TestRepo, set_config_file};
use gix::bstr::BString;
use gix::index::entry::Mode;
use gix::objs::tree::EntryKind;
use std::{fs, path::Path};

#[test]
fn relative_dot_submodule_paths_remain_readable() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    set_config_file(
        &tmp.path().join(".gitmodules"),
        "submodule",
        Some("my-sub"),
        "path",
        "./my-sub",
    );
    query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
}

#[test]
fn metadata_registrations_keep_head_index_and_conflict_stages_distinct() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    let repo = TestRepo::open(tmp.path());
    let original = repo.index_entry_oid("my-sub", 0).unwrap();
    let staged = add_unpushed_commit_in_sub(tmp.path(), "my-sub");
    stage_submodule_pointer(tmp.path(), "my-sub");
    repo.stage_entry("index-only", Mode::COMMIT, staged, 0);
    let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
    let registrations = super::submodule::submodule_registrations(&gix_repo).unwrap();
    let module = registrations
        .iter()
        .find(|module| module.path == Path::new("my-sub"))
        .unwrap();
    assert_eq!(module.head_oid, Some(original));
    assert_eq!(module.index_oid, Some(staged));
    repo.remove_from_index("my-sub");
    for stage in [1u8, 2, 3] {
        repo.stage_entry("conflict-only", Mode::COMMIT, staged, stage);
    }
    let gix_fresh = crate::git::open_gix(tmp.path()).unwrap();
    let registrations = super::submodule::submodule_registrations(&gix_fresh).unwrap();
    assert!(
        !registrations
            .iter()
            .any(|module| module.path == Path::new("conflict-only"))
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
        let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
        assert!(
            super::submodule::submodule_registrations(&gix_repo).is_err(),
            "{config}"
        );
    }
}

/// Expected registration rows: (name, path, ignore, has HEAD gitlink, has index gitlink).
type Row = (
    &'static str,
    &'static str,
    super::super::submodule::SubmoduleIgnore,
    bool,
    bool,
);

#[test]
fn metadata_registrations_parse_gitmodules_variants_without_inspecting_checkouts() {
    use super::super::submodule::SubmoduleIgnore::{All, Dirty, None as Unset, Untracked};

    // Values match libgit2's `Repository::submodules()` for the same inputs.
    for ignore_case in [false, true] {
        let default_row: Row = ("my-sub", "my-sub", Unset, true, true);
        let cases: Vec<(Option<&str>, Vec<Row>)> = vec![
            (None, vec![default_row]),
            (Some(""), vec![default_row]),
            (
                Some("[submodule \"my-sub\"]\nurl = source\n"),
                vec![default_row],
            ),
            (
                Some("[submodule \"alias.with.dots\"]\npath = my-sub\nignore = untracked\n"),
                vec![("alias.with.dots", "my-sub", Untracked, true, true)],
            ),
            (
                Some("[submodule \"my-sub\"]\npath = -option\nunknown = value\n"),
                vec![default_row],
            ),
            (
                Some("[submodule \"url-only\"]\nurl = source\n"),
                vec![default_row, ("url-only", "url-only", Unset, false, false)],
            ),
            (
                Some("[submodule \"case-alias\"]\npath = MY-SUB\n"),
                vec![
                    ("case-alias", "MY-SUB", Unset, false, ignore_case),
                    default_row,
                ],
            ),
            (
                Some("[submodule \"my-sub\"]\npath = ./my-sub\n"),
                vec![("my-sub", "./my-sub", Unset, false, false)],
            ),
            (
                Some("[include]\npath = included.config\n"),
                vec![("included", "my-sub", Unset, true, true)],
            ),
            (
                Some("[submodule \"alias\"]\npath = my-sub\npath = -option\n"),
                vec![("alias", "alias", Unset, false, false)],
            ),
            (
                Some(
                    "[submodule \"my-sub\"]\nignore = invalid\nignore = dirty\nupdate = invalid\nupdate = checkout\nfetchRecurseSubmodules = invalid\nfetchRecurseSubmodules = on-demand\n",
                ),
                vec![("my-sub", "my-sub", Dirty, true, true)],
            ),
            (
                Some("[submodule \"my-sub\"]\nignore\nupdate\nfetchRecurseSubmodules\n"),
                vec![default_row],
            ),
            (
                Some(
                    "[submodule \"my-sub\"]\nignore = true\nupdate = merge\nfetchRecurseSubmodules = on-demand\n",
                ),
                vec![("my-sub", "my-sub", All, true, true)],
            ),
        ];

        for (config, expected_rows) in cases {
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
            let repo = TestRepo::open(tmp.path());
            let recorded = repo.index_entry_oid("my-sub", 0).unwrap();
            repo.set_config_bool("core", None, "ignorecase", ignore_case);

            let mut expected: Vec<_> = expected_rows
                .into_iter()
                .map(|(name, path, ignore, head, index)| {
                    (
                        name.as_bytes().to_vec(),
                        PathBuf::from(path),
                        ignore,
                        head.then_some(recorded),
                        index.then_some(recorded),
                    )
                })
                .collect();
            let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
            let mut observed: Vec<_> = super::submodule::submodule_registrations(&gix_repo)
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
                .collect();
            expected.sort_by(|a, b| a.0.cmp(&b.0));
            observed.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!(observed, expected, "{config:?}, ignorecase={ignore_case}");
        }
    }
}

#[test]
fn corrupt_child_index_is_reported_instead_of_a_clean_child_observation() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    let child = TestRepo::open(&tmp.path().join("my-sub"));
    fs::write(child.git_dir().join("index"), b"not a Git index").unwrap();
    let error = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap_err();
    assert!(error.to_string().to_lowercase().contains("index"));
}

#[test]
fn direct_child_observations_match_git_submodule_ignore_modes() {
    use super::super::submodule::{SubmoduleIgnore, SubmoduleStatusFlags as F};

    for scenario in [
        "clean",
        "untracked",
        "working",
        "staged",
        "pointer",
        "mixed",
    ] {
        let (tmp, _source, _child) = init_repo_with_submodule();
        let parent = TestRepo::open(tmp.path());
        let child = TestRepo::open(&tmp.path().join("my-sub"));
        let recorded = parent.index_entry_oid("my-sub", 0).unwrap();
        if matches!(scenario, "pointer" | "mixed") {
            add_commit_on_head(&child, "committed.rs", "committed change");
        }
        if scenario == "untracked" {
            fs::write(tmp.path().join("my-sub/new.rs"), "untracked").unwrap();
        }
        if matches!(scenario, "working" | "staged" | "mixed") {
            fs::write(tmp.path().join("my-sub/lib.rs"), "changed").unwrap();
            if matches!(scenario, "staged" | "mixed") {
                child.stage_path(Path::new("lib.rs"));
            }
        }
        let gix_child = crate::git::open_gix(&tmp.path().join("my-sub")).unwrap();
        let base_flags = match scenario {
            "clean" => F::empty(),
            "untracked" => F::WD_UNTRACKED,
            "working" => F::WD_WD_MODIFIED,
            "staged" => F::WD_INDEX_MODIFIED,
            "pointer" => F::WD_MODIFIED,
            "mixed" => F::WD_MODIFIED | F::WD_INDEX_MODIFIED,
            _ => unreachable!(),
        };
        for gix_ignore in [
            SubmoduleIgnore::None,
            SubmoduleIgnore::Untracked,
            SubmoduleIgnore::Dirty,
            SubmoduleIgnore::All,
        ] {
            let expected = match gix_ignore {
                SubmoduleIgnore::None | SubmoduleIgnore::Unspecified => base_flags,
                SubmoduleIgnore::Untracked => base_flags - F::WD_UNTRACKED,
                SubmoduleIgnore::Dirty => {
                    base_flags & (F::WD_ADDED | F::WD_DELETED | F::WD_MODIFIED)
                }
                SubmoduleIgnore::All => F::empty(),
            };
            let observed =
                super::super::submodule::observe_child(&gix_child, Some(recorded), gix_ignore)
                    .unwrap();
            assert_eq!(observed.status, expected, "{scenario} {gix_ignore:?}");
            assert_eq!(observed.head_oid, child.head_oid());
        }
    }
}

#[test]
fn ignored_submodule_addition_keeps_staged_and_working_type_change() {
    let (tmp, _source, _child) = init_repo_with_submodule();
    let repo = TestRepo::open(tmp.path());
    let oid = repo.index_entry_oid("my-sub", 0).unwrap();
    repo.stage_entry("new-sub", Mode::COMMIT, oid, 0);
    fs::write(tmp.path().join("new-sub"), "replacement file").unwrap();
    let config = SubmoduleConfig {
        ignore_dirty: true,
        warn_unpushed: false,
    };
    let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
    let records = serde_json::to_value(collect_changes(&gix_repo, &config, 100).unwrap()).unwrap();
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
        let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
        let candidates = submodule_candidate_paths(&gix_repo).unwrap();
        assert!(candidates.contains(&Path::new("my-sub").to_path_buf()));
        if let Some(extra) = extra {
            assert!(candidates.contains(&Path::new(extra).to_path_buf()));
        }
        for module in super::submodule::submodule_registrations(&gix_repo).unwrap() {
            assert!(candidates.contains(&module.path), "{config}");
        }
        fs::remove_file(tmp.path().join(".gitmodules")).unwrap();
        assert!(
            submodule_candidate_paths(&gix_repo)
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
    let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
    let error = submodule_candidate_paths(&gix_repo).unwrap_err();
    assert!(error.message().contains("no value"));
}

#[cfg(unix)]
#[test]
fn submodule_candidates_preserve_native_paths_and_unrelated_tree_names() {
    use std::os::unix::ffi::OsStrExt;
    let (tmp, _source, _child) = init_repo_with_submodule();
    let repo = TestRepo::open(tmp.path());
    let parent = repo.head_oid().unwrap();
    let my_sub_oid = repo.index_entry_oid("my-sub", 0).unwrap();
    let gitmodules_oid = repo.index_entry_oid(".gitmodules", 0).unwrap();
    let file_oid = repo.write_blob(b"ordinary file");
    let dir_tree = repo.write_tree(&[("file", EntryKind::Blob, file_oid)]);
    let mut root_entries = vec![
        gix::objs::tree::Entry {
            mode: EntryKind::Blob.into(),
            filename: BString::from(".gitmodules"),
            oid: gitmodules_oid.to_gix(),
        },
        gix::objs::tree::Entry {
            mode: EntryKind::Commit.into(),
            filename: BString::from("my-sub"),
            oid: my_sub_oid.to_gix(),
        },
        gix::objs::tree::Entry {
            mode: EntryKind::Tree.into(),
            filename: BString::from(b"directory-\xff".as_slice()),
            oid: dir_tree.to_gix(),
        },
        gix::objs::tree::Entry {
            mode: EntryKind::Commit.into(),
            filename: BString::from(b"module-\xfe".as_slice()),
            oid: my_sub_oid.to_gix(),
        },
    ];
    root_entries.sort();
    let root_tree = ObjectId::from(
        repo.gix()
            .write_object(&gix::objs::Tree {
                entries: root_entries,
            })
            .unwrap()
            .detach(),
    );
    repo.commit_tree(Some("HEAD"), "Native paths", root_tree, &[parent]);
    let mut config = fs::read(tmp.path().join(".gitmodules")).unwrap();
    config.extend_from_slice(b"\n[submodule \"native\"]\npath = configured-\xfd\n");
    fs::write(tmp.path().join(".gitmodules"), config).unwrap();
    let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
    let paths = submodule_candidate_paths(&gix_repo).unwrap();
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
    let gix_repo = crate::git::open_gix(tmp.path()).unwrap();
    assert_eq!(
        submodule_candidate_paths(&gix_repo).unwrap(),
        vec![Path::new("my-sub").to_path_buf()]
    );
    let registrations = super::submodule::submodule_registrations(&gix_repo).unwrap();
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
        let parent = TestRepo::open(tmp.path());
        parent.commit_file("other.txt", "original\n", "Track unrelated file");
        fs::write(tmp.path().join("other.txt"), "changed\n").unwrap();
        fs::remove_dir_all(tmp.path().join("my-sub")).unwrap();
        std::os::unix::fs::symlink(&destination, tmp.path().join("my-sub")).unwrap();
        if ignore_all {
            set_config_file(
                &tmp.path().join(".gitmodules"),
                "submodule",
                Some("my-sub"),
                "ignore",
                "all",
            );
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

    let status = query_status(tmp.path(), &SubmoduleConfig::default()).unwrap();
    assert!(status.has_submodules);
    assert!(!status.has_dirty_submodules);
    assert!(status.submodules.is_empty());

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

    let file_entry = status.files.iter().find(|f| f.path == Path::new("my-sub"));
    assert!(file_entry.is_some());
    let file_entry = file_entry.unwrap();
    assert!(file_entry.is_submodule);
    assert_eq!(file_entry.submodule_state, Some(SubmoduleState::Dirty));
}

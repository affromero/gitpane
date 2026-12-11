use std::fs;
use std::path::Path;

use git2::{IndexEntry, IndexTime, Oid, Repository};
use tempfile::TempDir;

use super::{
    FileStatusFlags, GixHead, INVALID_HEAD_PLACEHOLDER, StatusFileError, WorktreeScanOptions,
    collect_index_changes_gix, collect_worktree_changes_gix, raw_head_is_invalid_placeholder,
    read_head_gix, status_file_gix,
};

fn init_repo() -> (TempDir, Repository) {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(dir.path()).unwrap();
    (dir, repo)
}

fn write_head(repo: &Repository, content: &str) {
    fs::write(repo.path().join("HEAD"), content).unwrap();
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
    let mut index = repo.index().unwrap();
    let gitlink = IndexEntry {
        ctime: IndexTime::new(0, 0),
        mtime: IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: 0o160000,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: Oid::from_str("1111111111111111111111111111111111111111").unwrap(),
        flags: 0,
        flags_extended: 0,
        path: b"sub".to_vec(),
    };
    index.add(&gitlink).unwrap();
    index.write().unwrap();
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
        repo.config()
            .unwrap()
            .set_bool("core.filemode", filemode)
            .unwrap();
        let typechanged = collect(true);
        assert_eq!(typechanged.len(), 1);
        assert_eq!(typechanged[0].0, b"sub");
        assert!(typechanged[0].1.contains(FileStatusFlags::INDEX_NEW));
        assert!(typechanged[0].1.contains(FileStatusFlags::WT_TYPECHANGE));
    }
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

    let mut index = repo.index().unwrap();
    for path in [
        "staged.txt",
        "staged_mod.txt",
        "staged_del.txt",
        "docs/file[1].txt",
    ] {
        index.add_path(Path::new(path)).unwrap();
    }
    index.write().unwrap();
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
    let second = Repository::open(root).unwrap();
    let mut second_index = second.index().unwrap();
    second_index.add_path(Path::new("later.txt")).unwrap();
    second_index.write().unwrap();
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

use std::fs;
use std::path::Path;

use git2::{ErrorCode, IndexEntry, IndexTime, Oid, Repository, Status, StatusShow};
use tempfile::TempDir;

use super::{
    UnbornStatusOptions, for_each_unborn_status, is_invalid_head_placeholder, resolve_head,
    status_file,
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
    let (_dir, repo) = init_repo();
    assert!(!is_invalid_head_placeholder(&repo));
    assert!(resolve_head(&repo).unwrap().is_none());

    for raw in ["ref: refs/heads/.invalid\n", "ref: refs/heads/.invalid\r\n"] {
        write_head(&repo, raw);
        assert!(is_invalid_head_placeholder(&repo));
        assert!(resolve_head(&repo).unwrap().is_none());
    }

    write_head(&repo, "ref: refs/heads/..bad\n");
    assert!(!is_invalid_head_placeholder(&repo));
    assert_eq!(
        resolve_head(&repo).err().unwrap().code(),
        ErrorCode::InvalidSpec
    );
}

#[test]
fn status_file_on_placeholder_head_matches_unborn_branch_semantics() {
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

    let cases = [
        "untracked.txt",
        "dir/nested.txt",
        "ignored.log",
        "ign/hidden.txt",
        "staged.txt",
        "staged_mod.txt",
        "staged_del.txt",
        "docs/file[1].txt",
    ];
    let expected: Vec<Status> = cases
        .iter()
        .map(|path| repo.status_file(Path::new(path)).unwrap())
        .collect();
    let expected_missing = repo
        .status_file(Path::new("absent.txt"))
        .unwrap_err()
        .code();
    let expected_dir = repo.status_file(Path::new("dir")).unwrap_err().code();
    assert_eq!(expected_missing, ErrorCode::NotFound);
    assert_eq!(expected_dir, ErrorCode::Ambiguous);

    write_head(&repo, "ref: refs/heads/.invalid\n");
    assert_eq!(
        repo.status_file(Path::new("staged.txt"))
            .unwrap_err()
            .code(),
        ErrorCode::InvalidSpec
    );

    for (path, want) in cases.iter().zip(expected) {
        assert_eq!(
            status_file(&repo, Path::new(path)).unwrap(),
            want,
            "mismatch for {path}"
        );
    }
    assert_eq!(
        status_file(&repo, Path::new("absent.txt"))
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    assert_eq!(
        status_file(&repo, Path::new("dir")).unwrap_err().code(),
        ErrorCode::Ambiguous
    );

    // Refreshing the index from disk must reflect changes made by another handle.
    fs::write(root.join("later.txt"), "later\n").unwrap();
    assert_eq!(
        status_file(&repo, Path::new("later.txt")).unwrap(),
        Status::WT_NEW
    );
    let second = Repository::open(root).unwrap();
    let mut second_index = second.index().unwrap();
    second_index.add_path(Path::new("later.txt")).unwrap();
    second_index.write().unwrap();
    assert_eq!(
        status_file(&repo, Path::new("later.txt")).unwrap(),
        Status::INDEX_NEW
    );

    // Genuinely malformed HEAD must still fail with InvalidSpec.
    write_head(&repo, "ref: refs/heads/..bad\n");
    assert_eq!(
        status_file(&repo, Path::new("staged.txt"))
            .unwrap_err()
            .code(),
        ErrorCode::InvalidSpec
    );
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
        let mut out = Vec::new();
        let options = UnbornStatusOptions {
            show: StatusShow::IndexAndWorkdir,
            exclude_submodules,
            include_untracked: true,
            recurse_untracked_dirs: true,
            include_ignored: false,
            recurse_ignored_dirs: false,
            include_unmodified: false,
            disable_pathspec_match: false,
            pathspecs: &[],
        };
        for_each_unborn_status::<git2::Error, _>(&repo, &index, &options, |status, h2i, i2w| {
            let path = i2w
                .or(h2i)
                .and_then(|d| d.new_file().path().map(Path::to_path_buf))
                .unwrap();
            out.push((path, status));
            Ok(())
        })
        .unwrap();
        out
    };

    // Pure staged gitlink with missing workdir is excluded when exclude_submodules=true.
    assert!(collect(true).is_empty());
    let included = collect(false);
    assert_eq!(included.len(), 1);
    assert_eq!(included[0].0, Path::new("sub"));
    assert!(included[0].1.is_index_new());

    // Replacing the gitlink with a regular file is a typechange and stays visible,
    // including when core.filemode is false (Windows default) where libgit2 emits
    // raw mode 0o100000 for the replacement file.
    fs::write(root.join("sub"), "regular file\n").unwrap();
    for filemode in [true, false] {
        repo.config()
            .unwrap()
            .set_bool("core.filemode", filemode)
            .unwrap();
        let typechanged = collect(true);
        assert_eq!(typechanged.len(), 1);
        assert_eq!(typechanged[0].0, Path::new("sub"));
        assert!(typechanged[0].1.is_index_new());
        assert!(typechanged[0].1.is_wt_typechange());
    }
}

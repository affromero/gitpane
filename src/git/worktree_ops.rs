use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path};

pub(crate) fn create_arguments(branch: &str, path: &Path) -> Vec<String> {
    vec![
        "worktree".into(),
        "add".into(),
        "-b".into(),
        branch.into(),
        "--".into(),
        crate::repo_id::boundary_path(path)
            .to_string_lossy()
            .into_owned(),
    ]
}

pub(crate) fn remove_arguments(path: &Path) -> Vec<String> {
    vec![
        "worktree".into(),
        "remove".into(),
        "--".into(),
        crate::repo_id::boundary_path(path)
            .to_string_lossy()
            .into_owned(),
    ]
}

/// Remove a single verified worktree admin directory (`<common_dir>/worktrees/<name>`)
/// without running `git worktree prune` or pruning sibling worktree registrations.
///
/// Rejects path traversal, separators, symlinks/junctions at `worktrees` or
/// `worktrees/<name>`, and locked worktrees (including dangling `locked` symlinks).
pub(crate) fn prune_admin_dir(common_dir: &Path, name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.contains('\0')
        || name.contains('/')
        || name.contains('\\')
        || !matches!(
            Path::new(name).components().collect::<Vec<_>>().as_slice(),
            [Component::Normal(component)] if *component == OsStr::new(name)
        )
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "worktree name must be a single path component",
        ));
    }

    let worktrees_dir = common_dir.join("worktrees");
    let worktrees_meta = std::fs::symlink_metadata(&worktrees_dir)?;
    if !worktrees_meta.file_type().is_dir() || worktrees_meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "worktree metadata directory must not be a symlink",
        ));
    }

    let entry_dir = worktrees_dir.join(name);
    let entry_meta = std::fs::symlink_metadata(&entry_dir)?;
    if !entry_meta.file_type().is_dir() || entry_meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "worktree registration directory must not be a symlink",
        ));
    }

    match std::fs::symlink_metadata(entry_dir.join("locked")) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "worktree is locked and cannot be pruned",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    std::fs::remove_dir_all(&entry_dir)
}

#[cfg(test)]
mod tests {
    use super::prune_admin_dir;
    use std::io::ErrorKind;
    use tempfile::TempDir;

    #[test]
    fn prune_admin_dir_removes_only_target_and_keeps_siblings_and_parent() {
        let tmp = TempDir::new().unwrap();
        let common_dir = tmp.path().join(".git");
        let target = common_dir.join("worktrees/stale-one");
        let sibling = common_dir.join("worktrees/stale-two");
        std::fs::create_dir_all(target.join("logs")).unwrap();
        std::fs::write(target.join("HEAD"), "ref: refs/heads/stale-1\n").unwrap();
        std::fs::write(target.join("logs/HEAD"), "log\n").unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(sibling.join("HEAD"), "ref: refs/heads/stale-2\n").unwrap();

        prune_admin_dir(&common_dir, "stale-one").unwrap();

        assert!(!target.exists());
        assert!(sibling.join("HEAD").exists());
        assert!(common_dir.join("worktrees").is_dir());
    }

    #[test]
    fn prune_admin_dir_rejects_invalid_and_traversal_names() {
        let tmp = TempDir::new().unwrap();
        let common_dir = tmp.path().join(".git");
        std::fs::create_dir_all(common_dir.join("worktrees/foo")).unwrap();

        for bad in [
            "", ".", "..", "a/b", "a\\b", "foo/", "foo/.", "foo\\.", "foo\0bar",
        ] {
            let err = prune_admin_dir(&common_dir, bad).unwrap_err();
            assert_eq!(
                err.kind(),
                ErrorKind::InvalidInput,
                "expected InvalidInput for {bad:?}, got {err:?}"
            );
        }
        assert!(common_dir.join("worktrees/foo").is_dir());
    }

    #[test]
    fn prune_admin_dir_rejects_missing_and_locked_worktrees() {
        let tmp = TempDir::new().unwrap();
        let common_dir = tmp.path().join(".git");

        let missing_parent = prune_admin_dir(&common_dir, "absent").unwrap_err();
        assert_eq!(missing_parent.kind(), ErrorKind::NotFound);

        let entry = common_dir.join("worktrees/locked-wt");
        std::fs::create_dir_all(&entry).unwrap();

        let missing_entry = prune_admin_dir(&common_dir, "absent").unwrap_err();
        assert_eq!(missing_entry.kind(), ErrorKind::NotFound);

        std::fs::write(entry.join("locked"), "keep\n").unwrap();
        let locked_err = prune_admin_dir(&common_dir, "locked-wt").unwrap_err();
        assert_eq!(locked_err.kind(), ErrorKind::PermissionDenied);
        assert!(entry.exists());
    }

    #[cfg(unix)]
    #[test]
    fn prune_admin_dir_rejects_symlinks_and_does_not_follow_internal_symlinks() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let common_dir = tmp.path().join(".git");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let sentinel = outside.join("keep.txt");
        std::fs::write(&sentinel, "do not delete").unwrap();

        // Symlinked `worktrees` parent is rejected without touching target.
        std::fs::create_dir_all(&common_dir).unwrap();
        symlink(&outside, common_dir.join("worktrees")).unwrap();
        let err = prune_admin_dir(&common_dir, "any").unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
        assert!(sentinel.exists());
        std::fs::remove_file(common_dir.join("worktrees")).unwrap();

        // Symlinked `worktrees/<name>` is rejected without touching target.
        std::fs::create_dir_all(common_dir.join("worktrees")).unwrap();
        symlink(&outside, common_dir.join("worktrees/linked")).unwrap();
        let err = prune_admin_dir(&common_dir, "linked").unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
        assert!(sentinel.exists());
        std::fs::remove_file(common_dir.join("worktrees/linked")).unwrap();

        // Dangling `locked` symlink still prevents pruning.
        let locked_entry = common_dir.join("worktrees/dangling-lock");
        std::fs::create_dir_all(&locked_entry).unwrap();
        symlink(tmp.path().join("nowhere"), locked_entry.join("locked")).unwrap();
        let err = prune_admin_dir(&common_dir, "dangling-lock").unwrap_err();
        assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        assert!(locked_entry.exists());

        // Internal symlink inside admin dir is unlinked without deleting target.
        let internal = common_dir.join("worktrees/with-symlink");
        std::fs::create_dir_all(&internal).unwrap();
        symlink(&outside, internal.join("escape")).unwrap();
        prune_admin_dir(&common_dir, "with-symlink").unwrap();
        assert!(!internal.exists());
        assert!(sentinel.exists());
    }
}

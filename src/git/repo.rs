use std::path::Path;

/// Crate-owned handle to an opened Git repository, keeping `git2::Repository`
/// behind `src/git/` while subsystems migrate to `gix`.
pub(crate) struct RepoHandle {
    inner: git2::Repository,
}

impl RepoHandle {
    pub(crate) fn open(path: &Path) -> Result<Self, git2::Error> {
        Ok(Self {
            inner: git2::Repository::open(path)?,
        })
    }

    /// Path to the repository's `.git` directory (or per-worktree gitdir).
    pub(crate) fn git_dir(&self) -> &Path {
        self.inner.path()
    }

    /// Path to the shared common Git directory (equals `git_dir` for main repos).
    pub(crate) fn common_dir(&self) -> &Path {
        self.inner.commondir()
    }

    /// Working tree root, or `None` for bare repositories.
    pub(crate) fn workdir(&self) -> Option<&Path> {
        self.inner.workdir()
    }

    /// Transitional access to the underlying `git2::Repository` during migration.
    pub(crate) fn git2(&self) -> &git2::Repository {
        &self.inner
    }
}

impl From<git2::Repository> for RepoHandle {
    fn from(inner: git2::Repository) -> Self {
        Self { inner }
    }
}

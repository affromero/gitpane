use std::cell::OnceCell;
use std::path::Path;

/// Minimum object cache size for tree/commit diffs on an opened `gix::Repository`.
pub(crate) const MIN_OBJECT_CACHE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum object cache size for tree/commit diffs (clamps `gix`'s linear
/// `10 MiB / 10k tracked files` heuristic on huge monorepos).
pub(crate) const MAX_OBJECT_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// Build `gix::open::Options` matching `gitpane`'s repository-scoped contract:
/// loads user/system Git configuration for normal behavior (global excludes,
/// remote URLs, user defaults) while denying `GIT_*` environment overrides so
/// inherited hook variables cannot redirect repository operations.
pub(crate) fn gix_open_options() -> gix::open::Options {
    let mut permissions = gix::open::Permissions::all();
    permissions.env.git_prefix = gix::sec::Permission::Deny;
    permissions.env.objects = gix::sec::Permission::Deny;
    permissions.config.env = false;
    gix::open::Options::default()
        .permissions(permissions)
        .lossy_config(true)
}

/// Open a `gix::Repository` directly at `path` (without walking parent
/// directories and immune to inherited `GIT_*` environment variables).
pub(crate) fn open_gix(path: &Path) -> Result<gix::Repository, gix::Error> {
    gix::open_opts(path, gix_open_options())
}

/// Open a `gix::Repository` and configure a bounded in-memory object cache
/// suitable for revwalks and tree diffs.
pub(crate) fn open_gix_for_graph(path: &Path) -> Result<gix::Repository, gix::Error> {
    let mut repo = open_gix(path)?;
    configure_bounded_object_cache(&mut repo);
    Ok(repo)
}

/// Clamp `gix`'s object cache heuristic to `[MIN_OBJECT_CACHE_BYTES, MAX_OBJECT_CACHE_BYTES]`.
pub(crate) fn configure_bounded_object_cache(repo: &mut gix::Repository) {
    let size = repo
        .compute_object_cache_size_for_tree_diffs(&gix::index::State::new(repo.object_hash()))
        .clamp(MIN_OBJECT_CACHE_BYTES, MAX_OBJECT_CACHE_BYTES);
    repo.object_cache_size_if_unset(size);
}

/// Crate-owned handle to an opened Git repository, backed by `gix::Repository`
/// with lazy transitional `git2::Repository` access while subsystems migrate.
pub(crate) struct RepoHandle {
    gix: gix::Repository,
    git2: OnceCell<git2::Repository>,
}

impl RepoHandle {
    pub(crate) fn open(path: &Path) -> Result<Self, gix::Error> {
        let gix = open_gix(path)?;
        Ok(Self {
            gix,
            git2: OnceCell::new(),
        })
    }

    pub(crate) fn from_gix(gix: gix::Repository) -> Self {
        Self {
            gix,
            git2: OnceCell::new(),
        }
    }

    /// Underlying `gix::Repository` handle.
    pub(crate) fn gix(&self) -> &gix::Repository {
        &self.gix
    }

    /// Path to the repository's `.git` directory (or per-worktree gitdir).
    pub(crate) fn git_dir(&self) -> &Path {
        self.gix.git_dir()
    }

    /// Path to the shared common Git directory (equals `git_dir` for main repos).
    pub(crate) fn common_dir(&self) -> &Path {
        self.gix.common_dir()
    }

    /// Working tree root, or `None` for bare repositories.
    pub(crate) fn workdir(&self) -> Option<&Path> {
        self.gix.workdir()
    }

    /// Transitional access to `git2::Repository` for subsystems migrating in Phase 2.
    pub(crate) fn git2(&self) -> &git2::Repository {
        self.git2.get_or_init(|| {
            let target = self.gix.workdir().unwrap_or_else(|| self.gix.git_dir());
            git2::Repository::open(target)
                .expect("transitional git2 open should succeed for an opened SHA-1 repository")
        })
    }
}

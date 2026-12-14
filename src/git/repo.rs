use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

/// Minimum object cache size for tree/commit diffs on an opened `gix::Repository`.
pub(crate) const MIN_OBJECT_CACHE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum object cache size for tree/commit diffs (clamps `gix`'s linear
/// `10 MiB / 10k tracked files` heuristic on huge monorepos).
pub(crate) const MAX_OBJECT_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum number of `ThreadSafeRepository` instances retained across polls.
const MAX_CACHED_REPOS: usize = 64;

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Signal in-flight `gix` status scans to abort cleanly during app shutdown.
pub(crate) fn request_shutdown() {
    SHUTDOWN_REQUESTED.store(true, Ordering::Release);
}

/// Shared cancellation flag checked by in-flight `gix` worktree scans.
pub(crate) fn shutdown_flag() -> &'static AtomicBool {
    &SHUTDOWN_REQUESTED
}

/// Choose an APFS-safe worker thread cap for `gix` index-to-worktree scans.
///
/// On macOS, uncapped parallel `lstat` calls across concurrent repo polls hit
/// kernel vnode lock contention; capping threads keeps multi-repo polls faster
/// and prevents CPU spikes.
pub(crate) fn status_thread_limit(concurrent_poll: bool) -> Option<usize> {
    if cfg!(target_os = "macos") {
        Some(if concurrent_poll { 1 } else { 2 })
    } else if concurrent_poll {
        Some(2)
    } else {
        None
    }
}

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
        // Start with 4 pack-index slots (grows automatically via multiplier for
        // repos with many packs) instead of pre-allocating 32 slots per cached repo.
        .object_store_slots(gix::odb::store::init::Slots::AsNeededByDiskState {
            multiplier: 1.1,
            minimum: 4,
        })
        // Git compares index and file timestamps to the nanosecond on macOS
        // and Linux. gix defaults to whole seconds, which treats every file
        // written in the index's second as racy and re-hashes it each poll.
        .config_overrides(["gitoxide.core.useNsec=true"])
}

/// Open a `gix::Repository` directly at `path` (without walking parent
/// directories and immune to inherited `GIT_*` environment variables).
pub(crate) fn open_gix(path: &Path) -> Result<gix::Repository, gix::Error> {
    gix::open_opts(path, gix_open_options())
}

/// Open a `gix::Repository` via a bounded `ThreadSafeRepository` cache,
/// revalidating directory and config stat signatures so config edits or
/// replaced repositories always invalidate the cached entry.
pub(crate) fn open_gix_cached(path: &Path) -> Result<gix::Repository, gix::Error> {
    let Ok(canonical) = path.canonicalize() else {
        return open_gix(path);
    };
    let cache = repo_cache();
    let cached = cache
        .lock()
        .ok()
        .and_then(|guard| guard.entries.get(&canonical).cloned());
    if let Some(entry) = cached {
        if entry.signature_matches() {
            return Ok(entry.repo.to_thread_local());
        }
        if let Ok(mut guard) = cache.lock()
            && guard
                .entries
                .get(&canonical)
                .is_some_and(|current| Arc::ptr_eq(current, &entry))
        {
            guard.remove(&canonical);
        }
    }

    open_gix_cached_miss(path, canonical, cache)
}

#[inline(never)]
fn open_gix_cached_miss(
    path: &Path,
    canonical: PathBuf,
    cache: &Mutex<RepoCache>,
) -> Result<gix::Repository, gix::Error> {
    let opened = gix::ThreadSafeRepository::open_opts(path, gix_open_options())?;
    let local = opened.to_thread_local();
    let entry = Arc::new(CachedRepo {
        workdir_root: canonical.clone(),
        git_dir: local.git_dir().to_path_buf(),
        common_dir: local.common_dir().to_path_buf(),
        signature: RepoStatSignature::read(&canonical, local.git_dir(), local.common_dir()),
        repo: opened,
    });
    if let Ok(mut guard) = cache.lock() {
        guard.insert(canonical, entry);
    }
    Ok(local)
}

/// Open a `gix::Repository` and configure a bounded in-memory object cache
/// suitable for revwalks and tree diffs.
pub(crate) fn open_gix_for_graph(path: &Path) -> Result<gix::Repository, gix::Error> {
    let mut repo = open_gix_cached(path)?;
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

/// Read the repository's index file fresh from disk, returning an empty in-memory
/// index only when the index file does not exist yet (e.g. freshly initialized repo).
pub(crate) fn open_index_or_empty(repo: &gix::Repository) -> Result<gix::index::File, gix::Error> {
    match repo.open_index() {
        Ok(index) => Ok(index),
        Err(err)
            if err
                .downcast_any_ref::<gix::index::file::init::OpenError>()
                .is_some_and(|open_err| {
                    open_err.path == repo.index_path()
                        && open_err.source.kind() == std::io::ErrorKind::NotFound
                }) =>
        {
            Ok(gix::index::File::from_state(
                gix::index::State::new(repo.object_hash()),
                repo.index_path(),
            ))
        }
        Err(err) => Err(err),
    }
}

#[derive(Clone, PartialEq, Eq)]
struct FileStatStamp {
    exists: bool,
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl FileStatStamp {
    fn read(path: &Path) -> Self {
        match std::fs::symlink_metadata(path) {
            Ok(meta) => {
                #[cfg(unix)]
                use std::os::unix::fs::MetadataExt;
                Self {
                    exists: true,
                    len: meta.len(),
                    modified: meta.modified().ok(),
                    #[cfg(unix)]
                    dev: meta.dev(),
                    #[cfg(unix)]
                    ino: meta.ino(),
                    #[cfg(unix)]
                    ctime: meta.ctime(),
                    #[cfg(unix)]
                    ctime_nsec: meta.ctime_nsec(),
                }
            }
            Err(_) => Self {
                exists: false,
                len: 0,
                modified: None,
                #[cfg(unix)]
                dev: 0,
                #[cfg(unix)]
                ino: 0,
                #[cfg(unix)]
                ctime: 0,
                #[cfg(unix)]
                ctime_nsec: 0,
            },
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct RepoStatSignature {
    git_dir: FileStatStamp,
    common_dir: FileStatStamp,
    common_config: FileStatStamp,
    #[cfg(not(unix))]
    common_config_bytes: Option<Vec<u8>>,
    local_config: FileStatStamp,
    #[cfg(not(unix))]
    local_config_bytes: Option<Vec<u8>>,
    dot_git_entry: FileStatStamp,
}

#[cfg(not(unix))]
fn read_small_config(path: &Path, stamp: &FileStatStamp) -> Option<Vec<u8>> {
    const MAX_INLINE_CONFIG_BYTES: u64 = 64 * 1024;
    if !stamp.exists || stamp.len > MAX_INLINE_CONFIG_BYTES {
        return None;
    }
    std::fs::read(path).ok()
}

impl RepoStatSignature {
    fn read(workdir_root: &Path, git_dir: &Path, common_dir: &Path) -> Self {
        let common_config_path = common_dir.join("config");
        let local_config_path = git_dir.join("config.worktree");
        let common_config = FileStatStamp::read(&common_config_path);
        let local_config = FileStatStamp::read(&local_config_path);
        Self {
            git_dir: FileStatStamp::read(git_dir),
            common_dir: FileStatStamp::read(common_dir),
            #[cfg(not(unix))]
            common_config_bytes: read_small_config(&common_config_path, &common_config),
            common_config,
            #[cfg(not(unix))]
            local_config_bytes: read_small_config(&local_config_path, &local_config),
            local_config,
            dot_git_entry: FileStatStamp::read(&workdir_root.join(".git")),
        }
    }
}

struct CachedRepo {
    workdir_root: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    signature: RepoStatSignature,
    repo: gix::ThreadSafeRepository,
}

impl CachedRepo {
    fn signature_matches(&self) -> bool {
        self.signature.git_dir.exists
            && RepoStatSignature::read(&self.workdir_root, &self.git_dir, &self.common_dir)
                == self.signature
    }
}

#[derive(Default)]
struct RepoCache {
    entries: HashMap<PathBuf, Arc<CachedRepo>>,
    order: VecDeque<PathBuf>,
}

impl RepoCache {
    fn remove(&mut self, key: &Path) {
        self.entries.remove(key);
        self.order.retain(|item| item.as_path() != key);
    }

    fn insert(&mut self, key: PathBuf, value: Arc<CachedRepo>) {
        if self.entries.contains_key(&key) {
            self.remove(&key);
        }
        while self.entries.len() >= MAX_CACHED_REPOS {
            let Some(evicted) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&evicted);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
    }
}

fn repo_cache() -> &'static Mutex<RepoCache> {
    static CACHE: OnceLock<Mutex<RepoCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(RepoCache::default()))
}

/// Crate-owned handle to an opened Git repository, backed by `gix::Repository`.
pub(crate) struct RepoHandle {
    gix: gix::Repository,
}

impl RepoHandle {
    pub(crate) fn open(path: &Path) -> Result<Self, gix::Error> {
        let gix = open_gix(path)?;
        Ok(Self { gix })
    }

    pub(crate) fn from_gix(gix: gix::Repository) -> Self {
        Self { gix }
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
}

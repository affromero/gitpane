use ignore::WalkBuilder;
use notify::{Config, PathOp, RecommendedWatcher};
use notify_debouncer_full::{DebounceEventResult, Debouncer, NoCache, new_debouncer_opt};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use walkdir::WalkDir;

use crate::event::Event;

pub(crate) struct RepoWatcher {
    _debouncer: Debouncer<RecommendedWatcher, NoCache>,
}

/// The worktree owns its HEAD/index; refs and packed-refs belong to every
/// tracked worktree sharing the common directory. Resolve through gix so
/// gitdir pointer files, symlinks, and bare repositories use the same routing.
#[derive(Debug)]
struct RepoMetadata {
    owner: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
}

impl RepoMetadata {
    fn resolve(owner: &Path) -> Option<Self> {
        // Resolve git_dir and common_dir directly without opening a full
        // repository or parsing Git config on the watcher setup thread.
        let dot_git = owner.join(".git");
        let raw_git_dir = match std::fs::metadata(&dot_git) {
            Ok(meta) if meta.is_dir() => dot_git,
            Ok(meta) if meta.is_file() => gix::discover::path::from_gitdir_file(&dot_git).ok()?,
            _ => owner.to_path_buf(),
        };
        if !raw_git_dir.join("HEAD").is_file() {
            return None;
        }
        let git_dir = raw_git_dir.canonicalize().ok()?;
        let common_dir =
            match gix::discover::path::from_plain_file_relative_to_file(&git_dir.join("commondir"))
            {
                Some(Ok(path)) => path.canonicalize().ok()?,
                Some(Err(_)) => return None,
                None => git_dir.clone(),
            };
        Some(Self {
            owner: owner.to_path_buf(),
            git_dir,
            common_dir,
        })
    }
}

fn is_shared_metadata(relative: &Path) -> bool {
    relative == Path::new("packed-refs") || relative.starts_with("refs")
}

fn is_private_metadata(relative: &Path) -> bool {
    matches!(
        relative.to_str(),
        Some("HEAD" | "index" | "MERGE_HEAD" | "REBASE_HEAD" | "COMMIT_EDITMSG")
    ) || is_shared_metadata(relative)
}

/// Pre-indexed path router for filesystem events. Normalizes every repo,
/// metadata directory, and root once at watcher construction so per-event
/// routing walks `changed_path.ancestors()` in O(path depth) with zero
/// per-event `HashSet` allocations and always attributes nested pinned repos
/// to the deepest matching checkout.
struct WatchRouter {
    git_dirs: HashMap<PathBuf, Vec<PathBuf>>,
    common_dirs: HashMap<PathBuf, Vec<PathBuf>>,
    repo_paths: HashMap<PathBuf, PathBuf>,
    root_dirs: HashSet<PathBuf>,
    exclude_set: Arc<HashSet<String>>,
}

impl WatchRouter {
    fn new(
        metadata: &[RepoMetadata],
        repo_paths: &[PathBuf],
        root_dirs: &[PathBuf],
        exclude_set: Arc<HashSet<String>>,
    ) -> Self {
        let mut git_dirs: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
        let mut common_dirs: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
        for repo in metadata {
            git_dirs
                .entry(crate::repo_id::boundary_path(&repo.git_dir).into_owned())
                .or_default()
                .push(repo.owner.clone());
            common_dirs
                .entry(crate::repo_id::boundary_path(&repo.common_dir).into_owned())
                .or_default()
                .push(repo.owner.clone());
        }
        let repo_map = repo_paths
            .iter()
            .map(|p| (crate::repo_id::boundary_path(p).into_owned(), p.clone()))
            .collect();
        let root_set = root_dirs
            .iter()
            .map(|r| crate::repo_id::boundary_path(r).into_owned())
            .collect();
        Self {
            git_dirs,
            common_dirs,
            repo_paths: repo_map,
            root_dirs: root_set,
            exclude_set,
        }
    }

    fn route(
        &self,
        changed_path: &Path,
        affected_repos: &mut HashSet<PathBuf>,
        roots_changed: &mut bool,
    ) {
        let changed = crate::repo_id::boundary_path(changed_path);

        // A linked worktree's metadata can live beneath another tracked repo.
        // Resolve metadata ownership before lexical routing, checking every
        // ancestor so a worktree git_dir nested inside a shared common_dir
        // evaluates both private and shared metadata rules.
        let mut inside_metadata = false;
        for ancestor in changed.ancestors() {
            if let Some(owners) = self.git_dirs.get(ancestor) {
                inside_metadata = true;
                if let Ok(relative) = changed.strip_prefix(ancestor)
                    && is_private_metadata(relative)
                {
                    affected_repos.extend(owners.iter().cloned());
                }
            }
            if let Some(owners) = self.common_dirs.get(ancestor) {
                inside_metadata = true;
                if let Ok(relative) = changed.strip_prefix(ancestor)
                    && is_shared_metadata(relative)
                {
                    affected_repos.extend(owners.iter().cloned());
                }
            }
        }
        if inside_metadata {
            return;
        }

        if is_excluded_or_noisy_git(changed.as_ref(), &self.exclude_set) {
            return;
        }

        // Bottom-up ancestor lookup matches the deepest tracked repo first, so
        // nested pinned submodules/repos route to themselves instead of their
        // parent regardless of `repo_paths` ordering.
        for ancestor in changed.ancestors() {
            if let Some(repo) = self.repo_paths.get(ancestor) {
                affected_repos.insert(repo.clone());
                return;
            }
        }

        if let Some(parent) = changed.parent()
            && self.root_dirs.contains(parent)
        {
            *roots_changed = true;
        }
    }
}

fn is_excluded_or_noisy_git(changed_path: &Path, exclude_set: &HashSet<String>) -> bool {
    // Skip events from excluded directories (node_modules, target, etc.).
    if changed_path
        .components()
        .any(|c| exclude_set.contains(c.as_os_str().to_string_lossy().as_ref()))
    {
        return true;
    }

    // Allow key .git/ files that change on commit/pull/checkout, but skip
    // noisy internals that cause feedback loops with in-process Git reads.
    if changed_path.components().any(|c| c.as_os_str() == ".git") {
        let name = changed_path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let is_meaningful = name == "HEAD"
            || name == "index"
            || name == "MERGE_HEAD"
            || name == "REBASE_HEAD"
            || name == "COMMIT_EDITMSG"
            || name == "packed-refs"
            || changed_path
                .components()
                .zip(changed_path.components().skip(1))
                .any(|(a, b)| a.as_os_str() == ".git" && b.as_os_str() == "refs");
        if !is_meaningful {
            return true;
        }
    }
    false
}

/// `Some` claims the event even when the owner set is empty: object/log noise
/// inside a real git directory must not fall through as a working-tree edit.
#[cfg(test)]
fn metadata_owners(changed: &Path, metadata: &[RepoMetadata]) -> Option<HashSet<PathBuf>> {
    let changed = crate::repo_id::boundary_path(changed);
    let mut inside_metadata = false;
    let mut owners = HashSet::new();
    for repo in metadata {
        if let Ok(relative) = changed.strip_prefix(crate::repo_id::boundary_path(&repo.git_dir)) {
            inside_metadata = true;
            if is_private_metadata(relative) {
                owners.insert(repo.owner.clone());
            }
        }
        if let Ok(relative) = changed.strip_prefix(crate::repo_id::boundary_path(&repo.common_dir))
        {
            inside_metadata = true;
            if is_shared_metadata(relative) {
                owners.insert(repo.owner.clone());
            }
        }
    }
    inside_metadata.then_some(owners)
}

/// How a single filesystem event is attributed.
#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
enum Classification {
    /// The change happened inside this known repo; emit `RepoChanged`.
    Repo(PathBuf),
    /// The change happened at the top level of a configured root dir but
    /// outside any known repo (e.g. a new clone). Emit `ReposRootChanged`.
    RootDir,
    /// Excluded, noise, or unrelated — drop.
    Ignore,
}

/// Pure routing logic, extracted so it can be unit-tested without a real
/// filesystem watcher.
#[cfg(test)]
fn classify(
    changed_path: &Path,
    repo_paths: &[PathBuf],
    root_dirs: &[PathBuf],
    exclude_set: &HashSet<String>,
) -> Classification {
    let changed_path = crate::repo_id::boundary_path(changed_path);
    if is_excluded_or_noisy_git(changed_path.as_ref(), exclude_set) {
        return Classification::Ignore;
    }

    // Inside a known repo? Prefer the deepest match so nested pinned repos win
    // over their enclosing parent regardless of slice order.
    let mut best_repo: Option<(&PathBuf, usize)> = None;
    for repo_path in repo_paths {
        let boundary = crate::repo_id::boundary_path(repo_path);
        if changed_path.starts_with(boundary.as_ref()) {
            let depth = boundary.components().count();
            if best_repo.is_none_or(|(_, best)| depth > best) {
                best_repo = Some((repo_path, depth));
            }
        }
    }
    if let Some((repo_path, _)) = best_repo {
        return Classification::Repo(repo_path.clone());
    }

    // Otherwise, treat as a root-level event only when the change is a direct
    // child of a configured root. This filters out the recursive event noise
    // macOS FSEvents delivers regardless of the requested watch depth and
    // limits the trigger to the depth-1 case where `discover_repos` will
    // actually find the new repo.
    for root in root_dirs {
        if let Some(parent) = changed_path.parent()
            && parent == crate::repo_id::boundary_path(root).as_ref()
        {
            return Classification::RootDir;
        }
    }

    Classification::Ignore
}

/// Pure decision: should the walk descend into / install a watch for this
/// entry? `depth == 0` is the repo root itself — always kept (even if its
/// name matches an exclude, the user explicitly tracks it). Symlinks are
/// never followed: a Wine prefix's `dosdevices/z:` -> `/` would otherwise
/// drag in restricted system paths like `/tmp/systemd-private-*`. The repo's
/// own `.git` directory is pruned here and re-watched selectively by
/// `watch_git_metadata`, so we never install watches across `.git/objects`.
fn should_keep_walk_entry(
    is_symlink: bool,
    depth: usize,
    name: Option<&str>,
    exclude_set: &HashSet<String>,
) -> bool {
    if is_symlink {
        return false;
    }
    if depth > 0
        && let Some(name) = name
        && (name == ".git" || exclude_set.contains(name))
    {
        return false;
    }
    true
}

/// Enumerate the working-tree directories that should receive a watch. The walk
/// is `.gitignore`-aware (via the `ignore` crate, honoring `.gitignore`,
/// `.git/info/exclude`, and the global gitignore), skips symlinks and any
/// directory whose name is in `exclude_set`, and prunes the repo's own `.git`
/// directory (re-watched separately by `watch_git_metadata`).
///
/// Respecting `.gitignore` is the whole point: without it, the startup walk
/// stats every ignored file and installs a watch per directory across huge
/// vendored / data / virtualenv trees (an ML checkout can hold >1M ignored
/// files), which blocks startup. Changes inside ignored directories never
/// affect `git status`, so watching them is pure waste.
fn watch_dirs(root: &Path, exclude_set: &Arc<HashSet<String>>) -> Vec<PathBuf> {
    // `ignore`'s filter_entry closure is `Send + Sync + 'static`, so share the
    // caller's Arc instead of cloning the whole HashSet per repo.
    let predicate_excludes = Arc::clone(exclude_set);
    WalkBuilder::new(root)
        .hidden(false) // keep .github / .vscode etc.; .git is pruned by the predicate
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .follow_links(false)
        .filter_entry(move |e| {
            should_keep_walk_entry(
                e.path_is_symlink(),
                e.depth(),
                e.file_name().to_str(),
                &predicate_excludes,
            )
        })
        .build()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_some_and(|ft| ft.is_dir()))
        .map(|e| e.path().to_path_buf())
        .collect()
}

/// Keep the successful prefix of a failed batch and resume after the bad path.
/// An error without a path means the watcher itself may be unusable.
fn install_watches(
    debouncer: &mut Debouncer<RecommendedWatcher, NoCache>,
    mut pending: Vec<PathOp>,
    roots: &HashSet<&Path>,
) -> color_eyre::Result<()> {
    let mut installed = false;
    let mut last_error = None;
    while !pending.is_empty() {
        let attempted = pending.len();
        let Err(error) = debouncer.update_paths(pending) else {
            return Ok(());
        };
        let Some(failed) = error.origin else {
            return Err(error.source.into());
        };
        let path = failed.as_path();
        if roots.contains(path) {
            tracing::warn!("Failed to watch root {}: {}", path.display(), error.source);
        } else {
            tracing::debug!("skip watch on {}: {}", path.display(), error.source);
        }
        installed |= attempted > error.remaining.len() + 1;
        last_error = Some(error.source);
        pending = error.remaining;
    }
    match last_error {
        Some(error) if !installed => Err(error.into()),
        _ => Ok(()),
    }
}

/// Collect the small set of `.git` watches the change classifier depends on.
/// `classify` treats `.git/HEAD`, `index`, `packed-refs`, `MERGE_HEAD`,
/// `REBASE_HEAD`, `COMMIT_EDITMSG`, and anything under `.git/refs/` as
/// meaningful — that is how commits, checkouts, merges, and branch updates
/// trigger a refresh. We watch `.git` itself (its top-level files) plus every
/// directory under `.git/refs`, and deliberately skip `.git/objects` (huge and
/// never classified as meaningful). `git_dir` is a resolved private or shared
/// metadata directory, including the target of a worktree's gitdir file.
fn collect_git_metadata_dirs(dirs: &mut Vec<PathBuf>, git_dir: &Path) {
    if !git_dir.is_dir() {
        return;
    }
    dirs.push(git_dir.to_path_buf());
    let refs_dir = git_dir.join("refs");
    if !refs_dir.is_dir() {
        return;
    }
    dirs.extend(
        WalkDir::new(refs_dir)
            .follow_links(false)
            .into_iter()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_dir())
            .map(walkdir::DirEntry::into_path),
    );
}

#[cfg(target_os = "macos")]
fn watcher_nofile_target(
    soft: libc::rlim_t,
    hard: libc::rlim_t,
    paths: usize,
) -> Option<libc::rlim_t> {
    // Notify 9 derives its FSEvents root budget from one twelfth of the soft
    // limit. Allow room for the current and replacement watchers to overlap.
    const DESCRIPTORS_PER_PATH: usize = 12 * 2;
    const MAX_AUTOMATIC_LIMIT: usize = 16_384;
    let needed = paths
        .saturating_mul(DESCRIPTORS_PER_PATH)
        .min(MAX_AUTOMATIC_LIMIT) as libc::rlim_t;
    let target = needed.min(hard);
    (target > soft).then_some(target)
}

#[cfg(target_os = "macos")]
fn reserve_fsevents_budget(paths: usize) {
    static LIMIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LIMIT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
    // SAFETY: getrlimit writes a valid rlimit on success.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) } != 0 {
        tracing::warn!(
            "Could not read the open-file limit: {}",
            std::io::Error::last_os_error()
        );
        return;
    }
    // SAFETY: getrlimit succeeded above.
    let mut limit = unsafe { limit.assume_init() };
    let Some(target) = watcher_nofile_target(limit.rlim_cur, limit.rlim_max, paths) else {
        return;
    };
    let previous = limit.rlim_cur;
    limit.rlim_cur = target;
    // SAFETY: limit is initialized and the inherited hard limit is unchanged.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
        tracing::warn!(
            "Could not raise the open-file limit to {target}: {}",
            std::io::Error::last_os_error()
        );
    } else {
        tracing::debug!(
            "Raised the process open-file limit from {previous} to {target} for filesystem watches"
        );
    }
}

impl RepoWatcher {
    pub fn new(
        repo_paths: &[PathBuf],
        root_dirs: &[PathBuf],
        debounce_ms: u64,
        event_tx: UnboundedSender<Event>,
        watch_exclude_dirs: &[String],
        watch_worktree_dirs: bool,
    ) -> color_eyre::Result<Self> {
        let owned_repo_paths: Vec<PathBuf> = repo_paths.to_vec();
        let owned_root_dirs: Vec<PathBuf> = root_dirs.to_vec();
        let metadata: Vec<RepoMetadata> = repo_paths
            .iter()
            .filter_map(|path| RepoMetadata::resolve(path))
            .collect();
        let metadata_dirs: HashSet<PathBuf> = metadata
            .iter()
            .flat_map(|repo| [repo.git_dir.clone(), repo.common_dir.clone()])
            .collect();

        // Bridge channel: notify callback (OS thread) -> tokio task
        let (bridge_tx, mut bridge_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<PathBuf>>();

        // Spawn tokio task to route changed paths to repo paths or root dirs.
        let exclude_set: Arc<HashSet<String>> =
            Arc::new(watch_exclude_dirs.iter().cloned().collect());
        let router = WatchRouter::new(
            &metadata,
            &owned_repo_paths,
            &owned_root_dirs,
            Arc::clone(&exclude_set),
        );
        tokio::spawn(async move {
            while let Some(changed_paths) = bridge_rx.recv().await {
                let mut affected_repos: HashSet<PathBuf> = HashSet::new();
                let mut roots_changed = false;

                for changed_path in &changed_paths {
                    router.route(changed_path, &mut affected_repos, &mut roots_changed);
                }

                for path in affected_repos {
                    let _ = event_tx.send(Event::RepoChanged(path));
                }
                if roots_changed {
                    let _ = event_tx.send(Event::ReposRootChanged);
                }
            }
        });

        let config = notify_debouncer_full::Config::default()
            .with_timeout(Duration::from_millis(debounce_ms))
            .with_notify_config(Config::default().with_poll_interval(Duration::from_secs(2)));

        let mut debouncer = new_debouncer_opt::<_, RecommendedWatcher, NoCache>(
            config,
            move |result: DebounceEventResult| match result {
                Ok(events) => {
                    let paths: Vec<PathBuf> =
                        events.into_iter().flat_map(|e| e.event.paths).collect();
                    if !paths.is_empty() {
                        let _ = bridge_tx.send(paths);
                    }
                }
                Err(errors) => {
                    for error in errors {
                        tracing::warn!("filesystem watcher error: {error}");
                    }
                }
            },
            NoCache,
        )?;

        // Walk each repo ourselves and install a non-recursive watch per
        // directory, skipping symlinks and `watch_exclude_dirs` entries.
        // This stops notify from descending into things like a Wine prefix's
        // `dosdevices/z:` -> `/` link (which would attempt to watch
        // root-owned dirs like `/tmp/systemd-private-*` and emit permission
        // errors). It also keeps inotify off vendored / build dirs.
        let roots: HashSet<_> = owned_repo_paths
            .iter()
            .chain(&owned_root_dirs)
            .map(PathBuf::as_path)
            .collect();
        // Reserve watches for discovery and Git metadata before optional
        // nested worktree paths, which can otherwise fill the OS watch budget.
        let mut dirs: Vec<_> = owned_root_dirs
            .iter()
            .chain(&owned_repo_paths)
            .filter(|path| path.exists())
            .cloned()
            .collect();
        for git_dir in metadata_dirs {
            collect_git_metadata_dirs(&mut dirs, &git_dir);
        }
        if watch_worktree_dirs {
            for path in owned_repo_paths.iter().filter(|path| path.exists()) {
                dirs.extend(watch_dirs(path, &exclude_set));
            }
        }
        let mut seen = HashSet::with_capacity(dirs.len());
        let mut ops = Vec::with_capacity(dirs.len());
        for path in dirs {
            if !seen.contains(&path) {
                seen.insert(path.clone());
                ops.push(PathOp::watch_non_recursive(path));
            }
        }
        #[cfg(target_os = "macos")]
        reserve_fsevents_budget(ops.len());
        install_watches(&mut debouncer, ops, &roots)?;

        Ok(Self {
            _debouncer: debouncer,
        })
    }
}

#[cfg(test)]
mod tests;

use crate::config::SubmoduleConfig;
use git2::Repository;
use std::path::{Path, PathBuf};

mod change_summary;
mod changes;
mod submodule;
#[cfg(test)]
mod tests;
#[cfg(test)]
use tests::test_support;
mod worktree;

use change_summary::{ChangeSummary, collect_change_summary};
pub(crate) use changes::{ChangeError, collect_changes};
pub(crate) use submodule::{
    regular_submodule_blocker, submodule_candidate_paths, submodule_registrations,
};
use worktree::{HeadSyncInfo, collect_head_sync_info, collect_worktree_info, fetch_remote_silent};

#[derive(Clone, Debug)]
pub(crate) struct RepoStatus {
    pub branch: String,
    pub head_oid: Option<String>,
    pub files: Vec<FileEntry>,
    /// Number of compact dirty entries, excluding warning-only submodules.
    pub file_count_lower_bound: usize,
    pub ahead: usize,
    pub behind: usize,
    pub default_branch_lag: Option<DefaultBranchLag>,
    pub base_branch_lag: Option<Box<DefaultBranchLag>>,
    pub is_dirty: bool,
    /// Linked worktrees (excludes the main working tree)
    pub worktree_info: Vec<WorktreeEntry>,
    /// True when .gitmodules exists (repo uses submodules)
    pub has_submodules: bool,
    pub submodules: Vec<SubmoduleInfo>,
    pub checkout_submodules: Vec<SubmoduleInfo>,
    pub has_dirty_submodules: bool,
    /// Any submodule has unpushed_commits>0 OR pointer_unreachable
    pub has_unpushed_submodules: bool,
    /// True when the last `git fetch` failed (auth, network, timeout)
    pub fetch_failed: bool,
    /// Local stash entries (oldest at index 0; `stash@{n}` matches by index).
    pub stashes: Vec<StashEntry>,
    /// Fingerprint of the ref tips the graph renders (branches + tags), bucketed
    /// so the change check can be scoped to the active `BranchFilter`. Lets the
    /// graph reload when a commit lands on a branch that is not the root's
    /// checked-out HEAD (e.g. a commit made in a linked worktree, whose branch
    /// shares the root's `refs/heads/*`).
    pub refs: RefsFingerprint,
}

/// Order-independent hashes of the rendered ref tips, split by category so the
/// reload check can compare only what the current `BranchFilter` actually draws.
/// Each bucket XORs `hash(name, oid)` over its refs: order-free, allocation-free,
/// and O(ref count) with no sort. Names are included so a new branch/tag at an
/// existing commit still registers as a change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RefsFingerprint {
    pub local: u64,
    pub remote: u64,
    pub tags: u64,
}

impl RepoStatus {
    pub fn stash_count(&self) -> usize {
        self.stashes.len()
    }
}

/// Snapshot the tips of the refs the graph renders (`refs/heads/*`,
/// `refs/remotes/*`, `refs/tags/*`), mirroring `git::graph::resolve_refs`:
/// annotated tags are peeled to their commit. Symbolic refs (e.g.
/// `refs/remotes/origin/HEAD`) have no direct target and are skipped, matching
/// the graph's branch iteration. Reuses the already-open repo, so it costs one
/// extra ref-db pass on a poll that already walks full status.
fn graph_refs_fingerprint(repo: &Repository) -> RefsFingerprint {
    use std::hash::{Hash, Hasher};

    fn mix(acc: &mut u64, name: &str, oid: git2::Oid) {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        name.hash(&mut hasher);
        oid.as_bytes().hash(&mut hasher);
        *acc ^= hasher.finish();
    }

    let mut fp = RefsFingerprint::default();
    let Ok(references) = repo.references() else {
        return fp;
    };
    for reference in references {
        let Ok(reference) = reference else {
            continue;
        };
        let Ok(name) = reference.name() else {
            continue;
        };
        if name.starts_with("refs/heads/") {
            if let Some(oid) = reference.target() {
                mix(&mut fp.local, name, oid);
            }
        } else if name.starts_with("refs/remotes/") {
            if let Some(oid) = reference.target() {
                mix(&mut fp.remote, name, oid);
            }
        } else if name.starts_with("refs/tags/") {
            // Hash the tag ref's target directly (object OID for annotated tags,
            // commit OID for lightweight tags) without loading tag objects: any
            // added, deleted, or moved tag changes the fingerprint.
            let oid = reference
                .target()
                .or_else(|| reference.resolve().ok().and_then(|r| r.target()));
            if let Some(oid) = oid {
                mix(&mut fp.tags, name, oid);
            }
        }
    }
    fp
}

/// One entry in a repo's stash list, mirroring `git stash list`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StashEntry {
    /// Position in the stash list (matches `stash@{index}`).
    pub index: usize,
    /// Stash message, e.g. `"WIP on main: 1234abcd Initial"`.
    pub message: String,
    /// Hex oid of the stash commit, for downstream diff/show.
    pub oid: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FileEntry {
    pub path: PathBuf,
    pub status: FileStatus,
    /// Index/staged side is dirty (any `is_index_*`); the row can be unstaged.
    pub staged: bool,
    /// Worktree/unstaged side is dirty (any `is_wt_*`, including untracked); the
    /// row can be staged. `status` collapses both sides for display; these two
    /// keep them apart so a context menu can offer Stage vs Unstage correctly.
    pub unstaged: bool,
    pub is_submodule: bool,
    pub submodule_state: Option<SubmoduleState>,
    pub submodule_warn: SubmoduleWarn,
    /// Checked-out branch of the submodule (or detached). `None` for non
    /// submodule rows and for submodules that could not be opened.
    pub submodule_head: Option<SubmoduleHead>,
    pub recorded_commits: Option<(crate::git::ObjectId, crate::git::ObjectId)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SubmoduleState {
    Modified,
    Uninitialized,
    Dirty,
}

/// The submodule's currently checked-out HEAD. After `git submodule update`
/// a submodule sits on a detached HEAD by default, so `Detached` is common and
/// itself a useful signal: a modification there is not on any tracked branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SubmoduleHead {
    Branch(String),
    Detached,
}

/// "You owe a push" warnings for a submodule. Orthogonal to `SubmoduleState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SubmoduleWarn {
    /// Submodule HEAD branch ahead of its upstream (0 if no upstream).
    pub unpushed_commits: usize,
    /// Parent's recorded oid is not reachable from any of the submodule's
    /// `refs/remotes/*` refs — committing the parent would pin a sha nobody
    /// else can fetch.
    pub pointer_unreachable: bool,
    /// The recorded oid needs merging to the branch declared in `.gitmodules`
    /// or, without a declaration, the remote default branch. This is false
    /// when the target cannot be resolved. The serialized field keeps its
    /// original name for existing bridge consumers.
    pub needs_merge_to_default: bool,
}

#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct DefaultBranchLag {
    pub branch: String,
    pub short_branch: String,
    pub behind: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct WorktreeEntry {
    #[allow(
        dead_code,
        reason = "Preserves the worktree identity returned by status queries"
    )]
    pub name: String,
    pub path: PathBuf,
    pub branch: String,
    pub ahead: usize,
    pub behind: usize,
    pub default_branch_lag: Option<DefaultBranchLag>,
    pub base_branch_lag: Option<Box<DefaultBranchLag>>,
    pub is_dirty: bool,
    pub file_count: usize,
    pub has_dirty_submodules: bool,
    pub has_unpushed_submodules: bool,
    pub checkout_submodules: Vec<SubmoduleInfo>,
}

#[derive(Clone, Debug)]
pub(crate) struct SubmoduleInfo {
    #[allow(
        dead_code,
        reason = "Preserves the submodule identity returned by status queries"
    )]
    pub name: String,
    pub path: PathBuf,
    pub state: Option<SubmoduleState>,
    #[allow(
        dead_code,
        reason = "Status tests verify the classified submodule head"
    )]
    pub head: Option<SubmoduleHead>,
    pub head_oid: Option<String>,
    pub workdir_oid: Option<String>,
    #[allow(dead_code, reason = "Status tests verify warning aggregation")]
    pub warn: SubmoduleWarn,
}

/// Fast local-only status query (no network). Used by filesystem watcher refreshes.
pub(crate) fn query_status(
    path: &Path,
    sub_cfg: &SubmoduleConfig,
) -> color_eyre::Result<RepoStatus> {
    query_status_inner(path, false, sub_cfg, None, true, true)
}

/// Query local status while limiting which linked worktrees may be inspected.
pub(crate) fn query_status_scoped(
    path: &Path,
    sub_cfg: &SubmoduleConfig,
    allow_worktree: &dyn Fn(&Path) -> bool,
    include_worktrees: bool,
) -> color_eyre::Result<RepoStatus> {
    query_status_inner(
        path,
        false,
        sub_cfg,
        Some(allow_worktree),
        include_worktrees,
        false,
    )
}

/// Inspect one watched path without expanding every compact untracked directory.
pub(crate) fn watched_file(
    repo: &git2::Repository,
    path: &Path,
) -> Result<Option<FileEntry>, git2::Error> {
    match crate::git::status_file(repo, path) {
        Ok(status) => Ok(change_summary::file_entry(path.to_path_buf(), status)),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) struct WatchedSymlinkStatuses {
    pub files: std::collections::HashMap<PathBuf, Option<FileEntry>>,
    pub fallback: std::collections::HashSet<PathBuf>,
}

/// Resolve literal symlink paths together using the same flags as status_file.
pub(crate) fn watched_symlinks(
    repo: &git2::Repository,
    paths: &[&Path],
) -> Result<WatchedSymlinkStatuses, git2::Error> {
    let mut files = std::collections::HashMap::new();
    if paths.is_empty() {
        return Ok(WatchedSymlinkStatuses {
            files,
            fallback: std::collections::HashSet::new(),
        });
    }
    let ignore_case = match repo.config()?.get_bool("core.ignorecase") {
        Ok(value) => value,
        Err(error) if error.code() == git2::ErrorCode::NotFound => false,
        Err(error) => return Err(error),
    };
    let mut case_matches = std::collections::HashMap::<&Path, usize>::new();
    let lower_index: std::collections::HashMap<String, Vec<&Path>> = if ignore_case {
        let mut map = std::collections::HashMap::<String, Vec<&Path>>::with_capacity(paths.len());
        for &requested_path in paths {
            if let Some(wanted) = requested_path.to_str() {
                map.entry(wanted.to_ascii_lowercase())
                    .or_default()
                    .push(requested_path);
            }
        }
        map
    } else {
        std::collections::HashMap::new()
    };
    let mut options = git2::StatusOptions::new();
    options
        .include_ignored(true)
        .recurse_ignored_dirs(true)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_unmodified(true)
        .disable_pathspec_match(true);
    for path in paths {
        options.pathspec(*path);
    }
    let requested: std::collections::HashSet<&Path> = paths.iter().copied().collect();
    let mut record = |path: PathBuf, status: git2::Status| {
        if ignore_case
            && let Some(found) = path.to_str()
            && let Some(matches) = lower_index.get(&found.to_ascii_lowercase())
        {
            for &requested_path in matches {
                *case_matches.entry(requested_path).or_default() += 1;
            }
        }
        if requested.contains(path.as_path()) {
            files.insert(path.clone(), change_summary::file_entry(path, status));
        }
    };
    match repo.statuses(Some(&mut options)) {
        Ok(statuses) => {
            for entry in statuses.iter() {
                let Some(path) = entry
                    .index_to_workdir()
                    .and_then(|delta| delta.new_file().path().map(Path::to_path_buf))
                    .or_else(|| {
                        entry
                            .head_to_index()
                            .and_then(|delta| delta.new_file().path().map(Path::to_path_buf))
                    })
                else {
                    return Err(git2::Error::from_str("Git status entry has no path"));
                };
                record(path, entry.status());
            }
        }
        Err(error) if crate::git::is_invalid_head_placeholder_error(repo, &error) => {
            let mut index = repo.index()?;
            let _ = index.read(false);
            let unborn_opts = crate::git::UnbornStatusOptions {
                show: git2::StatusShow::IndexAndWorkdir,
                exclude_submodules: false,
                include_untracked: true,
                recurse_untracked_dirs: true,
                include_ignored: true,
                recurse_ignored_dirs: true,
                include_unmodified: true,
                disable_pathspec_match: true,
                pathspecs: paths,
            };
            crate::git::for_each_unborn_status::<git2::Error, _>(
                repo,
                &index,
                &unborn_opts,
                |status, h2i, i2w| {
                    let Some(path) = i2w
                        .and_then(|delta| delta.new_file().path().map(Path::to_path_buf))
                        .or_else(|| {
                            h2i.and_then(|delta| delta.new_file().path().map(Path::to_path_buf))
                        })
                    else {
                        return Err(git2::Error::from_str("Git status entry has no path"));
                    };
                    record(path, status);
                    Ok(())
                },
            )?;
        }
        Err(error) => return Err(error),
    }
    let fallback = if ignore_case {
        paths
            .iter()
            .filter(|path| {
                !files.contains_key(**path) || case_matches.get(**path).copied().unwrap_or(0) > 1
            })
            .map(|path| (*path).to_path_buf())
            .collect()
    } else {
        std::collections::HashSet::new()
    };
    Ok(WatchedSymlinkStatuses { files, fallback })
}

/// Validate a scoped descendant's repository metadata (index, config, HEAD)
/// without duplicating the parent's full working-tree status scan.
pub(crate) fn validate_initialized_submodule_repo(repo: &Repository) -> color_eyre::Result<()> {
    repo.config()?;
    repo.index()?;
    match repo.head() {
        Ok(_) => Ok(()),
        Err(error)
            if error.code() == git2::ErrorCode::NotFound
                || crate::git::is_unborn_head_error(repo, &error) =>
        {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

/// Status query with `git fetch` first. Used by explicit user refresh (`r` key).
pub(crate) fn query_status_with_fetch(
    path: &Path,
    sub_cfg: &SubmoduleConfig,
) -> color_eyre::Result<RepoStatus> {
    // Keep untracked directories compact, matching local-poll and
    // watcher-triggered queries. Otherwise a fetch refresh expands every file
    // only for the next local refresh to collapse it again.
    query_status_inner(path, true, sub_cfg, None, true, true)
}

fn query_status_inner(
    path: &Path,
    fetch: bool,
    sub_cfg: &SubmoduleConfig,
    allow_worktree: Option<&dyn Fn(&Path) -> bool>,
    include_worktrees: bool,
    compute_refs_fingerprint: bool,
) -> color_eyre::Result<RepoStatus> {
    let mut repo = Repository::open(path)?;

    // Stash entries: requires &mut, so do this before any immutable borrow of `repo`.
    let mut stashes: Vec<StashEntry> = Vec::new();
    let _ = repo.stash_foreach(|index, message, oid| {
        stashes.push(StashEntry {
            index,
            message: message.to_string(),
            oid: oid.to_string(),
        });
        true
    });

    // Only fetch remote-tracking refs when explicitly requested (before
    // computing ahead/behind so fetched remote tips are reflected).
    let fetch_failed = if fetch {
        !fetch_remote_silent(path)
    } else {
        false
    };

    // Single pass for branch name, HEAD oid, ahead/behind, and worktree lags.
    let HeadSyncInfo {
        branch,
        head_oid,
        ahead,
        behind,
        default_branch_lag,
        base_branch_lag,
    } = collect_head_sync_info(&repo, repo.is_worktree(), None);

    let ChangeSummary {
        files,
        file_count_lower_bound,
        is_dirty,
        has_submodules,
        submodules,
        checkout_submodules,
        has_dirty_submodules,
        has_unpushed_submodules,
    } = collect_change_summary(&repo, path, false, sub_cfg, allow_worktree.is_some())?;

    // Collect linked worktree details (excludes the main working tree)
    let worktree_info = if include_worktrees {
        collect_worktree_info(&repo, sub_cfg, allow_worktree)?
    } else {
        Vec::new()
    };

    // Snapshot rendered ref tips (post-fetch, so moved remotes are reflected).
    let refs = if compute_refs_fingerprint {
        graph_refs_fingerprint(&repo)
    } else {
        RefsFingerprint::default()
    };

    Ok(RepoStatus {
        branch,
        head_oid,
        files,
        file_count_lower_bound,
        ahead,
        behind,
        default_branch_lag,
        base_branch_lag,
        is_dirty,
        worktree_info,
        has_submodules,
        submodules,
        checkout_submodules,
        has_dirty_submodules,
        has_unpushed_submodules,
        fetch_failed,
        stashes,
        refs,
    })
}

/// Resolve the repository's default branch as a diff-able ref name in
/// `<remote>/<branch>` form (so `git diff <base>...HEAD` works without a
/// matching local branch): the preferred remote's `HEAD` symbolic target
/// first, then its `main`, then its `master`. `None` when none resolve.
/// The remote comes from [`crate::git::preferred_remote`] so Gerrit/mirror
/// workspaces without an `origin` still get a review base; repos with
/// remote-tracking refs but no configured remotes fall back to `origin`.
#[cfg(test)]
pub(crate) fn default_branch_name(repo: &Repository) -> Option<String> {
    default_branch_name_at_path(repo.workdir().unwrap_or_else(|| repo.path()))
}

pub(crate) fn default_branch_name_gix(repo: &gix::Repository) -> Option<String> {
    default_branch_names_gix(repo).map(|(branch, _)| branch)
}

pub(crate) fn default_branch_name_at_path(repo_path: &Path) -> Option<String> {
    let repo = crate::git::open_gix(repo_path).ok()?;
    default_branch_name_gix(&repo)
}

pub(super) fn default_branch_names_gix(repo: &gix::Repository) -> Option<(String, String)> {
    let remote = crate::git::preferred_remote_gix(repo).unwrap_or_else(|| "origin".to_string());
    let prefix = format!("{remote}/");
    if let Ok(Some(head_ref)) = repo.try_find_reference(&format!("refs/remotes/{prefix}HEAD"))
        && let gix::refs::TargetRef::Symbolic(target_name) = head_ref.target()
        && repo
            .try_find_reference(target_name)
            .ok()
            .flatten()
            .is_some()
        && let Ok(target_str) = std::str::from_utf8(target_name.as_bstr().as_ref())
        && let Some(short) = target_str.strip_prefix("refs/remotes/")
    {
        return Some((
            short.to_string(),
            short.strip_prefix(&prefix).unwrap_or(short).to_string(),
        ));
    }
    for branch in ["main", "master"] {
        if repo
            .try_find_reference(&format!("refs/remotes/{remote}/{branch}"))
            .ok()
            .flatten()
            .is_some()
        {
            return Some((format!("{prefix}{branch}"), branch.to_string()));
        }
    }
    None
}

fn default_branch_names(repo: &Repository) -> Option<(String, String)> {
    let remote = crate::git::preferred_remote(repo).unwrap_or_else(|| "origin".to_string());
    let prefix = format!("{remote}/");
    if let Ok(head_ref) = repo.find_reference(&format!("refs/remotes/{prefix}HEAD"))
        && let Ok(Some(target_name)) = head_ref.symbolic_target()
        && repo.find_reference(target_name).is_ok()
        && let Some(short) = target_name.strip_prefix("refs/remotes/")
    {
        return Some((
            short.to_string(),
            short.strip_prefix(&prefix).unwrap_or(short).to_string(),
        ));
    }
    for branch in ["main", "master"] {
        if repo
            .find_reference(&format!("refs/remotes/{remote}/{branch}"))
            .is_ok()
        {
            return Some((format!("{prefix}{branch}"), branch.to_string()));
        }
    }
    None
}

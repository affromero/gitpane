use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::config::SubmoduleConfig;
use crate::git::head::{
    StatusFileError, read_head_gix, repo_ignore_case_gix, status_file_gix, status_files_batch_gix,
};
use crate::git::{open_gix, open_gix_cached, open_index_or_empty};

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
    load_gitmodules_config, regular_submodule_blocker, submodule_candidate_paths,
    submodule_registrations,
};
use worktree::{
    HeadSyncInfo, collect_head_sync_info_gix, collect_worktree_info, fetch_remote_silent,
};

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
    /// so the change check can be scoped to the active `BranchFilter`.
    pub refs: RefsFingerprint,
}

/// Order-independent hashes of the rendered ref tips, split by category so the
/// reload check can compare only what the current `BranchFilter` actually draws.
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
/// `refs/remotes/*`, `refs/tags/*`), mirroring `git::graph::resolve_refs`.
fn graph_refs_fingerprint(repo: &gix::Repository) -> RefsFingerprint {
    use std::hash::{Hash, Hasher};

    fn mix(acc: &mut u64, name: &str, oid: &gix::oid) {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        name.hash(&mut hasher);
        oid.as_bytes().hash(&mut hasher);
        *acc ^= hasher.finish();
    }

    let mut fp = RefsFingerprint::default();
    let Ok(platform) = repo.references() else {
        return fp;
    };
    let Ok(all) = platform.all() else {
        return fp;
    };
    for reference in all.flatten() {
        let Ok(name_str) = std::str::from_utf8(reference.name().as_bstr().as_ref()) else {
            continue;
        };
        if name_str.starts_with("refs/heads/") {
            if let Some(oid) = reference.target().try_id() {
                mix(&mut fp.local, name_str, oid);
            }
        } else if name_str.starts_with("refs/remotes/") {
            if let Some(oid) = reference.target().try_id() {
                mix(&mut fp.remote, name_str, oid);
            }
        } else if name_str.starts_with("refs/tags/") {
            if let Some(oid) = reference.target().try_id() {
                mix(&mut fp.tags, name_str, oid);
            } else {
                let owned_name = name_str.to_owned();
                if let Ok(id) = reference.into_fully_peeled_id() {
                    mix(&mut fp.tags, &owned_name, id.as_ref());
                }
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
    /// row can be staged.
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

/// The submodule's currently checked-out HEAD.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SubmoduleHead {
    Branch(String),
    Unborn,
    Detached,
}

/// "You owe a push" warnings for a submodule. Orthogonal to `SubmoduleState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SubmoduleWarn {
    /// Submodule HEAD branch ahead of its upstream (0 if no upstream).
    pub unpushed_commits: usize,
    /// Parent's recorded oid is not reachable from any of the submodule's
    /// `refs/remotes/*` refs.
    pub pointer_unreachable: bool,
    /// The recorded oid needs merging to the branch declared in `.gitmodules`
    /// or, without a declaration, the remote default branch.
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
    /// `<common>/worktrees/<id>`, as enumerated from the common directory.
    pub admin_dir: PathBuf,
    /// What is known about when this worktree was created.
    pub creation: crate::worktree_details::created::CreationFacts,
    pub branch: String,
    pub ahead: usize,
    pub behind: usize,
    pub default_branch_lag: Option<DefaultBranchLag>,
    pub base_branch_lag: Option<Box<DefaultBranchLag>>,
    /// Bound task ID read from local Git config (`branch.<name>.gitpaneTask`,
    /// falling back to `gitpaneBead`).
    pub bound_task_id: Option<String>,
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
    pub head: Option<SubmoduleHead>,
    pub head_oid: Option<String>,
    pub workdir_oid: Option<String>,
    pub ahead: usize,
    pub behind: usize,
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
    repo: &gix::Repository,
    path: &Path,
) -> Result<Option<FileEntry>, StatusFileError> {
    match status_file_gix(repo, path) {
        Ok(status) => Ok(change_summary::file_entry(path.to_path_buf(), status)),
        Err(StatusFileError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) struct WatchedSymlinkStatuses {
    pub files: HashMap<PathBuf, Option<FileEntry>>,
    pub fallback: HashSet<PathBuf>,
}

/// Resolve literal symlink paths together using the same flags as status_file.
pub(crate) fn watched_symlinks(
    repo: &gix::Repository,
    paths: &[&Path],
) -> Result<WatchedSymlinkStatuses, StatusFileError> {
    let mut files = HashMap::new();
    if paths.is_empty() {
        return Ok(WatchedSymlinkStatuses {
            files,
            fallback: HashSet::new(),
        });
    }
    let ignore_case = repo_ignore_case_gix(repo);
    let mut case_matches = HashMap::<&Path, usize>::new();
    let lower_index: HashMap<String, Vec<&Path>> = if ignore_case {
        let mut map = HashMap::<String, Vec<&Path>>::with_capacity(paths.len());
        for &requested_path in paths {
            if let Some(wanted) = requested_path.to_str() {
                map.entry(wanted.to_ascii_lowercase())
                    .or_default()
                    .push(requested_path);
            }
        }
        map
    } else {
        HashMap::new()
    };
    let requested: HashSet<&Path> = paths.iter().copied().collect();
    for (path, status) in status_files_batch_gix(repo, paths)? {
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
        HashSet::new()
    };
    Ok(WatchedSymlinkStatuses { files, fallback })
}

/// Validate a scoped descendant's repository metadata (index, config, HEAD)
/// without duplicating the parent's full working-tree status scan.
pub(crate) fn validate_initialized_submodule_repo(
    repo: &gix::Repository,
) -> color_eyre::Result<()> {
    let config_path = repo.common_dir().join("config");
    if config_path.exists() {
        gix::config::File::from_path_no_includes(config_path, gix::config::Source::Local)?;
    }
    open_index_or_empty(repo)?;
    read_head_gix(repo)?;
    Ok(())
}

/// Status query with `git fetch` first. Used by explicit user refresh (`r` key).
pub(crate) fn query_status_with_fetch(
    path: &Path,
    sub_cfg: &SubmoduleConfig,
) -> color_eyre::Result<RepoStatus> {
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
    let strict = allow_worktree.is_some();
    let concurrent_poll = !strict;
    let repo = if strict || fetch {
        open_gix(path)?
    } else {
        open_gix_cached(path)?
    };

    let stashes = crate::git::stash::list_stashes_gix(&repo, false)
        .unwrap_or_default()
        .into_iter()
        .map(|(index, message, oid)| StashEntry {
            index,
            message,
            oid: oid.to_string(),
        })
        .collect();

    let fetch_failed = if fetch {
        !fetch_remote_silent(path)
    } else {
        false
    };

    let is_linked_worktree = repo.git_dir() != repo.common_dir();
    let HeadSyncInfo {
        branch,
        head_oid,
        ahead,
        behind,
        default_branch_lag,
        base_branch_lag,
    } = collect_head_sync_info_gix(&repo, is_linked_worktree, None);

    let ChangeSummary {
        files,
        file_count_lower_bound,
        is_dirty,
        has_submodules,
        submodules,
        checkout_submodules,
        has_dirty_submodules,
        has_unpushed_submodules,
        cli_branch_info,
    } = collect_change_summary(&repo, path, false, sub_cfg, strict, concurrent_poll)?;

    let (branch, head_oid, ahead, behind) = if let Some((b, oid, a, bh)) = cli_branch_info {
        (b, oid, a, bh)
    } else {
        (branch, head_oid, ahead, behind)
    };

    let worktree_info = if include_worktrees {
        collect_worktree_info(&repo, sub_cfg, allow_worktree, concurrent_poll)?
    } else {
        Vec::new()
    };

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
/// `<remote>/<branch>` form.
pub(crate) fn default_branch_name_gix(repo: &gix::Repository) -> Option<String> {
    default_branch_names_gix(repo).map(|(branch, _)| branch)
}

pub(crate) fn default_branch_name_at_path(repo_path: &Path) -> Option<String> {
    let repo = open_gix(repo_path).ok()?;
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

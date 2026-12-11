use crate::config::SubmoduleConfig;
use crate::git::head::{GixHead, read_head_gix};
use crate::git::process::{kill_process_group, spawn_killable, unregister_killable_pid};
use crate::git::{ObjectId, open_gix};
use git2::Repository;
use std::path::Path;

use super::change_summary::{ChangeSummary, collect_change_summary};
use super::{DefaultBranchLag, WorktreeEntry, default_branch_names_gix};

/// Resolved remote default branch ref reused across linked worktrees.
pub(super) struct DefaultBranchRef {
    ref_name: Vec<u8>,
    branch: String,
    short_branch: String,
    oid: ObjectId,
}

pub(super) fn resolve_default_branch_ref_gix(repo: &gix::Repository) -> Option<DefaultBranchRef> {
    let (branch, short_branch) = default_branch_names_gix(repo)?;
    let mut reference = repo
        .try_find_reference(&format!("refs/remotes/{branch}"))
        .ok()??;
    let oid = reference.follow_to_object().ok()?.detach();
    Some(DefaultBranchRef {
        ref_name: reference.name().as_bstr().to_vec(),
        branch,
        short_branch,
        oid: ObjectId::from(oid),
    })
}

pub(super) fn resolve_default_branch_ref(repo: &Repository) -> Option<DefaultBranchRef> {
    let target = repo.workdir().unwrap_or_else(|| repo.path());
    let gix_repo = open_gix(target).ok()?;
    resolve_default_branch_ref_gix(&gix_repo)
}

pub(super) struct HeadSyncInfo {
    pub(super) branch: String,
    pub(super) head_oid: Option<String>,
    pub(super) ahead: usize,
    pub(super) behind: usize,
    pub(super) default_branch_lag: Option<DefaultBranchLag>,
    pub(super) base_branch_lag: Option<Box<DefaultBranchLag>>,
}

/// Resolve HEAD, ahead/behind, and optional worktree lags in a single pass
/// over `repo.head()` and its upstream branch using `gix`.
pub(super) fn collect_head_sync_info_gix(
    repo: &gix::Repository,
    compute_lags: bool,
    shared_default: Option<&DefaultBranchRef>,
) -> HeadSyncInfo {
    let Ok(head) = read_head_gix(repo) else {
        return HeadSyncInfo {
            branch: "(no branch)".to_string(),
            head_oid: None,
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
        };
    };
    let (branch_name, head_oid, local_oid, full_ref_name) = match head {
        GixHead::Unborn { .. } => {
            return HeadSyncInfo {
                branch: "(no branch)".to_string(),
                head_oid: None,
                ahead: 0,
                behind: 0,
                default_branch_lag: None,
                base_branch_lag: None,
            };
        }
        GixHead::Detached { oid } => {
            return HeadSyncInfo {
                branch: "HEAD".to_string(),
                head_oid: Some(oid.to_string()),
                ahead: 0,
                behind: 0,
                default_branch_lag: None,
                base_branch_lag: None,
            };
        }
        GixHead::Attached { ref_name, oid } => {
            let short = ref_name
                .strip_prefix(b"refs/heads/")
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .map(str::to_owned);
            let Some(branch_name) = short else {
                let fallback = std::str::from_utf8(&ref_name).unwrap_or("HEAD").to_string();
                return HeadSyncInfo {
                    branch: fallback,
                    head_oid: Some(oid.to_string()),
                    ahead: 0,
                    behind: 0,
                    default_branch_lag: None,
                    base_branch_lag: None,
                };
            };
            (branch_name, Some(oid.to_string()), oid, ref_name)
        }
    };

    let upstream = resolve_upstream_ref_gix(repo, &full_ref_name);

    let (ahead, behind) = if let Some((_, upstream_oid)) = &upstream {
        ahead_behind_gix(repo, local_oid.to_gix(), upstream_oid.to_gix()).unwrap_or((0, 0))
    } else {
        ahead_against_remote_tips_gix(repo, local_oid.to_gix())
    };

    let (default_branch_lag, base_branch_lag) = if compute_lags {
        compute_branch_lags_gix(
            repo,
            &branch_name,
            local_oid,
            upstream.as_ref().map(|(name, _)| name.as_slice()),
            shared_default,
        )
    } else {
        (None, None)
    };

    HeadSyncInfo {
        branch: branch_name,
        head_oid,
        ahead,
        behind,
        default_branch_lag,
        base_branch_lag,
    }
}

pub(super) fn collect_head_sync_info(
    repo: &Repository,
    compute_lags: bool,
    shared_default: Option<&DefaultBranchRef>,
) -> HeadSyncInfo {
    let target = repo.workdir().unwrap_or_else(|| repo.path());
    match open_gix(target) {
        Ok(gix_repo) => collect_head_sync_info_gix(&gix_repo, compute_lags, shared_default),
        Err(_) => HeadSyncInfo {
            branch: "(no branch)".to_string(),
            head_oid: None,
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
        },
    }
}

/// Collect details for each linked worktree using the git2 API.
/// Mirrors the pattern in `git/graph.rs::collect_worktree_branches`.
pub(super) fn collect_worktree_info(
    repo: &Repository,
    sub_cfg: &SubmoduleConfig,
    allow_worktree: Option<&dyn Fn(&Path) -> bool>,
) -> color_eyre::Result<Vec<WorktreeEntry>> {
    let wt_names = match repo.worktrees() {
        Ok(names) => names,
        Err(error) if allow_worktree.is_some() => return Err(error.into()),
        Err(_) => return Ok(Vec::new()),
    };
    if wt_names.is_empty() {
        return Ok(Vec::new());
    }
    // Linked worktrees share the parent's `refs/remotes/*`; resolve default once.
    let shared_default = resolve_default_branch_ref(repo);
    let mut entries = Vec::with_capacity(wt_names.len());
    for i in 0..wt_names.len() {
        let name = match wt_names.get(i) {
            Ok(Some(n)) => n,
            Ok(None) if allow_worktree.is_some() => {
                return Err(color_eyre::eyre::eyre!("worktree name is not valid UTF-8"));
            }
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            _ => continue,
        };
        let wt = match repo.find_worktree(name) {
            Ok(wt) => wt,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        let wt_path = wt.path().to_path_buf();
        if allow_worktree.is_some_and(|allow| !allow(&wt_path)) {
            continue;
        }
        let wt_repo = match Repository::open(&wt_path) {
            Ok(wt_repo) => wt_repo,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        let sync = collect_head_sync_info(&wt_repo, true, shared_default.as_ref());
        let summary = match collect_change_summary(
            &wt_repo,
            &wt_path,
            false,
            sub_cfg,
            allow_worktree.is_some(),
        ) {
            Ok(summary) => summary,
            Err(error) if allow_worktree.is_some() => return Err(error),
            Err(_) => ChangeSummary {
                files: Vec::new(),
                file_count_lower_bound: 0,
                is_dirty: false,
                has_submodules: false,
                submodules: Vec::new(),
                checkout_submodules: Vec::new(),
                has_dirty_submodules: false,
                has_unpushed_submodules: false,
            },
        };

        entries.push(WorktreeEntry {
            name: name.to_string(),
            path: wt_path,
            branch: sync.branch,
            ahead: sync.ahead,
            behind: sync.behind,
            default_branch_lag: sync.default_branch_lag,
            base_branch_lag: sync.base_branch_lag,
            is_dirty: summary.is_dirty,
            file_count: summary.file_count_lower_bound,
            has_dirty_submodules: summary.has_dirty_submodules,
            has_unpushed_submodules: summary.has_unpushed_submodules,
            checkout_submodules: summary.checkout_submodules,
        });
    }
    Ok(entries)
}

/// Run `git fetch` with a 30-second timeout to update remote-tracking refs.
/// Uses the CLI because git2 fetch doesn't support SSH agent / credential helpers
/// out of the box. Returns `true` on success, `false` on failure/timeout.
///
/// The fetch runs in its own process group so a timeout kill takes the whole
/// tree down with it: `git fetch` over SSH leaves a detached `ssh`
/// (git-upload-pack) child behind if only the git process is killed, and that
/// orphan keeps the server-side connection alive until the network gives up.
///
/// The child pid is also registered (see `kill_in_flight_git_ops`) so that
/// quitting the app takes the whole group down too, instead of leaving the ssh
/// connection running until the fetch times out.
///
/// The 30s timeout here is a fixed background-poll bound, deliberately separate
/// from the mutating-op timeout (which governs user-initiated
/// pull/push/worktree operations): a background poll should not hold a
/// blocking-pool thread for long.
pub(super) fn fetch_remote_silent(path: &Path) -> bool {
    use wait_timeout::ChildExt;

    let mut cmd = crate::git::process::git_command(path);
    cmd.arg("fetch")
        .arg("--quiet")
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // `spawn_killable` puts the child in its own process group and registers
    // the pid, so a quit can take git + its ssh child down together.
    let mut c = match spawn_killable(&mut cmd) {
        Ok(c) => c,
        Err(_) => return false,
    };
    let pid = c.id() as i32;

    let result = match c.wait_timeout(std::time::Duration::from_secs(30)) {
        Ok(Some(status)) => status.success(),
        Ok(None) => {
            // Timed out — kill the whole process group (git + its ssh
            // children), not just git.
            kill_process_group(&mut c);
            let _ = c.wait();
            false
        }
        Err(_) => {
            // Spawn/wait error — kill the whole group too, so a still-running
            // child is not left untracked (and unregistered) as an orphan.
            kill_process_group(&mut c);
            let _ = c.wait();
            false
        }
    };

    unregister_killable_pid(pid);
    result
}

fn resolve_upstream_ref_gix(
    repo: &gix::Repository,
    full_local_ref: &[u8],
) -> Option<(Vec<u8>, ObjectId)> {
    use gix::bstr::ByteSlice;
    let full_name: &gix::refs::FullNameRef = full_local_ref.as_bstr().try_into().ok()?;
    let tracking = repo
        .branch_remote_tracking_ref_name(full_name, gix::remote::Direction::Fetch)?
        .ok()?;
    let mut reference = repo.try_find_reference(tracking.as_ref()).ok()??;
    let oid = reference.follow_to_object().ok()?.detach();
    Some((reference.name().as_bstr().to_vec(), ObjectId::from(oid)))
}

pub(super) fn ahead_behind_gix(
    repo: &gix::Repository,
    local: gix::ObjectId,
    upstream: gix::ObjectId,
) -> Option<(usize, usize)> {
    if local == upstream {
        return Some((0, 0));
    }
    let ahead = repo
        .rev_walk([local])
        .with_hidden([upstream])
        .all()
        .ok()?
        .filter_map(Result::ok)
        .count();
    let behind = repo
        .rev_walk([upstream])
        .with_hidden([local])
        .all()
        .ok()?
        .filter_map(Result::ok)
        .count();
    Some((ahead, behind))
}

fn compute_branch_lags_gix(
    repo: &gix::Repository,
    name: &str,
    oid: ObjectId,
    upstream_name: Option<&[u8]>,
    shared_default: Option<&DefaultBranchRef>,
) -> (Option<DefaultBranchLag>, Option<Box<DefaultBranchLag>>) {
    let owned_default;
    let default = match shared_default {
        Some(default) => Some(default),
        None => {
            owned_default = resolve_default_branch_ref_gix(repo);
            owned_default.as_ref()
        }
    };
    let lag = |target_name: &[u8], target_oid: ObjectId, branch: String, short_branch: String| {
        if upstream_name.is_some_and(|upstream| upstream == target_name) {
            return None;
        }
        let (_, behind) = ahead_behind_gix(repo, oid.to_gix(), target_oid.to_gix())?;
        (behind > 0).then_some(DefaultBranchLag {
            branch,
            short_branch,
            behind,
        })
    };
    let configured = (|| {
        let config = repo.config_snapshot();
        let base_val = config.string_by("branch", Some(name.into()), "gitpaneBase")?;
        let base = std::str::from_utf8(base_val.as_ref()).ok()?;
        base.strip_prefix("refs/remotes/")?;
        let mut reference = repo.try_find_reference(base).ok()??;
        let target_oid = reference.follow_to_object().ok()?.detach();
        let ref_bytes = reference.name().as_bstr().to_vec();
        let ref_str = std::str::from_utf8(&ref_bytes).ok()?;
        let branch = ref_str.strip_prefix("refs/remotes/")?;
        if default.is_some_and(|target| target.ref_name.as_slice() == ref_bytes.as_slice()) {
            return None;
        }
        lag(
            &ref_bytes,
            ObjectId::from(target_oid),
            branch.to_owned(),
            branch.to_owned(),
        )
    })();
    (
        default.and_then(|target| {
            lag(
                &target.ref_name,
                target.oid,
                target.branch.clone(),
                target.short_branch.clone(),
            )
        }),
        configured.map(Box::new),
    )
}

/// Returns (ahead, behind) for HEAD relative to its publishing target.
///
/// Fast path: if HEAD's branch has a configured upstream, compute ahead/behind
/// against that upstream's tip.
///
/// Fallback (no upstream, e.g. a freshly-created local branch): walk HEAD
/// hiding every `refs/remotes/*` tip, count what remains. Semantics match
/// `git log HEAD --not --remotes`. `behind` is always 0 in this case. If the
/// repo has no remote-tracking refs at all, returns (0, 0).
pub(super) fn compute_ahead_behind_gix(repo: &gix::Repository) -> (usize, usize) {
    let Ok(GixHead::Attached { ref_name, oid }) = read_head_gix(repo) else {
        return (0, 0);
    };
    if !ref_name.starts_with(b"refs/heads/") {
        return (0, 0);
    }
    if let Some((_, upstream_oid)) = resolve_upstream_ref_gix(repo, &ref_name) {
        return ahead_behind_gix(repo, oid.to_gix(), upstream_oid.to_gix()).unwrap_or((0, 0));
    }
    ahead_against_remote_tips_gix(repo, oid.to_gix())
}

pub(super) fn compute_ahead_behind(repo: &Repository) -> (usize, usize) {
    let target = repo.workdir().unwrap_or_else(|| repo.path());
    match open_gix(target) {
        Ok(gix_repo) => compute_ahead_behind_gix(&gix_repo),
        Err(_) => (0, 0),
    }
}

/// Count commits reachable from `local_oid` but not from any
/// `refs/remotes/*` tip. Used when the branch has no configured upstream.
fn ahead_against_remote_tips_gix(
    repo: &gix::Repository,
    local_oid: gix::ObjectId,
) -> (usize, usize) {
    let Ok(platform) = repo.references() else {
        return (0, 0);
    };
    let Ok(branches) = platform.remote_branches() else {
        return (0, 0);
    };
    let mut remote_tips = Vec::new();
    for reference in branches.flatten() {
        if let Some(tip) = reference.target().try_id() {
            let tip = tip.to_owned();
            if tip == local_oid {
                return (0, 0);
            }
            remote_tips.push(tip);
        }
    }
    if remote_tips.is_empty() {
        return (0, 0);
    }
    let Ok(walk) = repo.rev_walk([local_oid]).with_hidden(remote_tips).all() else {
        return (0, 0);
    };
    let count = walk.filter_map(Result::ok).count();
    (count, 0)
}

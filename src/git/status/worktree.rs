use crate::config::SubmoduleConfig;
use crate::git::process::{kill_process_group, spawn_killable, unregister_killable_pid};
use git2::Repository;
use std::path::Path;

use super::change_summary::{ChangeSummary, collect_change_summary};
use super::{DefaultBranchLag, WorktreeEntry, default_branch_names};

/// Resolved remote default branch ref reused across linked worktrees.
pub(super) struct DefaultBranchRef {
    ref_name: Vec<u8>,
    branch: String,
    short_branch: String,
    oid: git2::Oid,
}

pub(super) fn resolve_default_branch_ref(repo: &Repository) -> Option<DefaultBranchRef> {
    let (branch, short_branch) = default_branch_names(repo)?;
    let reference = repo
        .find_reference(&format!("refs/remotes/{branch}"))
        .ok()?
        .resolve()
        .ok()?;
    Some(DefaultBranchRef {
        ref_name: reference.name_bytes().to_vec(),
        branch,
        short_branch,
        oid: reference.target()?,
    })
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
/// over `repo.head()` and its upstream branch.
pub(super) fn collect_head_sync_info(
    repo: &Repository,
    compute_lags: bool,
    shared_default: Option<&DefaultBranchRef>,
) -> HeadSyncInfo {
    let Ok(head) = repo.head() else {
        return HeadSyncInfo {
            branch: "(no branch)".to_string(),
            head_oid: None,
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
        };
    };
    let target = head.target();
    let head_oid = target
        .or_else(|| head.peel_to_commit().ok().map(|commit| commit.id()))
        .map(|oid| oid.to_string());
    let branch_name = head.shorthand().unwrap_or("HEAD").to_string();

    if !head.is_branch() {
        return HeadSyncInfo {
            branch: branch_name,
            head_oid,
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
        };
    }
    let Some(local_oid) = target else {
        return HeadSyncInfo {
            branch: branch_name,
            head_oid,
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
        };
    };

    let upstream = repo
        .find_branch(&branch_name, git2::BranchType::Local)
        .ok()
        .and_then(|local| local.upstream().ok())
        .and_then(|upstream| upstream.get().resolve().ok());

    let (ahead, behind) = if let Some(upstream_oid) = upstream.as_ref().and_then(|u| u.target()) {
        repo.graph_ahead_behind(local_oid, upstream_oid)
            .unwrap_or((0, 0))
    } else {
        ahead_against_remote_tips(repo, local_oid)
    };

    let (default_branch_lag, base_branch_lag) = if compute_lags {
        compute_branch_lags(
            repo,
            &branch_name,
            local_oid,
            upstream.as_ref(),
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

fn compute_branch_lags(
    repo: &Repository,
    name: &str,
    oid: git2::Oid,
    upstream: Option<&git2::Reference<'_>>,
    shared_default: Option<&DefaultBranchRef>,
) -> (Option<DefaultBranchLag>, Option<Box<DefaultBranchLag>>) {
    let owned_default;
    let default = match shared_default {
        Some(default) => Some(default),
        None => {
            owned_default = resolve_default_branch_ref(repo);
            owned_default.as_ref()
        }
    };
    let lag = |target_name: &[u8], target_oid: git2::Oid, branch: String, short_branch: String| {
        if upstream.is_some_and(|upstream| upstream.name_bytes() == target_name) {
            return None;
        }
        let (_, behind) = repo.graph_ahead_behind(oid, target_oid).ok()?;
        (behind > 0).then_some(DefaultBranchLag {
            branch,
            short_branch,
            behind,
        })
    };
    let configured = (|| {
        let config = repo.config().ok()?;
        let base = config
            .get_string(&format!("branch.{name}.gitpaneBase"))
            .ok()?;
        base.strip_prefix("refs/remotes/")?;
        let reference = repo.find_reference(&base).ok()?.resolve().ok()?;
        let branch = reference.name().ok()?.strip_prefix("refs/remotes/")?;
        if default.is_some_and(|target| target.ref_name.as_slice() == reference.name_bytes()) {
            return None;
        }
        lag(
            reference.name_bytes(),
            reference.target()?,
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
/// Fast path: if HEAD's branch has a configured upstream, use git2's
/// `graph_ahead_behind` against that upstream's tip.
///
/// Fallback (no upstream, e.g. a freshly-created local branch): walk HEAD
/// hiding every `refs/remotes/*` tip, count what remains. Semantics match
/// `git log HEAD --not --remotes`. `behind` is always 0 in this case (there
/// is no single ref to be behind of). If the repo has no remote-tracking
/// refs at all, returns (0, 0) since "unpushed" needs a remote to mean
/// anything.
pub(super) fn compute_ahead_behind(repo: &Repository) -> (usize, usize) {
    let head = match repo.head() {
        Ok(h) => h,
        Err(_) => return (0, 0),
    };
    if !head.is_branch() {
        return (0, 0);
    }

    let local_oid = match head.target() {
        Some(oid) => oid,
        None => return (0, 0),
    };

    let branch_name = match head.shorthand() {
        Ok(name) => name,
        Err(_) => return (0, 0),
    };

    let branch = match repo.find_branch(branch_name, git2::BranchType::Local) {
        Ok(b) => b,
        Err(_) => return (0, 0),
    };

    if let Ok(upstream) = branch.upstream()
        && let Some(upstream_oid) = upstream.get().target()
    {
        return repo
            .graph_ahead_behind(local_oid, upstream_oid)
            .unwrap_or((0, 0));
    }

    ahead_against_remote_tips(repo, local_oid)
}

/// Count commits reachable from `local_oid` but not from any
/// `refs/remotes/*` tip. Used when the branch has no configured upstream.
fn ahead_against_remote_tips(repo: &Repository, local_oid: git2::Oid) -> (usize, usize) {
    let mut walk = match repo.revwalk() {
        Ok(w) => w,
        Err(_) => return (0, 0),
    };
    if walk.push(local_oid).is_err() {
        return (0, 0);
    }

    let mut any_remote = false;
    if let Ok(branches) = repo.branches(Some(git2::BranchType::Remote)) {
        for (branch, _) in branches.flatten() {
            if let Some(tip) = branch.get().target() {
                any_remote = true;
                let _ = walk.hide(tip);
            }
        }
    }

    if !any_remote {
        return (0, 0);
    }

    let count = walk.filter_map(Result::ok).count();
    (count, 0)
}

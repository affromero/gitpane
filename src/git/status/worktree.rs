use crate::config::SubmoduleConfig;
use crate::git::process::{kill_process_group, spawn_killable, unregister_killable_pid};
use git2::Repository;
use std::path::Path;

use super::change_summary::{ChangeSummary, collect_change_summary};
use super::{DefaultBranchLag, WorktreeEntry, default_branch_names};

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
    let mut entries = Vec::new();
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
        let branch = match wt_repo.head() {
            Ok(head) => head.shorthand().unwrap_or("HEAD").to_string(),
            Err(_) => "(no branch)".to_string(),
        };
        let (ahead, behind) = compute_ahead_behind(&wt_repo);
        let (default_branch_lag, base_branch_lag) = worktree_branch_lags(&wt_repo);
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
            branch,
            ahead,
            behind,
            default_branch_lag,
            base_branch_lag,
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

pub(super) fn worktree_branch_lags(
    repo: &Repository,
) -> (Option<DefaultBranchLag>, Option<Box<DefaultBranchLag>>) {
    let Ok(head) = repo.head() else {
        return (None, None);
    };
    let Some((name, oid)) = head
        .shorthand()
        .ok()
        .zip(head.target())
        .filter(|_| head.is_branch())
    else {
        return (None, None);
    };
    let upstream = repo
        .find_branch(name, git2::BranchType::Local)
        .ok()
        .and_then(|local| local.upstream().ok())
        .and_then(|upstream| upstream.get().resolve().ok());
    let default = default_branch_names(repo).and_then(|(branch, short)| {
        let reference = repo
            .find_reference(&format!("refs/remotes/{branch}"))
            .ok()?
            .resolve()
            .ok()?;
        Some((reference, branch, short))
    });
    let lag = |target: &git2::Reference<'_>, branch: String, short_branch: String| {
        if upstream
            .as_ref()
            .is_some_and(|upstream| upstream.name_bytes() == target.name_bytes())
        {
            return None;
        }
        let (_, behind) = repo.graph_ahead_behind(oid, target.target()?).ok()?;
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
        if default
            .as_ref()
            .is_some_and(|(target, _, _)| target.name_bytes() == reference.name_bytes())
        {
            return None;
        }
        lag(&reference, branch.to_owned(), branch.to_owned())
    })();
    (
        default.and_then(|(target, branch, short)| lag(&target, branch, short)),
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

    let local_oid = match head.target() {
        Some(oid) => oid,
        None => return (0, 0),
    };

    let branch_name = match head.shorthand() {
        Ok(name) => name.to_string(),
        Err(_) => return (0, 0),
    };

    let branch = match repo.find_branch(&branch_name, git2::BranchType::Local) {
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

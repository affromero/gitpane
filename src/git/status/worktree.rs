use std::path::Path;

use crate::config::SubmoduleConfig;
use crate::git::head::{GixHead, read_head_gix};
use crate::git::process::{kill_process_group, spawn_killable, unregister_killable_pid};
use crate::git::{ObjectId, open_gix, open_gix_cached};
use crate::worktree_details::created::CreationFacts;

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

/// Collect details for each linked worktree using `gix`.
pub(super) fn collect_worktree_info(
    repo: &gix::Repository,
    sub_cfg: &SubmoduleConfig,
    allow_worktree: Option<&dyn Fn(&Path) -> bool>,
    concurrent_poll: bool,
) -> color_eyre::Result<Vec<WorktreeEntry>> {
    let proxies = match repo.worktrees() {
        Ok(proxies) => proxies,
        Err(error) if allow_worktree.is_some() => return Err(error.into()),
        Err(_) => return Ok(Vec::new()),
    };
    if proxies.is_empty() {
        return Ok(Vec::new());
    }
    let shared_default = resolve_default_branch_ref_gix(repo);
    let mut entries = Vec::with_capacity(proxies.len());
    for proxy in proxies {
        let raw_id = match proxy.id() {
            Ok(id) => id,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        let name = match std::str::from_utf8(raw_id.as_ref()) {
            Ok(name) => name.to_owned(),
            Err(_) if allow_worktree.is_some() => {
                return Err(color_eyre::eyre::eyre!("worktree name is not valid UTF-8"));
            }
            Err(_) => continue,
        };
        let wt_path = match proxy.base() {
            Ok(path) => path,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        if allow_worktree.is_some_and(|allow| !allow(&wt_path)) {
            continue;
        }
        let wt_repo = match if concurrent_poll {
            open_gix_cached(&wt_path)
        } else {
            open_gix(&wt_path)
        } {
            Ok(wt_repo) => wt_repo,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        let sync = collect_head_sync_info_gix(&wt_repo, true, shared_default.as_ref());
        let summary = match collect_change_summary(
            &wt_repo,
            &wt_path,
            false,
            sub_cfg,
            allow_worktree.is_some(),
            concurrent_poll,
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
                cli_branch_info: None,
            },
        };
        let (branch, ahead, behind) = if let Some((b, _, a, bh)) = summary.cli_branch_info {
            (b, a, bh)
        } else {
            (sync.branch, sync.ahead, sync.behind)
        };
        let bound_task_id = read_branch_task_id_gix(&wt_repo, &branch);

        let admin_dir = proxy.git_dir().to_path_buf();
        let creation = CreationFacts::read(&admin_dir, &wt_path);
        entries.push(WorktreeEntry {
            name,
            path: wt_path,
            admin_dir,
            creation,
            branch,
            ahead,
            behind,
            default_branch_lag: sync.default_branch_lag,
            base_branch_lag: sync.base_branch_lag,
            bound_task_id,
            is_dirty: summary.is_dirty,
            file_count: summary.file_count_lower_bound,
            has_dirty_submodules: summary.has_dirty_submodules,
            has_unpushed_submodules: summary.has_unpushed_submodules,
            checkout_submodules: summary.checkout_submodules,
        });
    }
    Ok(entries)
}

/// Read `branch.<name>.gitpaneTask` (falling back to legacy `gitpaneBead`) from
/// local Git config via `gix` without spawning a subprocess.
fn read_branch_task_id_gix(repo: &gix::Repository, branch: &str) -> Option<String> {
    if branch.is_empty() || branch == "HEAD" || branch == "(no branch)" {
        return None;
    }
    let config = repo.config_snapshot();
    for key in [
        crate::tasks::binding::GIT_CONFIG_TASK_KEY,
        crate::tasks::binding::LEGACY_GIT_CONFIG_TASK_KEY,
    ] {
        if let Some(val) = config.string_by("branch", Some(branch.into()), key)
            && let Ok(text) = std::str::from_utf8(val.as_ref())
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Run `git fetch` with a 30-second timeout to update remote-tracking refs.
/// Uses the CLI so SSH agent and credential helpers work out of the box.
/// Returns `true` on success, `false` on failure/timeout.
pub(super) fn fetch_remote_silent(path: &Path) -> bool {
    use wait_timeout::ChildExt;

    let mut cmd = crate::git::process::git_command(path);
    cmd.arg("fetch")
        .arg("--quiet")
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut c = match spawn_killable(&mut cmd) {
        Ok(c) => c,
        Err(_) => return false,
    };
    let pid = c.id() as i32;

    let result = match c.wait_timeout(std::time::Duration::from_secs(30)) {
        Ok(Some(status)) => status.success(),
        Ok(None) => {
            kill_process_group(&mut c);
            let _ = c.wait();
            false
        }
        Err(_) => {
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

/// Returns `(ahead, behind)` for an attached branch ref relative to its
/// upstream tracking branch, or `(ahead_against_remote_tips, 0)` when no
/// upstream is configured.
pub(super) fn compute_attached_ahead_behind_gix(
    repo: &gix::Repository,
    ref_name: &[u8],
    oid: ObjectId,
) -> (usize, usize) {
    if !ref_name.starts_with(b"refs/heads/") {
        return (0, 0);
    }
    if let Some((_, upstream_oid)) = resolve_upstream_ref_gix(repo, ref_name) {
        return ahead_behind_gix(repo, oid.to_gix(), upstream_oid.to_gix()).unwrap_or((0, 0));
    }
    ahead_against_remote_tips_gix(repo, oid.to_gix())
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

use std::collections::HashSet;
use std::io;
use std::ops::ControlFlow;
use std::path::PathBuf;

use crate::git::head::{GixHead, WorktreeScanOptions, collect_worktree_changes_gix, read_head_gix};
use crate::git::{ObjectId, open_index_or_empty};

use super::super::worktree::compute_attached_ahead_behind_gix;
use super::super::{SubmoduleHead, SubmoduleWarn, default_branch_names_gix};
use super::{
    SubmoduleError, SubmoduleIgnore, SubmoduleStatusFlags, open_verified_submodule_repo,
    registration_setting, regular_submodule_blocker, submodule_registrations_with_index,
    validate_relative_submodule_path,
};

pub(in crate::git::status) struct ChildObservation {
    pub(in crate::git::status) status: SubmoduleStatusFlags,
    pub(in crate::git::status) head_oid: Option<ObjectId>,
}

pub(in crate::git::status) fn diff_submodule_ignore(
    repo: &gix::Repository,
) -> Result<SubmoduleIgnore, SubmoduleError> {
    let snapshot = repo.config_snapshot();
    let config = snapshot.plumbing();
    let Some(sections) = config.sections_by_name("diff") else {
        return Ok(SubmoduleIgnore::Unspecified);
    };
    let mut found: Option<Option<Vec<u8>>> = None;
    for section in sections {
        if section.header().subsection_name().is_some() {
            continue;
        }
        if let Some(implicit) = section.value_implicit("ignoreSubmodules") {
            found = Some(implicit.map(Into::into));
        }
    }
    match found {
        None => Ok(SubmoduleIgnore::Unspecified),
        Some(None) => Ok(SubmoduleIgnore::All),
        Some(Some(bytes)) => {
            Ok(registration_setting(b"ignore", Some(&bytes)).unwrap_or(SubmoduleIgnore::None))
        }
    }
}

/// Choose the less restrictive of two ignore levels so a single `observe_child`
/// pass collects every bit needed by both views, and each view can be masked
/// with [`mask_submodule_status`].
pub(in crate::git::status) fn less_restrictive_ignore(
    a: SubmoduleIgnore,
    b: SubmoduleIgnore,
) -> SubmoduleIgnore {
    let rank = |level: SubmoduleIgnore| match level {
        SubmoduleIgnore::None | SubmoduleIgnore::Unspecified => 0,
        SubmoduleIgnore::Untracked => 1,
        SubmoduleIgnore::Dirty => 2,
        SubmoduleIgnore::All => 3,
    };
    if rank(a) <= rank(b) { a } else { b }
}

/// Project a child observation captured at a less restrictive ignore level down
/// to `ignore` without re-diffing the child repository.
pub(in crate::git::status) fn mask_submodule_status(
    status: SubmoduleStatusFlags,
    ignore: SubmoduleIgnore,
) -> SubmoduleStatusFlags {
    match ignore {
        SubmoduleIgnore::All => SubmoduleStatusFlags::empty(),
        SubmoduleIgnore::Dirty => {
            status
                & (SubmoduleStatusFlags::WD_ADDED
                    | SubmoduleStatusFlags::WD_DELETED
                    | SubmoduleStatusFlags::WD_MODIFIED)
        }
        SubmoduleIgnore::Untracked => status - SubmoduleStatusFlags::WD_UNTRACKED,
        SubmoduleIgnore::None | SubmoduleIgnore::Unspecified => status,
    }
}

/// Inspect an already opened checkout independently of the parent's
/// submodule cache. Match Git's separate child index/workdir dirty signals.
#[cfg(test)]
pub(in crate::git::status) fn observe_child(
    child: &gix::Repository,
    recorded: Option<ObjectId>,
    ignore: SubmoduleIgnore,
) -> Result<ChildObservation, SubmoduleError> {
    let canonical = child
        .workdir()
        .ok_or_else(|| SubmoduleError::new("Submodule has no working tree"))?
        .canonicalize()
        .map_err(|error| SubmoduleError::new(error.to_string()))?;
    observe_child_with_canonical(child, canonical, recorded, ignore, true)
}

pub(in crate::git::status) fn observe_child_with_canonical(
    child: &gix::Repository,
    canonical_root: PathBuf,
    recorded: Option<ObjectId>,
    ignore: SubmoduleIgnore,
    strict: bool,
) -> Result<ChildObservation, SubmoduleError> {
    observe_child_inner(
        child,
        canonical_root,
        recorded,
        ignore,
        strict,
        0,
        &mut HashSet::new(),
    )
}

fn observe_child_inner(
    child: &gix::Repository,
    canonical: PathBuf,
    recorded: Option<ObjectId>,
    ignore: SubmoduleIgnore,
    strict: bool,
    depth: usize,
    seen: &mut HashSet<PathBuf>,
) -> Result<ChildObservation, SubmoduleError> {
    let root = child
        .workdir()
        .ok_or_else(|| SubmoduleError::new("Submodule has no working tree"))?;
    if depth >= 32 || seen.len() >= 1024 || !seen.insert(canonical) {
        return Err(SubmoduleError::new(
            "Submodule nesting exceeds the inspection limit",
        ));
    }
    let head = match read_head_gix(child) {
        Ok(head) => head,
        Err(error) if strict => return Err(error.into()),
        Err(_) => {
            return Ok(ChildObservation {
                status: SubmoduleStatusFlags::empty(),
                head_oid: None,
            });
        }
    };
    let head_commit = match head {
        GixHead::Unborn { .. } => None,
        GixHead::Attached { oid, .. } | GixHead::Detached { oid } => {
            let commit = child.find_object(oid.to_gix())?.peel_to_commit()?;
            Some((ObjectId::from(commit.id), commit.tree_id()?.detach()))
        }
    };
    let head_oid = head_commit.map(|(oid, _)| oid);
    let mut status = SubmoduleStatusFlags::empty();
    if ignore == SubmoduleIgnore::All {
        return Ok(ChildObservation { status, head_oid });
    }
    match (recorded, head_oid) {
        (None, Some(_)) => status |= SubmoduleStatusFlags::WD_ADDED,
        (Some(_), None) => status |= SubmoduleStatusFlags::WD_DELETED,
        (Some(old), Some(new)) if old != new => status |= SubmoduleStatusFlags::WD_MODIFIED,
        _ => {}
    }
    if ignore == SubmoduleIgnore::Dirty {
        return Ok(ChildObservation { status, head_oid });
    }
    let index = open_index_or_empty(child)
        .map_err(|error| SubmoduleError::new(format!("Failed to read submodule index: {error}")))?;
    if let Some((_, tree_id)) = head_commit {
        let mut has_staged = false;
        if !index.is_sparse() && !crate::git::head::index_matches_head_tree_fast(&index, &tree_id) {
            child.tree_index_status(
                &tree_id,
                &index,
                None,
                gix::status::tree_index::TrackRenames::Disabled,
                |_, _, _| {
                    has_staged = true;
                    Ok(ControlFlow::Break(()))
                },
            )?;
        }
        if has_staged {
            status |= SubmoduleStatusFlags::WD_INDEX_MODIFIED;
        }
    }
    let working = collect_worktree_changes_gix(
        child,
        &index,
        &[],
        WorktreeScanOptions {
            include_untracked: ignore == SubmoduleIgnore::None,
            recurse_untracked_dirs: false,
            include_ignored: false,
            recurse_ignored_dirs: false,
            emit_tracked: false,
            exclude_submodules: false,
            thread_limit: Some(1),
        },
    )?;
    for change in working {
        if change.flags.is_wt_new() && !change.is_intent_to_add {
            status |= SubmoduleStatusFlags::WD_UNTRACKED;
        } else {
            status |= SubmoduleStatusFlags::WD_WD_MODIFIED;
        }
    }
    // Inspect registered nested checkouts explicitly while validating every
    // child path against symlinks and regular-file blockers.
    let diff_ignore = diff_submodule_ignore(child)?;
    for nested in submodule_registrations_with_index(child, &index)? {
        let nested_ignore = if diff_ignore == SubmoduleIgnore::Unspecified {
            nested.ignore
        } else {
            diff_ignore
        };
        if nested.index_oid.is_none() || nested_ignore == SubmoduleIgnore::All {
            continue;
        }
        validate_relative_submodule_path(&nested.path)?;
        let path = root.join(&nested.path);
        if path
            .symlink_metadata()
            .is_ok_and(|entry| entry.file_type().is_symlink())
            || regular_submodule_blocker(&path)
                .map_err(|error| SubmoduleError::new(error.to_string()))?
                .is_some()
        {
            continue;
        }
        match path.join(".git").symlink_metadata() {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(SubmoduleError::new(error.to_string())),
        }
        let (repository, nested_canonical) = open_verified_submodule_repo(&path)
            .map_err(|error| SubmoduleError::new(error.to_string()))?;
        let observation = observe_child_inner(
            &repository,
            nested_canonical,
            nested.index_oid,
            nested_ignore,
            strict,
            depth + 1,
            seen,
        )?;
        if working_submodule_modified(observation.status) {
            status |= SubmoduleStatusFlags::WD_WD_MODIFIED;
        }
    }
    Ok(ChildObservation { status, head_oid })
}

pub(in crate::git::status) fn working_submodule_modified(status: SubmoduleStatusFlags) -> bool {
    status.intersects(
        SubmoduleStatusFlags::WD_ADDED
            | SubmoduleStatusFlags::WD_DELETED
            | SubmoduleStatusFlags::WD_MODIFIED
            | SubmoduleStatusFlags::WD_INDEX_MODIFIED
            | SubmoduleStatusFlags::WD_WD_MODIFIED
            | SubmoduleStatusFlags::WD_UNTRACKED,
    )
}

#[derive(Default)]
pub(in crate::git::status) struct SubmoduleHeadSync {
    pub(in crate::git::status) head: Option<SubmoduleHead>,
    pub(in crate::git::status) ahead: usize,
    pub(in crate::git::status) behind: usize,
    pub(in crate::git::status) warn: SubmoduleWarn,
}

/// Observe a validated child's HEAD, optional upstream sync counts, and
/// push/merge warnings using the parent's staged pointer.
pub(in crate::git::status) fn submodule_head_and_warn(
    parent: &gix::Repository,
    inner: &gix::Repository,
    recorded: Option<ObjectId>,
    branch: Option<&[u8]>,
    include_sync: bool,
    warn_enabled: bool,
) -> SubmoduleHeadSync {
    let compute_sync = include_sync || (warn_enabled && recorded.is_some());
    let (head, ahead, behind) = read_submodule_head_and_sync(inner, compute_sync);
    let warn = if warn_enabled {
        compute_submodule_warn(recorded, parent, inner, branch, ahead)
    } else {
        SubmoduleWarn::default()
    };
    SubmoduleHeadSync {
        head,
        ahead,
        behind,
        warn,
    }
}

/// Read the submodule's current branch (distinguishing unborn branches,
/// detached HEAD, and unreadable HEAD) and, when requested, its `(ahead,
/// behind)` counts relative to upstream.
fn read_submodule_head_and_sync(
    inner: &gix::Repository,
    compute_sync: bool,
) -> (Option<SubmoduleHead>, usize, usize) {
    match read_head_gix(inner) {
        Ok(GixHead::Attached { ref_name, oid }) => {
            let head = match ref_name
                .strip_prefix(b"refs/heads/")
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
            {
                Some(short) => SubmoduleHead::Branch(short.to_string()),
                None => SubmoduleHead::Detached,
            };
            let (ahead, behind) = if compute_sync {
                compute_attached_ahead_behind_gix(inner, &ref_name, oid)
            } else {
                (0, 0)
            };
            (Some(head), ahead, behind)
        }
        Ok(GixHead::Unborn { .. }) => (Some(SubmoduleHead::Unborn), 0, 0),
        Ok(GixHead::Detached { .. }) => (Some(SubmoduleHead::Detached), 0, 0),
        Err(_) => (None, 0, 0),
    }
}

/// Compute "you owe a push/merge" warnings for a submodule, given an already
/// open handle to it. Uses the parent's staged index pointer so the warning
/// fires before the parent commit ships.
fn compute_submodule_warn(
    recorded: Option<ObjectId>,
    parent: &gix::Repository,
    inner: &gix::Repository,
    branch: Option<&[u8]>,
    unpushed_commits: usize,
) -> SubmoduleWarn {
    let Some(recorded) = recorded else {
        return SubmoduleWarn::default();
    };
    let recorded_gix = recorded.to_gix();

    if inner.find_header(recorded_gix).is_err() {
        return SubmoduleWarn {
            unpushed_commits,
            pointer_unreachable: true,
            needs_merge_to_default: false,
        };
    }

    let target_tip = match branch {
        Some(branch) => declared_branch_tip(parent, inner, branch),
        None => default_branch_tip(inner),
    };
    if let Some(tip) = target_tip
        && reaches(inner, tip, recorded_gix)
    {
        return SubmoduleWarn {
            unpushed_commits,
            pointer_unreachable: false,
            needs_merge_to_default: false,
        };
    }

    if !remote_reaches(inner, recorded_gix, target_tip) {
        return SubmoduleWarn {
            unpushed_commits,
            pointer_unreachable: true,
            needs_merge_to_default: false,
        };
    }

    SubmoduleWarn {
        unpushed_commits,
        pointer_unreachable: false,
        needs_merge_to_default: target_tip.is_some(),
    }
}

fn declared_branch_tip(
    parent: &gix::Repository,
    inner: &gix::Repository,
    branch: &[u8],
) -> Option<gix::ObjectId> {
    let parent_head;
    let branch = if branch == b"." {
        parent_head = read_head_gix(parent).ok()?;
        parent_head
            .symbolic_target_bytes()?
            .strip_prefix(b"refs/heads/")?
    } else {
        branch
    };
    let remote = crate::git::preferred_remote_gix(inner)?;
    let branch = std::str::from_utf8(branch).ok()?;
    let reference = inner
        .try_find_reference(&format!("refs/remotes/{remote}/{branch}"))
        .ok()??;
    reference.target().try_id().map(ToOwned::to_owned)
}

/// Whether `recorded` is reachable from `tip` (equal, or an ancestor of it).
fn reaches(inner: &gix::Repository, tip: gix::ObjectId, recorded: gix::ObjectId) -> bool {
    tip == recorded
        || inner
            .merge_base(tip, recorded)
            .ok()
            .flatten()
            .is_some_and(|base| base.detach() == recorded)
}

/// Whether `recorded` is reachable from any `refs/remotes/*` branch tip,
/// skipping `already_checked` (which was tested against `recorded` first).
fn remote_reaches(
    inner: &gix::Repository,
    recorded: gix::ObjectId,
    already_checked: Option<gix::ObjectId>,
) -> bool {
    let Ok(platform) = inner.references() else {
        return false;
    };
    let Ok(branches) = platform.remote_branches() else {
        return false;
    };
    let mut tips = HashSet::new();
    for reference in branches.flatten() {
        let Some(tip) = reference.target().try_id().map(ToOwned::to_owned) else {
            continue;
        };
        if tip == recorded {
            return true;
        }
        if already_checked != Some(tip) {
            tips.insert(tip);
        }
    }
    if tips.is_empty() {
        return false;
    }
    let cache = inner.commit_graph_if_enabled().ok().flatten();
    let mut graph = inner.revision_graph(cache.as_ref());
    tips.into_iter().any(|tip| {
        inner
            .merge_base_with_graph(tip, recorded, &mut graph)
            .ok()
            .flatten()
            .is_some_and(|base| base.detach() == recorded)
    })
}

/// Resolve the submodule's default-branch tip using the preferred remote
/// (`origin` when present, else the first remote alphabetically). `None` when
/// no default ref resolves.
fn default_branch_tip(inner: &gix::Repository) -> Option<gix::ObjectId> {
    let (branch, _) = default_branch_names_gix(inner)?;
    let mut reference = inner
        .try_find_reference(&format!("refs/remotes/{branch}"))
        .ok()??;
    reference.follow_to_object().ok().map(gix::Id::detach)
}

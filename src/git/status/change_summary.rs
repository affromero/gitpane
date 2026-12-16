use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::config::SubmoduleConfig;
use crate::git::cli_status::{CliFallbackReason, fallback_reason, query_cli_status};
use crate::git::head::{
    FileStatusFlags, WorktreeScanOptions, bytes_to_path, collect_index_changes_gix,
    collect_worktree_changes_gix,
};
use crate::git::{open_index_or_empty, status_thread_limit};

use super::submodule::{
    SubmoduleHeadSync, SubmoduleIgnore, SubmoduleRegistration, SubmoduleStatusFlags,
    diff_submodule_ignore, less_restrictive_ignore, mask_submodule_status,
    observe_child_with_canonical, open_verified_submodule_repo, regular_submodule_blocker,
    submodule_head_and_warn, submodule_registrations_with_index, validate_relative_submodule_path,
    working_submodule_modified,
};
use super::{FileEntry, FileStatus, SubmoduleInfo, SubmoduleState, SubmoduleWarn};

pub(super) struct ChangeSummary {
    pub(super) files: Vec<FileEntry>,
    pub(super) file_count_lower_bound: usize,
    pub(super) is_dirty: bool,
    pub(super) has_submodules: bool,
    pub(super) submodules: Vec<SubmoduleInfo>,
    pub(super) checkout_submodules: Vec<SubmoduleInfo>,
    pub(super) has_dirty_submodules: bool,
    pub(super) has_unpushed_submodules: bool,
    pub(super) cli_branch_info: Option<(String, Option<String>, usize, usize)>,
}

pub(super) fn file_entry(path: PathBuf, s: FileStatusFlags) -> Option<FileEntry> {
    let status = if s.is_conflicted() {
        FileStatus::Conflicted
    } else if s.is_index_new() || s.is_wt_new() {
        if s.is_wt_new() && !s.is_index_new() {
            FileStatus::Untracked
        } else {
            FileStatus::Added
        }
    } else if s.is_index_deleted() || s.is_wt_deleted() {
        FileStatus::Deleted
    } else if s.is_index_renamed() || s.is_wt_renamed() {
        FileStatus::Renamed
    } else if s.is_index_modified()
        || s.is_wt_modified()
        || s.is_index_typechange()
        || s.is_wt_typechange()
    {
        FileStatus::Modified
    } else {
        return None;
    };
    Some(FileEntry {
        path,
        status,
        staged: s.is_index_new()
            || s.is_index_modified()
            || s.is_index_deleted()
            || s.is_index_renamed()
            || s.is_index_typechange(),
        unstaged: s.is_wt_new()
            || s.is_wt_modified()
            || s.is_wt_deleted()
            || s.is_wt_renamed()
            || s.is_wt_typechange(),
        is_submodule: false,
        submodule_state: None,
        submodule_warn: SubmoduleWarn::default(),
        submodule_head: None,
        recorded_commits: None,
    })
}

pub(super) struct SubmoduleObservation {
    pub(super) path: PathBuf,
    pub(super) in_index: bool,
    pub(super) status: SubmoduleStatusFlags,
    pub(super) details: Option<SubmoduleInfo>,
    pub(super) listing: Option<SubmoduleInfo>,
}

pub(super) struct SubmoduleObservationOptions<'a> {
    pub(super) strict: bool,
    pub(super) preloaded: Option<&'a [SubmoduleRegistration]>,
    pub(super) has_gitmodules: bool,
    pub(super) include_checkout_sync: bool,
}

pub(super) fn collect_submodule_observations(
    repo: &gix::Repository,
    index: &gix::index::State,
    path: &Path,
    sub_cfg: &SubmoduleConfig,
    options: SubmoduleObservationOptions<'_>,
) -> color_eyre::Result<Vec<SubmoduleObservation>> {
    let SubmoduleObservationOptions {
        strict,
        preloaded,
        has_gitmodules,
        include_checkout_sync,
    } = options;
    let mut submodules = Vec::new();
    let display_details = has_gitmodules;
    if !sub_cfg.ignore_dirty || sub_cfg.warn_unpushed {
        let diff_ignore = diff_submodule_ignore(repo)?;
        let owned_subs;
        let subs: &[SubmoduleRegistration] = match preloaded {
            Some(subs) => subs,
            None => {
                owned_subs = match submodule_registrations_with_index(repo, index) {
                    Ok(subs) => subs,
                    Err(error) if strict => return Err(error.into()),
                    Err(_) => Vec::new(),
                };
                &owned_subs
            }
        };
        for sub in subs {
            let name = match std::str::from_utf8(&sub.name) {
                Ok(name) => name.to_string(),
                Err(error) if strict => return Err(error.into()),
                Err(_) => String::new(),
            };
            let sub_path = &sub.path;
            validate_relative_submodule_path(sub_path)?;
            let child_path = path.join(sub_path);
            let replaced_link = child_path
                .symlink_metadata()
                .is_ok_and(|entry| entry.file_type().is_symlink());

            // Dirty-state mapping (gated on !ignore_dirty).
            let uninitialized = if replaced_link {
                true
            } else if strict {
                match child_path.join(".git").symlink_metadata() {
                    Ok(_) => false,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                    Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => {
                        if regular_submodule_blocker(&child_path)?.is_some() {
                            true
                        } else {
                            return Err(error.into());
                        }
                    }
                    Err(error) => return Err(error.into()),
                }
            } else {
                false
            };
            let ignore = sub.ignore;
            let working_inspection = !sub_cfg.ignore_dirty
                && !matches!(
                    diff_ignore,
                    SubmoduleIgnore::Unspecified | SubmoduleIgnore::All
                );
            let include_sync = include_checkout_sync && display_details;
            let mut missing_checkout = false;
            let inner = if uninitialized
                || (ignore == SubmoduleIgnore::All
                    && !sub_cfg.warn_unpushed
                    && !working_inspection
                    && !include_sync)
            {
                None
            } else {
                match open_verified_submodule_repo(&child_path) {
                    Ok(opened) => Some(opened),
                    Err(error) if strict => return Err(error),
                    Err(error) => {
                        missing_checkout =
                            error.downcast_ref::<std::io::Error>().is_some_and(|error| {
                                matches!(
                                    error.kind(),
                                    std::io::ErrorKind::NotFound
                                        | std::io::ErrorKind::NotADirectory
                                )
                            });
                        None
                    }
                }
            };
            let inspect = if sub_cfg.ignore_dirty && !strict {
                SubmoduleIgnore::Dirty
            } else {
                ignore
            };
            let needs_diff_view = !sub_cfg.ignore_dirty
                && diff_ignore != SubmoduleIgnore::Unspecified
                && diff_ignore != inspect;
            let observe_level = if needs_diff_view {
                less_restrictive_ignore(inspect, diff_ignore)
            } else {
                inspect
            };
            let raw_observation = inner
                .as_ref()
                .map(|(inner, canonical)| {
                    observe_child_with_canonical(
                        inner,
                        canonical.clone(),
                        sub.index_oid,
                        observe_level,
                        strict,
                    )
                })
                .transpose()?;
            let status = if !sub_cfg.ignore_dirty || (strict && sub_cfg.warn_unpushed) {
                if replaced_link && ignore == SubmoduleIgnore::All {
                    Some(SubmoduleStatusFlags::empty())
                } else if uninitialized {
                    Some(SubmoduleStatusFlags::WD_UNINITIALIZED)
                } else if let Some(observation) = &raw_observation {
                    Some(mask_submodule_status(observation.status, inspect))
                } else if ignore == SubmoduleIgnore::All {
                    Some(SubmoduleStatusFlags::empty())
                } else if child_path.is_dir() && !child_path.join(".git").exists() {
                    Some(SubmoduleStatusFlags::WD_UNINITIALIZED)
                } else {
                    Some(SubmoduleStatusFlags::WD_DELETED)
                }
            } else {
                None
            };
            let state = if sub_cfg.ignore_dirty {
                None
            } else {
                let status = status.unwrap_or(SubmoduleStatusFlags::empty());
                if status.is_wd_uninitialized() {
                    Some(SubmoduleState::Uninitialized)
                } else if status.is_wd_wd_modified()
                    || status.contains(SubmoduleStatusFlags::WD_UNTRACKED)
                {
                    Some(SubmoduleState::Dirty)
                } else if status.is_wd_modified()
                    || status.contains(SubmoduleStatusFlags::WD_INDEX_MODIFIED)
                {
                    Some(SubmoduleState::Modified)
                } else {
                    None
                }
            };

            let is_uninit = state == Some(SubmoduleState::Uninitialized)
                || status.is_some_and(|status| status.is_wd_uninitialized());
            let SubmoduleHeadSync {
                head,
                ahead,
                behind,
                warn,
            } = if !is_uninit
                && (include_sync || state.is_some() || sub_cfg.warn_unpushed)
                && let Some((inner, _)) = &inner
            {
                submodule_head_and_warn(
                    repo,
                    inner,
                    sub.index_oid,
                    sub.branch.as_deref(),
                    include_sync,
                    sub_cfg.warn_unpushed,
                )
            } else {
                SubmoduleHeadSync::default()
            };

            let has_dirty_signal = state.is_some();
            let has_warn_signal = !warn.is_clean();

            let working_status = if needs_diff_view {
                raw_observation
                    .as_ref()
                    .map(|observed| mask_submodule_status(observed.status, diff_ignore))
                    .unwrap_or(SubmoduleStatusFlags::empty())
            } else {
                status.unwrap_or(SubmoduleStatusFlags::empty())
            };

            let (details, listing) = if display_details {
                let head_oid = sub.head_oid.map(|id| id.to_string());
                let workdir_oid = raw_observation
                    .as_ref()
                    .and_then(|observation| observation.head_oid)
                    .map(|id| id.to_string());
                let mut listing = SubmoduleInfo {
                    name,
                    path: sub_path.clone(),
                    state,
                    head,
                    head_oid,
                    workdir_oid,
                    ahead,
                    behind,
                    warn,
                };
                let details = (has_dirty_signal || has_warn_signal).then(|| listing.clone());
                if listing.state.is_none() && (replaced_link || is_uninit || missing_checkout) {
                    listing.state = Some(SubmoduleState::Uninitialized);
                }
                (details, Some(listing))
            } else {
                (None, None)
            };
            submodules.push(SubmoduleObservation {
                path: sub_path.clone(),
                in_index: sub.index_oid.is_some(),
                status: working_status,
                details,
                listing,
            });
        }
    }
    Ok(submodules)
}

fn path_key_from_bytes(bytes: &[u8]) -> color_eyre::Result<OsString> {
    bytes_to_path(bytes)
        .map(PathBuf::into_os_string)
        .map_err(|message| color_eyre::eyre::eyre!(message))
}

pub(super) fn collect_change_summary(
    repo: &gix::Repository,
    path: &Path,
    recurse_untracked_dirs: bool,
    sub_cfg: &SubmoduleConfig,
    strict: bool,
    concurrent_poll: bool,
) -> color_eyre::Result<ChangeSummary> {
    if repo.is_bare() {
        return Ok(ChangeSummary {
            files: Vec::new(),
            file_count_lower_bound: 0,
            is_dirty: false,
            has_submodules: false,
            submodules: Vec::new(),
            checkout_submodules: Vec::new(),
            has_dirty_submodules: false,
            has_unpushed_submodules: false,
            cli_branch_info: None,
        });
    }
    let index = open_index_or_empty(repo)?;
    // Preserve Git's distinct `child` staged deletion and `child/`
    // untracked-directory entries. Path equality normalizes that separator.
    let mut flags = BTreeMap::<OsString, FileStatusFlags>::new();
    let mut recorded_commits = BTreeMap::new();
    let mut cli_branch_info = None;

    let fallback = fallback_reason(repo, Some(&index));
    if let Some(reason) = fallback {
        let report = query_cli_status(
            path,
            recurse_untracked_dirs,
            sub_cfg.ignore_dirty,
            false,
            &[],
        )?;
        if reason == CliFallbackReason::Reftable {
            cli_branch_info = Some((report.branch, report.head_oid, report.ahead, report.behind));
        }
        for entry in report.entries {
            let key = OsString::from(&entry.path);
            *flags.entry(key).or_insert(FileStatusFlags::empty()) |= entry.flags;
        }
    } else {
        let index_changes = collect_index_changes_gix(repo, &index, &[], true)?;
        let worktree_changes = collect_worktree_changes_gix(
            repo,
            &index,
            &[],
            WorktreeScanOptions {
                include_untracked: true,
                recurse_untracked_dirs,
                include_ignored: false,
                recurse_ignored_dirs: false,
                emit_tracked: false,
                exclude_submodules: sub_cfg.ignore_dirty,
                thread_limit: status_thread_limit(concurrent_poll),
            },
        )?;
        let non_pure_wt_paths: HashSet<&[u8]> = if sub_cfg.ignore_dirty {
            worktree_changes
                .iter()
                .filter(|change| !change.is_pure_gitlink)
                .map(|change| change.path.as_slice())
                .collect()
        } else {
            HashSet::new()
        };
        for change in index_changes {
            if sub_cfg.ignore_dirty
                && change.is_pure_gitlink
                && !non_pure_wt_paths.contains(change.path.as_slice())
            {
                continue;
            }
            let key = path_key_from_bytes(&change.path)?;
            if let Some(commits) = change.recorded_commits {
                recorded_commits.insert(key.clone(), commits);
            }
            *flags.entry(key).or_insert(FileStatusFlags::empty()) |= change.flags;
        }
        for change in worktree_changes {
            let mut raw = change.path;
            if !recurse_untracked_dirs && change.is_untracked_dir && !raw.ends_with(b"/") {
                raw.push(b'/');
            }
            let key = path_key_from_bytes(&raw)?;
            *flags.entry(key).or_insert(FileStatusFlags::empty()) |= change.flags;
        }
    }

    // Detect submodules once by checking for .gitmodules
    let has_submodules = path.join(".gitmodules").is_file();
    let observations = if fallback == Some(CliFallbackReason::Reftable) {
        Vec::new()
    } else {
        collect_submodule_observations(
            repo,
            &index,
            path,
            sub_cfg,
            SubmoduleObservationOptions {
                strict,
                preloaded: None,
                has_gitmodules: has_submodules,
                include_checkout_sync: !strict,
            },
        )?
    };
    if !sub_cfg.ignore_dirty {
        for module in &observations {
            if module.in_index && working_submodule_modified(module.status) {
                *flags
                    .entry(module.path.as_os_str().to_owned())
                    .or_insert(FileStatusFlags::empty()) |= FileStatusFlags::WT_MODIFIED;
            }
        }
    }
    let mut files: Vec<_> = flags
        .into_iter()
        .filter_map(|(path, flags)| {
            let commits = recorded_commits.remove(&path);
            let mut entry = file_entry(path.into(), flags)?;
            entry.recorded_commits = commits;
            entry.is_submodule = commits.is_some();
            Some(entry)
        })
        .collect();

    let is_dirty = !files.is_empty();
    let mut file_count_lower_bound = files.len();

    let mut checkout_submodules = Vec::new();
    let mut submodules = Vec::new();
    for module in observations {
        if let Some(listing) = module.listing {
            checkout_submodules.push(listing);
        }
        if let Some(details) = module.details {
            submodules.push(details);
        }
    }
    let mut has_dirty_submodules = false;
    let mut has_unpushed_submodules = false;
    if !submodules.is_empty() {
        let file_index: HashMap<PathBuf, usize> = files
            .iter()
            .enumerate()
            .map(|(i, file)| (file.path.clone(), i))
            .collect();
        for module in &submodules {
            let has_dirty_signal = module.state.is_some();
            has_dirty_submodules |= has_dirty_signal;
            has_unpushed_submodules |= !module.warn.is_clean();

            if let Some(&idx) = file_index.get(&module.path) {
                let file_entry = &mut files[idx];
                file_entry.is_submodule = true;
                file_entry.submodule_state = module.state.clone();
                file_entry.submodule_warn = module.warn;
                file_entry.submodule_head = module.head.clone();
            } else {
                files.push(FileEntry {
                    path: module.path.clone(),
                    status: FileStatus::Modified,
                    staged: false,
                    unstaged: true,
                    is_submodule: true,
                    submodule_state: module.state.clone(),
                    submodule_warn: module.warn,
                    submodule_head: module.head.clone(),
                    recorded_commits: None,
                });
                if has_dirty_signal {
                    file_count_lower_bound += 1;
                }
            }
        }
    }

    Ok(ChangeSummary {
        files,
        file_count_lower_bound,
        is_dirty: is_dirty || has_dirty_submodules,
        has_submodules,
        submodules,
        checkout_submodules,
        has_dirty_submodules,
        has_unpushed_submodules,
        cli_branch_info,
    })
}

impl FileStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "?",
            Self::Conflicted => "C",
        }
    }
}

use crate::config::SubmoduleConfig;
use git2::{Repository, Status, StatusOptions, SubmoduleStatus};
use std::path::{Path, PathBuf};

use super::submodule::{
    SubmoduleRegistration, diff_submodule_ignore, less_restrictive_ignore, mask_submodule_status,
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
}

pub(super) fn status_options(
    recurse_untracked_dirs: bool,
    sub_cfg: &SubmoduleConfig,
) -> StatusOptions {
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(recurse_untracked_dirs)
        .renames_head_to_index(true);
    if sub_cfg.ignore_dirty {
        options.exclude_submodules(true);
    }
    options
}

pub(super) fn file_entry(path: PathBuf, s: Status) -> Option<FileEntry> {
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
    pub(super) status: SubmoduleStatus,
    pub(super) details: Option<SubmoduleInfo>,
    pub(super) listing: Option<SubmoduleInfo>,
}

pub(super) fn collect_submodule_observations(
    repo: &Repository,
    index: &git2::Index,
    path: &Path,
    sub_cfg: &SubmoduleConfig,
    strict: bool,
    preloaded: Option<&[SubmoduleRegistration]>,
    has_gitmodules: bool,
) -> color_eyre::Result<Vec<SubmoduleObservation>> {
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
                    git2::SubmoduleIgnore::Unspecified | git2::SubmoduleIgnore::All
                );
            let mut missing_checkout = false;
            let inner = if uninitialized
                || (ignore == git2::SubmoduleIgnore::All
                    && !sub_cfg.warn_unpushed
                    && !working_inspection)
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
                git2::SubmoduleIgnore::Dirty
            } else {
                ignore
            };
            let needs_diff_view = !sub_cfg.ignore_dirty
                && diff_ignore != git2::SubmoduleIgnore::Unspecified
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
                    )
                })
                .transpose()?;
            let status = if !sub_cfg.ignore_dirty || (strict && sub_cfg.warn_unpushed) {
                if replaced_link && ignore == git2::SubmoduleIgnore::All {
                    Some(SubmoduleStatus::empty())
                } else if uninitialized {
                    Some(SubmoduleStatus::WD_UNINITIALIZED)
                } else if let Some(observation) = &raw_observation {
                    Some(mask_submodule_status(observation.status, inspect))
                } else if ignore == git2::SubmoduleIgnore::All {
                    Some(SubmoduleStatus::empty())
                } else if child_path.is_dir() && !child_path.join(".git").exists() {
                    Some(SubmoduleStatus::WD_UNINITIALIZED)
                } else {
                    Some(SubmoduleStatus::WD_DELETED)
                }
            } else {
                None
            };
            let state = if sub_cfg.ignore_dirty {
                None
            } else {
                let status = status.unwrap_or(SubmoduleStatus::empty());
                if status.is_wd_uninitialized() {
                    Some(SubmoduleState::Uninitialized)
                } else if status.is_wd_wd_modified()
                    || status.contains(SubmoduleStatus::WD_UNTRACKED)
                {
                    Some(SubmoduleState::Dirty)
                } else if status.is_wd_modified()
                    || status.contains(SubmoduleStatus::WD_INDEX_MODIFIED)
                {
                    Some(SubmoduleState::Modified)
                } else {
                    None
                }
            };

            // Read branch and warning details only for initialized checkouts
            // with a dirty or warning signal to display.
            let is_uninit = state == Some(SubmoduleState::Uninitialized)
                || status.is_some_and(|status| status.is_wd_uninitialized());
            let (head, warn) = if !is_uninit
                && (state.is_some() || sub_cfg.warn_unpushed)
                && let Some((inner, _)) = &inner
            {
                submodule_head_and_warn(
                    repo,
                    inner,
                    sub.index_oid,
                    sub.branch.as_deref(),
                    sub_cfg.warn_unpushed,
                )
            } else {
                (None, SubmoduleWarn::default())
            };

            let has_dirty_signal = state.is_some();
            let has_warn_signal = !warn.is_clean();

            let working_status = if needs_diff_view {
                raw_observation
                    .as_ref()
                    .map(|observed| mask_submodule_status(observed.status, diff_ignore))
                    .unwrap_or(SubmoduleStatus::empty())
            } else {
                status.unwrap_or(SubmoduleStatus::empty())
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

pub(super) fn working_diff<'repo>(
    repo: &'repo Repository,
    index: &git2::Index,
    recurse: bool,
) -> Result<git2::Diff<'repo>, git2::Error> {
    let mut options = git2::DiffOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(recurse)
        .include_typechange(true)
        .ignore_submodules(true);
    repo.diff_index_to_workdir(Some(index), Some(&mut options))
}

pub(super) fn working_status(delta: &git2::DiffDelta<'_>) -> Status {
    match delta.status() {
        git2::Delta::Added | git2::Delta::Untracked => Status::WT_NEW,
        git2::Delta::Deleted => Status::WT_DELETED,
        git2::Delta::Modified => Status::WT_MODIFIED,
        git2::Delta::Renamed => Status::WT_RENAMED,
        git2::Delta::Typechange => Status::WT_TYPECHANGE,
        git2::Delta::Conflicted => Status::CONFLICTED,
        _ => Status::empty(),
    }
}

pub(super) fn collect_change_summary(
    repo: &Repository,
    path: &Path,
    recurse_untracked_dirs: bool,
    sub_cfg: &SubmoduleConfig,
    strict: bool,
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
        });
    }
    let mut index = repo.index()?;
    index.read(false)?;
    let mut opts = status_options(recurse_untracked_dirs, sub_cfg);
    opts.no_refresh(true);
    if !sub_cfg.ignore_dirty {
        opts.show(git2::StatusShow::Index);
    }
    // Preserve Git's distinct `child` staged deletion and `child/`
    // untracked-directory entries. Path equality normalizes that separator.
    let mut flags = std::collections::BTreeMap::<std::ffi::OsString, Status>::new();
    let mut recorded_commits = std::collections::BTreeMap::new();
    match repo.statuses(Some(&mut opts)) {
        Ok(statuses) => {
            for entry in statuses.iter() {
                if let Some(staged) = entry.head_to_index() {
                    let old = staged.old_file();
                    let new = staged.new_file();
                    if old.mode() == git2::FileMode::Commit
                        && new.mode() == git2::FileMode::Commit
                        && old.id() != new.id()
                        && let Some(path) = new.path()
                    {
                        recorded_commits.insert(
                            path.as_os_str().to_owned(),
                            (
                                crate::git::ObjectId::from(old.id()),
                                crate::git::ObjectId::from(new.id()),
                            ),
                        );
                    }
                }
                let delta = entry
                    .index_to_workdir()
                    .or_else(|| entry.head_to_index())
                    .ok_or_else(|| color_eyre::eyre::eyre!("Git status entry has no delta"))?;
                let path = delta
                    .new_file()
                    .path()
                    .map(|path| path.as_os_str().to_owned())
                    .ok_or_else(|| color_eyre::eyre::eyre!("Git status entry has no path"))?;
                *flags.entry(path).or_insert(Status::empty()) |= entry.status();
            }
        }
        Err(error) if crate::git::is_invalid_head_placeholder_error(repo, &error) => {
            let unborn_opts = crate::git::UnbornStatusOptions {
                show: if sub_cfg.ignore_dirty {
                    git2::StatusShow::IndexAndWorkdir
                } else {
                    git2::StatusShow::Index
                },
                exclude_submodules: sub_cfg.ignore_dirty,
                include_untracked: true,
                recurse_untracked_dirs,
                include_ignored: false,
                recurse_ignored_dirs: false,
                include_unmodified: false,
                disable_pathspec_match: false,
                pathspecs: &[],
            };
            crate::git::for_each_unborn_status::<color_eyre::Report, _>(
                repo,
                &index,
                &unborn_opts,
                |status, h2i, i2w| {
                    let delta = i2w
                        .or(h2i)
                        .ok_or_else(|| color_eyre::eyre::eyre!("Git status entry has no delta"))?;
                    let path = delta
                        .new_file()
                        .path()
                        .map(|path| path.as_os_str().to_owned())
                        .ok_or_else(|| color_eyre::eyre::eyre!("Git status entry has no path"))?;
                    *flags.entry(path).or_insert(Status::empty()) |= status;
                    Ok(())
                },
            )?;
        }
        Err(error) => return Err(error.into()),
    }
    if !sub_cfg.ignore_dirty {
        for delta in working_diff(repo, &index, recurse_untracked_dirs)?.deltas() {
            let path = delta
                .new_file()
                .path()
                .map(|path| path.as_os_str().to_owned())
                .ok_or_else(|| color_eyre::eyre::eyre!("Git working delta has no path"))?;
            *flags.entry(path).or_insert(Status::empty()) |= working_status(&delta);
        }
    }
    // Detect submodules once by checking for .gitmodules
    let has_submodules = path.join(".gitmodules").is_file();
    let observations =
        collect_submodule_observations(repo, &index, path, sub_cfg, strict, None, has_submodules)?;
    if !sub_cfg.ignore_dirty {
        for module in &observations {
            if module.in_index && working_submodule_modified(module.status) {
                *flags
                    .entry(module.path.as_os_str().to_owned())
                    .or_insert(Status::empty()) |= Status::WT_MODIFIED;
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
        let file_index: std::collections::HashMap<PathBuf, usize> = files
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

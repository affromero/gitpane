use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use gix::bstr::ByteSlice;
use gix::index::entry::Mode as IndexMode;
use serde::Serialize;

use crate::config::SubmoduleConfig;
use crate::git::cli_status::{CliFallbackReason, fallback_reason, query_cli_status};
use crate::git::head::{
    GixHead, IndexChange, WorktreeChange, WorktreeScanOptions, collect_index_changes_gix,
    collect_worktree_changes_gix, read_head_gix,
};
use crate::git::{ObjectId, open_index_or_empty, status_thread_limit};

use super::change_summary::collect_submodule_observations;
use super::submodule::{SubmoduleError, working_submodule_modified};
use super::{SubmoduleHead, SubmoduleInfo, SubmoduleState, SubmoduleWarn};

#[derive(Debug, Serialize)]
pub(crate) struct ConflictStages {
    base: Option<String>,
    ours: Option<String>,
    theirs: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ChangeRecord {
    path: String,
    group: &'static str,
    kind: &'static str,
    original_path: Option<String>,
    conflict_stages: Option<ConflictStages>,
    is_submodule: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    submodule: Option<SubmoduleDetails>,
}

#[derive(Clone, Debug, Serialize)]
struct SubmoduleDetails {
    state: Option<&'static str>,
    head: Option<SubmoduleHeadRecord>,
    warn: SubmoduleWarn,
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
enum SubmoduleHeadRecord {
    Branch { branch: String },
    Detached { detached: bool },
}

impl From<&SubmoduleInfo> for SubmoduleDetails {
    fn from(module: &SubmoduleInfo) -> Self {
        let state = module.state.as_ref().map(|state| match state {
            SubmoduleState::Modified => "modified",
            SubmoduleState::Uninitialized => "uninitialized",
            SubmoduleState::Dirty => "dirty",
        });
        let head = module.head.as_ref().map(|head| match head {
            SubmoduleHead::Branch(branch) => SubmoduleHeadRecord::Branch {
                branch: branch.clone(),
            },
            SubmoduleHead::Detached => SubmoduleHeadRecord::Detached { detached: true },
        });
        Self {
            state,
            head,
            warn: module.warn,
        }
    }
}

impl ChangeRecord {
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn group(&self) -> &'static str {
        self.group
    }

    pub(crate) fn matches(&self, path: &str, group: &str) -> bool {
        self.path == path && self.group == group
    }
}

#[derive(Debug)]
pub(crate) enum ChangeError {
    Git(String),
    Repository(String),
    InvalidPath,
    Limit,
}

impl From<gix::Error> for ChangeError {
    fn from(error: gix::Error) -> Self {
        Self::Git(error.to_string())
    }
}

impl From<SubmoduleError> for ChangeError {
    fn from(error: SubmoduleError) -> Self {
        Self::Git(error.to_string())
    }
}

fn path_string(path: &Path) -> Result<String, ChangeError> {
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(ChangeError::InvalidPath);
    }
    path.to_str()
        .map(str::to_owned)
        .ok_or(ChangeError::InvalidPath)
}

fn bytes_path_string(bytes: &[u8]) -> Result<String, ChangeError> {
    let text = std::str::from_utf8(bytes).map_err(|_| ChangeError::InvalidPath)?;
    path_string(Path::new(text))
}

fn add(
    records: &mut Vec<ChangeRecord>,
    max_records: usize,
    record: ChangeRecord,
) -> Result<(), ChangeError> {
    if records.len() >= max_records {
        return Err(ChangeError::Limit);
    }
    records.push(record);
    Ok(())
}

fn collect_conflicts(
    index: &gix::index::State,
    records: &mut Vec<ChangeRecord>,
    max_records: usize,
    submodules: &HashSet<PathBuf>,
) -> Result<(), ChangeError> {
    let entries = index.entries();
    let mut i = 0usize;
    while i < entries.len() {
        if entries[i].stage_raw() == 0 {
            i += 1;
            continue;
        }
        let path_bytes = entries[i].path(index);
        let mut base = None;
        let mut ours = None;
        let mut theirs = None;
        let mut has_gitlink = false;
        let path_str = bytes_path_string(path_bytes.as_ref())?;
        while i < entries.len()
            && entries[i].stage_raw() != 0
            && entries[i].path(index) == path_bytes
        {
            if entries[i].mode == IndexMode::COMMIT {
                has_gitlink = true;
            }
            match entries[i].stage_raw() {
                1 => base = Some(path_str.clone()),
                2 => ours = Some(path_str.clone()),
                3 => theirs = Some(path_str.clone()),
                _ => {}
            }
            i += 1;
        }
        let is_submodule = has_gitlink || submodules.contains(Path::new(&path_str));
        add(
            records,
            max_records,
            ChangeRecord {
                path: path_str,
                group: "merge",
                kind: "conflicted",
                original_path: None,
                conflict_stages: Some(ConflictStages { base, ours, theirs }),
                is_submodule,
                submodule: None,
            },
        )?;
    }
    Ok(())
}

fn index_entry_is_gitlink(index: &gix::index::State, path: &str) -> bool {
    index
        .entry_by_path_and_stage(
            path.as_bytes().as_bstr(),
            gix::index::entry::Stage::Unconflicted,
        )
        .is_some_and(|entry| entry.mode == IndexMode::COMMIT)
}

fn add_index(
    change: &IndexChange,
    index: &gix::index::State,
    records: &mut Vec<ChangeRecord>,
    max_records: usize,
    submodules: &HashSet<PathBuf>,
) -> Result<(), ChangeError> {
    let status = change.flags;
    let kind = if change.is_copy {
        "index_copied"
    } else if status.is_index_new() {
        "index_added"
    } else if status.is_index_deleted() {
        "index_deleted"
    } else if status.is_index_renamed() {
        "index_renamed"
    } else if status.is_index_typechange() {
        "index_type_changed"
    } else if status.is_index_modified() {
        "index_modified"
    } else {
        return Ok(());
    };
    let path = bytes_path_string(&change.path)?;
    let original = change
        .original_path
        .as_deref()
        .map(bytes_path_string)
        .transpose()?;
    let is_submodule = change.is_submodule_side
        || submodules.contains(Path::new(&path))
        || index_entry_is_gitlink(index, &path);
    add(
        records,
        max_records,
        ChangeRecord {
            path,
            group: "index",
            kind,
            original_path: original,
            conflict_stages: None,
            is_submodule,
            submodule: None,
        },
    )
}

fn add_working(
    change: &WorktreeChange,
    index: &gix::index::State,
    records: &mut Vec<ChangeRecord>,
    max_records: usize,
    submodules: &HashSet<PathBuf>,
) -> Result<(), ChangeError> {
    let status = change.flags;
    if status.is_conflicted()
        || !(status.is_wt_new()
            || status.is_wt_deleted()
            || status.is_wt_renamed()
            || status.is_wt_typechange()
            || status.is_wt_modified())
    {
        return Ok(());
    }
    let raw = change.path.strip_suffix(b"/").unwrap_or(&change.path);
    let path = bytes_path_string(raw)?;
    let directory = status.is_wt_new() && (change.is_untracked_dir || change.path.ends_with(b"/"));
    let kind = if status.is_wt_deleted() {
        "working_deleted"
    } else if change.is_intent_to_add {
        "intent_to_add"
    } else if directory {
        "untracked_directory"
    } else if status.is_wt_new() {
        "untracked"
    } else if status.is_wt_renamed() {
        "working_renamed"
    } else if status.is_wt_typechange() {
        "type_changed"
    } else {
        "working_modified"
    };
    let group = if matches!(kind, "untracked" | "untracked_directory") {
        "untracked"
    } else {
        "working"
    };
    let is_submodule = change.is_submodule_side
        || submodules.contains(Path::new(&path))
        || index_entry_is_gitlink(index, &path);
    add(
        records,
        max_records,
        ChangeRecord {
            path,
            group,
            kind,
            original_path: None,
            conflict_stages: None,
            is_submodule,
            submodule: None,
        },
    )
}

fn current_head(repo: &gix::Repository) -> Result<Option<ObjectId>, ChangeError> {
    match read_head_gix(repo)? {
        GixHead::Unborn { .. } => Ok(None),
        GixHead::Attached { oid, .. } | GixHead::Detached { oid } => {
            let commit = repo.find_object(oid.to_gix())?.peel_to_commit()?;
            Ok(Some(ObjectId::from(commit.id)))
        }
    }
}

fn require_head(repo: &gix::Repository, expected: Option<ObjectId>) -> Result<(), ChangeError> {
    if current_head(repo)? != expected {
        return Err(ChangeError::Repository(
            "Repository HEAD changed while collecting changes.".into(),
        ));
    }
    Ok(())
}

fn collect_changes_cli(
    workdir: &Path,
    sub_cfg: &SubmoduleConfig,
    max_records: usize,
    submodules: &HashSet<PathBuf>,
) -> Result<Vec<ChangeRecord>, ChangeError> {
    let report = query_cli_status(workdir, true, sub_cfg.ignore_dirty, false, &[])
        .map_err(|error| ChangeError::Repository(error.to_string()))?;
    let mut records = Vec::new();
    for entry in report.entries {
        let trimmed = entry.path.trim_end_matches('/');
        let path = path_string(Path::new(trimmed))?;
        let is_submodule = entry.is_submodule || submodules.contains(Path::new(&path));
        if entry.flags.is_conflicted() {
            let (has_base, has_ours, has_theirs) =
                entry.conflict_stages.unwrap_or((false, false, false));
            add(
                &mut records,
                max_records,
                ChangeRecord {
                    path: path.clone(),
                    group: "merge",
                    kind: "conflicted",
                    original_path: None,
                    conflict_stages: Some(ConflictStages {
                        base: has_base.then(|| path.clone()),
                        ours: has_ours.then(|| path.clone()),
                        theirs: has_theirs.then(|| path.clone()),
                    }),
                    is_submodule,
                    submodule: None,
                },
            )?;
            continue;
        }
        let s = entry.flags;
        let index_kind = if entry.is_copied {
            Some("index_copied")
        } else if s.is_index_new() {
            Some("index_added")
        } else if s.is_index_deleted() {
            Some("index_deleted")
        } else if s.is_index_renamed() {
            Some("index_renamed")
        } else if s.is_index_typechange() {
            Some("index_type_changed")
        } else if s.is_index_modified() {
            Some("index_modified")
        } else {
            None
        };
        if let Some(kind) = index_kind {
            let original_path = entry
                .original_path
                .as_deref()
                .map(|orig| path_string(Path::new(orig)))
                .transpose()?;
            add(
                &mut records,
                max_records,
                ChangeRecord {
                    path: path.clone(),
                    group: "index",
                    kind,
                    original_path,
                    conflict_stages: None,
                    is_submodule,
                    submodule: None,
                },
            )?;
        }
        if s.is_wt_new()
            || s.is_wt_deleted()
            || s.is_wt_renamed()
            || s.is_wt_typechange()
            || s.is_wt_modified()
        {
            let kind = if s.is_wt_deleted() {
                "working_deleted"
            } else if entry.is_intent_to_add {
                "intent_to_add"
            } else if entry.is_untracked_dir {
                "untracked_directory"
            } else if s.is_wt_new() {
                "untracked"
            } else if s.is_wt_renamed() {
                "working_renamed"
            } else if s.is_wt_typechange() {
                "type_changed"
            } else {
                "working_modified"
            };
            let group = if matches!(kind, "untracked" | "untracked_directory") {
                "untracked"
            } else {
                "working"
            };
            add(
                &mut records,
                max_records,
                ChangeRecord {
                    path,
                    group,
                    kind,
                    original_path: None,
                    conflict_stages: None,
                    is_submodule,
                    submodule: None,
                },
            )?;
        }
    }
    Ok(records)
}

/// Collect independent index and worktree changes for consumers that need
/// individual files. The TUI continues using its compact summary.
pub(crate) fn collect_changes(
    repo: &gix::Repository,
    sub_cfg: &SubmoduleConfig,
    max_records: usize,
) -> Result<Vec<ChangeRecord>, ChangeError> {
    let index = open_index_or_empty(repo)?;
    let fallback = fallback_reason(repo, Some(&index));
    if let Some(reason) = fallback {
        let workdir = repo.workdir().ok_or_else(|| {
            ChangeError::Repository("Repository has no working directory.".to_owned())
        })?;
        let registrations = if reason == CliFallbackReason::Reftable {
            Vec::new()
        } else {
            super::submodule::submodule_registrations_with_index(repo, &index)?
        };
        let submodules: HashSet<_> = registrations
            .iter()
            .map(|module| module.path.clone())
            .collect();
        let mut records = collect_changes_cli(workdir, sub_cfg, max_records, &submodules)?;
        records.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then(a.group.cmp(b.group))
                .then(a.kind.cmp(b.kind))
        });
        return Ok(records);
    }

    let baseline = current_head(repo)?;
    let registrations = super::submodule::submodule_registrations_with_index(repo, &index)?;
    let submodules: HashSet<_> = registrations
        .iter()
        .map(|module| module.path.clone())
        .collect();
    let mut records = Vec::new();
    collect_conflicts(&index, &mut records, max_records, &submodules)?;

    let index_changes = collect_index_changes_gix(repo, &index, &[], true)?;
    require_head(repo, baseline)?;
    let worktree_changes = collect_worktree_changes_gix(
        repo,
        &index,
        &[],
        WorktreeScanOptions {
            include_untracked: true,
            recurse_untracked_dirs: true,
            include_ignored: false,
            recurse_ignored_dirs: false,
            emit_tracked: false,
            exclude_submodules: sub_cfg.ignore_dirty,
            thread_limit: status_thread_limit(false),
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

    for change in &index_changes {
        if sub_cfg.ignore_dirty
            && change.is_pure_gitlink
            && !non_pure_wt_paths.contains(change.path.as_slice())
        {
            continue;
        }
        add_index(change, &index, &mut records, max_records, &submodules)?;
    }
    for change in &worktree_changes {
        add_working(change, &index, &mut records, max_records, &submodules)?;
    }

    if !submodules.is_empty() {
        let workdir = repo.workdir().ok_or_else(|| {
            ChangeError::Repository("Repository has no working directory.".to_owned())
        })?;
        let has_gitmodules = workdir.join(".gitmodules").is_file();
        let modules = collect_submodule_observations(
            repo,
            &index,
            workdir,
            sub_cfg,
            true,
            Some(&registrations),
            has_gitmodules,
        )
        .map_err(|error| ChangeError::Repository(error.to_string()))?;
        let mut working_paths: HashSet<_> = records
            .iter()
            .filter(|record| matches!(record.group, "working" | "untracked" | "merge"))
            .map(|record| record.path.clone())
            .collect();
        let mut details = HashMap::with_capacity(modules.len());
        for module in &modules {
            let path = path_string(&module.path)?;
            if !sub_cfg.ignore_dirty
                && module.in_index
                && working_submodule_modified(module.status)
                && working_paths.insert(path.clone())
            {
                add(
                    &mut records,
                    max_records,
                    ChangeRecord {
                        path: path.clone(),
                        group: "working",
                        kind: "working_modified",
                        original_path: None,
                        conflict_stages: None,
                        is_submodule: true,
                        submodule: None,
                    },
                )?;
            }
            if let Some(info) = &module.details {
                details.insert(path, SubmoduleDetails::from(info));
            }
        }
        let mut changed_paths = HashSet::new();
        for record in &mut records {
            if record.is_submodule {
                record.submodule = details.get(&record.path).cloned();
                changed_paths.insert(record.path.clone());
            }
        }
        for (path, submodule) in details {
            if changed_paths.contains(&path) {
                continue;
            }
            add(
                &mut records,
                max_records,
                ChangeRecord {
                    path,
                    group: "attention",
                    kind: "submodule_attention",
                    original_path: None,
                    conflict_stages: None,
                    is_submodule: true,
                    submodule: Some(submodule),
                },
            )?;
        }
    }
    require_head(repo, baseline)?;
    records.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.group.cmp(b.group))
            .then(a.kind.cmp(b.kind))
    });
    Ok(records)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use git2::{IndexEntry, IndexTime, Repository, Signature};
    use tempfile::TempDir;

    use crate::config::SubmoduleConfig;
    use crate::git::head::{
        WorktreeScanOptions, collect_index_changes_gix, collect_worktree_changes_gix,
    };
    use crate::git::{open_gix, open_index_or_empty};

    #[test]
    fn status_passes_keep_the_captured_index_when_another_process_stages() {
        use crate::git::status::test_support::{commit_index, init_temp_repo};
        let (temporary, repo) = init_temp_repo();
        let path = Path::new("file");
        std::fs::write(temporary.path().join(path), "original\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(path).unwrap();
        index.write().unwrap();
        commit_index(&repo, "Original");

        let gix_repo = open_gix(temporary.path()).unwrap();
        let captured = open_index_or_empty(&gix_repo).unwrap();
        let original = captured
            .entry_by_path_and_stage("file".into(), gix::index::entry::Stage::Unconflicted)
            .unwrap()
            .id;
        assert!(
            collect_index_changes_gix(&gix_repo, &captured, &[], true)
                .unwrap()
                .is_empty()
        );

        std::fs::write(temporary.path().join(path), "new staged content\n").unwrap();
        let external = Repository::open(temporary.path()).unwrap();
        let mut external_index = external.index().unwrap();
        external_index.add_path(path).unwrap();
        external_index.write().unwrap();

        let working = collect_worktree_changes_gix(
            &gix_repo,
            &captured,
            &[],
            WorktreeScanOptions {
                include_untracked: true,
                recurse_untracked_dirs: true,
                include_ignored: false,
                recurse_ignored_dirs: false,
                emit_tracked: false,
                exclude_submodules: true,
                thread_limit: Some(1),
            },
        )
        .unwrap();
        assert_eq!(working.len(), 1);
        assert!(working[0].flags.is_wt_modified());
        assert_eq!(
            captured
                .entry_by_path_and_stage("file".into(), gix::index::entry::Stage::Unconflicted)
                .unwrap()
                .id,
            original
        );
    }

    #[test]
    fn a_changed_head_is_rejected_even_when_the_tree_is_unchanged() {
        use crate::git::status::test_support::{commit_index, init_temp_repo};
        let (temporary, repo) = init_temp_repo();
        let gix_repo = open_gix(temporary.path()).unwrap();
        let original = super::current_head(&gix_repo).unwrap();
        let tree = repo.head().unwrap().peel_to_tree().unwrap().id();
        commit_index(&repo, "New commit with unchanged tree");
        assert_eq!(repo.head().unwrap().peel_to_tree().unwrap().id(), tree);
        assert!(super::require_head(&gix_repo, original).is_err());
    }

    #[test]
    fn deleted_gitlink_is_identified_without_a_configured_module_name() {
        let temporary = TempDir::new().unwrap();
        let repo = Repository::init(temporary.path()).unwrap();
        let mut index = repo.index().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let signature = Signature::now("Test", "test@example.invalid").unwrap();
        let root_id = repo
            .commit(Some("HEAD"), &signature, &signature, "root", &tree, &[])
            .unwrap();
        let root = repo.find_commit(root_id).unwrap();
        index
            .add(&IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o160000,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: root_id,
                flags: 0,
                flags_extended: 0,
                path: b"child".to_vec(),
            })
            .unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        repo.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "gitlink",
            &tree,
            &[&root],
        )
        .unwrap();
        index.remove_path(Path::new("child")).unwrap();
        index.write().unwrap();

        let gix_repo = open_gix(temporary.path()).unwrap();
        let records = super::collect_changes(&gix_repo, &SubmoduleConfig::default(), 100).unwrap();
        let entry = records
            .iter()
            .find(|record| record.path == "child" && record.kind == "index_deleted")
            .unwrap();
        assert!(entry.is_submodule);
    }
}

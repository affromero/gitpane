use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::ops::{BitAnd, BitOr, BitOrAssign, ControlFlow};
use std::path::{Path, PathBuf};

use gix::bstr::{BStr, BString};
use gix::diff::index::ChangeRef as IndexChangeRef;
use gix::dir::entry::{Kind as DirKind, Status as DirStatus};
use gix::dir::walk::{Action as DirAction, CollapsedEntriesEmissionMode, EmissionMode};
use gix::index::entry::Mode as IndexMode;
use gix::status::plumbing::index_as_worktree::{Change as WtChange, EntryStatus as WtEntryStatus};

use super::{GixHead, cmp_path_bytes, normalize_repo_path_bytes, read_head_gix};

/// Crate-owned per-file index and worktree status bitflags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct FileStatusFlags(u32);

impl FileStatusFlags {
    pub(crate) const CURRENT: Self = Self(0);
    pub(crate) const INDEX_NEW: Self = Self(1 << 0);
    pub(crate) const INDEX_MODIFIED: Self = Self(1 << 1);
    pub(crate) const INDEX_DELETED: Self = Self(1 << 2);
    pub(crate) const INDEX_RENAMED: Self = Self(1 << 3);
    pub(crate) const INDEX_TYPECHANGE: Self = Self(1 << 4);
    pub(crate) const WT_NEW: Self = Self(1 << 7);
    pub(crate) const WT_MODIFIED: Self = Self(1 << 8);
    pub(crate) const WT_DELETED: Self = Self(1 << 9);
    pub(crate) const WT_TYPECHANGE: Self = Self(1 << 10);
    pub(crate) const WT_RENAMED: Self = Self(1 << 11);
    pub(crate) const IGNORED: Self = Self(1 << 14);
    pub(crate) const CONFLICTED: Self = Self(1 << 15);

    pub(crate) const fn empty() -> Self {
        Self::CURRENT
    }

    pub(crate) const fn bits(self) -> u32 {
        self.0
    }

    pub(crate) const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub(crate) const fn is_index_new(self) -> bool {
        self.contains(Self::INDEX_NEW)
    }

    pub(crate) const fn is_index_modified(self) -> bool {
        self.contains(Self::INDEX_MODIFIED)
    }

    pub(crate) const fn is_index_deleted(self) -> bool {
        self.contains(Self::INDEX_DELETED)
    }

    pub(crate) const fn is_index_renamed(self) -> bool {
        self.contains(Self::INDEX_RENAMED)
    }

    pub(crate) const fn is_index_typechange(self) -> bool {
        self.contains(Self::INDEX_TYPECHANGE)
    }

    pub(crate) const fn is_wt_new(self) -> bool {
        self.contains(Self::WT_NEW)
    }

    pub(crate) const fn is_wt_modified(self) -> bool {
        self.contains(Self::WT_MODIFIED)
    }

    pub(crate) const fn is_wt_deleted(self) -> bool {
        self.contains(Self::WT_DELETED)
    }

    pub(crate) const fn is_wt_renamed(self) -> bool {
        self.contains(Self::WT_RENAMED)
    }

    pub(crate) const fn is_wt_typechange(self) -> bool {
        self.contains(Self::WT_TYPECHANGE)
    }

    pub(crate) const fn is_conflicted(self) -> bool {
        self.contains(Self::CONFLICTED)
    }
}

impl BitOr for FileStatusFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for FileStatusFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for FileStatusFlags {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

/// Errors returned by [`status_file_gix`] and [`status_files_batch_gix`].
#[derive(Debug)]
pub(crate) enum StatusFileError {
    NotFound(PathBuf),
    Ambiguous(PathBuf),
    Other(String),
}

impl std::fmt::Display for StatusFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(path) => {
                write!(
                    f,
                    "attempt to get status of nonexistent file '{}'",
                    path.display()
                )
            }
            Self::Ambiguous(path) => {
                write!(
                    f,
                    "ambiguous path '{}' given to status_file",
                    path.display()
                )
            }
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for StatusFileError {}

impl From<gix::Error> for StatusFileError {
    fn from(error: gix::Error) -> Self {
        Self::Other(error.to_string())
    }
}

/// One change between `HEAD^{tree}` (or empty tree) and the index.
#[derive(Clone, Debug)]
pub(crate) struct IndexChange {
    pub path: Vec<u8>,
    pub original_path: Option<Vec<u8>>,
    pub flags: FileStatusFlags,
    pub is_copy: bool,
    pub is_pure_gitlink: bool,
    pub is_submodule_side: bool,
    pub recorded_commits: Option<(crate::git::ObjectId, crate::git::ObjectId)>,
}

/// One change between the index and the working tree (or dirwalk entry).
#[derive(Clone, Debug)]
pub(crate) struct WorktreeChange {
    pub path: Vec<u8>,
    pub flags: FileStatusFlags,
    pub is_untracked_dir: bool,
    pub is_intent_to_add: bool,
    pub is_pure_gitlink: bool,
    pub is_submodule_side: bool,
}

/// Options controlling `gix` index-to-worktree + dirwalk scans.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WorktreeScanOptions {
    pub include_untracked: bool,
    pub recurse_untracked_dirs: bool,
    pub include_ignored: bool,
    pub recurse_ignored_dirs: bool,
    pub emit_tracked: bool,
    pub exclude_submodules: bool,
    pub thread_limit: Option<usize>,
}

/// Convert raw Git repository-relative path bytes to a native [`PathBuf`].
pub(crate) fn bytes_to_path(bytes: &[u8]) -> Result<PathBuf, String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(Path::new(std::ffi::OsStr::from_bytes(bytes)).to_path_buf())
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(bytes)
            .map(PathBuf::from)
            .map_err(|_| "Git path is not valid UTF-8".to_owned())
    }
}

/// Read `core.ignorecase` from `repo`, defaulting to `false`.
pub(crate) fn repo_ignore_case_gix(repo: &gix::Repository) -> bool {
    repo.config_snapshot()
        .boolean("core.ignorecase")
        .unwrap_or(false)
}

/// Resolve `HEAD^{tree}` through `gix`, returning the empty tree OID for
/// unborn branches and Git's transient `.invalid` placeholder.
pub(crate) fn head_tree_id_gix(repo: &gix::Repository) -> Result<gix::ObjectId, gix::Error> {
    match read_head_gix(repo)? {
        GixHead::Unborn { .. } => Ok(repo.empty_tree().id),
        GixHead::Attached { oid, .. } | GixHead::Detached { oid } => {
            let commit = repo.find_object(oid.to_gix())?.peel_to_commit()?;
            Ok(commit.tree_id()?.detach())
        }
    }
}

fn literal_pathspec_bytes(path: &Path) -> BString {
    let mut raw = Vec::with_capacity(14 + path.as_os_str().as_encoded_bytes().len());
    raw.extend_from_slice(b":(top,literal)");
    raw.extend_from_slice(&normalize_repo_path_bytes(path));
    BString::from(raw)
}

fn mode_kind_differs(old: IndexMode, new: IndexMode) -> bool {
    let bucket = |mode: IndexMode| match mode {
        IndexMode::FILE | IndexMode::FILE_EXECUTABLE => 0u8,
        IndexMode::SYMLINK => 1u8,
        IndexMode::COMMIT => 2u8,
        IndexMode::DIR => 3u8,
        _ => 4u8,
    };
    bucket(old) != bucket(new)
}

pub(crate) fn index_matches_head_tree_fast(
    index: &gix::index::State,
    head_tree_id: &gix::ObjectId,
) -> bool {
    let Some(tree) = index.tree() else {
        return false;
    };
    let Ok(expected) = u32::try_from(index.entries().len()) else {
        return false;
    };
    if tree.id != *head_tree_id || tree.num_entries != Some(expected) {
        return false;
    }
    index.entries().iter().all(|entry| {
        entry.stage_raw() == 0
            && !entry
                .flags
                .contains(gix::index::entry::Flags::INTENT_TO_ADD)
            && !entry.flags.contains(gix::index::entry::Flags::REMOVE)
    })
}

/// Collect HEAD-to-index changes using `gix::Repository::tree_index_status`.
pub(crate) fn collect_index_changes_gix(
    repo: &gix::Repository,
    index: &gix::index::State,
    literal_paths: &[&Path],
    detect_renames: bool,
) -> Result<Vec<IndexChange>, gix::Error> {
    let head_tree_id = head_tree_id_gix(repo)?;
    if index_matches_head_tree_fast(index, &head_tree_id) {
        return Ok(Vec::new());
    }
    let memo_key = literal_paths
        .is_empty()
        .then(|| super::index_memo::key(&head_tree_id, index, detect_renames));
    if let Some(key) = &memo_key
        && let Some(changes) = super::index_memo::get(repo.git_dir(), key)
    {
        return Ok(changes);
    }
    let out = collect_index_changes_gix_uncached(
        repo,
        &head_tree_id,
        index,
        literal_paths,
        detect_renames,
    )?;
    if let Some(key) = memo_key {
        super::index_memo::put(repo.git_dir(), key, &out);
    }
    Ok(out)
}

#[inline(never)]
fn collect_index_changes_gix_uncached(
    repo: &gix::Repository,
    head_tree_id: &gix::ObjectId,
    index: &gix::index::State,
    literal_paths: &[&Path],
    detect_renames: bool,
) -> Result<Vec<IndexChange>, gix::Error> {
    let mut pathspec_storage = if literal_paths.is_empty() {
        None
    } else {
        let patterns: Vec<BString> = literal_paths
            .iter()
            .map(|p| literal_pathspec_bytes(p))
            .collect();
        Some(Box::new(repo.pathspec(
            false,
            patterns,
            true,
            index,
            gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
        )?))
    };
    let track = if detect_renames {
        gix::status::tree_index::TrackRenames::Given(gix::diff::Rewrites {
            copies: None,
            percentage: Some(0.5),
            limit: 1000,
            track_empty: false,
        })
    } else {
        gix::status::tree_index::TrackRenames::Disabled
    };
    let mut out = Vec::new();
    repo.tree_index_status(
        head_tree_id,
        index,
        pathspec_storage.as_deref_mut(),
        track,
        |change, _, _| {
            let item = match change {
                IndexChangeRef::Addition {
                    location,
                    entry_mode,
                    ..
                } => IndexChange {
                    path: location.as_ref().to_vec(),
                    original_path: None,
                    flags: FileStatusFlags::INDEX_NEW,
                    is_copy: false,
                    is_pure_gitlink: entry_mode == IndexMode::COMMIT,
                    is_submodule_side: entry_mode == IndexMode::COMMIT,
                    recorded_commits: None,
                },
                IndexChangeRef::Deletion {
                    location,
                    entry_mode,
                    ..
                } => IndexChange {
                    path: location.as_ref().to_vec(),
                    original_path: None,
                    flags: FileStatusFlags::INDEX_DELETED,
                    is_copy: false,
                    is_pure_gitlink: entry_mode == IndexMode::COMMIT,
                    is_submodule_side: entry_mode == IndexMode::COMMIT,
                    recorded_commits: None,
                },
                IndexChangeRef::Modification {
                    location,
                    previous_entry_mode,
                    previous_id,
                    entry_mode,
                    id,
                    ..
                } => {
                    let is_pure_gitlink =
                        previous_entry_mode == IndexMode::COMMIT && entry_mode == IndexMode::COMMIT;
                    let is_submodule_side =
                        previous_entry_mode == IndexMode::COMMIT || entry_mode == IndexMode::COMMIT;
                    let flags = if mode_kind_differs(previous_entry_mode, entry_mode) {
                        FileStatusFlags::INDEX_TYPECHANGE
                    } else {
                        FileStatusFlags::INDEX_MODIFIED
                    };
                    let recorded_commits = (is_pure_gitlink && previous_id.as_ref() != id.as_ref())
                        .then(|| {
                            (
                                crate::git::ObjectId::from(previous_id.into_owned()),
                                crate::git::ObjectId::from(id.into_owned()),
                            )
                        });
                    IndexChange {
                        path: location.as_ref().to_vec(),
                        original_path: None,
                        flags,
                        is_copy: false,
                        is_pure_gitlink,
                        is_submodule_side,
                        recorded_commits,
                    }
                }
                IndexChangeRef::Rewrite {
                    source_location,
                    source_entry_mode,
                    source_id,
                    location,
                    entry_mode,
                    id,
                    copy,
                    ..
                } => {
                    let is_pure_gitlink =
                        source_entry_mode == IndexMode::COMMIT && entry_mode == IndexMode::COMMIT;
                    let is_submodule_side =
                        source_entry_mode == IndexMode::COMMIT || entry_mode == IndexMode::COMMIT;
                    let mut flags = if copy {
                        FileStatusFlags::INDEX_NEW
                    } else {
                        FileStatusFlags::INDEX_RENAMED
                    };
                    if !copy && source_id.as_ref() != id.as_ref() {
                        flags |= FileStatusFlags::INDEX_MODIFIED;
                    }
                    IndexChange {
                        path: location.as_ref().to_vec(),
                        original_path: Some(source_location.as_ref().to_vec()),
                        flags,
                        is_copy: copy,
                        is_pure_gitlink,
                        is_submodule_side,
                        recorded_commits: None,
                    }
                }
            };
            out.push(item);
            Ok(ControlFlow::Continue(()))
        },
    )?;
    Ok(out)
}

#[derive(Clone, Default)]
struct NoopSubmoduleStatus;

impl gix::status::plumbing::index_as_worktree::traits::SubmoduleStatus for NoopSubmoduleStatus {
    type Output = ();

    fn status(
        &mut self,
        _entry: &gix::index::Entry,
        _rela_path: &BStr,
    ) -> Result<Option<Self::Output>, gix::Error> {
        Ok(None)
    }
}

struct WorktreeChangeCollector {
    exclude_submodules: bool,
    filter_empty_collapsed_untracked: bool,
    non_empty_untracked_dirs: HashSet<Vec<u8>>,
    changes: Vec<WorktreeChange>,
}

impl WorktreeChangeCollector {
    fn record_untracked_ancestors(&mut self, rela_path: &[u8]) {
        let mut cur = rela_path;
        while let Some(pos) = cur.iter().rposition(|&b| b == b'/') {
            let parent = &cur[..pos];
            if self.non_empty_untracked_dirs.contains(parent) {
                break;
            }
            self.non_empty_untracked_dirs.insert(parent.to_vec());
            cur = parent;
        }
    }
}

impl<'index> gix::status::plumbing::index_as_worktree::VisitEntry<'index>
    for WorktreeChangeCollector
{
    type ContentChange = ();
    type SubmoduleStatus = ();

    fn visit_entry(
        &mut self,
        _entries: &'index [gix::index::Entry],
        entry: &'index gix::index::Entry,
        _entry_index: usize,
        rela_path: &'index BStr,
        status: WtEntryStatus<Self::ContentChange, Self::SubmoduleStatus>,
    ) {
        let is_gitlink = entry.mode == IndexMode::COMMIT;
        match status {
            WtEntryStatus::NeedsUpdate(_) => {}
            WtEntryStatus::IntentToAdd => {
                self.changes.push(WorktreeChange {
                    path: rela_path.to_vec(),
                    flags: FileStatusFlags::WT_NEW,
                    is_untracked_dir: false,
                    is_intent_to_add: true,
                    is_pure_gitlink: false,
                    is_submodule_side: is_gitlink,
                });
            }
            WtEntryStatus::Conflict { .. } => {
                self.changes.push(WorktreeChange {
                    path: rela_path.to_vec(),
                    flags: FileStatusFlags::CONFLICTED,
                    is_untracked_dir: false,
                    is_intent_to_add: false,
                    is_pure_gitlink: false,
                    is_submodule_side: is_gitlink,
                });
            }
            WtEntryStatus::Change(change) => match change {
                WtChange::Removed => {
                    if is_gitlink && self.exclude_submodules {
                        return;
                    }
                    self.changes.push(WorktreeChange {
                        path: rela_path.to_vec(),
                        flags: FileStatusFlags::WT_DELETED,
                        is_untracked_dir: false,
                        is_intent_to_add: false,
                        is_pure_gitlink: is_gitlink,
                        is_submodule_side: is_gitlink,
                    });
                }
                WtChange::Type { .. } => {
                    self.changes.push(WorktreeChange {
                        path: rela_path.to_vec(),
                        flags: FileStatusFlags::WT_TYPECHANGE,
                        is_untracked_dir: false,
                        is_intent_to_add: false,
                        is_pure_gitlink: false,
                        is_submodule_side: is_gitlink,
                    });
                }
                WtChange::Modification { .. } => {
                    if is_gitlink && self.exclude_submodules {
                        return;
                    }
                    self.changes.push(WorktreeChange {
                        path: rela_path.to_vec(),
                        flags: FileStatusFlags::WT_MODIFIED,
                        is_untracked_dir: false,
                        is_intent_to_add: false,
                        is_pure_gitlink: is_gitlink,
                        is_submodule_side: is_gitlink,
                    });
                }
                WtChange::SubmoduleModification(()) => {}
            },
        }
    }
}

impl gix::dir::walk::Delegate for WorktreeChangeCollector {
    fn emit(
        &mut self,
        entry: gix::dir::EntryRef<'_>,
        collapsed_directory_status: Option<DirStatus>,
    ) -> DirAction {
        if let Some(collapsed_status) = collapsed_directory_status {
            if self.filter_empty_collapsed_untracked
                && collapsed_status == DirStatus::Untracked
                && entry.status == DirStatus::Untracked
                && entry.disk_kind != Some(DirKind::Directory)
            {
                self.record_untracked_ancestors(entry.rela_path.as_ref());
            }
            return DirAction::Continue(());
        }
        match entry.status {
            DirStatus::Untracked => {
                if self.filter_empty_collapsed_untracked
                    && entry.disk_kind == Some(DirKind::Directory)
                {
                    let dir_key = entry
                        .rela_path
                        .strip_suffix(b"/")
                        .unwrap_or(entry.rela_path.as_ref());
                    if !self.non_empty_untracked_dirs.contains(dir_key) {
                        return DirAction::Continue(());
                    }
                }
                let is_dir = entry.disk_kind.is_some_and(|kind| kind.is_dir());
                self.changes.push(WorktreeChange {
                    path: entry.rela_path.to_vec(),
                    flags: FileStatusFlags::WT_NEW,
                    is_untracked_dir: is_dir,
                    is_intent_to_add: false,
                    is_pure_gitlink: false,
                    is_submodule_side: false,
                });
            }
            DirStatus::Ignored(_) => {
                let is_dir = entry.disk_kind.is_some_and(|kind| kind.is_dir());
                self.changes.push(WorktreeChange {
                    path: entry.rela_path.to_vec(),
                    flags: FileStatusFlags::IGNORED,
                    is_untracked_dir: is_dir,
                    is_intent_to_add: false,
                    is_pure_gitlink: false,
                    is_submodule_side: false,
                });
            }
            DirStatus::Tracked => {
                let is_dir = entry.disk_kind.is_some_and(|kind| kind.is_dir());
                self.changes.push(WorktreeChange {
                    path: entry.rela_path.to_vec(),
                    flags: FileStatusFlags::CURRENT,
                    is_untracked_dir: is_dir,
                    is_intent_to_add: false,
                    is_pure_gitlink: false,
                    is_submodule_side: false,
                });
            }
            DirStatus::Pruned => {}
        }
        DirAction::Continue(())
    }
}

/// Collect index-to-worktree (and optional untracked/ignored dirwalk) changes via `gix`.
///
/// Runs the directory walk and tracked modification check directly on the
/// caller's thread with a single shared attributes/excludes stack (avoiding the
/// two per-call OS threads and channel that `index_worktree_status` spawns for
/// worktree rename tracking, which gitpane never enables).
pub(crate) fn collect_worktree_changes_gix(
    repo: &gix::Repository,
    index: &gix::index::State,
    literal_paths: &[&Path],
    options: WorktreeScanOptions,
) -> Result<Vec<WorktreeChange>, gix::Error> {
    let workdir = repo.workdir().ok_or_else(|| {
        gix::Error::from_error(std::io::Error::other(
            "A working tree is required to collect worktree changes",
        ))
    })?;
    let filter_empty_collapsed_untracked =
        options.include_untracked && !options.recurse_untracked_dirs;
    let need_dirwalk = options.include_untracked || options.include_ignored || options.emit_tracked;
    let dirwalk_options = if need_dirwalk {
        let mut dw = repo.dirwalk_options()?;
        if options.include_untracked {
            dw = dw.emit_untracked(if options.recurse_untracked_dirs {
                EmissionMode::Matching
            } else {
                EmissionMode::CollapseDirectory
            });
            if filter_empty_collapsed_untracked {
                // Work around gix-dir collapsing a directory containing only
                // ignored entries and empty subdirectories as Untracked.
                dw = dw.emit_collapsed(Some(CollapsedEntriesEmissionMode::All));
            }
        } else {
            dw = dw.emit_untracked(EmissionMode::Matching);
        }
        if options.include_ignored {
            dw = dw.emit_ignored(Some(if options.recurse_ignored_dirs {
                EmissionMode::Matching
            } else {
                EmissionMode::CollapseDirectory
            }));
        }
        if options.emit_tracked {
            dw = dw.emit_tracked(true);
        }
        Some(dw)
    } else {
        None
    };

    let mut search = if literal_paths.is_empty() {
        gix::pathspec::Search::from_specs(std::iter::empty(), None, workdir)?
    } else {
        let patterns: Vec<BString> = literal_paths
            .iter()
            .map(|p| literal_pathspec_bytes(p))
            .collect();
        repo.pathspec(
            false,
            patterns,
            true,
            index,
            gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
        )?
        .into_parts()
        .0
    };

    let should_interrupt = crate::git::shutdown_flag();
    let mut collector = WorktreeChangeCollector {
        exclude_submodules: options.exclude_submodules,
        filter_empty_collapsed_untracked,
        non_empty_untracked_dirs: HashSet::new(),
        changes: Vec::new(),
    };

    let ctx = WorktreeScanCtx {
        repo,
        workdir,
        index,
        should_interrupt,
    };
    if let Some(dw) = dirwalk_options {
        run_worktree_dirwalk(&ctx, dw, &mut search, &mut collector)?;
    }
    run_index_as_worktree(&ctx, options.thread_limit, search, &mut collector)?;

    if !options.include_untracked {
        collector
            .changes
            .retain(|c| !c.flags.is_wt_new() || c.is_intent_to_add);
    }
    Ok(collector.changes)
}

struct WorktreeScanCtx<'a> {
    repo: &'a gix::Repository,
    workdir: &'a Path,
    index: &'a gix::index::State,
    should_interrupt: &'a std::sync::atomic::AtomicBool,
}

#[inline(never)]
fn run_worktree_dirwalk(
    ctx: &WorktreeScanCtx<'_>,
    dw: gix::dirwalk::Options,
    search: &mut gix::pathspec::Search,
    collector: &mut WorktreeChangeCollector,
) -> Result<(), gix::Error> {
    // Use an excludes-only stack during dirwalk so traversal does not probe
    // `.gitattributes` in every directory when pathspec attributes are unused.
    let mut excludes = ctx
        .repo
        .excludes(
            ctx.index,
            None,
            gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        )?
        .detach();
    let git_dir_realpath = gix::path::realpath_opts(
        ctx.repo.git_dir(),
        ctx.repo.current_dir(),
        gix::path::realpath::MAX_SYMLINKS,
    )?;
    let fs_caps = ctx.repo.filesystem_options()?;
    let accelerate_lookup = fs_caps
        .ignore_case
        .then(|| ctx.index.prepare_icase_backing());
    gix::dir::walk(
        ctx.workdir,
        gix::dir::walk::Context {
            should_interrupt: Some(ctx.should_interrupt),
            git_dir_realpath: git_dir_realpath.as_path(),
            current_dir: ctx.repo.current_dir(),
            index: ctx.index,
            ignore_case_index_lookup: accelerate_lookup.as_ref(),
            pathspec: search,
            pathspec_attributes: &mut |_, _, _, _| false,
            excludes: Some(&mut excludes),
            objects: &ctx.repo.objects,
            explicit_traversal_root: Some(ctx.workdir),
        },
        dw.into(),
        collector,
    )?;
    Ok(())
}

#[inline(never)]
fn run_index_as_worktree(
    ctx: &WorktreeScanCtx<'_>,
    thread_limit: Option<usize>,
    search: gix::pathspec::Search,
    collector: &mut WorktreeChangeCollector,
) -> Result<(), gix::Error> {
    let fs_caps = ctx.repo.filesystem_options()?;
    let attr_stack = ctx
        .repo
        .attributes_only(
            ctx.index,
            gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
        )?
        .detach();
    let (filter, stack) = gix::filter::Pipeline::new(ctx.repo, attr_stack)?.into_parts();
    let fscache = ctx
        .repo
        .config_snapshot()
        .boolean("core.fscache")
        .unwrap_or(cfg!(windows));
    let objects = ctx.repo.objects.clone().into_arc().map_err(|_| {
        gix::Error::from_error(std::io::Error::other(
            "failed to convert object database handle to Arc",
        ))
    })?;
    gix::status::plumbing::index_as_worktree(
        ctx.index,
        ctx.workdir,
        collector,
        gix::status::plumbing::index_as_worktree::traits::FastEq,
        NoopSubmoduleStatus,
        objects,
        &mut gix::progress::Discard,
        gix::status::plumbing::index_as_worktree::Context {
            pathspec: search,
            stack,
            filter,
            should_interrupt: ctx.should_interrupt,
        },
        gix::status::plumbing::index_as_worktree::Options {
            fs: fs_caps,
            thread_limit,
            stat: ctx.repo.stat_options()?,
            fscache,
        },
    )?;
    Ok(())
}

/// Read the status of one literal path using `gix` (or trust-gated `git` CLI
/// fallback for reftable/sparse-index/fsmonitor repos).
pub(crate) fn status_file_gix(
    repo: &gix::Repository,
    path: &Path,
) -> Result<FileStatusFlags, StatusFileError> {
    let index = crate::git::open_index_or_empty(repo)?;
    let ignore_case = repo_ignore_case_gix(repo);
    let expected = normalize_repo_path_bytes(path);

    if crate::git::cli_status::fallback_reason(repo, Some(&index)).is_some()
        && let Some(workdir) = repo.workdir()
    {
        return status_file_cli(workdir, path, &index, &expected, ignore_case);
    }

    // Validates HEAD (including rejecting malformed specs like `..bad` while
    // accepting `.invalid` as unborn) and computes index changes for this path.
    let index_changes = collect_index_changes_gix(repo, &index, &[path], false)?;
    let worktree_changes = collect_worktree_changes_gix(
        repo,
        &index,
        &[path],
        WorktreeScanOptions {
            include_untracked: true,
            recurse_untracked_dirs: true,
            include_ignored: true,
            recurse_ignored_dirs: true,
            emit_tracked: true,
            exclude_submodules: false,
            thread_limit: Some(1),
        },
    )?;

    let mut matched: BTreeMap<Vec<u8>, FileStatusFlags> = BTreeMap::new();
    for change in index_changes {
        *matched
            .entry(change.path)
            .or_insert(FileStatusFlags::CURRENT) |= change.flags;
    }
    for change in worktree_changes {
        *matched
            .entry(change.path)
            .or_insert(FileStatusFlags::CURRENT) |= change.flags;
    }
    let mut expected_prefix = expected.clone();
    expected_prefix.push(b'/');
    for entry in index.entries() {
        let entry_path = entry.path(&index);
        let raw: &[u8] = entry_path.as_ref();
        if cmp_path_bytes(raw, &expected, ignore_case) == Ordering::Equal {
            let slot = matched
                .entry(raw.to_vec())
                .or_insert(FileStatusFlags::CURRENT);
            if entry.stage_raw() != 0 {
                *slot |= FileStatusFlags::CONFLICTED;
            }
        } else if raw.len() > expected_prefix.len()
            && cmp_path_bytes(&raw[..expected_prefix.len()], &expected_prefix, ignore_case)
                == Ordering::Equal
        {
            return Err(StatusFileError::Ambiguous(path.to_path_buf()));
        }
    }

    if matched.is_empty() {
        return Err(StatusFileError::NotFound(path.to_path_buf()));
    }
    if matched.len() > 1 {
        return Err(StatusFileError::Ambiguous(path.to_path_buf()));
    }
    let (found_path, flags) = matched.into_iter().next().expect("non-empty");
    if cmp_path_bytes(&found_path, &expected, ignore_case) != Ordering::Equal {
        return Err(StatusFileError::Ambiguous(path.to_path_buf()));
    }
    Ok(flags)
}

fn status_file_cli(
    workdir: &Path,
    path: &Path,
    index: &gix::index::State,
    expected: &[u8],
    ignore_case: bool,
) -> Result<FileStatusFlags, StatusFileError> {
    let report = crate::git::cli_status::query_cli_status(workdir, true, false, true, &[path])
        .map_err(|err| StatusFileError::Other(err.to_string()))?;
    let mut matched: BTreeMap<Vec<u8>, FileStatusFlags> = BTreeMap::new();
    for entry in report.entries {
        let raw = entry.path.trim_end_matches('/').as_bytes().to_vec();
        *matched.entry(raw).or_insert(FileStatusFlags::CURRENT) |= entry.flags;
    }
    let mut expected_prefix = expected.to_vec();
    expected_prefix.push(b'/');
    for entry in index.entries() {
        let raw: &[u8] = entry.path(index).as_ref();
        if cmp_path_bytes(raw, expected, ignore_case) == Ordering::Equal {
            matched
                .entry(raw.to_vec())
                .or_insert(FileStatusFlags::CURRENT);
        } else if raw.len() > expected_prefix.len()
            && cmp_path_bytes(&raw[..expected_prefix.len()], &expected_prefix, ignore_case)
                == Ordering::Equal
        {
            return Err(StatusFileError::Ambiguous(path.to_path_buf()));
        }
    }
    if matched.is_empty() {
        return Err(StatusFileError::NotFound(path.to_path_buf()));
    }
    if matched.len() > 1 {
        return Err(StatusFileError::Ambiguous(path.to_path_buf()));
    }
    let (found_path, flags) = matched.into_iter().next().expect("non-empty");
    if cmp_path_bytes(&found_path, expected, ignore_case) != Ordering::Equal {
        return Err(StatusFileError::Ambiguous(path.to_path_buf()));
    }
    Ok(flags)
}

/// Batch status query for multiple literal paths (used by `watched_symlinks`).
pub(crate) fn status_files_batch_gix(
    repo: &gix::Repository,
    paths: &[&Path],
) -> Result<Vec<(PathBuf, FileStatusFlags)>, StatusFileError> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let index = crate::git::open_index_or_empty(repo)?;
    if crate::git::cli_status::fallback_reason(repo, Some(&index)).is_some()
        && let Some(workdir) = repo.workdir()
    {
        let report = crate::git::cli_status::query_cli_status(workdir, true, false, true, paths)
            .map_err(|err| StatusFileError::Other(err.to_string()))?;
        let mut by_path: BTreeMap<Vec<u8>, FileStatusFlags> = BTreeMap::new();
        for entry in report.entries {
            *by_path
                .entry(entry.path.into_bytes())
                .or_insert(FileStatusFlags::CURRENT) |= entry.flags;
        }
        return by_path
            .into_iter()
            .map(|(raw, flags)| Ok((bytes_to_path(&raw).map_err(StatusFileError::Other)?, flags)))
            .collect();
    }

    let index_changes = collect_index_changes_gix(repo, &index, paths, false)?;
    let worktree_changes = collect_worktree_changes_gix(
        repo,
        &index,
        paths,
        WorktreeScanOptions {
            include_untracked: true,
            recurse_untracked_dirs: true,
            include_ignored: true,
            recurse_ignored_dirs: true,
            emit_tracked: true,
            exclude_submodules: false,
            thread_limit: Some(1),
        },
    )?;

    let mut by_path: BTreeMap<Vec<u8>, FileStatusFlags> = BTreeMap::new();
    for change in index_changes {
        *by_path
            .entry(change.path)
            .or_insert(FileStatusFlags::CURRENT) |= change.flags;
    }
    for change in worktree_changes {
        *by_path
            .entry(change.path)
            .or_insert(FileStatusFlags::CURRENT) |= change.flags;
    }
    by_path
        .into_iter()
        .map(|(raw, flags)| Ok((bytes_to_path(&raw).map_err(StatusFileError::Other)?, flags)))
        .collect()
}

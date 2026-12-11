use std::cmp::Ordering;
use std::path::Path;

use git2::{DiffDelta, DiffOptions, Error, ErrorClass, ErrorCode, FileMode, Index, Repository};
use git2::{Status, StatusShow};

#[cfg(test)]
mod tests;

/// Placeholder symbolic target Git transiently writes to `HEAD` during
/// `git clone`, `git init`, `git worktree add`, and `git submodule update --init`.
pub(crate) const INVALID_HEAD_PLACEHOLDER: &[u8] = b"refs/heads/.invalid";

/// Parsed state of a repository's `HEAD` through `gix`, treating Git's transient
/// `ref: refs/heads/.invalid` placeholder identically to an unborn branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GixHead {
    /// Attached to a branch that points to an object ID.
    Attached {
        ref_name: Vec<u8>,
        oid: crate::git::ObjectId,
    },
    /// Attached to an unborn branch (no commit yet), including `.invalid` placeholder.
    Unborn { ref_name: Vec<u8> },
    /// Detached directly on an object ID.
    Detached { oid: crate::git::ObjectId },
}

impl GixHead {
    pub(crate) fn symbolic_target_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Attached { ref_name, .. } | Self::Unborn { ref_name } => Some(ref_name),
            Self::Detached { .. } => None,
        }
    }

    pub(crate) fn target_oid(&self) -> Option<crate::git::ObjectId> {
        match self {
            Self::Attached { oid, .. } | Self::Detached { oid } => Some(*oid),
            Self::Unborn { .. } => None,
        }
    }

    pub(crate) fn direct_oid(&self) -> Option<crate::git::ObjectId> {
        match self {
            Self::Detached { oid } => Some(*oid),
            Self::Attached { .. } | Self::Unborn { .. } => None,
        }
    }

    pub(crate) fn branch_name(&self) -> Option<&str> {
        self.symbolic_target_bytes()
            .and_then(|bytes| bytes.strip_prefix(b"refs/heads/"))
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    }
}

/// Whether `repo` configures `extensions.refStorage = reftable`.
pub(crate) fn is_reftable_repo(repo: &gix::Repository) -> bool {
    repo.config_snapshot()
        .string("extensions.refStorage")
        .is_some_and(|val| val.as_slice().eq_ignore_ascii_case(b"reftable"))
}

/// Whether `repo`'s `HEAD` file literally holds Git's transient `.invalid`
/// placeholder (and the repository is not a reftable repository, which uses
/// the same stub in `HEAD`).
pub(crate) fn raw_head_is_invalid_placeholder(repo: &gix::Repository) -> bool {
    if is_reftable_repo(repo) {
        return false;
    }
    let Ok(bytes) = std::fs::read(repo.git_dir().join("HEAD")) else {
        return false;
    };
    let trimmed = bytes
        .strip_suffix(b"\n")
        .unwrap_or(&bytes)
        .strip_suffix(b"\r")
        .unwrap_or_else(|| bytes.strip_suffix(b"\n").unwrap_or(&bytes));
    trimmed == b"ref: refs/heads/.invalid"
}

/// Read `HEAD` through `gix`, normalizing Git's transient `.invalid` placeholder
/// into [`GixHead::Unborn`] while keeping invalid refs like `..bad` as errors.
pub(crate) fn read_head_gix(repo: &gix::Repository) -> Result<GixHead, gix::Error> {
    match repo.head() {
        Ok(head) => {
            if let Some(name) = head.referent_name() {
                let ref_name = name.as_bstr().to_vec();
                match head.id() {
                    Some(id) => Ok(GixHead::Attached {
                        ref_name,
                        oid: crate::git::ObjectId::from(id.detach()),
                    }),
                    None => Ok(GixHead::Unborn { ref_name }),
                }
            } else if let Some(id) = head.id() {
                Ok(GixHead::Detached {
                    oid: crate::git::ObjectId::from(id.detach()),
                })
            } else {
                Err(gix::Error::from_error(std::io::Error::other(
                    "HEAD has neither a symbolic target nor an object ID",
                )))
            }
        }
        Err(_) if raw_head_is_invalid_placeholder(repo) => Ok(GixHead::Unborn {
            ref_name: INVALID_HEAD_PLACEHOLDER.to_vec(),
        }),
        Err(error) => Err(error),
    }
}

/// Whether `repo`'s `HEAD` currently holds Git's transient `.invalid` placeholder.
pub(crate) fn is_invalid_head_placeholder(repo: &Repository) -> bool {
    repo.find_reference("HEAD")
        .ok()
        .and_then(|head| {
            head.symbolic_target_bytes()
                .map(|target| target == INVALID_HEAD_PLACEHOLDER)
        })
        .unwrap_or(false)
}

/// Whether `error` is libgit2 rejecting Git's `.invalid` `HEAD` placeholder.
pub(crate) fn is_invalid_head_placeholder_error(repo: &Repository, error: &Error) -> bool {
    error.code() == ErrorCode::InvalidSpec && is_invalid_head_placeholder(repo)
}

/// Whether `error` from resolving `HEAD` means the repository has no commit yet,
/// including Git's transient `ref: refs/heads/.invalid` placeholder.
pub(crate) fn is_unborn_head_error(repo: &Repository, error: &Error) -> bool {
    error.code() == ErrorCode::UnbornBranch || is_invalid_head_placeholder_error(repo, error)
}

/// Resolve `HEAD` to a commit-bearing reference, returning `Ok(None)` for unborn
/// branches and Git's transient `.invalid` placeholder.
pub(crate) fn resolve_head(repo: &Repository) -> Result<Option<git2::Reference<'_>>, Error> {
    match repo.head() {
        Ok(head) => Ok(Some(head)),
        Err(error) if is_unborn_head_error(repo, &error) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn index_delta_status(delta: &DiffDelta<'_>) -> Status {
    match delta.status() {
        git2::Delta::Added | git2::Delta::Copied => Status::INDEX_NEW,
        git2::Delta::Deleted => Status::INDEX_DELETED,
        git2::Delta::Modified => Status::INDEX_MODIFIED,
        git2::Delta::Renamed => {
            let mut status = Status::INDEX_RENAMED;
            if delta.old_file().id() != delta.new_file().id() {
                status |= Status::INDEX_MODIFIED;
            }
            status
        }
        git2::Delta::Typechange => Status::INDEX_TYPECHANGE,
        git2::Delta::Conflicted => Status::CONFLICTED,
        _ => Status::CURRENT,
    }
}

pub(crate) fn workdir_delta_status(delta: &DiffDelta<'_>) -> Status {
    match delta.status() {
        git2::Delta::Added | git2::Delta::Copied | git2::Delta::Untracked => Status::WT_NEW,
        git2::Delta::Unreadable => Status::WT_UNREADABLE,
        git2::Delta::Deleted => Status::WT_DELETED,
        git2::Delta::Modified => Status::WT_MODIFIED,
        git2::Delta::Ignored => Status::IGNORED,
        git2::Delta::Renamed => {
            let mut status = Status::WT_RENAMED;
            if delta.old_file().id() != delta.new_file().id() {
                status |= Status::WT_MODIFIED;
            }
            status
        }
        git2::Delta::Typechange => Status::WT_TYPECHANGE,
        git2::Delta::Conflicted => Status::CONFLICTED,
        _ => Status::CURRENT,
    }
}

fn delta_is_pure_gitlink(delta: &DiffDelta<'_>) -> bool {
    match delta.status() {
        // A typechange cannot have FileMode::Commit on both sides, and under
        // core.filemode = false (Windows default) libgit2 emits raw mode
        // 0o100000 for a regular file replacing a gitlink, which panics in
        // git2::DiffFile::mode().
        git2::Delta::Typechange
        | git2::Delta::Untracked
        | git2::Delta::Ignored
        | git2::Delta::Unreadable => false,
        git2::Delta::Added | git2::Delta::Copied => delta.new_file().mode() == FileMode::Commit,
        git2::Delta::Deleted => delta.old_file().mode() == FileMode::Commit,
        _ => {
            delta.old_file().mode() == FileMode::Commit
                && delta.new_file().mode() == FileMode::Commit
        }
    }
}

fn repo_ignore_case(repo: &Repository) -> Result<bool, Error> {
    match repo.config()?.get_bool("core.ignorecase") {
        Ok(value) => Ok(value),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn cmp_path_bytes(left: &[u8], right: &[u8], ignore_case: bool) -> Ordering {
    if !ignore_case {
        return left.cmp(right);
    }
    for (&a, &b) in left.iter().zip(right.iter()) {
        let ord = a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase());
        if ord != Ordering::Equal {
            return ord;
        }
    }
    left.len().cmp(&right.len())
}

fn normalize_repo_path_bytes(path: &Path) -> Vec<u8> {
    let bytes = path.as_os_str().as_encoded_bytes();
    if cfg!(windows) {
        bytes
            .iter()
            .map(|&byte| if byte == b'\\' { b'/' } else { byte })
            .collect()
    } else {
        bytes.to_vec()
    }
}

pub(crate) struct UnbornStatusOptions<'a> {
    pub show: StatusShow,
    pub exclude_submodules: bool,
    pub include_untracked: bool,
    pub recurse_untracked_dirs: bool,
    pub include_ignored: bool,
    pub recurse_ignored_dirs: bool,
    pub include_unmodified: bool,
    pub disable_pathspec_match: bool,
    pub pathspecs: &'a [&'a Path],
}

/// Emulate `git_status_list_new` with an empty baseline tree (`head = NULL`) so
/// repositories whose `HEAD` holds Git's `.invalid` placeholder behave identically
/// to unborn branches.
pub(crate) fn for_each_unborn_status<E, F>(
    repo: &Repository,
    index: &Index,
    options: &UnbornStatusOptions<'_>,
    mut visit: F,
) -> Result<(), E>
where
    E: From<Error>,
    F: FnMut(Status, Option<DiffDelta<'_>>, Option<DiffDelta<'_>>) -> Result<(), E>,
{
    let mut diff_opts = DiffOptions::new();
    diff_opts
        .include_typechange(true)
        .include_untracked(options.include_untracked)
        .recurse_untracked_dirs(options.recurse_untracked_dirs)
        .include_ignored(options.include_ignored)
        .recurse_ignored_dirs(options.recurse_ignored_dirs)
        .include_unmodified(options.include_unmodified)
        .disable_pathspec_match(options.disable_pathspec_match)
        .ignore_submodules(options.exclude_submodules);
    for path in options.pathspecs {
        diff_opts.pathspec(*path);
    }

    let head2idx = if !matches!(options.show, StatusShow::Workdir) {
        Some(repo.diff_tree_to_index(None, Some(index), Some(&mut diff_opts))?)
    } else {
        None
    };
    let idx2wd = if !matches!(options.show, StatusShow::Index) {
        Some(repo.diff_index_to_workdir(Some(index), Some(&mut diff_opts))?)
    } else {
        None
    };

    let ignore_case = repo_ignore_case(repo)?;
    let mut h2i_indices: Vec<usize> = head2idx
        .as_ref()
        .map_or_else(Vec::new, |diff| (0..diff.deltas().len()).collect());
    let mut i2w_indices: Vec<usize> = idx2wd
        .as_ref()
        .map_or_else(Vec::new, |diff| (0..diff.deltas().len()).collect());

    if let Some(diff) = &head2idx {
        h2i_indices.sort_by(|&a, &b| {
            let left = diff
                .get_delta(a)
                .and_then(|d| d.new_file().path_bytes())
                .unwrap_or(b"");
            let right = diff
                .get_delta(b)
                .and_then(|d| d.new_file().path_bytes())
                .unwrap_or(b"");
            cmp_path_bytes(left, right, ignore_case)
        });
    }
    if let Some(diff) = &idx2wd {
        i2w_indices.sort_by(|&a, &b| {
            let left = diff
                .get_delta(a)
                .and_then(|d| {
                    d.old_file()
                        .path_bytes()
                        .or_else(|| d.new_file().path_bytes())
                })
                .unwrap_or(b"");
            let right = diff
                .get_delta(b)
                .and_then(|d| {
                    d.old_file()
                        .path_bytes()
                        .or_else(|| d.new_file().path_bytes())
                })
                .unwrap_or(b"");
            cmp_path_bytes(left, right, ignore_case)
        });
    }

    let mut i = 0usize;
    let mut j = 0usize;
    while i < h2i_indices.len() || j < i2w_indices.len() {
        let h2i = head2idx
            .as_ref()
            .and_then(|diff| h2i_indices.get(i).and_then(|&idx| diff.get_delta(idx)));
        let i2w = idx2wd
            .as_ref()
            .and_then(|diff| i2w_indices.get(j).and_then(|&idx| diff.get_delta(idx)));

        let ordering = match (&h2i, &i2w) {
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(left), Some(right)) => cmp_path_bytes(
                left.new_file().path_bytes().unwrap_or(b""),
                right
                    .old_file()
                    .path_bytes()
                    .or_else(|| right.new_file().path_bytes())
                    .unwrap_or(b""),
                ignore_case,
            ),
            (None, None) => break,
        };

        let (paired_h2i, paired_i2w) = match ordering {
            Ordering::Less => {
                i += 1;
                (h2i, None)
            }
            Ordering::Greater => {
                j += 1;
                (None, i2w)
            }
            Ordering::Equal => {
                i += 1;
                j += 1;
                (h2i, i2w)
            }
        };

        if options.exclude_submodules
            && paired_h2i.as_ref().is_none_or(delta_is_pure_gitlink)
            && paired_i2w.as_ref().is_none_or(delta_is_pure_gitlink)
        {
            continue;
        }

        let mut status = Status::CURRENT;
        if let Some(delta) = &paired_h2i {
            status |= index_delta_status(delta);
        }
        if let Some(delta) = &paired_i2w {
            status |= workdir_delta_status(delta);
        }
        visit(status, paired_h2i, paired_i2w)?;
    }

    Ok(())
}

/// Read the status of one literal path, falling back to an unborn-HEAD diff when
/// `HEAD` holds Git's transient `.invalid` placeholder.
pub(crate) fn status_file(repo: &Repository, path: &Path) -> Result<Status, Error> {
    match repo.status_file(path) {
        Ok(status) => Ok(status),
        Err(error) if is_invalid_head_placeholder_error(repo, &error) => {
            status_file_unborn(repo, path)
        }
        Err(error) => Err(error),
    }
}

fn status_file_unborn(repo: &Repository, path: &Path) -> Result<Status, Error> {
    let mut index = repo.index()?;
    let _ = index.read(false);
    let ignore_case = repo_ignore_case(repo)?;
    let expected = normalize_repo_path_bytes(path);
    let pathspecs = [path];
    let options = UnbornStatusOptions {
        show: StatusShow::IndexAndWorkdir,
        exclude_submodules: false,
        include_untracked: true,
        recurse_untracked_dirs: true,
        include_ignored: true,
        recurse_ignored_dirs: true,
        include_unmodified: true,
        disable_pathspec_match: true,
        pathspecs: &pathspecs,
    };

    let mut count = 0usize;
    let mut matched_status = Status::CURRENT;
    for_each_unborn_status::<Error, _>(repo, &index, &options, |status, h2i, i2w| {
        count += 1;
        matched_status = status;
        let entry_path = i2w
            .as_ref()
            .or(h2i.as_ref())
            .and_then(|delta| delta.new_file().path_bytes())
            .unwrap_or(b"");
        if count > 1 || cmp_path_bytes(entry_path, &expected, ignore_case) != Ordering::Equal {
            return Err(Error::new(
                ErrorCode::Ambiguous,
                ErrorClass::Invalid,
                format!("ambiguous path '{}' given to status_file", path.display()),
            ));
        }
        Ok(())
    })?;

    if count == 0 {
        return Err(Error::new(
            ErrorCode::NotFound,
            ErrorClass::Invalid,
            format!(
                "attempt to get status of nonexistent file '{}'",
                path.display()
            ),
        ));
    }

    Ok(matched_status)
}

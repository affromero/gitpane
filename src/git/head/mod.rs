use std::cmp::Ordering;
use std::path::Path;

mod index_memo;
mod status;
pub(crate) use status::{
    FileStatusFlags, IndexChange, StatusFileError, WorktreeChange, WorktreeScanOptions,
    bytes_to_path, collect_index_changes_gix, collect_worktree_changes_gix,
    index_matches_head_tree_fast, repo_ignore_case_gix, status_file_gix, status_files_batch_gix,
};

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

pub(super) fn cmp_path_bytes(left: &[u8], right: &[u8], ignore_case: bool) -> Ordering {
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

pub(super) fn normalize_repo_path_bytes(path: &Path) -> Vec<u8> {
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

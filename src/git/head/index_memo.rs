//! Memoized HEAD-to-index status.
//!
//! `gix::Repository::tree_index_status` expands the whole `HEAD^{tree}` into
//! an in-memory index on every call, reading every tree object. Status polls
//! repeat that for unchanged repositories every few seconds. The result is a
//! pure function of the HEAD tree, the index entries, and rename detection,
//! so it is cached per repository under a digest of exactly those inputs.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use sha2::{Digest, Sha256};

use super::status::IndexChange;

/// Repositories remembered across polls (matches the open-repository cache).
const MAX_ENTRIES: usize = 64;

type Key = [u8; 32];

#[derive(Default)]
struct Memo {
    entries: HashMap<PathBuf, (Key, Vec<IndexChange>)>,
    order: VecDeque<PathBuf>,
}

fn memo() -> &'static Mutex<Memo> {
    static MEMO: OnceLock<Mutex<Memo>> = OnceLock::new();
    MEMO.get_or_init(|| Mutex::new(Memo::default()))
}

/// Digest every input that can change the HEAD-to-index comparison: the tree,
/// rename detection, and each index entry's path, stage, flags, mode, and ID.
/// Stat data is excluded because it does not affect tree-to-index results.
pub(super) fn key(head_tree_id: &gix::oid, index: &gix::index::State, detect_renames: bool) -> Key {
    let mut hasher = Sha256::new();
    hasher.update(head_tree_id.as_bytes());
    hasher.update([u8::from(detect_renames)]);
    for entry in index.entries() {
        let path = entry.path(index);
        hasher.update((path.len() as u64).to_le_bytes());
        hasher.update(path.as_ref() as &[u8]);
        hasher.update(entry.flags.bits().to_le_bytes());
        hasher.update(entry.mode.bits().to_le_bytes());
        hasher.update(entry.id.as_bytes());
    }
    hasher.finalize().into()
}

pub(super) fn get(git_dir: &Path, key: &Key) -> Option<Vec<IndexChange>> {
    let guard = memo().lock().ok()?;
    let (stored, changes) = guard.entries.get(git_dir)?;
    (stored == key).then(|| changes.clone())
}

pub(super) fn put(git_dir: &Path, key: Key, changes: &[IndexChange]) {
    let Ok(mut guard) = memo().lock() else {
        return;
    };
    let git_dir = git_dir.to_path_buf();
    if guard.entries.contains_key(&git_dir) {
        guard.order.retain(|item| item != &git_dir);
    }
    while guard.entries.len() >= MAX_ENTRIES && !guard.entries.contains_key(&git_dir) {
        let Some(evicted) = guard.order.pop_front() else {
            break;
        };
        guard.entries.remove(&evicted);
    }
    guard.order.push_back(git_dir.clone());
    guard.entries.insert(git_dir, (key, changes.to_vec()));
}

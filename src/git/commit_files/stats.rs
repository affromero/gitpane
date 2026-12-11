use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::path::Path;

use git2::{DiffOptions, ObjectType, Odb, Oid, Repository, Tree, TreeEntry};

use crate::git::graph::DiffStat;
use crate::git::{ObjectId, RepoHandle};

/// Blobs larger than this threshold are treated as binary for graph statistics
/// without inflating their content from the object database.
const MAX_STAT_BLOB_BYTES: usize = 16 * 1024 * 1024;
/// Prefix length checked for NUL bytes, matching Git's binary heuristic.
const BINARY_PREFIX_LEN: usize = 8_000;
/// Bounds for the per-batch tree cache used to avoid reparsing >4 KiB trees
/// across adjacent commits (`libgit2`'s internal cache skips trees >= 4 KiB).
const TREE_CACHE_MAX_TREES: usize = 64;
const TREE_CACHE_MAX_ENTRIES: usize = 50_000;

/// Compute diff stats (additions/deletions) for a batch of commits.
pub(crate) fn batch_diff_stats(
    path: &Path,
    oids: &[ObjectId],
) -> color_eyre::Result<Vec<(ObjectId, DiffStat)>> {
    let repo = RepoHandle::open(path)?;
    batch_diff_stats_with_repo(&repo, oids, || false)
}

/// Compute diff stats on an already-open repository by walking parent and commit
/// trees directly and skipping unchanged subtrees by OID.
///
/// Compared to `libgit2`'s `diff_tree_to_tree` + `diff.stats()`, this skips
/// equal-OID subtrees instead of expanding the full repository tree on every
/// commit, checks blob headers before inflating blobs over [`MAX_STAT_BLOB_BYTES`],
/// avoids `.gitattributes` filesystem lookups, and streams modified-blob line
/// counts without allocating full patches.
///
/// Skips shallow-clone boundary commits whose parent commit object is absent,
/// while propagating corrupt-tree, corrupt-blob, and diff errors.
pub(crate) fn batch_diff_stats_with_repo(
    repo: &RepoHandle,
    oids: &[ObjectId],
    should_cancel: impl Fn() -> bool,
) -> color_eyre::Result<Vec<(ObjectId, DiffStat)>> {
    batch_diff_stats_with_limit(repo.git2(), oids, MAX_STAT_BLOB_BYTES, should_cancel)
}

fn batch_diff_stats_with_limit(
    repo: &Repository,
    oids: &[ObjectId],
    max_blob_bytes: usize,
    should_cancel: impl Fn() -> bool,
) -> color_eyre::Result<Vec<(ObjectId, DiffStat)>> {
    let odb = repo.odb()?;
    let mut ctx = StatContext::new(repo, &odb, max_blob_bytes, &should_cancel);
    let mut results = Vec::with_capacity(oids.len());
    for &oid in oids {
        if should_cancel() {
            break;
        }
        let commit = repo.find_commit(oid.to_git2()?)?;
        let new_tree_id = commit.tree_id();
        let old_tree_id = if commit.parent_count() == 0 {
            None
        } else {
            let parent = match commit.parent(0) {
                Ok(parent) => parent,
                Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            Some(parent.tree_id())
        };
        let Some(stat) = ctx.diff_commit_trees(old_tree_id, new_tree_id)? else {
            break;
        };
        results.push((oid, stat));
    }
    Ok(results)
}

struct StatContext<'repo, 'a, F> {
    repo: &'repo Repository,
    odb: &'a Odb<'repo>,
    tree_cache: TreeCache<'repo>,
    max_blob_bytes: usize,
    diff_opts: DiffOptions,
    should_cancel: &'a F,
}

impl<'repo, 'a, F: Fn() -> bool> StatContext<'repo, 'a, F> {
    fn new(
        repo: &'repo Repository,
        odb: &'a Odb<'repo>,
        max_blob_bytes: usize,
        should_cancel: &'a F,
    ) -> Self {
        let mut diff_opts = DiffOptions::new();
        diff_opts
            .context_lines(0)
            .interhunk_lines(0)
            .force_text(true);
        Self {
            repo,
            odb,
            tree_cache: TreeCache::new(),
            max_blob_bytes,
            diff_opts,
            should_cancel,
        }
    }

    fn diff_commit_trees(
        &mut self,
        old_tree_id: Option<Oid>,
        new_tree_id: Oid,
    ) -> color_eyre::Result<Option<DiffStat>> {
        if old_tree_id == Some(new_tree_id) {
            // Validate that the tree object exists and is readable.
            self.tree_cache.get(self.repo, new_tree_id)?;
            return Ok(Some(DiffStat {
                additions: 0,
                deletions: 0,
            }));
        }

        let mut stack = Vec::new();
        match old_tree_id {
            Some(old_id) => stack.push(TreeWork::Diff(old_id, new_tree_id)),
            None => stack.push(TreeWork::Added(new_tree_id)),
        }

        let mut additions = 0usize;
        let mut deletions = 0usize;

        while let Some(work) = stack.pop() {
            if (self.should_cancel)() {
                return Ok(None);
            }
            match work {
                TreeWork::Added(tree_id) => {
                    let Some(added) = self.walk_single_tree(tree_id, true, &mut stack)? else {
                        return Ok(None);
                    };
                    additions += added;
                }
                TreeWork::Deleted(tree_id) => {
                    let Some(deleted) = self.walk_single_tree(tree_id, false, &mut stack)? else {
                        return Ok(None);
                    };
                    deletions += deleted;
                }
                TreeWork::Diff(old_id, new_id) => {
                    let Some((add, del)) = self.diff_tree_pair(old_id, new_id, &mut stack)? else {
                        return Ok(None);
                    };
                    additions += add;
                    deletions += del;
                }
            }
        }

        Ok(Some(DiffStat {
            additions,
            deletions,
        }))
    }

    fn walk_single_tree(
        &mut self,
        tree_id: Oid,
        is_added: bool,
        stack: &mut Vec<TreeWork>,
    ) -> color_eyre::Result<Option<usize>> {
        let tree = self.tree_cache.get(self.repo, tree_id)?;
        let mut lines = 0usize;
        for idx in 0..tree.len() {
            if (self.should_cancel)() {
                return Ok(None);
            }
            let Some(entry) = tree.get(idx) else {
                continue;
            };
            match classify_entry(&entry)? {
                EntryKind::Tree => {
                    stack.push(if is_added {
                        TreeWork::Added(entry.id())
                    } else {
                        TreeWork::Deleted(entry.id())
                    });
                }
                EntryKind::Commit => {}
                EntryKind::RegularBlob | EntryKind::SymlinkBlob => {
                    lines += self.count_blob_lines(entry.id())?;
                }
            }
        }
        Ok(Some(lines))
    }

    fn diff_tree_pair(
        &mut self,
        old_id: Oid,
        new_id: Oid,
        stack: &mut Vec<TreeWork>,
    ) -> color_eyre::Result<Option<(usize, usize)>> {
        if old_id == new_id {
            return Ok(Some((0, 0)));
        }
        let old_tree = self.tree_cache.get(self.repo, old_id)?;
        let new_tree = self.tree_cache.get(self.repo, new_id)?;
        let old_order = EntryOrder::for_tree(&old_tree);
        let new_order = EntryOrder::for_tree(&new_tree);
        let (mut oi, mut ni) = (0usize, 0usize);
        let (mut additions, mut deletions) = (0usize, 0usize);

        while oi < old_order.len() || ni < new_order.len() {
            if (self.should_cancel)() {
                return Ok(None);
            }
            let old_entry = (oi < old_order.len())
                .then(|| old_tree.get(old_order.index(oi)))
                .flatten();
            let new_entry = (ni < new_order.len())
                .then(|| new_tree.get(new_order.index(ni)))
                .flatten();

            match (old_entry, new_entry) {
                (Some(old_e), Some(new_e)) => match cmp_tree_entry(&old_e, &new_e) {
                    Ordering::Less => {
                        oi += 1;
                        self.handle_deleted_entry(&old_e, &mut deletions, stack)?;
                    }
                    Ordering::Greater => {
                        ni += 1;
                        self.handle_added_entry(&new_e, &mut additions, stack)?;
                    }
                    Ordering::Equal => {
                        oi += 1;
                        ni += 1;
                        let Some((add, del)) =
                            self.handle_matched_entries(&old_e, &new_e, stack)?
                        else {
                            return Ok(None);
                        };
                        additions += add;
                        deletions += del;
                    }
                },
                (Some(old_e), None) => {
                    oi += 1;
                    self.handle_deleted_entry(&old_e, &mut deletions, stack)?;
                }
                (None, Some(new_e)) => {
                    ni += 1;
                    self.handle_added_entry(&new_e, &mut additions, stack)?;
                }
                (None, None) => break,
            }
        }
        Ok(Some((additions, deletions)))
    }

    fn handle_added_entry(
        &self,
        entry: &TreeEntry<'_>,
        additions: &mut usize,
        stack: &mut Vec<TreeWork>,
    ) -> color_eyre::Result<()> {
        match classify_entry(entry)? {
            EntryKind::Tree => stack.push(TreeWork::Added(entry.id())),
            EntryKind::Commit => {}
            EntryKind::RegularBlob | EntryKind::SymlinkBlob => {
                *additions += self.count_blob_lines(entry.id())?;
            }
        }
        Ok(())
    }

    fn handle_deleted_entry(
        &self,
        entry: &TreeEntry<'_>,
        deletions: &mut usize,
        stack: &mut Vec<TreeWork>,
    ) -> color_eyre::Result<()> {
        match classify_entry(entry)? {
            EntryKind::Tree => stack.push(TreeWork::Deleted(entry.id())),
            EntryKind::Commit => {}
            EntryKind::RegularBlob | EntryKind::SymlinkBlob => {
                *deletions += self.count_blob_lines(entry.id())?;
            }
        }
        Ok(())
    }

    fn handle_matched_entries(
        &mut self,
        old_entry: &TreeEntry<'_>,
        new_entry: &TreeEntry<'_>,
        stack: &mut Vec<TreeWork>,
    ) -> color_eyre::Result<Option<(usize, usize)>> {
        let old_kind = classify_entry(old_entry)?;
        let new_kind = classify_entry(new_entry)?;
        match (old_kind, new_kind) {
            (EntryKind::Tree, EntryKind::Tree) => {
                if old_entry.id() != new_entry.id() {
                    stack.push(TreeWork::Diff(old_entry.id(), new_entry.id()));
                }
                Ok(Some((0, 0)))
            }
            (EntryKind::Commit, EntryKind::Commit) => Ok(Some((0, 0))),
            (EntryKind::Commit, EntryKind::RegularBlob | EntryKind::SymlinkBlob) => {
                Ok(Some((self.count_blob_lines(new_entry.id())?, 0)))
            }
            (EntryKind::RegularBlob | EntryKind::SymlinkBlob, EntryKind::Commit) => {
                Ok(Some((0, self.count_blob_lines(old_entry.id())?)))
            }
            (EntryKind::RegularBlob, EntryKind::SymlinkBlob)
            | (EntryKind::SymlinkBlob, EntryKind::RegularBlob) => {
                let del = self.count_blob_lines(old_entry.id())?;
                let add = self.count_blob_lines(new_entry.id())?;
                Ok(Some((add, del)))
            }
            (EntryKind::RegularBlob, EntryKind::RegularBlob)
            | (EntryKind::SymlinkBlob, EntryKind::SymlinkBlob) => {
                if old_entry.id() == new_entry.id() {
                    return Ok(Some((0, 0)));
                }
                self.diff_blob_pair(old_entry.id(), new_entry.id())
            }
            // Unreachable under `cmp_tree_entry` (tree sorts with trailing `/`),
            // but handled explicitly as delete + add for completeness.
            (EntryKind::Tree, _) | (_, EntryKind::Tree) => {
                let mut add = 0usize;
                let mut del = 0usize;
                self.handle_deleted_entry(old_entry, &mut del, stack)?;
                self.handle_added_entry(new_entry, &mut add, stack)?;
                Ok(Some((add, del)))
            }
        }
    }

    fn count_blob_lines(&self, oid: Oid) -> color_eyre::Result<usize> {
        let size = read_blob_size(self.odb, oid)?;
        self.count_blob_lines_with_size(oid, size)
    }

    fn count_blob_lines_with_size(&self, oid: Oid, size: usize) -> color_eyre::Result<usize> {
        if size == 0 || size > self.max_blob_bytes {
            return Ok(0);
        }
        let blob = self.repo.find_blob(oid)?;
        Ok(count_text_lines(blob.content()))
    }

    fn diff_blob_pair(
        &mut self,
        old_oid: Oid,
        new_oid: Oid,
    ) -> color_eyre::Result<Option<(usize, usize)>> {
        if (self.should_cancel)() {
            return Ok(None);
        }
        let old_size = read_blob_size(self.odb, old_oid)?;
        let new_size = read_blob_size(self.odb, new_oid)?;
        if old_size > self.max_blob_bytes || new_size > self.max_blob_bytes {
            return Ok(Some((0, 0)));
        }
        if old_size == 0 && new_size == 0 {
            return Ok(Some((0, 0)));
        }
        if old_size == 0 {
            let added = self.count_blob_lines_with_size(new_oid, new_size)?;
            return Ok(Some((added, 0)));
        }
        if new_size == 0 {
            let deleted = self.count_blob_lines_with_size(old_oid, old_size)?;
            return Ok(Some((0, deleted)));
        }

        let old_blob = self.repo.find_blob(old_oid)?;
        let new_blob = self.repo.find_blob(new_oid)?;
        if is_binary(old_blob.content()) || is_binary(new_blob.content()) {
            return Ok(Some((0, 0)));
        }

        let mut additions = 0usize;
        let mut deletions = 0usize;
        let mut cancelled = false;
        let should_cancel = self.should_cancel;
        let result = self.repo.diff_blobs(
            Some(&old_blob),
            Some(""),
            Some(&new_blob),
            Some(""),
            Some(&mut self.diff_opts),
            None,
            None,
            None,
            Some(&mut |_delta, _hunk, line| {
                if should_cancel() {
                    cancelled = true;
                    return false;
                }
                match line.origin() {
                    '+' => additions += 1,
                    '-' => deletions += 1,
                    _ => {}
                }
                true
            }),
        );
        match result {
            Ok(()) => Ok(Some((additions, deletions))),
            Err(error) if cancelled && error.code() == git2::ErrorCode::User => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

struct TreeCache<'repo> {
    entries: HashMap<Oid, Tree<'repo>>,
    order: VecDeque<Oid>,
    total_tree_entries: usize,
}

impl<'repo> TreeCache<'repo> {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            total_tree_entries: 0,
        }
    }

    fn get(&mut self, repo: &'repo Repository, oid: Oid) -> Result<Tree<'repo>, git2::Error> {
        if let Some(tree) = self.entries.get(&oid) {
            return Ok(tree.clone());
        }
        let tree = repo.find_tree(oid)?;
        let count = tree.len();
        if count <= TREE_CACHE_MAX_ENTRIES {
            while self.entries.len() >= TREE_CACHE_MAX_TREES
                || self.total_tree_entries + count > TREE_CACHE_MAX_ENTRIES
            {
                let Some(evicted_oid) = self.order.pop_front() else {
                    break;
                };
                if let Some(evicted) = self.entries.remove(&evicted_oid) {
                    self.total_tree_entries = self.total_tree_entries.saturating_sub(evicted.len());
                }
            }
            self.total_tree_entries += count;
            self.order.push_back(oid);
            self.entries.insert(oid, tree.clone());
        }
        Ok(tree)
    }
}

enum TreeWork {
    Diff(Oid, Oid),
    Added(Oid),
    Deleted(Oid),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum EntryKind {
    Tree,
    Commit,
    RegularBlob,
    SymlinkBlob,
}

fn classify_entry(entry: &TreeEntry<'_>) -> color_eyre::Result<EntryKind> {
    match entry.kind() {
        Some(ObjectType::Tree) => Ok(EntryKind::Tree),
        Some(ObjectType::Commit) => Ok(EntryKind::Commit),
        Some(ObjectType::Blob) => {
            if entry.filemode() == 0o120000 {
                Ok(EntryKind::SymlinkBlob)
            } else {
                Ok(EntryKind::RegularBlob)
            }
        }
        other => Err(color_eyre::eyre::eyre!(
            "unexpected Git tree entry type: {:?} (mode {:o})",
            other,
            entry.filemode()
        )),
    }
}

/// Compare two Git tree entries using Git's canonical tree sort order, where
/// directory entries sort as if followed by a trailing `/`.
fn cmp_tree_entry(a: &TreeEntry<'_>, b: &TreeEntry<'_>) -> Ordering {
    let a_name = a.name_bytes();
    let b_name = b.name_bytes();
    let a_is_tree = a.kind() == Some(ObjectType::Tree);
    let b_is_tree = b.kind() == Some(ObjectType::Tree);
    let common = a_name.len().min(b_name.len());
    match a_name[..common].cmp(&b_name[..common]) {
        Ordering::Equal => {}
        other => return other,
    }
    let a_next = a_name
        .get(common)
        .copied()
        .or_else(|| a_is_tree.then_some(b'/'));
    let b_next = b_name
        .get(common)
        .copied()
        .or_else(|| b_is_tree.then_some(b'/'));
    a_next.cmp(&b_next)
}

enum EntryOrder {
    Direct(usize),
    Sorted(Vec<usize>),
}

impl EntryOrder {
    fn for_tree(tree: &Tree<'_>) -> Self {
        let len = tree.len();
        let mut sorted = true;
        for idx in 1..len {
            let (Some(prev), Some(curr)) = (tree.get(idx - 1), tree.get(idx)) else {
                break;
            };
            if cmp_tree_entry(&prev, &curr) == Ordering::Greater {
                sorted = false;
                break;
            }
        }
        if sorted {
            Self::Direct(len)
        } else {
            let mut indices: Vec<usize> = (0..len).collect();
            indices.sort_by(|&a, &b| match (tree.get(a), tree.get(b)) {
                (Some(ea), Some(eb)) => cmp_tree_entry(&ea, &eb),
                _ => a.cmp(&b),
            });
            Self::Sorted(indices)
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Direct(len) => *len,
            Self::Sorted(indices) => indices.len(),
        }
    }

    fn index(&self, pos: usize) -> usize {
        match self {
            Self::Direct(_) => pos,
            Self::Sorted(indices) => indices[pos],
        }
    }
}

fn read_blob_size(odb: &Odb<'_>, oid: Oid) -> color_eyre::Result<usize> {
    let (size, kind) = odb.read_header(oid)?;
    if kind != ObjectType::Blob {
        return Err(color_eyre::eyre::eyre!(
            "expected blob object for {oid}, found {kind:?}"
        ));
    }
    Ok(size)
}

fn is_binary(bytes: &[u8]) -> bool {
    let prefix = &bytes[..bytes.len().min(BINARY_PREFIX_LEN)];
    prefix.contains(&0)
}

fn count_text_lines(bytes: &[u8]) -> usize {
    if bytes.is_empty() || is_binary(bytes) {
        return 0;
    }
    let newlines = bytes.iter().filter(|&&byte| byte == b'\n').count();
    if bytes.last() == Some(&b'\n') {
        newlines
    } else {
        newlines + 1
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;

    use git2::{Oid, Repository, Signature};
    use tempfile::TempDir;

    use super::*;

    fn init_repo() -> (TempDir, Repository) {
        let tmp = TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        (tmp, repo)
    }

    fn commit_tree_oid(repo: &Repository, parent: Option<Oid>, tree_oid: Oid, msg: &str) -> Oid {
        let tree = repo.find_tree(tree_oid).unwrap();
        let sig = Signature::now("Test", "test@example.invalid").unwrap();
        let parent_commit = parent.map(|oid| repo.find_commit(oid).unwrap());
        let parents: Vec<_> = parent_commit.iter().collect();
        repo.commit(None, &sig, &sig, msg, &tree, &parents).unwrap()
    }

    fn build_tree(repo: &Repository, entries: &[(&[u8], Oid, i32)]) -> Oid {
        let mut builder = repo.treebuilder(None).unwrap();
        for &(name, oid, mode) in entries {
            builder.insert(name, oid, mode).unwrap();
        }
        builder.write().unwrap()
    }

    fn create_repo_with_file(file_name: &str, content: &str) -> (TempDir, Repository, Oid) {
        let (tmp, repo) = init_repo();
        let blob = repo.blob(content.as_bytes()).unwrap();
        let tree = build_tree(&repo, &[(file_name.as_bytes(), blob, 0o100644)]);
        let oid = commit_tree_oid(&repo, None, tree, "Add file");
        (tmp, repo, oid)
    }

    #[test]
    fn test_batch_diff_stats_returns_additions() {
        let (tmp, repo, first_oid) = create_repo_with_file("file.txt", "line1\n");
        let blob2 = repo.blob(b"line1\nline2\nline3\n").unwrap();
        let tree2 = build_tree(&repo, &[(b"file.txt", blob2, 0o100644)]);
        let oid2 = commit_tree_oid(&repo, Some(first_oid), tree2, "Add lines");

        let stats = batch_diff_stats(tmp.path(), &[oid2.into()]).unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].0, ObjectId::from(oid2));
        assert_eq!(stats[0].1.additions, 2);
        assert_eq!(stats[0].1.deletions, 0);
    }

    #[test]
    fn test_batch_diff_stats_root_commit() {
        let (tmp, _repo, oid) = create_repo_with_file("root.txt", "content\n");

        let stats = batch_diff_stats(tmp.path(), &[oid.into()]).unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].0, ObjectId::from(oid));
        assert_eq!(stats[0].1.additions, 1);
        assert_eq!(stats[0].1.deletions, 0);
    }

    #[test]
    fn test_batch_diff_stats_skips_missing_shallow_parent_instead_of_aborting() {
        let (tmp, repo, first_oid) = create_repo_with_file("file.txt", "line1\n");
        let blob2 = repo.blob(b"line1\nline2\n").unwrap();
        let tree2 = build_tree(&repo, &[(b"file.txt", blob2, 0o100644)]);
        let oid2 = commit_tree_oid(&repo, Some(first_oid), tree2, "Second");
        let blob3 = repo.blob(b"line1\nline2\nline3\n").unwrap();
        let tree3 = build_tree(&repo, &[(b"file.txt", blob3, 0o100644)]);
        let oid3 = commit_tree_oid(&repo, Some(oid2), tree3, "Third");

        let hex = first_oid.to_string();
        let loose = repo.path().join("objects").join(&hex[..2]).join(&hex[2..]);
        fs::remove_file(&loose).unwrap();

        let stats = batch_diff_stats(tmp.path(), &[oid3.into(), oid2.into()]).unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].0, ObjectId::from(oid3));
        assert_eq!(stats[0].1.additions, 1);
        assert_eq!(stats[0].1.deletions, 0);
    }

    #[test]
    fn unchanged_subtrees_are_skipped_without_reading_their_tree_objects() {
        let (_tmp, repo) = init_repo();
        let untouched_blob = repo.blob(b"untouched\n").unwrap();
        let untouched_dir = build_tree(&repo, &[(b"keep.txt", untouched_blob, 0o100644)]);
        let active_v1 = repo.blob(b"a\nb\n").unwrap();
        let active_v2 = repo.blob(b"a\nb\nc\n").unwrap();
        let tree1 = build_tree(
            &repo,
            &[
                (b"active.txt", active_v1, 0o100644),
                (b"untouched", untouched_dir, 0o040000),
            ],
        );
        let tree2 = build_tree(
            &repo,
            &[
                (b"active.txt", active_v2, 0o100644),
                (b"untouched", untouched_dir, 0o040000),
            ],
        );
        let c1 = commit_tree_oid(&repo, None, tree1, "c1");
        let c2 = commit_tree_oid(&repo, Some(c1), tree2, "c2");

        // Remove the untouched subtree's loose object. Any implementation that
        // expands unchanged subtrees (such as `diff_tree_to_tree`) fails here.
        let hex = untouched_dir.to_string();
        let loose = repo.path().join("objects").join(&hex[..2]).join(&hex[2..]);
        fs::remove_file(&loose).unwrap();

        let stats = batch_diff_stats_with_limit(&repo, &[c2.into()], MAX_STAT_BLOB_BYTES, || false)
            .unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].1.additions, 1);
        assert_eq!(stats[0].1.deletions, 0);
    }

    #[test]
    fn file_directory_typechange_respects_git_trailing_slash_tree_ordering() {
        let (_tmp, repo) = init_repo();
        let foo_file = repo.blob(b"old1\nold2\n").unwrap();
        let foo_dash = repo.blob(b"same\n").unwrap();
        let child = repo.blob(b"new1\nnew2\nnew3").unwrap();
        let foo_dir = build_tree(&repo, &[(b"child.txt", child, 0o100644)]);

        // In Git tree sort order: "foo" (file) < "foo-bar" (file) < "foo/" (dir).
        let tree1 = build_tree(
            &repo,
            &[
                (b"foo", foo_file, 0o100644),
                (b"foo-bar", foo_dash, 0o100644),
            ],
        );
        let tree2 = build_tree(
            &repo,
            &[
                (b"foo-bar", foo_dash, 0o100644),
                (b"foo", foo_dir, 0o040000),
            ],
        );
        let c1 = commit_tree_oid(&repo, None, tree1, "c1");
        let c2 = commit_tree_oid(&repo, Some(c1), tree2, "replace file with dir");

        let stats = batch_diff_stats_with_limit(&repo, &[c2.into()], MAX_STAT_BLOB_BYTES, || false)
            .unwrap();
        assert_eq!(stats[0].1.additions, 3);
        assert_eq!(stats[0].1.deletions, 2);
    }

    #[test]
    fn file_symlink_typechange_with_identical_oid_counts_delete_and_add() {
        let (_tmp, repo) = init_repo();
        let shared = repo.blob(b"target").unwrap();
        let tree1 = build_tree(&repo, &[(b"entry", shared, 0o100644)]);
        let tree2 = build_tree(&repo, &[(b"entry", shared, 0o120000)]);
        let tree3 = build_tree(&repo, &[(b"entry", shared, 0o100755)]);
        let tree4 = build_tree(&repo, &[(b"entry", shared, 0o100644)]);
        let c1 = commit_tree_oid(&repo, None, tree1, "file");
        let c2 = commit_tree_oid(&repo, Some(c1), tree2, "file to symlink");
        let c3 = commit_tree_oid(&repo, Some(c2), tree3, "symlink to exec file");
        let c4 = commit_tree_oid(&repo, Some(c3), tree4, "chmod only");

        let stats = batch_diff_stats_with_limit(
            &repo,
            &[c2.into(), c3.into(), c4.into()],
            MAX_STAT_BLOB_BYTES,
            || false,
        )
        .unwrap();
        assert_eq!((stats[0].1.additions, stats[0].1.deletions), (1, 1));
        assert_eq!((stats[1].1.additions, stats[1].1.deletions), (1, 1));
        assert_eq!((stats[2].1.additions, stats[2].1.deletions), (0, 0));
    }

    #[test]
    fn binary_and_oversized_blobs_contribute_zero_lines() {
        let (_tmp, repo) = init_repo();
        let empty = repo.blob(b"").unwrap();
        let bin = repo.blob(b"line1\n\0line2\n").unwrap();
        let text = repo.blob(b"a\nb\n").unwrap();
        let big = repo.blob(&vec![b'x'; 256]).unwrap();

        let t1 = build_tree(
            &repo,
            &[
                (b"a_bin", empty, 0o100644),
                (b"b_text_to_bin", text, 0o100644),
                (b"c_big", empty, 0o100644),
            ],
        );
        let t2 = build_tree(
            &repo,
            &[
                (b"a_bin", bin, 0o100644),
                (b"b_text_to_bin", bin, 0o100644),
                (b"c_big", big, 0o100644),
            ],
        );
        let c1 = commit_tree_oid(&repo, None, t1, "c1");
        let c2 = commit_tree_oid(&repo, Some(c1), t2, "c2");

        // Cap at 128 bytes so `big` (256 bytes) is skipped by header size check.
        let stats = batch_diff_stats_with_limit(&repo, &[c2.into()], 128, || false).unwrap();
        assert_eq!((stats[0].1.additions, stats[0].1.deletions), (0, 0));
    }

    #[test]
    fn gitlinks_are_ignored_and_typechange_counts_only_file_side() {
        let (_tmp, repo, first) = create_repo_with_file("seed.txt", "seed\n");
        let second = commit_tree_oid(&repo, Some(first), build_tree(&repo, &[]), "second");
        let text = repo.blob(b"line1\nline2\n").unwrap();
        let t1 = build_tree(&repo, &[(b"sub", first, 0o160000)]);
        let t2 = build_tree(&repo, &[(b"sub", second, 0o160000)]);
        let t3 = build_tree(&repo, &[(b"sub", text, 0o100644)]);
        let t4 = build_tree(&repo, &[(b"sub", first, 0o160000)]);
        let c1 = commit_tree_oid(&repo, None, t1, "add gitlink");
        let c2 = commit_tree_oid(&repo, Some(c1), t2, "update gitlink");
        let c3 = commit_tree_oid(&repo, Some(c2), t3, "gitlink to file");
        let c4 = commit_tree_oid(&repo, Some(c3), t4, "file to gitlink");

        let stats = batch_diff_stats_with_limit(
            &repo,
            &[c1.into(), c2.into(), c3.into(), c4.into()],
            MAX_STAT_BLOB_BYTES,
            || false,
        )
        .unwrap();
        assert_eq!((stats[0].1.additions, stats[0].1.deletions), (0, 0));
        assert_eq!((stats[1].1.additions, stats[1].1.deletions), (0, 0));
        assert_eq!((stats[2].1.additions, stats[2].1.deletions), (2, 0));
        assert_eq!((stats[3].1.additions, stats[3].1.deletions), (0, 2));
    }

    #[test]
    fn corrupt_non_blob_object_with_file_mode_returns_error() {
        let (_tmp, repo) = init_repo();
        // Build a raw tree object whose 100644 file entry points at the empty
        // tree object (size 0, ObjectType::Tree). `read_header` must reject it.
        let empty_tree = build_tree(&repo, &[]);
        let mut raw_tree = Vec::new();
        raw_tree.extend_from_slice(b"100644 bogus.txt\0");
        raw_tree.extend_from_slice(empty_tree.as_bytes());
        let corrupt_tree_oid = repo
            .odb()
            .unwrap()
            .write(ObjectType::Tree, &raw_tree)
            .unwrap();
        let commit = commit_tree_oid(&repo, None, corrupt_tree_oid, "corrupt");

        let err =
            batch_diff_stats_with_limit(&repo, &[commit.into()], MAX_STAT_BLOB_BYTES, || false)
                .unwrap_err();
        assert!(
            err.to_string().contains("expected blob object"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn non_utf8_tree_entry_name_is_counted_without_error() {
        let (_tmp, repo) = init_repo();
        let blob1 = repo.blob(b"one\n").unwrap();
        let blob2 = repo.blob(b"one\ntwo\n").unwrap();
        let bad_name: &[u8] = b"file-\xff.txt";
        let t1 = build_tree(&repo, &[(bad_name, blob1, 0o100644)]);
        let t2 = build_tree(&repo, &[(bad_name, blob2, 0o100644)]);
        let c1 = commit_tree_oid(&repo, None, t1, "c1");
        let c2 = commit_tree_oid(&repo, Some(c1), t2, "c2");

        let stats = batch_diff_stats_with_limit(&repo, &[c2.into()], MAX_STAT_BLOB_BYTES, || false)
            .unwrap();
        assert_eq!((stats[0].1.additions, stats[0].1.deletions), (1, 0));
    }

    #[test]
    fn mid_commit_cancellation_omits_partial_commit_stat() {
        let (_tmp, repo) = init_repo();
        let b1 = repo.blob(b"a\nb\nc\n").unwrap();
        let b2 = repo.blob(b"x\ny\nz\n").unwrap();
        let t1 = build_tree(&repo, &[(b"a.txt", b1, 0o100644), (b"b.txt", b1, 0o100644)]);
        let t2 = build_tree(&repo, &[(b"a.txt", b2, 0o100644), (b"b.txt", b2, 0o100644)]);
        let c1 = commit_tree_oid(&repo, None, t1, "c1");
        let c2 = commit_tree_oid(&repo, Some(c1), t2, "c2");

        let checks = Cell::new(0usize);
        let stats = batch_diff_stats_with_limit(&repo, &[c2.into()], MAX_STAT_BLOB_BYTES, || {
            let n = checks.get() + 1;
            checks.set(n);
            n >= 4
        })
        .unwrap();
        assert!(
            stats.is_empty(),
            "partial commit stat should not be emitted"
        );
    }

    #[test]
    fn count_text_lines_handles_empty_trailing_newline_and_no_trailing_newline() {
        assert_eq!(count_text_lines(b""), 0);
        assert_eq!(count_text_lines(b"\n"), 1);
        assert_eq!(count_text_lines(b"single"), 1);
        assert_eq!(count_text_lines(b"single\n"), 1);
        assert_eq!(count_text_lines(b"one\ntwo"), 2);
        assert_eq!(count_text_lines(b"one\ntwo\n"), 2);
        assert_eq!(count_text_lines(b"nul\0byte\n"), 0);
    }

    #[test]
    fn non_canonical_tree_entry_order_is_normalized_before_merging() {
        let (_tmp, repo) = init_repo();
        let b_a = repo.blob(b"a\n").unwrap();
        let b_b = repo.blob(b"b\n").unwrap();
        let b_b2 = repo.blob(b"b\nc\n").unwrap();

        let write_raw_tree = |entries: &[(&[u8], Oid)]| -> Oid {
            let mut raw = Vec::new();
            for &(name, oid) in entries {
                raw.extend_from_slice(b"100644 ");
                raw.extend_from_slice(name);
                raw.push(0);
                raw.extend_from_slice(oid.as_bytes());
            }
            repo.odb().unwrap().write(ObjectType::Tree, &raw).unwrap()
        };
        let t1 = write_raw_tree(&[(b"z.txt", b_b), (b"a.txt", b_a)]);
        let t2 = write_raw_tree(&[(b"z.txt", b_b2), (b"a.txt", b_a)]);
        let c1 = commit_tree_oid(&repo, None, t1, "c1");
        let c2 = commit_tree_oid(&repo, Some(c1), t2, "c2");

        let stats = batch_diff_stats_with_limit(&repo, &[c2.into()], MAX_STAT_BLOB_BYTES, || false)
            .unwrap();
        assert_eq!((stats[0].1.additions, stats[0].1.deletions), (1, 0));
    }

    #[test]
    fn matches_libgit2_diff_stats_for_multi_file_commit_with_edits() {
        let (_tmp, repo) = init_repo();
        let a1 = repo.blob(b"1\n2\n3\n4\n").unwrap();
        let a2 = repo.blob(b"1\n2_mod\n3\n4\n5\n").unwrap();
        let b1 = repo.blob(b"del1\ndel2").unwrap();
        let c2 = repo.blob(b"add1\nadd2\nadd3").unwrap();
        let sub1 = build_tree(&repo, &[(b"nested.txt", a1, 0o100644)]);
        let sub2 = build_tree(&repo, &[(b"nested.txt", a2, 0o100644)]);
        let t1 = build_tree(
            &repo,
            &[(b"deleted.txt", b1, 0o100644), (b"dir", sub1, 0o040000)],
        );
        let t2 = build_tree(
            &repo,
            &[(b"added.txt", c2, 0o100644), (b"dir", sub2, 0o040000)],
        );
        let commit1 = commit_tree_oid(&repo, None, t1, "c1");
        let commit2 = commit_tree_oid(&repo, Some(commit1), t2, "c2");

        let mut opts = DiffOptions::new();
        opts.context_lines(0).interhunk_lines(0);
        let expected = repo
            .diff_tree_to_tree(
                Some(&repo.find_tree(t1).unwrap()),
                Some(&repo.find_tree(t2).unwrap()),
                Some(&mut opts),
            )
            .unwrap()
            .stats()
            .unwrap();

        let stats =
            batch_diff_stats_with_limit(&repo, &[commit2.into()], MAX_STAT_BLOB_BYTES, || false)
                .unwrap();
        assert_eq!(stats[0].1.additions, expected.insertions());
        assert_eq!(stats[0].1.deletions, expected.deletions());
        assert_eq!((stats[0].1.additions, stats[0].1.deletions), (5, 3));
    }
}

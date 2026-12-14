use gix::objs::tree::EntryKind;

use crate::git::ObjectId;
use crate::git::test_fixture::TestRepo;

pub(crate) fn tree(repo: &TestRepo, entries: &[(&str, ObjectId, i32)]) -> ObjectId {
    let converted: Vec<_> = entries
        .iter()
        .map(|(path, oid, mode)| {
            let kind = match mode {
                0o100644 => EntryKind::Blob,
                0o100755 => EntryKind::BlobExecutable,
                0o120000 => EntryKind::Link,
                0o160000 => EntryKind::Commit,
                0o040000 => EntryKind::Tree,
                other => panic!("unexpected mode {other:#o}"),
            };
            (*path, kind, *oid)
        })
        .collect();
    repo.write_tree(&converted)
}

pub(crate) fn files(repo: &TestRepo, entries: &[(&str, &[u8])]) -> ObjectId {
    let entries: Vec<_> = entries
        .iter()
        .map(|(path, bytes)| (*path, repo.write_blob(bytes), 0o100644))
        .collect();
    tree(repo, &entries)
}

pub(crate) fn commit(
    repo: &TestRepo,
    tree_id: ObjectId,
    parents: &[ObjectId],
    message: &str,
) -> ObjectId {
    repo.commit_tree(None, message, tree_id, parents)
}

pub(crate) fn stash(
    repo: &TestRepo,
    base: ObjectId,
    index_tree: ObjectId,
    saved_tree: ObjectId,
    untracked_tree: Option<ObjectId>,
) -> ObjectId {
    let index = commit(repo, index_tree, &[base], "index snapshot");
    let mut parents = vec![base, index];
    if let Some(tree) = untracked_tree {
        parents.push(commit(repo, tree, &[], "saved untracked and ignored"));
    }
    commit(repo, saved_tree, &parents, "On main: saved snapshot")
}

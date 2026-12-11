mod stats;

pub(crate) use stats::{batch_diff_stats, batch_diff_stats_with_repo};

use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::path::Path;
use std::str::FromStr;

use gix::bstr::{BStr, BString, ByteSlice};
use gix::diff::tree_with_rewrites::ChangeRef;
use gix::object::tree::EntryMode;
use gix::objs::TreeRefIter;

use crate::git::diff_format::{PatchInput, format_patch, is_binary, isolated_diff_platform};
use crate::git::{ObjectId, RepoHandle, open_gix, open_gix_for_graph};

/// List files changed in a commit (vs its first parent, or empty tree for root).
/// Returns the full commit message and `(status_label, file_path)` pairs.
pub(crate) fn list_commit_files(
    path: &Path,
    oid_str: &str,
) -> color_eyre::Result<(String, Vec<(String, String)>)> {
    let (message, _, files) = list_commit_files_inner(path, oid_str, false)?;
    Ok((
        message,
        files
            .into_iter()
            .map(|file| (file.status, file.path))
            .collect(),
    ))
}

pub(crate) struct CommitFile {
    pub status: String,
    pub path: String,
    pub old_path: Option<String>,
    pub is_submodule: bool,
    pub gitlink: Option<GitlinkDelta>,
}

pub(crate) struct GitlinkDelta {
    pub old: Option<GitlinkSide>,
    pub new: Option<GitlinkSide>,
}

pub(crate) struct GitlinkSide {
    pub kind: &'static str,
    pub oid: ObjectId,
    pub mode: i32,
}

fn gitlink_side(
    path: &BStr,
    tree: Option<&gix::Tree<'_>>,
) -> color_eyre::Result<Option<GitlinkSide>> {
    let Some(tree) = tree else { return Ok(None) };
    let path_str = std::str::from_utf8(path.as_ref())
        .map_err(|_| color_eyre::eyre::eyre!("committed file path is not valid UTF-8"))?;
    let Some(entry) = tree.lookup_entry_by_path(path_str)? else {
        return Ok(None);
    };
    let mode = i32::from(entry.mode().value());
    let kind = match mode {
        0o160000 => "gitlink",
        0o100644 | 0o100664 | 0o100755 => "file",
        0o120000 => "symlink",
        0o040000 => "tree",
        _ => {
            return Err(color_eyre::eyre::eyre!("invalid committed file mode"));
        }
    };
    let oid = ObjectId::from(entry.id().detach());
    if oid.is_zero() {
        return Err(color_eyre::eyre::eyre!(
            "committed file has an invalid object ID"
        ));
    }
    Ok(Some(GitlinkSide { kind, oid, mode }))
}

pub(crate) fn list_commit_files_detailed(
    path: &Path,
    oid_str: &str,
) -> color_eyre::Result<(String, Option<ObjectId>, Vec<CommitFile>)> {
    list_commit_files_inner(path, oid_str, true)
}

fn list_commit_files_inner(
    path: &Path,
    oid_str: &str,
    detect_renames: bool,
) -> color_eyre::Result<(String, Option<ObjectId>, Vec<CommitFile>)> {
    let repo = open_gix_for_graph(path)?;
    let oid = ObjectId::from_str(oid_str)?;
    let commit = repo.find_commit(oid.to_gix())?;

    let message = std::str::from_utf8(commit.message_raw_sloppy().as_ref())
        .unwrap_or("")
        .trim()
        .to_string();

    let tree = commit.tree()?;
    let parent = match commit.parent_ids().next() {
        Some(parent_id) => Some(repo.find_commit(parent_id.detach())?),
        None => None,
    };
    let parent_oid = parent.as_ref().map(|commit| ObjectId::from(commit.id));
    let parent_tree = parent.as_ref().map(gix::Commit::tree).transpose()?;

    let files = changed_tree_files(&repo, parent_tree.as_ref(), Some(&tree), detect_renames)?;
    Ok((message, parent_oid, files))
}

struct RawChange {
    status: &'static str,
    path: BString,
    old_path: Option<BString>,
    old_mode: Option<EntryMode>,
    new_mode: Option<EntryMode>,
}

fn changed_tree_files(
    repo: &gix::Repository,
    old_tree: Option<&gix::Tree<'_>>,
    new_tree: Option<&gix::Tree<'_>>,
    detect_renames: bool,
) -> color_eyre::Result<Vec<CommitFile>> {
    let empty_tree = repo.empty_tree();
    let old_ref = old_tree.unwrap_or(&empty_tree);
    let new_ref = new_tree.unwrap_or(&empty_tree);

    let mut cache = isolated_diff_platform(repo.object_hash());
    let mut state = gix::diff::tree::State::default();
    let options = gix::diff::tree_with_rewrites::Options {
        location: Some(gix::diff::tree::recorder::Location::Path),
        rewrites: detect_renames.then(|| gix::diff::Rewrites {
            copies: None,
            ..gix::diff::Rewrites::default()
        }),
    };

    let mut raw_changes = Vec::new();
    gix::diff::tree_with_rewrites(
        TreeRefIter::from_bytes(&old_ref.data, old_ref.id.kind()),
        TreeRefIter::from_bytes(&new_ref.data, new_ref.id.kind()),
        &mut cache,
        &mut state,
        &repo.objects,
        |change| -> gix::Result<ControlFlow<()>> {
            match change {
                ChangeRef::Addition {
                    location,
                    entry_mode,
                    ..
                } if !entry_mode.is_tree() => {
                    raw_changes.push(RawChange {
                        status: "A",
                        path: location.to_owned(),
                        old_path: None,
                        old_mode: None,
                        new_mode: Some(entry_mode),
                    });
                }
                ChangeRef::Deletion {
                    location,
                    entry_mode,
                    ..
                } if !entry_mode.is_tree() => {
                    raw_changes.push(RawChange {
                        status: "D",
                        path: location.to_owned(),
                        old_path: None,
                        old_mode: Some(entry_mode),
                        new_mode: None,
                    });
                }
                ChangeRef::Modification {
                    location,
                    previous_entry_mode,
                    entry_mode,
                    ..
                } if !previous_entry_mode.is_tree() && !entry_mode.is_tree() => {
                    raw_changes.push(RawChange {
                        status: "M",
                        path: location.to_owned(),
                        old_path: None,
                        old_mode: Some(previous_entry_mode),
                        new_mode: Some(entry_mode),
                    });
                }
                ChangeRef::Rewrite {
                    source_location,
                    source_entry_mode,
                    location,
                    entry_mode,
                    copy: false,
                    ..
                } if !source_entry_mode.is_tree() && !entry_mode.is_tree() => {
                    if source_entry_mode.is_commit() || entry_mode.is_commit() {
                        // Keep moved gitlinks as canonical deleted + added entries,
                        // matching libgit2/Git submodule pointer diff semantics.
                        raw_changes.push(RawChange {
                            status: "D",
                            path: source_location.to_owned(),
                            old_path: None,
                            old_mode: Some(source_entry_mode),
                            new_mode: None,
                        });
                        raw_changes.push(RawChange {
                            status: "A",
                            path: location.to_owned(),
                            old_path: None,
                            old_mode: None,
                            new_mode: Some(entry_mode),
                        });
                    } else {
                        raw_changes.push(RawChange {
                            status: "R",
                            path: location.to_owned(),
                            old_path: Some(source_location.to_owned()),
                            old_mode: Some(source_entry_mode),
                            new_mode: Some(entry_mode),
                        });
                    }
                }
                _ => {}
            }
            Ok(ControlFlow::Continue(()))
        },
        options,
    )?;

    let mut files = Vec::with_capacity(raw_changes.len());
    let mut gitlink_typechange_dirs: BTreeSet<BString> = BTreeSet::new();
    for raw in raw_changes {
        let file_path = std::str::from_utf8(raw.path.as_ref())
            .map_err(|_| color_eyre::eyre::eyre!("commit file path is not valid UTF-8"))?
            .to_string();
        let old_path = raw
            .old_path
            .as_ref()
            .map(|value| {
                std::str::from_utf8(value.as_ref())
                    .map(str::to_owned)
                    .map_err(|_| color_eyre::eyre::eyre!("original commit path is not valid UTF-8"))
            })
            .transpose()?;
        let is_submodule = raw.old_mode.is_some_and(|mode| mode.is_commit())
            || raw.new_mode.is_some_and(|mode| mode.is_commit());
        let (status, gitlink) = if is_submodule {
            let old_lookup = raw
                .old_path
                .as_ref()
                .map(|p| p.as_bstr())
                .unwrap_or_else(|| raw.path.as_bstr());
            let old_side = gitlink_side(old_lookup, old_tree)?;
            let new_side = gitlink_side(raw.path.as_bstr(), new_tree)?;
            let status = if old_side.is_some() && new_side.is_some() && raw.status != "R" {
                if old_side.as_ref().is_some_and(|s| s.kind == "tree")
                    || new_side.as_ref().is_some_and(|s| s.kind == "tree")
                {
                    gitlink_typechange_dirs.insert(raw.path.clone());
                }
                "M"
            } else {
                raw.status
            };
            (
                status,
                Some(GitlinkDelta {
                    old: old_side,
                    new: new_side,
                }),
            )
        } else {
            (raw.status, None)
        };
        files.push(CommitFile {
            status: status.to_string(),
            path: file_path,
            old_path,
            is_submodule,
            gitlink,
        });
    }

    // Silence unused-set lint while preserving child file entries under replaced dirs.
    let _ = gitlink_typechange_dirs;

    Ok(files)
}

/// Select the configured review ref or the repository's detected default branch.
pub(crate) fn resolve_review_base(
    repo: &gix::Repository,
    configured_base: Option<&str>,
) -> Option<String> {
    configured_base
        .map(str::to_owned)
        .or_else(|| crate::git::status::default_branch_name_gix(repo))
}

/// Open `repo_path` and resolve its review base, propagating open errors separately
/// from an unresolved default branch (`Ok(None)`).
pub(crate) fn resolve_review_base_at_path(
    repo_path: &Path,
    configured_base: Option<&str>,
) -> Result<Option<String>, gix::Error> {
    let repo = open_gix(repo_path)?;
    Ok(resolve_review_base(&repo, configured_base))
}

/// Compare committed HEAD against the merge base with the configured review base.
pub(crate) fn list_review_files(
    path: &Path,
    configured_base: Option<&str>,
) -> color_eyre::Result<(String, ObjectId, ObjectId, Vec<CommitFile>)> {
    let repo = open_gix_for_graph(path)?;
    let base_ref = resolve_review_base(&repo, configured_base).ok_or_else(|| {
        color_eyre::eyre::eyre!("No review base resolved; set [review] base in config")
    })?;
    let base = repo
        .rev_parse_single(base_ref.as_bytes().as_bstr())?
        .object()?
        .peel_to_commit()?;
    let head = repo.head_commit()?;
    let merge_base = repo
        .merge_base(base.id, head.id)?
        .ok_or_else(|| color_eyre::eyre::eyre!("no merge base found"))?
        .detach();
    let base_tree = repo.find_commit(merge_base)?.tree()?;
    let head_tree = head.tree()?;
    let files = changed_tree_files(&repo, Some(&base_tree), Some(&head_tree), true)?;
    Ok((
        base_ref,
        ObjectId::from(merge_base),
        ObjectId::from(head.id),
        files,
    ))
}

/// Compare two committed trees, substituting an empty tree for either missing side.
pub(crate) fn list_revision_files(
    path: &Path,
    base: Option<ObjectId>,
    head: Option<ObjectId>,
) -> color_eyre::Result<Vec<CommitFile>> {
    if base.is_none() && head.is_none() {
        return Ok(Vec::new());
    }
    let repo = RepoHandle::from_gix(open_gix_for_graph(path)?);
    list_revision_files_with_repo(&repo, base, head)
}

pub(crate) fn list_revision_files_with_repo(
    repo: &RepoHandle,
    base: Option<ObjectId>,
    head: Option<ObjectId>,
) -> color_eyre::Result<Vec<CommitFile>> {
    if base.is_none() && head.is_none() {
        return Ok(Vec::new());
    }
    let gix_repo = repo.gix();
    let base_tree = base
        .map(|oid| -> color_eyre::Result<_> { Ok(gix_repo.find_commit(oid.to_gix())?.tree()?) })
        .transpose()?;
    let head_tree = head
        .map(|oid| -> color_eyre::Result<_> { Ok(gix_repo.find_commit(oid.to_gix())?.tree()?) })
        .transpose()?;
    changed_tree_files(gix_repo, base_tree.as_ref(), head_tree.as_ref(), true)
}

/// Get the diff text for a single file in a commit.
pub(crate) fn commit_file_diff(
    path: &Path,
    oid_str: &str,
    file_path: &str,
) -> color_eyre::Result<String> {
    let repo = open_gix_for_graph(path)?;
    let oid = ObjectId::from_str(oid_str)?;
    let commit = repo.find_commit(oid.to_gix())?;

    let new_tree = commit.tree()?;
    let old_tree = commit
        .parent_ids()
        .next()
        .and_then(|parent_id| repo.find_commit(parent_id.detach()).ok())
        .and_then(|parent| parent.tree().ok());

    let read_side =
        |tree: Option<&gix::Tree<'_>>| -> color_eyre::Result<Option<(ObjectId, u32, Vec<u8>)>> {
            let Some(tree) = tree else {
                return Ok(None);
            };
            let Some(entry) = tree.lookup_entry_by_path(file_path)? else {
                return Ok(None);
            };
            if entry.mode().is_tree() {
                return Ok(None);
            }
            let oid = ObjectId::from(entry.id().detach());
            let mode = u32::from(entry.mode().value());
            let bytes = if entry.mode().is_commit() {
                format!("Subproject commit {oid}\n").into_bytes()
            } else {
                repo.find_blob(entry.id().detach())?.data.clone()
            };
            Ok(Some((oid, mode, bytes)))
        };

    let old_side = read_side(old_tree.as_ref())?;
    let new_side = read_side(Some(&new_tree))?;

    let output = match (old_side, new_side) {
        (None, None) => String::new(),
        (Some((old_oid, old_mode, _)), Some((new_oid, new_mode, _)))
            if old_oid == new_oid && old_mode == new_mode =>
        {
            String::new()
        }
        (old_side, new_side) => {
            let (old_oid, old_mode, old_bytes) = match old_side {
                Some((oid, mode, bytes)) => (Some(oid), Some(mode), bytes),
                None => (None, None, Vec::new()),
            };
            let (new_oid, new_mode, new_bytes) = match new_side {
                Some((oid, mode, bytes)) => (Some(oid), Some(mode), bytes),
                None => (None, None, Vec::new()),
            };
            let binary = (old_mode != Some(0o160000) && is_binary(&old_bytes))
                || (new_mode != Some(0o160000) && is_binary(&new_bytes));
            format_patch(&PatchInput {
                old_path: old_oid.map(|_| file_path.as_bytes()),
                new_path: new_oid.map(|_| file_path.as_bytes()),
                old_oid,
                new_oid,
                old_mode,
                new_mode,
                old_bytes: &old_bytes,
                new_bytes: &new_bytes,
                is_binary: binary,
                similarity_percent: None,
            })
        }
    };

    Ok(if output.is_empty() {
        "(no diff available)".to_string()
    } else {
        output
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use git2::{Oid, Repository, Signature};
    use std::fs;
    use tempfile::TempDir;

    fn committed_tree(repo: &Repository, parent: Option<Oid>, entries: &[(&str, Oid, i32)]) -> Oid {
        let mut builder = repo.treebuilder(None).unwrap();
        for (path, oid, mode) in entries {
            builder.insert(path, *oid, *mode).unwrap();
        }
        let tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let signature = Signature::now("Test", "test@example.invalid").unwrap();
        let parent = parent.map(|oid| repo.find_commit(oid).unwrap());
        let parents: Vec<_> = parent.iter().collect();
        repo.commit(None, &signature, &signature, "fixture", &tree, &parents)
            .unwrap()
    }

    fn single_detailed(repo: &Repository, oid: Oid) -> CommitFile {
        let (_, _, mut files) =
            list_commit_files_detailed(repo.workdir().unwrap(), &oid.to_string()).unwrap();
        assert_eq!(files.len(), 1);
        files.remove(0)
    }

    fn assert_side(side: &Option<GitlinkSide>, kind: &str, oid: Oid, mode: i32) {
        let side = side.as_ref().unwrap();
        assert_eq!(
            (side.kind, side.oid, side.mode),
            (kind, ObjectId::from(oid), mode)
        );
    }

    #[test]
    fn gitlink_root_add_modify_and_delete_use_commit_tree_pointers() {
        let (_temp, repo, first) = create_repo_with_file("base", "content");
        let first = Oid::from_str(&first).unwrap();
        let second = committed_tree(&repo, Some(first), &[]);
        let root = committed_tree(&repo, None, &[("child", first, 0o160000)]);
        let root_file = single_detailed(&repo, root);
        assert_eq!(root_file.status, "A");
        let root_delta = root_file.gitlink.unwrap();
        assert!(root_delta.old.is_none());
        assert_side(&root_delta.new, "gitlink", first, 0o160000);
        let empty = committed_tree(&repo, None, &[]);
        let added = committed_tree(&repo, Some(empty), &[("child", first, 0o160000)]);
        let added_delta = single_detailed(&repo, added).gitlink.unwrap();
        assert!(added_delta.old.is_none());
        assert_side(&added_delta.new, "gitlink", first, 0o160000);
        let modified = committed_tree(&repo, Some(added), &[("child", second, 0o160000)]);
        let modified_delta = single_detailed(&repo, modified).gitlink.unwrap();
        assert_side(&modified_delta.old, "gitlink", first, 0o160000);
        assert_side(&modified_delta.new, "gitlink", second, 0o160000);
        let deleted = committed_tree(&repo, Some(modified), &[]);
        let deleted_file = single_detailed(&repo, deleted);
        assert_eq!(deleted_file.status, "D");
        let deleted_delta = deleted_file.gitlink.unwrap();
        assert_side(&deleted_delta.old, "gitlink", second, 0o160000);
        assert!(deleted_delta.new.is_none());
    }

    #[test]
    fn moved_gitlink_reports_canonical_deleted_and_added_entries() {
        let (_temp, repo, pointer) = create_repo_with_file("base", "content");
        let pointer = Oid::from_str(&pointer).unwrap();
        let before = committed_tree(&repo, None, &[("old", pointer, 0o160000)]);
        let after = committed_tree(&repo, Some(before), &[("new", pointer, 0o160000)]);
        let (_, _, files) =
            list_commit_files_detailed(repo.workdir().unwrap(), &after.to_string()).unwrap();
        assert_eq!(files.len(), 2);
        let old = files.iter().find(|file| file.path == "old").unwrap();
        let new = files.iter().find(|file| file.path == "new").unwrap();
        assert_eq!(old.status, "D");
        assert_eq!(new.status, "A");
        let old_delta = old.gitlink.as_ref().unwrap();
        let new_delta = new.gitlink.as_ref().unwrap();
        assert_side(&old_delta.old, "gitlink", pointer, 0o160000);
        assert!(old_delta.new.is_none());
        assert!(new_delta.old.is_none());
        assert_side(&new_delta.new, "gitlink", pointer, 0o160000);
    }

    #[test]
    fn gitlink_type_changes_keep_the_real_file_side() {
        let (_temp, repo, pointer) = create_repo_with_file("base", "content");
        let pointer = Oid::from_str(&pointer).unwrap();
        let blob = repo.blob(b"regular content\n").unwrap();
        let file = committed_tree(&repo, None, &[("child", blob, 0o100644)]);
        let link = committed_tree(&repo, Some(file), &[("child", pointer, 0o160000)]);
        let changed = single_detailed(&repo, link);
        assert_eq!(changed.status, "M");
        let delta = changed.gitlink.unwrap();
        assert_side(&delta.old, "file", blob, 0o100644);
        assert_side(&delta.new, "gitlink", pointer, 0o160000);
        let back = committed_tree(&repo, Some(link), &[("child", blob, 0o100644)]);
        let delta = single_detailed(&repo, back).gitlink.unwrap();
        assert_side(&delta.old, "gitlink", pointer, 0o160000);
        assert_side(&delta.new, "file", blob, 0o100644);
    }

    #[test]
    fn revision_files_pair_gitlinks_with_file_and_symlink_type_changes() {
        let (_temp, repo, pointer) = create_repo_with_file("base", "content");
        let pointer = Oid::from_str(&pointer).unwrap();
        let file = repo.blob(b"regular content\n").unwrap();
        let symlink = repo.blob(b"target").unwrap();
        let link = committed_tree(&repo, None, &[("child", pointer, 0o160000)]);
        let regular = committed_tree(&repo, Some(link), &[("child", file, 0o100644)]);
        let symlink_commit = committed_tree(&repo, Some(link), &[("child", symlink, 0o120000)]);
        for (base, head, old_kind, new_kind, old_oid, new_oid, old_mode, new_mode) in [
            (
                link, regular, "gitlink", "file", pointer, file, 0o160000, 0o100644,
            ),
            (
                regular, link, "file", "gitlink", file, pointer, 0o100644, 0o160000,
            ),
            (
                link,
                symlink_commit,
                "gitlink",
                "symlink",
                pointer,
                symlink,
                0o160000,
                0o120000,
            ),
            (
                symlink_commit,
                link,
                "symlink",
                "gitlink",
                symlink,
                pointer,
                0o120000,
                0o160000,
            ),
        ] {
            let files = list_revision_files(
                repo.workdir().unwrap(),
                Some(ObjectId::from(base)),
                Some(ObjectId::from(head)),
            )
            .unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(
                (files[0].path.as_str(), files[0].status.as_str()),
                ("child", "M")
            );
            let delta = files[0].gitlink.as_ref().unwrap();
            assert_side(&delta.old, old_kind, old_oid, old_mode);
            assert_side(&delta.new, new_kind, new_oid, new_mode);
        }
    }

    #[test]
    fn gitlink_replaced_by_directory_reports_tree_mode() {
        let (_temp, repo, pointer) = create_repo_with_file("base", "content");
        let pointer = Oid::from_str(&pointer).unwrap();
        let blob = repo.blob(b"content").unwrap();
        let mut builder = repo.treebuilder(None).unwrap();
        builder.insert("file", blob, 0o100644).unwrap();
        let tree = builder.write().unwrap();
        let before = committed_tree(&repo, None, &[("child", pointer, 0o160000)]);
        let after = committed_tree(&repo, Some(before), &[("child", tree, 0o040000)]);
        let (_, _, files) =
            list_commit_files_detailed(repo.workdir().unwrap(), &after.to_string()).unwrap();
        let file = files.into_iter().find(|file| file.path == "child").unwrap();
        let delta = file.gitlink.unwrap();
        assert_side(&delta.old, "gitlink", pointer, 0o160000);
        assert_side(&delta.new, "tree", tree, 0o040000);
    }

    #[test]
    fn detailed_commit_files_reject_missing_and_invalid_commit_objects() {
        let (temp, _, _) = create_repo_with_file("base", "content");
        assert!(list_commit_files_detailed(temp.path(), "not-an-object").is_err());
        assert!(list_commit_files_detailed(temp.path(), &"1".repeat(40)).is_err());
    }

    fn create_repo_with_file(file_name: &str, content: &str) -> (TempDir, Repository, String) {
        let tmp = TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();

        fs::write(tmp.path().join(file_name), content).unwrap();
        let oid = {
            let mut index = repo.index().unwrap();
            index.add_path(Path::new(file_name)).unwrap();
            index.write().unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            let sig = Signature::now("Test", "test@test.com").unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "Add file", &tree, &[])
                .unwrap()
        };

        (tmp, repo, oid.to_string())
    }

    #[test]
    fn test_list_commit_files_on_known_commit() {
        let (tmp, repo, first_oid) = create_repo_with_file("hello.txt", "hello");

        // Second commit with a modification
        fs::write(tmp.path().join("hello.txt"), "world").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("hello.txt")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = Signature::now("Test", "test@test.com").unwrap();
        let parent = repo
            .find_commit(git2::Oid::from_str(&first_oid).unwrap())
            .unwrap();
        let oid2 = repo
            .commit(Some("HEAD"), &sig, &sig, "Modify file", &tree, &[&parent])
            .unwrap();

        let (message, files) = list_commit_files(tmp.path(), &oid2.to_string()).unwrap();
        assert_eq!(message, "Modify file");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "M");
        assert_eq!(files[0].1, "hello.txt");
    }

    #[test]
    fn test_root_commit_lists_files() {
        let (tmp, _repo, oid) = create_repo_with_file("root.txt", "content");

        let (message, files) = list_commit_files(tmp.path(), &oid).unwrap();
        assert_eq!(message, "Add file");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "A");
        assert_eq!(files[0].1, "root.txt");
    }
}

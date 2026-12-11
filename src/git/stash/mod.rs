//! Read immutable stash snapshots without consulting the index or working tree.

use std::fmt;
use std::ops::ControlFlow;
use std::path::Path;
use std::str::FromStr;

use color_eyre::eyre::{Result, bail, eyre};
use gix::bstr::BString;
use gix::diff::tree_with_rewrites::ChangeRef;
use gix::object::tree::{EntryKind, EntryMode};
use gix::objs::TreeRefIter;

use crate::git::diff_format::{PatchInput, format_patch, is_binary, isolated_diff_platform};
use crate::git::{ObjectId, open_gix_for_graph};

mod types;
pub(crate) use types::{
    StashContent, StashContentKind, StashFile, StashFileContent, StashFiles, StashSource,
};

#[cfg(test)]
mod cli_tests;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

/// Error sentinel used by bridge handlers to distinguish missing stash objects
/// (`content_not_found`) from other repository failures.
#[derive(Debug)]
struct StashNotFoundError(String);

impl fmt::Display for StashNotFoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StashNotFoundError {}

/// Whether `error` indicates that a stash commit or referenced object was not found.
pub(crate) fn is_not_found(error: &color_eyre::Report) -> bool {
    error.downcast_ref::<StashNotFoundError>().is_some()
}

/// List stash reflog entries `(index, message, oid)` in newest-first order
/// (`stash@{0}`, `stash@{1}`, ...), matching `git stash list`.
pub(crate) fn list_stashes_gix(
    repo: &gix::Repository,
    strict: bool,
) -> Result<Vec<(usize, String, ObjectId)>> {
    let Some(stash_ref) = repo.try_find_reference("refs/stash")? else {
        return Ok(Vec::new());
    };
    let mut platform = stash_ref.log_iter();
    let Some(iter) = platform.rev()? else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    for (index, line_result) in iter.enumerate() {
        let line = match line_result {
            Ok(line) => line,
            Err(error) if strict => return Err(error.into()),
            Err(_) => continue,
        };
        let message = String::from_utf8_lossy(line.message.as_ref()).into_owned();
        entries.push((index, message, ObjectId::from(line.new_oid)));
    }
    Ok(entries)
}

struct Snapshot {
    oid: ObjectId,
    message: String,
    parent_oid: ObjectId,
    untracked_parent_oid: Option<ObjectId>,
    base_tree_id: gix::ObjectId,
    saved_tree_id: gix::ObjectId,
    untracked_tree_id: Option<gix::ObjectId>,
}

#[derive(Clone)]
struct StashDelta {
    status: &'static str,
    old_path: Option<BString>,
    new_path: Option<BString>,
    old_oid: Option<gix::ObjectId>,
    new_oid: Option<gix::ObjectId>,
    old_mode: Option<u32>,
    new_mode: Option<u32>,
    similarity_percent: Option<u8>,
}

fn full_oid(value: &str) -> Result<ObjectId> {
    if !crate::hash::is_oid_hex(value) {
        bail!("A full 40-character stash object ID is required.");
    }
    ObjectId::from_str(value).map_err(|error| eyre!("{error}"))
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && !path.as_bytes().contains(&0)
        && !Path::new(path).is_absolute()
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        && (!cfg!(windows) || !path.contains('\\'))
        && (!cfg!(windows) || path.as_bytes().get(1).is_none_or(|byte| *byte != b':'))
}

fn find_commit_checked(repo: &gix::Repository, oid: gix::ObjectId) -> Result<gix::Commit<'_>> {
    let object = match repo.try_find_object(oid)? {
        Some(object) => object,
        None => {
            return Err(StashNotFoundError(format!("Object {oid} was not found.")).into());
        }
    };
    object
        .try_into_commit()
        .map_err(|_| eyre!("The requested object is not a commit."))
}

fn snapshot(repo: &gix::Repository, oid: ObjectId) -> Result<Snapshot> {
    let commit = find_commit_checked(repo, oid.to_gix())?;
    let parents: Vec<gix::ObjectId> = commit.parent_ids().map(|id| id.detach()).collect();
    if !matches!(parents.len(), 2 | 3) {
        bail!("The requested object does not have a stash's two or three parents.");
    }
    let parent = find_commit_checked(repo, parents[0])?;
    let untracked = if parents.len() == 3 {
        Some(find_commit_checked(repo, parents[2])?)
    } else {
        None
    };
    let message = std::str::from_utf8(commit.message_raw_sloppy().as_ref())
        .unwrap_or("")
        .trim()
        .to_string();
    Ok(Snapshot {
        oid,
        message,
        parent_oid: ObjectId::from(parent.id),
        untracked_parent_oid: untracked.as_ref().map(|c| ObjectId::from(c.id)),
        base_tree_id: parent.tree_id()?.detach(),
        saved_tree_id: commit.tree_id()?.detach(),
        untracked_tree_id: untracked
            .as_ref()
            .map(|c| c.tree_id().map(|id| id.detach()))
            .transpose()?,
    })
}

impl Snapshot {
    fn tree_ids(
        &self,
        repo: &gix::Repository,
        source: StashSource,
    ) -> Result<(Option<gix::ObjectId>, gix::ObjectId)> {
        match source {
            StashSource::Tracked => Ok((Some(self.base_tree_id), self.saved_tree_id)),
            StashSource::SavedUntracked => self
                .untracked_tree_id
                .map(|tree_id| (None, tree_id))
                .ok_or_else(|| {
                    let _ = repo;
                    eyre!("This stash has no saved-untracked parent.")
                }),
        }
    }
}

fn mode_bits(mode: EntryMode) -> u32 {
    u32::from(mode.value())
}

fn is_typechange(old: EntryMode, new: EntryMode) -> bool {
    let kind_group = |mode: EntryMode| match mode.kind() {
        EntryKind::Blob | EntryKind::BlobExecutable => 0u8,
        EntryKind::Link => 1u8,
        EntryKind::Commit => 2u8,
        EntryKind::Tree => 3u8,
    };
    kind_group(old) != kind_group(new)
}

fn tree_deltas(
    repo: &gix::Repository,
    old_tree_id: Option<gix::ObjectId>,
    new_tree_id: gix::ObjectId,
) -> Result<Vec<StashDelta>> {
    let empty_tree = repo.empty_tree();
    let old_tree = match old_tree_id {
        Some(id) => repo.find_tree(id)?,
        None => empty_tree,
    };
    let new_tree = repo.find_tree(new_tree_id)?;

    let mut cache = isolated_diff_platform(repo.object_hash());
    let mut state = gix::diff::tree::State::default();
    let rewrites = gix::diff::Rewrites {
        copies: None,
        percentage: Some(0.5),
        limit: 1000,
        track_empty: false,
    };
    let options = gix::diff::tree_with_rewrites::Options {
        location: Some(gix::diff::tree::recorder::Location::Path),
        rewrites: Some(rewrites),
    };

    let mut deltas = Vec::new();
    gix::diff::tree_with_rewrites(
        TreeRefIter::from_bytes(&old_tree.data, old_tree.id.kind()),
        TreeRefIter::from_bytes(&new_tree.data, new_tree.id.kind()),
        &mut cache,
        &mut state,
        &repo.objects,
        |change| -> gix::Result<ControlFlow<()>> {
            match change {
                ChangeRef::Addition {
                    location,
                    entry_mode,
                    id,
                    ..
                } if !entry_mode.is_tree() => {
                    deltas.push(StashDelta {
                        status: "A",
                        old_path: None,
                        new_path: Some(location.to_owned()),
                        old_oid: None,
                        new_oid: Some(id),
                        old_mode: None,
                        new_mode: Some(mode_bits(entry_mode)),
                        similarity_percent: None,
                    });
                }
                ChangeRef::Deletion {
                    location,
                    entry_mode,
                    id,
                    ..
                } if !entry_mode.is_tree() => {
                    deltas.push(StashDelta {
                        status: "D",
                        old_path: Some(location.to_owned()),
                        new_path: None,
                        old_oid: Some(id),
                        new_oid: None,
                        old_mode: Some(mode_bits(entry_mode)),
                        new_mode: None,
                        similarity_percent: None,
                    });
                }
                ChangeRef::Modification {
                    location,
                    previous_entry_mode,
                    previous_id,
                    entry_mode,
                    id,
                    ..
                } if !previous_entry_mode.is_tree() && !entry_mode.is_tree() => {
                    let status = if is_typechange(previous_entry_mode, entry_mode) {
                        "T"
                    } else {
                        "M"
                    };
                    deltas.push(StashDelta {
                        status,
                        old_path: Some(location.to_owned()),
                        new_path: Some(location.to_owned()),
                        old_oid: Some(previous_id),
                        new_oid: Some(id),
                        old_mode: Some(mode_bits(previous_entry_mode)),
                        new_mode: Some(mode_bits(entry_mode)),
                        similarity_percent: None,
                    });
                }
                ChangeRef::Rewrite {
                    source_location,
                    source_entry_mode,
                    source_id,
                    location,
                    entry_mode,
                    id,
                    similarity,
                    copy: false,
                    ..
                } if !source_entry_mode.is_tree() && !entry_mode.is_tree() => {
                    let similarity_percent = match similarity {
                        Some(sim) => {
                            ((u32::from(sim.score()) * 100)
                                / u32::from(gix::diff::rewrites::Similarity::MAX_SCORE))
                                as u8
                        }
                        None => 100,
                    };
                    deltas.push(StashDelta {
                        status: "R",
                        old_path: Some(source_location.to_owned()),
                        new_path: Some(location.to_owned()),
                        old_oid: Some(source_id),
                        new_oid: Some(id),
                        old_mode: Some(mode_bits(source_entry_mode)),
                        new_mode: Some(mode_bits(entry_mode)),
                        similarity_percent: Some(similarity_percent),
                    });
                }
                _ => {}
            }
            Ok(ControlFlow::Continue(()))
        },
        options,
    )?;

    Ok(deltas)
}

fn encoded_path(raw: &[u8]) -> Result<String> {
    // Reserve the prefix for escaped raw bytes, including when a literal path
    // starts with it, so distinct Git paths cannot share a preview identity.
    const PREFIX: &str = "~gitpane-raw~";
    if let Ok(text) = std::str::from_utf8(raw)
        && !text.starts_with(PREFIX)
    {
        return Ok(text.to_string());
    }
    #[cfg(unix)]
    {
        use std::fmt::Write;
        let mut result = PREFIX.to_string();
        for &byte in raw {
            write!(result, "{byte:02x}")?;
        }
        Ok(result)
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(raw)
            .map(str::to_string)
            .map_err(|_| eyre!("A stash file path is not valid UTF-8."))
    }
}

fn file_entry(delta: &StashDelta, source: StashSource) -> Result<StashFile> {
    let encode_checked = |raw: &[u8]| -> Result<String> {
        let encoded = encoded_path(raw)?;
        if !valid_path(&encoded) {
            bail!("A stash file path is invalid.");
        }
        Ok(encoded)
    };
    let old_path = delta
        .old_path
        .as_ref()
        .map(|raw| encode_checked(raw.as_slice()))
        .transpose()?;
    let new_path = delta
        .new_path
        .as_ref()
        .map(|raw| encode_checked(raw.as_slice()))
        .transpose()?;
    Ok(StashFile {
        source,
        status: delta.status.to_string(),
        path: new_path
            .as_ref()
            .or(old_path.as_ref())
            .ok_or_else(|| eyre!("A stash file has neither an old nor a new path."))?
            .clone(),
        old_path,
        new_path,
        is_binary: false,
        is_submodule: delta.old_mode == Some(0o160000) || delta.new_mode == Some(0o160000),
    })
}

fn side_content(
    repo: &gix::Repository,
    oid: Option<gix::ObjectId>,
    mode: Option<u32>,
) -> Result<(StashContent, Vec<u8>)> {
    let Some((oid, mode)) = oid.zip(mode) else {
        return Ok((
            StashContent {
                kind: StashContentKind::Missing,
                oid: None,
                mode: None,
                size: 0,
                text: Some(String::new()),
            },
            Vec::new(),
        ));
    };
    let (kind, size, text, raw_bytes) = match mode {
        0o160000 => {
            // A gitlink need not exist in this repository's object database.
            let text = format!("Subproject commit {oid}\n");
            let bytes = text.as_bytes().to_vec();
            (StashContentKind::Gitlink, text.len(), Some(text), bytes)
        }
        0o100644 | 0o100664 | 0o100755 | 0o120000 => {
            let blob = repo.find_blob(oid)?;
            let bytes = blob.data.clone();
            let len = bytes.len();
            if is_binary(&bytes) {
                (StashContentKind::Binary, len, None, bytes)
            } else if let Ok(text) = std::str::from_utf8(&bytes) {
                let owned = text.to_owned();
                (StashContentKind::Text, len, Some(owned), bytes)
            } else {
                (StashContentKind::Binary, len, None, bytes)
            }
        }
        _ => {
            bail!("Unsupported stash tree entry mode: {mode:o}.");
        }
    };
    Ok((
        StashContent {
            kind,
            oid: Some(oid.to_string()),
            mode: Some(mode),
            size,
            text,
        },
        raw_bytes,
    ))
}

fn entry_is_binary(
    repo: &gix::Repository,
    oid: Option<gix::ObjectId>,
    mode: Option<u32>,
) -> Result<bool> {
    let Some((oid, mode)) = oid.zip(mode) else {
        return Ok(false);
    };
    match mode {
        0o160000 => Ok(false),
        0o100644 | 0o100664 | 0o100755 | 0o120000 => {
            let blob = repo.find_blob(oid)?;
            Ok(is_binary(&blob.data) || std::str::from_utf8(&blob.data).is_err())
        }
        _ => Err(eyre!("Unsupported stash tree entry mode: {mode:o}.")),
    }
}

fn delta_is_binary(repo: &gix::Repository, delta: &StashDelta) -> Result<bool> {
    let old_binary = entry_is_binary(repo, delta.old_oid, delta.old_mode)?;
    let new_binary = entry_is_binary(repo, delta.new_oid, delta.new_mode)?;
    Ok(old_binary || new_binary)
}

fn delta_matches_path(delta: &StashDelta, target: &str) -> Result<bool> {
    let raw = if delta.status != "D" {
        delta.new_path.as_deref()
    } else {
        delta.old_path.as_deref()
    };
    let Some(raw) = raw else {
        return Ok(false);
    };
    const PREFIX: &str = "~gitpane-raw~";
    if let Ok(text) = std::str::from_utf8(raw)
        && !text.starts_with(PREFIX)
    {
        return Ok(text == target);
    }
    Ok(encoded_path(raw)? == target)
}

fn patch_text(
    delta: &StashDelta,
    old_bytes: &[u8],
    new_bytes: &[u8],
    is_binary_delta: bool,
) -> String {
    format_patch(&PatchInput {
        old_path: delta.old_path.as_ref().map(|p| p.as_slice()),
        new_path: delta.new_path.as_ref().map(|p| p.as_slice()),
        old_oid: delta.old_oid.map(ObjectId::from),
        new_oid: delta.new_oid.map(ObjectId::from),
        old_mode: delta.old_mode,
        new_mode: delta.new_mode,
        old_bytes,
        new_bytes,
        is_binary: is_binary_delta,
        similarity_percent: delta.similarity_percent,
    })
}

/// List the combined tracked changes and the files saved in the optional third parent.
pub(crate) fn list_stash_files(path: &Path, oid: &str) -> Result<StashFiles> {
    let oid = full_oid(oid)?;
    let repo = open_gix_for_graph(path)?;
    let snapshot = snapshot(&repo, oid)?;
    let mut files = Vec::new();
    for source in [StashSource::Tracked, StashSource::SavedUntracked] {
        if source == StashSource::SavedUntracked && snapshot.untracked_tree_id.is_none() {
            continue;
        }
        let (old_tree, new_tree) = snapshot.tree_ids(&repo, source)?;
        for delta in tree_deltas(&repo, old_tree, new_tree)? {
            let mut file = file_entry(&delta, source)?;
            file.is_binary = delta_is_binary(&repo, &delta)?;
            files.push(file);
        }
    }
    Ok(StashFiles {
        oid: snapshot.oid.to_string(),
        message: snapshot.message,
        parent_oid: snapshot.parent_oid.to_string(),
        untracked_parent_oid: snapshot.untracked_parent_oid.map(|oid| oid.to_string()),
        files,
    })
}

fn read_stash_file_content(
    path: &Path,
    oid: &str,
    source: StashSource,
    file_path: &str,
    include_diff: bool,
) -> Result<StashFileContent> {
    let oid = full_oid(oid)?;
    if !valid_path(file_path) {
        bail!("A literal repository-relative stash file path is required.");
    }
    let repo = open_gix_for_graph(path)?;
    let snapshot = snapshot(&repo, oid)?;
    let (old_tree, new_tree) = snapshot.tree_ids(&repo, source)?;
    for delta in tree_deltas(&repo, old_tree, new_tree)? {
        if !delta_matches_path(&delta, file_path)? {
            continue;
        }
        let mut file = file_entry(&delta, source)?;
        if file.path != file_path {
            continue;
        }
        let (old, old_bytes) = side_content(&repo, delta.old_oid, delta.old_mode)?;
        let (new, new_bytes) = side_content(&repo, delta.new_oid, delta.new_mode)?;
        file.is_binary =
            old.kind == StashContentKind::Binary || new.kind == StashContentKind::Binary;
        let diff = if include_diff {
            patch_text(&delta, &old_bytes, &new_bytes, file.is_binary)
        } else {
            String::new()
        };
        return Ok(StashFileContent {
            oid: snapshot.oid.to_string(),
            file,
            old,
            new,
            diff,
        });
    }
    bail!("The requested file was not found in this stash source.");
}

/// Read both saved sides and patch of one (source, path) returned by list_stash_files.
#[cfg(test)]
pub(crate) fn stash_file_content(
    path: &Path,
    oid: &str,
    source: StashSource,
    file_path: &str,
) -> Result<StashFileContent> {
    read_stash_file_content(path, oid, source, file_path, true)
}

/// Read both saved sides of one (source, path) without generating the unified patch.
pub(crate) fn stash_file_sides(
    path: &Path,
    oid: &str,
    source: StashSource,
    file_path: &str,
) -> Result<StashFileContent> {
    read_stash_file_content(path, oid, source, file_path, false)
}

/// Return the same object-backed patch used by the bridge for the TUI diff viewer.
pub(crate) fn stash_file_diff(
    path: &Path,
    oid: &str,
    source: StashSource,
    file_path: &str,
) -> Result<String> {
    read_stash_file_content(path, oid, source, file_path, true).map(|content| content.diff)
}

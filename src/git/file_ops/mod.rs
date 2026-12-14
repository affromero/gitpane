use std::path::Path;

use gix::bstr::ByteSlice;
use gix::index::entry::{Mode as IndexMode, Stage};

use crate::git::diff_format::{PatchInput, format_buffer_patch, format_patch, is_binary};
use crate::git::head::{
    GixHead, WorktreeScanOptions, bytes_to_path, collect_index_changes_gix,
    collect_worktree_changes_gix, read_head_gix, status_file_gix,
};
use crate::git::{open_gix, open_index_or_empty};

#[derive(Clone, Copy)]
pub(crate) enum FileOperation {
    Stage,
    Unstage,
    Discard,
    DeleteUntracked,
    Diff,
}

pub(crate) fn arguments(
    repo_path: &Path,
    selected: &Path,
    operation: FileOperation,
) -> color_eyre::Result<Vec<String>> {
    arguments_with_repo(repo_path, None, selected, operation)
}

fn normalized_path_bytes(path: &Path) -> Vec<u8> {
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

fn arguments_with_repo(
    repo_path: &Path,
    opened: Option<&gix::Repository>,
    selected: &Path,
    operation: FileOperation,
) -> color_eyre::Result<Vec<String>> {
    let mut words = match operation {
        FileOperation::Stage => vec!["add", "-A"],
        FileOperation::Unstage => vec!["reset", "-q"],
        FileOperation::Discard => vec!["restore", "--staged", "--worktree"],
        FileOperation::DeleteUntracked => vec!["clean", "-fdq"],
        FileOperation::Diff => vec!["diff", "HEAD"],
    };
    let mut paths = vec![selected.to_path_buf()];
    if !matches!(
        operation,
        FileOperation::DeleteUntracked | FileOperation::Stage
    ) {
        let owned;
        let repo = match opened {
            Some(repo) => repo,
            None => {
                owned = open_gix(repo_path)?;
                &owned
            }
        };
        let head = read_head_gix(repo)?;
        let is_unborn = matches!(head, GixHead::Unborn { .. });
        if matches!(operation, FileOperation::Discard) && is_unborn {
            if !status_file_gix(repo, selected)?.is_index_new() {
                return Err(color_eyre::eyre::eyre!(
                    "Cannot discard a path that is not a staged addition before the first commit"
                ));
            }
            words = vec!["rm", "-f"];
        }
        if !is_unborn {
            let index = open_index_or_empty(repo)?;
            if !index.is_sparse() {
                let selected_bytes = normalized_path_bytes(selected);
                for change in collect_index_changes_gix(repo, &index, &[], true)? {
                    if !change.flags.is_index_renamed() || change.path != selected_bytes {
                        continue;
                    }
                    if let Some(old_bytes) = change.original_path {
                        let old = bytes_to_path(&old_bytes)
                            .map_err(|msg| color_eyre::eyre::eyre!(msg))?;
                        if matches!(operation, FileOperation::Discard) {
                            match std::fs::symlink_metadata(repo_path.join(&old)) {
                                Ok(_) => {
                                    return Err(color_eyre::eyre::eyre!(
                                        "Cannot discard rename: '{}' already exists. Move it aside first to preserve its contents.",
                                        old.display()
                                    ));
                                }
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                                Err(error) => return Err(error.into()),
                            }
                        }
                        paths.push(old);
                    }
                }
            }
        }
    }
    let mut args = vec!["--literal-pathspecs".to_owned()];
    args.extend(words.into_iter().map(str::to_owned));
    args.push("--".into());
    for path in paths {
        let value = path.to_str().ok_or_else(|| {
            color_eyre::eyre::eyre!("Cannot run file operation on a non-UTF-8 path")
        })?;
        args.push(value.to_owned());
    }
    Ok(args)
}

fn untracked_entry_diff(repo_path: &Path, raw_path: &[u8]) -> color_eyre::Result<Option<String>> {
    let rel = bytes_to_path(raw_path).map_err(|msg| color_eyre::eyre::eyre!(msg))?;
    let full = repo_path.join(&rel);
    let meta = match std::fs::symlink_metadata(&full) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let (mode, bytes) = if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&full)?;
        (0o120000u32, target.as_os_str().as_encoded_bytes().to_vec())
    } else if meta.file_type().is_file() {
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 != 0 {
                0o100755u32
            } else {
                0o100644u32
            }
        };
        #[cfg(not(unix))]
        let mode = 0o100644u32;
        (mode, std::fs::read(&full)?)
    } else {
        return Ok(None);
    };
    Ok(Some(format_patch(&PatchInput {
        old_path: None,
        new_path: Some(raw_path),
        old_oid: None,
        new_oid: None,
        old_mode: None,
        new_mode: Some(mode),
        old_bytes: &[],
        new_bytes: &bytes,
        is_binary: is_binary(&bytes),
        similarity_percent: None,
    })))
}

pub(crate) fn diff(repo_path: &Path, selected: &Path) -> color_eyre::Result<String> {
    let repo = open_gix(repo_path)?;
    if let Some(text) = conflict_diff(&repo, selected)? {
        return Ok(text);
    }
    let untracked =
        repo_path.join(selected).is_dir() || status_file_gix(&repo, selected)?.is_wt_new();
    if untracked {
        let index = open_index_or_empty(&repo)?;
        let mut entries = collect_worktree_changes_gix(
            &repo,
            &index,
            &[selected],
            WorktreeScanOptions {
                include_untracked: true,
                recurse_untracked_dirs: true,
                include_ignored: false,
                recurse_ignored_dirs: false,
                emit_tracked: false,
                exclude_submodules: true,
                thread_limit: Some(1),
            },
        )?;
        entries.retain(|change| change.flags.is_wt_new() && !change.is_untracked_dir);
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let mut text = String::new();
        for entry in entries {
            if let Some(patch) = untracked_entry_diff(repo_path, &entry.path)? {
                text.push_str(&patch);
            }
        }
        return Ok(if text.is_empty() {
            "(no diff available)".into()
        } else {
            text
        });
    }
    let mut args = arguments_with_repo(repo_path, Some(&repo), selected, FileOperation::Diff)?;
    if matches!(read_head_gix(&repo)?, GixHead::Unborn { .. }) {
        // An unborn branch has an index but no HEAD tree yet.
        args[2] = "--cached".to_owned();
    }
    let output =
        super::process::run_git_op_bounded(repo_path, &args, std::time::Duration::from_secs(30))?;
    if !output.status.success() {
        return Err(color_eyre::eyre::eyre!(
            "{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok(if text.is_empty() {
        "(no diff available)".into()
    } else {
        text
    })
}

pub(crate) fn conflict_diff_at_path(
    repo_path: &Path,
    selected: &Path,
) -> color_eyre::Result<Option<String>> {
    let repo = open_gix(repo_path)?;
    conflict_diff(&repo, selected)
}

pub(crate) fn conflict_diff(
    repo: &gix::Repository,
    selected: &Path,
) -> color_eyre::Result<Option<String>> {
    let index = open_index_or_empty(repo)?;
    let selected_bytes = normalized_path_bytes(selected);
    let key = selected_bytes.as_bstr();
    let base = index.entry_by_path_and_stage(key, Stage::Base);
    let ours = index.entry_by_path_and_stage(key, Stage::Ours);
    let theirs = index.entry_by_path_and_stage(key, Stage::Theirs);
    if base.is_none() && ours.is_none() && theirs.is_none() {
        return Ok(None);
    }

    let missing = if base.is_some() { "deleted" } else { "absent" };
    let describe = |entry: Option<&gix::index::Entry>| match entry {
        Some(entry) if entry.mode == IndexMode::FILE => entry.id.to_string()[..7].to_owned(),
        Some(entry) => format!(
            "{} (mode {:06o})",
            &entry.id.to_string()[..7],
            entry.mode.bits()
        ),
        None => missing.to_owned(),
    };
    let mut text = format!(
        "Merge conflict\n- Ours (Current): {}\n+ Theirs (Incoming): {}\n  Base: {}\n\n",
        describe(ours),
        describe(theirs),
        base.map_or_else(|| "absent".into(), |entry| describe(Some(entry))),
    );
    let content = |entry: Option<&gix::index::Entry>| -> color_eyre::Result<Vec<u8>> {
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        if entry.mode == IndexMode::COMMIT {
            return Ok(format!("Subproject commit {}\n", entry.id).into_bytes());
        }
        Ok(repo.find_blob(entry.id)?.data.clone())
    };
    let old = content(ours)?;
    let new = content(theirs)?;
    let patch = format_buffer_patch(
        "ours/",
        "theirs/",
        &selected_bytes,
        &selected_bytes,
        &old,
        &new,
    );
    if patch.is_empty() {
        text.push_str("(no content differences)");
    } else {
        text.push_str(&patch);
    }
    Ok(Some(text))
}

pub(crate) fn merge_tool(
    repo_path: &Path,
    selected: &Path,
) -> color_eyre::Result<std::process::Command> {
    // Git's mergetool script expands its unquoted file list after selecting
    // paths. Literal pathspecs alone cannot prevent a second expansion.
    if !selected.to_str().is_some_and(|path| {
        !path
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '*' | '?' | '[' | '"' | '\\'))
    }) {
        return Err(color_eyre::eyre::eyre!(
            "Git mergetool cannot safely open this filename"
        ));
    }
    let repo = open_gix(repo_path)?;
    let index = open_index_or_empty(&repo)?;
    let selected_bytes = normalized_path_bytes(selected);
    let key = selected_bytes.as_bstr();
    let mut stages = [Stage::Base, Stage::Ours, Stage::Theirs]
        .into_iter()
        .filter_map(|stage| index.entry_by_path_and_stage(key, stage))
        .peekable();
    if stages.peek().is_none() || stages.any(|entry| entry.mode == IndexMode::COMMIT) {
        return Err(color_eyre::eyre::eyre!(
            "The selected file has no supported merge conflict"
        ));
    }
    let mut command = super::process::git_command(repo_path);
    command
        .env_remove("GIT_GLOB_PATHSPECS")
        .env_remove("GIT_NOGLOB_PATHSPECS")
        .env_remove("GIT_ICASE_PATHSPECS")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .args(["mergetool", "--"])
        .arg(selected);
    Ok(command)
}

#[cfg(test)]
mod tests;

//! Commit changes in the checkout shown in the Changes panel.

use std::path::Path;
use std::process::Output;
use std::time::Duration;

/// Hooks may run linters or tests, so allow as long as other mutating ops.
const COMMIT_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CommitOutcome {
    Committed(String),
    NothingStaged,
}

/// Use the current index to decide whether a commit can proceed.
pub(crate) fn commit(path: &Path, message: &str, stage_all: bool) -> Result<CommitOutcome, String> {
    let staged = has_staged_changes(path)?;
    if stage_all {
        if staged {
            return Err(
                "The index changed. Submit again to commit only the staged changes.".into(),
            );
        }
        git(path, &["add", "--all"])?;
    } else if !staged {
        return Ok(CommitOutcome::NothingStaged);
    }
    // A message may start with `-` or outgrow an argument, so feed it over stdin.
    git_with_stdin(path, &["commit", "-F", "-"], message.as_bytes())?;
    let summary = head_summary(path)?;
    Ok(CommitOutcome::Committed(summary))
}

fn has_staged_changes(path: &Path) -> Result<bool, String> {
    let repo = crate::git::open_gix(path).map_err(|e| format!("git diff: {e}"))?;
    let head_tree_id = match crate::git::head::read_head_gix(&repo)
        .map_err(|error| format!("git diff: {error}"))?
        .target_oid()
    {
        Some(oid) => repo
            .find_object(oid.to_gix())
            .and_then(|obj| obj.peel_to_tree())
            .map(|tree| tree.id)
            .map_err(|e| format!("git diff: {e}"))?,
        None => repo.empty_tree().id,
    };
    let index = repo
        .index_or_empty()
        .map_err(|e| format!("git diff: {e}"))?;
    if index.is_sparse() {
        let output = crate::git::process::run_git_op_noninteractive(
            path,
            &["diff".into(), "--cached".into(), "--quiet".into()],
            COMMIT_TIMEOUT,
        )
        .map_err(|e| format!("git diff: {}", crate::git::describe_spawn_error(&e)))?;
        return match output.status.code() {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(format!("git diff: {}", failure_text(&output))),
        };
    }
    let mut found = false;
    repo.tree_index_status(
        &head_tree_id,
        &index,
        None,
        gix::status::tree_index::TrackRenames::Disabled,
        |_, _, _| -> gix::Result<gix::diff::index::Action> {
            found = true;
            Ok(std::ops::ControlFlow::Break(()))
        },
    )
    .map_err(|e| format!("git diff: {e}"))?;
    Ok(found)
}

fn head_summary(path: &Path) -> Result<String, String> {
    let repo = crate::git::open_gix(path).map_err(|e| format!("git log: {e}"))?;
    let commit = repo.head_commit().map_err(|e| format!("git log: {e}"))?;
    let short = commit
        .id()
        .shorten()
        .map_err(|e| format!("git log: {e}"))?
        .to_string();
    let subject = commit
        .message()
        .ok()
        .and_then(|msg| {
            std::str::from_utf8(msg.summary().as_ref())
                .ok()
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let subject = subject.trim();
    if subject.is_empty() {
        Ok(short)
    } else {
        Ok(format!("{short} {subject}"))
    }
}

fn git(path: &Path, args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let output = crate::git::process::run_git_op_noninteractive(path, &args, COMMIT_TIMEOUT)
        .map_err(|error| {
            format!(
                "git {}: {}",
                args[0],
                crate::git::describe_spawn_error(&error)
            )
        })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(failure_text(&output))
    }
}

fn git_with_stdin(path: &Path, args: &[&str], input: &[u8]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let output = crate::git::process::run_git_op_with_stdin(path, &args, input, COMMIT_TIMEOUT)
        .map_err(|error| {
            format!(
                "git {}: {}",
                args[0],
                crate::git::describe_spawn_error(&error)
            )
        })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(failure_text(&output))
    }
}

/// Git prints `nothing to commit` on stdout and hooks use either stream, so a
/// failure shows both.
fn failure_text(output: &Output) -> String {
    let text: Vec<String> = [&output.stdout, &output.stderr]
        .iter()
        .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string())
        .filter(|text| !text.is_empty())
        .collect();
    if text.is_empty() {
        format!("exited with {}", output.status)
    } else {
        text.join("\n")
    }
}

#[cfg(test)]
mod tests;

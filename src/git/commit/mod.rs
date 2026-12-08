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
    let repo = git2::Repository::open(path).map_err(|e| format!("git diff: {e}"))?;
    let head_tree = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(|e| format!("git diff: {e}"))?),
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => None,
        Err(error) => return Err(format!("git diff: {error}")),
    };
    let mut opts = git2::DiffOptions::new();
    opts.ignore_submodules(false).include_typechange(true);
    let diff = repo
        .diff_tree_to_index(head_tree.as_ref(), None, Some(&mut opts))
        .map_err(|e| format!("git diff: {e}"))?;
    Ok(diff.deltas().len() > 0)
}

fn head_summary(path: &Path) -> Result<String, String> {
    let repo = git2::Repository::open(path).map_err(|e| format!("git log: {e}"))?;
    let commit = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|e| format!("git log: {e}"))?;
    let short_buf = commit
        .as_object()
        .short_id()
        .map_err(|e| format!("git log: {e}"))?;
    let short = short_buf.as_str().unwrap_or("");
    let subject = commit.summary().ok().flatten().unwrap_or("").trim();
    if subject.is_empty() {
        Ok(short.to_owned())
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

//! Beads (`bd`) task backend.
//!
//! Shells out to `bd` only for repositories that contain a `.beads/`
//! directory, mirroring how `src/git/github/` shells out to `gh`.

mod parse;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::tasks::process::{DEFAULT_MAX_STDOUT, DEFAULT_TIMEOUT, run_command_checked};
use crate::tasks::{StoreStamp, TaskDetail, TaskFilter, TaskItem, TaskList, TaskProvider};

const LIST_LIMIT: &str = "200";
const BD_MIGRATION_NOTE: &str = "NOTE: bd --json output format";

fn run_bd(binary: &Path, cwd: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = Command::new(binary);
    command
        .current_dir(cwd)
        .args(args)
        .env("BD_NON_INTERACTIVE", "1");
    run_command_checked(
        &mut command,
        "bd",
        DEFAULT_TIMEOUT,
        DEFAULT_MAX_STDOUT,
        Some(BD_MIGRATION_NOTE),
    )
}

/// Built-in Beads (`bd`) provider.
#[derive(Clone, Debug)]
pub(crate) struct BeadsProvider {
    binary: PathBuf,
}

impl Default for BeadsProvider {
    fn default() -> Self {
        Self {
            binary: PathBuf::from("bd"),
        }
    }
}

impl BeadsProvider {
    #[cfg(test)]
    pub(crate) fn with_binary(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
        }
    }
}

impl TaskProvider for BeadsProvider {
    fn name(&self) -> &'static str {
        "beads"
    }

    fn detect(&self, repo_path: &Path) -> bool {
        repo_path.join(".beads").is_dir()
    }

    fn stamp(&self, repo_path: &Path) -> Option<StoreStamp> {
        let beads_dir = repo_path.join(".beads");
        let last_touched = beads_dir.join("last-touched");
        if let Ok(meta) = std::fs::metadata(&last_touched) {
            return Some(StoreStamp::File {
                path: last_touched,
                modified: meta.modified().ok(),
                len: meta.len(),
            });
        }
        let meta = std::fs::metadata(&beads_dir).ok()?;
        Some(StoreStamp::Dir {
            modified: meta.modified().ok(),
        })
    }

    fn list(&self, repo_path: &Path, filter: TaskFilter) -> Result<TaskList, String> {
        let items = match filter {
            TaskFilter::Ready => {
                let bytes = run_bd(&self.binary, repo_path, &["ready", "--json"])?;
                parse::parse_list(&bytes, None, true)?
            }
            TaskFilter::Closed => {
                let bytes = run_bd(
                    &self.binary,
                    repo_path,
                    &[
                        "list", "--status", "closed", "--limit", LIST_LIMIT, "--json",
                    ],
                )?;
                parse::parse_list(&bytes, None, false)?
            }
            TaskFilter::Active => {
                let list_bytes = run_bd(
                    &self.binary,
                    repo_path,
                    &["list", "--limit", LIST_LIMIT, "--json"],
                )?;
                let ready_ids = run_bd(&self.binary, repo_path, &["ready", "--json"])
                    .ok()
                    .and_then(|bytes| parse::parse_ready_ids(&bytes).ok());
                parse::parse_list(&list_bytes, ready_ids.as_ref(), false)?
            }
            TaskFilter::All => {
                let list_bytes = run_bd(
                    &self.binary,
                    repo_path,
                    &["list", "--all", "--limit", LIST_LIMIT, "--json"],
                )?;
                let ready_ids = run_bd(&self.binary, repo_path, &["ready", "--json"])
                    .ok()
                    .and_then(|bytes| parse::parse_ready_ids(&bytes).ok());
                parse::parse_list(&list_bytes, ready_ids.as_ref(), false)?
            }
        };
        Ok(TaskList {
            provider: self.name().to_owned(),
            items,
        })
    }

    fn detail(&self, repo_path: &Path, id: &str) -> Result<TaskDetail, String> {
        let trimmed = id.trim();
        if trimmed.is_empty() || trimmed.starts_with('-') {
            return Err("invalid task id".to_owned());
        }
        let bytes = run_bd(
            &self.binary,
            repo_path,
            &[
                "show",
                trimmed,
                "--include-dependents",
                "--include-comments",
                "--json",
            ],
        )?;
        parse::parse_detail(&bytes)
    }

    fn claim(&self, repo_path: &Path, id: &str) -> Result<TaskItem, String> {
        let trimmed = id.trim();
        if trimmed.is_empty() || trimmed.starts_with('-') {
            return Err("invalid task id".to_owned());
        }
        let bytes = run_bd(
            &self.binary,
            repo_path,
            &["update", trimmed, "--claim", "--json"],
        )?;
        let mut items = parse::parse_list(&bytes, None, false)?;
        items
            .drain(..)
            .next()
            .ok_or_else(|| format!("bd update {trimmed} --claim returned no task"))
    }
}

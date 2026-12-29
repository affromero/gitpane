//! T3 Code thread activity through `t3 thread`.
//!
//! T3 Code is not a multiplexer: its threads have no pane to focus or capture,
//! so this source stays separate from [`crate::session::backends`] and never
//! changes which backend launches, focuses, or lists sessions.
//!
//! Invariants:
//! - Reads only through the documented CLI. T3's database, logs, and
//!   credentials are never opened.
//! - `thread show` always passes `--messages 0`, and CLI stderr is matched
//!   against fixed phrases, never shown or logged.
//! - A thread is placed on a checkout only from a path T3 reported, or from a
//!   project folder the user declared and T3 confirmed. Anything else is
//!   reported as unknown.

mod parse;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use crate::repo_id::boundary_path;
use crate::session::backends::{AgentState, AgentStatus, LivePane, types::clean_single_line};
use crate::session::liveness;

pub(crate) use parse::ThreadStatus;
use parse::{ThreadRow, thread_detail, thread_rows};

pub(crate) const APP_NAME: &str = "T3 Code";
/// Far longer than any screen row; only bounds what a card keeps in memory.
const MAX_TITLE_CHARS: usize = 200;
const NO_PROJECT: &str = "No T3 Code project matches";
const NO_SERVER: &str = "No running T3 Code server";

/// Why the state of T3 threads is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum T3Error {
    NotInstalled,
    NotRunning,
    TimedOut,
    CommandFailed,
    TooMuchOutput,
    UnexpectedOutput,
}

impl T3Error {
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::NotInstalled => "t3 command not found. Set [t3] command",
            Self::NotRunning => "T3 Code is not running",
            Self::TimedOut => "t3 did not answer in time",
            Self::CommandFailed => "t3 thread command failed",
            Self::TooMuchOutput => "t3 listed more thread data than gitpane reads (1 MiB)",
            Self::UnexpectedOutput => "t3 returned output gitpane does not understand",
        }
    }
}

/// Where a thread works, as far as T3 let us verify.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    /// Root of the Git checkout holding the thread's folder.
    Checkout {
        root: PathBuf,
        /// The same root spelled as reported, before resolving symlinks.
        reported: PathBuf,
    },
    /// Runs in the T3 project folder, whose path the CLI does not report.
    ProjectFolder,
    /// This refresh is still finding out where the thread runs.
    Pending,
    /// Not looked up yet, lookup failed, or the folder is gone.
    Unresolved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct T3Thread {
    pub(crate) id: String,
    /// Reported in the same list row as `id`. `None` when T3 gave no name.
    pub(crate) title: Option<String>,
    /// The project T3 files the thread under. The CLI reports no project name,
    /// and folder names prove nothing: projects can share or change theirs.
    pub(crate) project_id: String,
    pub(crate) app: String,
    pub(crate) status: ThreadStatus,
    pub(crate) placement: Placement,
}

/// A thread with a known state in a verified checkout, ready for row markers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct T3Pane {
    pub(crate) pane: LivePane,
    reported: PathBuf,
}

impl T3Pane {
    /// Exact match: a thread in a nested worktree is not in the outer repo.
    pub(crate) fn is_at(&self, path: &Path) -> bool {
        self.pane.cwd == path || self.reported == path
    }
}

impl T3Thread {
    pub(crate) fn handle(&self) -> String {
        format!("t3:{}", self.id)
    }

    pub(crate) fn marker(&self) -> Option<T3Pane> {
        let Placement::Checkout { root, reported } = &self.placement else {
            return None;
        };
        Some(T3Pane {
            pane: LivePane {
                handle: self.handle(),
                cwd: root.clone(),
                label: None,
                status: Some(AgentStatus {
                    state: self.status.state?,
                    kind: None,
                    app: Some(self.app.clone()),
                    title: None,
                    message: Some(self.status.label.to_owned()),
                    progress: None,
                }),
                focused: false,
            },
            // Git may list the same checkout without the Windows verbatim prefix.
            reported: boundary_path(reported).into_owned(),
        })
    }
}

/// Thread id to its `updatedAt` and reported worktree path.
type Folders = HashMap<String, (String, Option<PathBuf>)>;

/// Answers that stay valid between refreshes, so idle threads cost no lookups.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cache {
    project: String,
    folders: Folders,
    /// Thread id to the refresh that last tried to look it up.
    attempts: HashMap<String, u64>,
    refreshes: u64,
    /// Declared project folder to the project id T3 confirmed for it.
    confirmed_roots: HashMap<PathBuf, String>,
}

pub(crate) struct Request {
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) command: String,
    pub(crate) timeout: Duration,
    pub(crate) max_lookups: usize,
    /// Canonical path of the selected repository.
    pub(crate) repo: PathBuf,
    /// Canonical paths of the repository and its linked worktrees.
    pub(crate) checkouts: Vec<PathBuf>,
    /// Folders the user declared as T3 project folders.
    pub(crate) project_roots: Vec<PathBuf>,
}

/// List the current T3 threads of the project containing `request.repo`.
/// An empty list means T3 answered and has none.
///
/// Locating threads takes one slow command each, so `on_listed` first gets the
/// same threads with every location not known yet as [`Placement::Pending`].
/// It is skipped when nothing is left to look up.
pub(crate) fn probe(
    request: &Request,
    cache: &mut Cache,
    on_listed: impl FnOnce(Vec<T3Thread>),
) -> Result<Vec<T3Thread>, T3Error> {
    let run = |args: &[&str]| {
        let mut command = Command::new(&request.command);
        command.args(args);
        liveness::cancellable_probe(&mut command, request.timeout, &request.cancelled)
    };
    probe_with(request, cache, run, on_listed)
}

fn probe_with(
    request: &Request,
    cache: &mut Cache,
    run: impl Fn(&[&str]) -> std::io::Result<Output>,
    on_listed: impl FnOnce(Vec<T3Thread>),
) -> Result<Vec<T3Thread>, T3Error> {
    let mut rows = list(&run, &request.repo)?;
    let Some(project) = rows.first().map(|row| row.project_id.clone()) else {
        *cache = Cache::default();
        return Ok(Vec::new());
    };
    if cache.project != project {
        *cache = Cache {
            project: project.clone(),
            ..Cache::default()
        };
    }
    rows.retain(ThreadRow::is_current);
    // Spend lookups on the states people act on first; the sort is stable, so
    // T3's newest-first order survives within each state.
    rows.sort_by_key(|row| std::cmp::Reverse(row.status().state.map_or(0, AgentState::priority)));

    let mut folders = HashMap::new();
    let mut pending = Vec::new();
    for row in &rows {
        match cache.folders.get(&row.thread_id) {
            Some(known) if known.0 == row.updated_at => {
                folders.insert(row.thread_id.clone(), known.clone());
            }
            _ => pending.push(row),
        }
    }
    let in_project_folder = |folders: &Folders| folders.values().any(|(_, at)| at.is_none());
    if !pending.is_empty() || in_project_folder(&folders) {
        on_listed(threads(
            &rows,
            &folders,
            &Placement::Pending,
            &Placement::Pending,
        ));
    }
    // Longest untried first. Otherwise busy threads, which change every time,
    // or lookups that keep failing could use up the budget forever.
    let attempts = &mut cache.attempts;
    let active: HashSet<_> = rows.iter().map(|row| row.thread_id.as_str()).collect();
    attempts.retain(|id, _| active.contains(id.as_str()));
    pending.sort_by_key(|row| attempts.get(&row.thread_id).copied().unwrap_or(0));
    cache.refreshes += 1;
    for row in pending.into_iter().take(request.max_lookups) {
        if request.cancelled.load(Ordering::Relaxed) {
            break;
        }
        let result = reported_folder(&run, row);
        if request.cancelled.load(Ordering::Relaxed) {
            break;
        }
        attempts.insert(row.thread_id.clone(), cache.refreshes);
        match result {
            Ok(folder) => {
                folders.insert(row.thread_id.clone(), (row.updated_at.clone(), folder));
            }
            // The server is unlikely to answer the remaining lookups.
            Err(T3Error::TimedOut | T3Error::NotRunning | T3Error::NotInstalled) => break,
            Err(_) => {}
        }
    }

    // Keep completed lookups when selection changes. The interrupted one
    // keeps its place in the queue for the next visit.
    cache.folders = folders;
    if request.cancelled.load(Ordering::Relaxed) {
        return Err(T3Error::CommandFailed);
    }
    let project_folder = if in_project_folder(&cache.folders) {
        confirmed_project_folder(&run, request, &project, cache)
            .map_or(Placement::ProjectFolder, |folder| place(&folder))
    } else {
        Placement::ProjectFolder
    };
    if request.cancelled.load(Ordering::Relaxed) {
        return Err(T3Error::CommandFailed);
    }
    Ok(threads(
        &rows,
        &cache.folders,
        &project_folder,
        &Placement::Unresolved,
    ))
}

/// Combine listed rows with the folders known so far. `project_folder` places
/// threads that run in the project folder, `missing` those not looked up.
fn threads(
    rows: &[ThreadRow],
    folders: &Folders,
    project_folder: &Placement,
    missing: &Placement,
) -> Vec<T3Thread> {
    rows.iter()
        .map(|row| T3Thread {
            id: row.thread_id.clone(),
            title: clean_single_line(row.title.as_deref(), MAX_TITLE_CHARS),
            project_id: row.project_id.clone(),
            app: match clean_single_line(row.provider_instance_id.as_deref(), 48) {
                Some(provider) => format!("{APP_NAME} \u{00b7} {provider}"),
                None => APP_NAME.to_owned(),
            },
            status: row.status(),
            placement: match folders.get(&row.thread_id) {
                Some((_, Some(folder))) => place(folder),
                Some((_, None)) => project_folder.clone(),
                None => missing.clone(),
            },
        })
        .collect()
}

/// `[]` when no T3 project contains `folder`.
fn list(
    run: &impl Fn(&[&str]) -> std::io::Result<Output>,
    folder: &Path,
) -> Result<Vec<ThreadRow>, T3Error> {
    let folder = boundary_path(folder);
    let folder = folder.to_str().ok_or(T3Error::CommandFailed)?;
    match checked(run, &["thread", "list", "--project", folder, "--json"])? {
        Some(stdout) => {
            let rows = thread_rows(&stdout).ok_or(T3Error::UnexpectedOutput)?;
            let valid = |id: &str| !id.trim().is_empty() && !id.chars().any(char::is_control);
            let mut seen = HashSet::new();
            if let Some(first) = rows.first()
                && (!valid(&first.project_id)
                    || rows.iter().any(|row| {
                        row.project_id != first.project_id
                            || !valid(&row.thread_id)
                            || !seen.insert(&row.thread_id)
                    }))
            {
                return Err(T3Error::UnexpectedOutput);
            }
            Ok(rows)
        }
        None => Ok(Vec::new()),
    }
}

fn reported_folder(
    run: &impl Fn(&[&str]) -> std::io::Result<Output>,
    row: &ThreadRow,
) -> Result<Option<PathBuf>, T3Error> {
    // The id is passed as a positional argument, so it must not read as a flag.
    if row.thread_id.starts_with('-') {
        return Err(T3Error::UnexpectedOutput);
    }
    let args = [
        "thread",
        "show",
        &row.thread_id,
        "--messages",
        "0",
        "--json",
    ];
    let stdout = checked(run, &args)?.ok_or(T3Error::CommandFailed)?;
    let detail = thread_detail(&stdout).ok_or(T3Error::UnexpectedOutput)?;
    if detail.thread_id != row.thread_id || detail.project_id != row.project_id {
        return Err(T3Error::UnexpectedOutput);
    }
    Ok(detail.worktree_path)
}

/// Run one `t3` command. `None` means T3 has no project for the given folder.
fn checked(
    run: &impl Fn(&[&str]) -> std::io::Result<Output>,
    args: &[&str],
) -> Result<Option<Vec<u8>>, T3Error> {
    let output = run(args).map_err(|error| match error.kind() {
        ErrorKind::NotFound => T3Error::NotInstalled,
        ErrorKind::TimedOut => T3Error::TimedOut,
        ErrorKind::InvalidData => T3Error::TooMuchOutput,
        _ => T3Error::CommandFailed,
    })?;
    if output.status.success() {
        return Ok(Some(output.stdout));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains(NO_PROJECT) {
        Ok(None)
    } else if stderr.contains(NO_SERVER) {
        Err(T3Error::NotRunning)
    } else {
        Err(T3Error::CommandFailed)
    }
}

/// The declared folder that is this project's own root, if T3 does not
/// contradict it.
///
/// `--project <path>` resolves to the deepest project containing the path, so
/// a folder inside a larger project resolves to it too. The declared folder
/// can be the root only if it resolves to `project` while its parent does not.
///
/// T3 also resolves a linked worktree through the repository's other checkouts,
/// and its answer does not say so. Linked worktrees are therefore refused:
/// their match may only mean that the project owns the main checkout.
fn confirmed_project_folder(
    run: &impl Fn(&[&str]) -> std::io::Result<Output>,
    request: &Request,
    project: &str,
    cache: &mut Cache,
) -> Option<PathBuf> {
    let belongs = |folder: &Path| -> Result<bool, T3Error> {
        Ok(list(run, folder)?
            .first()
            .is_some_and(|row| row.project_id == project))
    };
    for root in &request.project_roots {
        if request.cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(root) = root.canonicalize() else {
            continue;
        };
        if !request.checkouts.contains(&root) || !is_main_checkout(&root) {
            continue;
        }
        if cache.confirmed_roots.get(&root).map(String::as_str) == Some(project) {
            return Some(root);
        }
        let resolves = root == request.repo || belongs(&root) == Ok(true);
        let parent_differs = match root.parent() {
            Some(parent) => belongs(parent) == Ok(false),
            None => true,
        };
        if resolves && parent_differs {
            cache
                .confirmed_roots
                .insert(root.clone(), project.to_owned());
            return Some(root);
        }
    }
    None
}

fn is_main_checkout(root: &Path) -> bool {
    crate::git::open_gix(root).is_ok_and(|repo| repo.git_dir() == repo.common_dir())
}

/// Resolve a folder to the Git checkout that owns it.
fn place(folder: &Path) -> Placement {
    let checkout = |path: &Path| {
        path.ancestors()
            .find(|dir| dir.join(".git").exists())
            .map(Path::to_path_buf)
    };
    if !folder.is_absolute() {
        return Placement::Unresolved;
    }
    let Some(root) = folder
        .canonicalize()
        .ok()
        .filter(|dir| dir.is_dir())
        .and_then(|dir| checkout(&dir))
    else {
        return Placement::Unresolved;
    };
    // The path as typed may pass through another checkout on its way to
    // a symlink. Only keep that spelling if it identifies the same root.
    let reported = checkout(folder)
        .filter(|dir| dir.canonicalize().is_ok_and(|real| real == root))
        .unwrap_or_else(|| root.clone());
    Placement::Checkout { root, reported }
}

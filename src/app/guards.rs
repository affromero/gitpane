use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::UnboundedSender;

use crate::action::Action;
use crate::repo_id::RepoId;
use crate::watcher::RepoWatcher;

#[derive(Default)]
pub(super) struct WatcherSlot {
    pub(super) requested: u64,
    pub(super) current: Option<(u64, RepoWatcher)>,
    pub(super) build: Arc<Mutex<()>>,
}

impl WatcherSlot {
    pub(super) fn request(&mut self) -> u64 {
        self.requested = self
            .requested
            .checked_add(1)
            .expect("watcher generation exhausted");
        self.requested
    }

    pub(super) fn install(&mut self, generation: u64, watcher: RepoWatcher) -> bool {
        if generation != self.requested {
            return false;
        }
        self.current = Some((generation, watcher));
        true
    }
}

/// RAII guard that sends `StatusQueryDone` if the spawned task exits
/// without sending a completion message (e.g., on panic). The guard's
/// `Drop` uses `UnboundedSender::send` which is non-blocking, so it
/// is safe to call from a synchronous `Drop`.
pub(super) struct StatusGuard {
    id: RepoId,
    tx: UnboundedSender<Action>,
    completed: bool,
}

impl StatusGuard {
    pub(super) fn new(id: RepoId, tx: UnboundedSender<Action>) -> Self {
        Self {
            id,
            tx,
            completed: false,
        }
    }

    /// Mark the guard as completed so `Drop` won't send cleanup.
    /// Consumes self to prevent accidental reuse.
    pub(super) fn complete(mut self) {
        self.completed = true;
    }
}

impl Drop for StatusGuard {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.tx.send(Action::StatusQueryDone(self.id.clone()));
        }
    }
}

/// RAII guard for git operations (push/pull/submodule) that set `git_op = true`.
/// Always emits `GitOpFinished` on drop so `active_git_ops` stays balanced, and
/// sends `RefreshRepo` if the task exited without completing (e.g. on panic).
pub(super) struct GitOpGuard {
    id: RepoId,
    tx: UnboundedSender<Action>,
    completed: bool,
}

/// In-flight mutating git operations (pull/push/submodule/custom ops)
/// across the whole process, one count per live [`GitOpGuard`]. Quit waits
/// for this to reach zero so exiting does not SIGPIPE a child mid-write.
pub(super) static MUTATING_GIT_OPS: AtomicUsize = AtomicUsize::new(0);

/// Number of in-flight mutating git operations. `main` consults this on the
/// panic path to give running git children a bounded window before shutdown
/// closes their pipes.
pub(crate) fn mutating_git_ops() -> usize {
    MUTATING_GIT_OPS.load(Ordering::SeqCst)
}

impl GitOpGuard {
    pub(super) fn new(id: RepoId, tx: UnboundedSender<Action>) -> Self {
        MUTATING_GIT_OPS.fetch_add(1, Ordering::SeqCst);
        Self {
            id,
            tx,
            completed: false,
        }
    }

    pub(super) fn complete(mut self) {
        self.completed = true;
    }
}

impl Drop for GitOpGuard {
    fn drop(&mut self) {
        MUTATING_GIT_OPS.fetch_sub(1, Ordering::SeqCst);
        let _ = self.tx.send(Action::GitOpFinished(self.id.clone()));
        if !self.completed {
            let _ = self.tx.send(Action::RefreshRepo(self.id.clone()));
        }
    }
}

/// RAII guard for active-worktree status polls so errors or panics clear `refresh_in_flight`.
pub(super) struct WorktreeRefreshGuard {
    path: std::path::PathBuf,
    tx: UnboundedSender<Action>,
    completed: bool,
}

impl WorktreeRefreshGuard {
    pub(super) fn new(path: std::path::PathBuf, tx: UnboundedSender<Action>) -> Self {
        Self {
            path,
            tx,
            completed: false,
        }
    }

    pub(super) fn complete(mut self) {
        self.completed = true;
    }
}

impl Drop for WorktreeRefreshGuard {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.tx.send(Action::WorktreeRefreshDone(self.path.clone()));
        }
    }
}

/// First non-empty line of stderr, falling back to `default`.
pub(super) fn first_stderr_line<'a>(stderr: &'a [u8], default: &'a str) -> String {
    let text = String::from_utf8_lossy(stderr);
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(default)
        .trim()
        .to_string()
}

/// Simple base64 encoder for OSC 52 clipboard and OSC 7501 status messages.
pub(crate) fn base64_encode(data: &[u8]) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        result.push(CHARS[(n >> 18 & 0x3f) as usize] as char);
        result.push(CHARS[(n >> 12 & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            result.push(CHARS[(n >> 6 & 0x3f) as usize] as char);
        } else {
            result.push('=');
        }
        if chunk.len() > 2 {
            result.push(CHARS[(n & 0x3f) as usize] as char);
        } else {
            result.push('=');
        }
    }
    result
}

/// Emit an OSC 52 terminal clipboard escape sequence for `text`.
pub(super) fn emit_osc52_copy(text: &str) {
    use std::io::Write;
    let encoded = base64_encode(text.as_bytes());
    let mut stdout = std::io::stdout();
    let _ = write!(stdout, "\x1b]52;c;{encoded}\x1b\\");
    let _ = stdout.flush();
}

//! Process-group kill and timed command capture for git operations.
//!
//! A git operation that can touch an SSH remote spawns an `ssh` child. When the
//! app exits (or is force-quit with a second `q`) with such an operation in
//! flight, or when it exceeds a timeout, we take the whole process group down
//! (git + its `ssh` child) rather than leaving the remote connection open. This
//! module owns that logic: a process-global killable registry, a deadline-
//! bounded capture, and the group-kill primitives.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// Keep explicit repository selection independent of the Git hook that may
/// have launched gitpane or its tests. Preserve authentication and user config.
pub(crate) fn clear_inherited_git_env(cmd: &mut std::process::Command) {
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
    ] {
        cmd.env_remove(var);
    }
}

/// Construct a Git command scoped to `path`, even when called from a hook.
pub(crate) fn git_command(path: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    clear_inherited_git_env(&mut cmd);
    cmd.arg("-C")
        .arg(crate::repo_id::boundary_path(path).as_ref());
    cmd
}

/// Decode Git output only after checking both spawn and command failures.
pub(crate) fn output_text(
    output: std::io::Result<std::process::Output>,
) -> color_eyre::Result<String> {
    let output = output
        .map_err(|error| color_eyre::eyre::eyre!("{}", super::describe_spawn_error(&error)))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(color_eyre::eyre::eyre!(
            "Git command failed ({}): {}",
            output.status,
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Seconds a user-initiated mutating git op (pull/push/submodule, and the file
/// and worktree ops) may run before it is killed as a process group. Long
/// enough to let a large transfer finish, but bounded so a stalled connection
/// cannot hang the app forever (a normal quit waits for mutating ops to
/// complete).
#[cfg(unix)]
const MUTATING_OP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// How long a success-path [`capture_with_timeout`] may keep draining a child's
/// pipes after that child already exited, before giving up. A `git` command
/// that exits cleanly can leave a descendant (e.g. a backgrounded hook) holding
/// a pipe write-end open; we poll with this short grace rather than killing that
/// descendant, and rather than blocking for minutes.
#[cfg(unix)]
const DRAIN_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Pids of in-flight git processes that should be taken down as a group when the
/// app exits. This covers the status poll's `git fetch` and the mutating
/// operations (push/pull/submodule) that can spawn an `ssh` child over a network
/// fetch; killing only the git process would orphan that ssh and keep the
/// server-side connection alive until the remote gives up.
///
/// Each process is spawned in its own process group (pgid == pid on unix), so an
/// exit-time kill of these pids takes the whole tree down. The lock is held
/// across `spawn`+registration. fork+exec of git is a few milliseconds, so
/// concurrent repo polls serialize their spawns for that window — harmless at
/// this scale — and it is what closes the spawn/kill race below. The lock is
/// never held while a process waits.
static KILLABLE_GIT_PIDS: OnceLock<Mutex<HashSet<i32>>> = OnceLock::new();

/// Set once the process is exiting, so a not-yet-started git process bails out
/// instead of registering after [`kill_in_flight_git_ops`] has snapshotted.
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

fn killable_pids() -> &'static Mutex<HashSet<i32>> {
    KILLABLE_GIT_PIDS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Spawn `cmd` in its own process group (unix) and register its pid for the
/// shutdown kill. The lock is held across spawn+register so a
/// [`kill_in_flight_git_ops`] racing us either sees this pid or makes us bail.
/// Returns an `Interrupted` error once the process is shutting down.
pub(crate) fn spawn_killable(
    cmd: &mut std::process::Command,
) -> std::io::Result<std::process::Child> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let child = {
        let mut pids = killable_pids().lock().unwrap_or_else(|e| e.into_inner());
        if SHUTTING_DOWN.load(Ordering::SeqCst) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "gitpane is shutting down",
            ));
        }
        let child = cmd.spawn()?;
        pids.insert(child.id() as i32);
        child
    };
    Ok(child)
}

pub(crate) fn unregister_killable_pid(pid: i32) {
    killable_pids()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&pid);
}

/// Kill every in-flight killable git process group, so quitting does not leave an
/// orphaned `ssh` (git-upload-pack / git-receive-pack) holding the remote
/// connection open. Sets `SHUTTING_DOWN` first so a process that has not spawned
/// yet bails out (see [`spawn_killable`]).
///
/// A process group that exits between the snapshot and the `killpg` and has its
/// pgid recycled could signal an unrelated group; the window is a few
/// microseconds and the pre-existing single-child kill has the same race, so it
/// is accepted.
///
/// Non-unix: the processes are not in their own process group (there is no pid
/// invariant to `killpg`), and killing by pid alone would miss ssh anyway, so
/// this is a no-op and the processes are left to finish on their own.
pub(crate) fn kill_in_flight_git_ops() {
    SHUTTING_DOWN.store(true, Ordering::SeqCst);
    let pids: Vec<i32> = {
        let mut pids = killable_pids().lock().unwrap_or_else(|e| e.into_inner());
        let snapshot: Vec<i32> = pids.iter().copied().collect();
        pids.clear();
        snapshot
    };
    #[cfg(unix)]
    for pid in pids {
        // SAFETY: processes are spawned with process_group(0), so the pgid
        // equals the child pid. ESRCH (group already gone) is harmless.
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
    #[cfg(not(unix))]
    let _ = pids;
}

/// Run `git -C <path> <args>` capturing stdout/stderr, in a killable process
/// group so a force-quit can take it (and its `ssh` child) down, and a stalled
/// connection is bounded by [`MUTATING_OP_TIMEOUT`] rather than hanging the app.
/// Used by the mutating operations (push/pull/submodule/worktree/file).
#[cfg(unix)]
pub(crate) fn run_git_op_capturing(
    path: &Path,
    args: &[String],
) -> std::io::Result<std::process::Output> {
    capture_git_op(path, args, MUTATING_OP_TIMEOUT, usize::MAX)
}

/// Run a bounded Git operation without prompting on service stdin, capturing up
/// to 64 KiB per stream.
#[cfg(unix)]
pub(crate) fn run_git_op_noninteractive(
    path: &Path,
    args: &[String],
    timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    capture_git_op(path, args, timeout, 64 * 1024)
}

/// Run a bounded Git operation without prompting on stdin and without truncating
/// stdout/stderr (for commands such as `git diff` whose full output is needed).
#[cfg(unix)]
pub(crate) fn run_git_op_bounded(
    path: &Path,
    args: &[String],
    timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    capture_git_op(path, args, timeout, usize::MAX)
}

/// Run a bounded Git operation feeding `input` to stdin (e.g. `git commit -F -`),
/// capturing up to 64 KiB per stream.
#[cfg(unix)]
pub(crate) fn run_git_op_with_stdin(
    path: &Path,
    args: &[String],
    input: &[u8],
    timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    use std::io::Write;
    use std::process::Stdio;
    let mut cmd = git_command(path);
    cmd.args(args)
        .stdin(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_killable(&mut cmd)?;
    let pid = child.id() as i32;
    if let Some(mut stdin) = child.stdin.take() {
        let bytes = input.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    let result = capture_with_limit(&mut child, timeout, 64 * 1024);
    unregister_killable_pid(pid);
    result
}

#[cfg(unix)]
fn capture_git_op(
    path: &Path,
    args: &[String],
    timeout: std::time::Duration,
    limit: usize,
) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    let mut cmd = git_command(path);
    cmd.args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_killable(&mut cmd)?;
    let pid = child.id() as i32;
    let result = capture_with_limit(&mut child, timeout, limit);
    unregister_killable_pid(pid);
    result
}

/// Non-unix has no process group to kill and no portable deadline-bounded pipe
/// drain, so fall back to the plain `Command::output()`, which drains both pipes
/// concurrently (the original behavior) and avoids a pipe-fill regression where
/// a large-output `git` op would block and be reported as a timeout.
#[cfg(not(unix))]
pub(crate) fn run_git_op_capturing(
    path: &Path,
    args: &[String],
) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    let mut cmd = git_command(path);
    cmd.args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.output()
}

/// Non-unix counterpart of the bounded run above. `timeout` is not enforced,
/// for the same reasons as [`run_git_op_capturing`].
#[cfg(not(unix))]
pub(crate) fn run_git_op_noninteractive(
    path: &Path,
    args: &[String],
    _timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    run_git_op_capturing(path, args)
}

#[cfg(not(unix))]
pub(crate) fn run_git_op_bounded(
    path: &Path,
    args: &[String],
    _timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    run_git_op_capturing(path, args)
}

#[cfg(not(unix))]
pub(crate) fn run_git_op_with_stdin(
    path: &Path,
    args: &[String],
    input: &[u8],
    _timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    use std::io::Write;
    use std::process::Stdio;
    let mut cmd = git_command(path);
    cmd.args(args)
        .stdin(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let bytes = input.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    child.wait_with_output()
}

/// Drain a spawned `child`'s stdout/stderr while waiting at most `timeout`,
/// killing the whole process group (git + its ssh child) if it does not exit in
/// time. Split out from [`run_git_op_capturing`] so tests can drive a short
/// timeout without going through the process-global killable registry.
///
/// `child` must be in its own process group (spawned by [`spawn_killable`] with
/// `process_group(0)`, or via `.process_group(0)` in tests) so a timeout kill
/// targets the git child and its descendants rather than the caller's group.
#[cfg(all(unix, test))]
pub(super) fn capture_with_timeout(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    capture_with_limit(child, timeout, usize::MAX)
}

#[cfg(unix)]
fn capture_with_limit(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
    limit: usize,
) -> std::io::Result<std::process::Output> {
    let deadline = std::time::Instant::now() + timeout;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut done = [stdout.is_none(), stderr.is_none()];

    // Poll both pipes while waiting for the child: pipe data and exit-induced
    // EOF wake poll(2) immediately instead of sleeping a fixed 20ms per op, and
    // alternating reads keeps a chatty stream from filling its pipe or starving
    // stderr/deadline checks.
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {}
            Err(e) => {
                // Spawn/wait error — kill the whole group so a still-running
                // child is not left untracked, then reap.
                kill_process_group(child);
                let _ = child.wait();
                return Err(e);
            }
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break None;
        }
        if done[0] && done[1] {
            std::thread::sleep(remaining.min(std::time::Duration::from_millis(5)));
            continue;
        }
        let wait = remaining.min(std::time::Duration::from_millis(20));
        let timeout_ms = wait.as_millis().clamp(1, i32::MAX as u128) as i32;
        poll_and_read_once(
            stdout.as_mut(),
            stderr.as_mut(),
            &mut done,
            &mut out,
            &mut err,
            &mut chunk,
            limit,
            timeout_ms,
        );
    };

    match status {
        Some(st) => {
            // The child exited. Drain the tail with a short grace so a descendant
            // still holding a pipe (e.g. a backgrounded hook) can't block us,
            // without killing that (possibly legitimate) descendant — a
            // success-path group kill would. Both pipes are polled together so
            // stderr (which carries error messages) can't be starved.
            drain_pipes(
                stdout.as_mut(),
                stderr.as_mut(),
                done,
                &mut out,
                &mut err,
                DRAIN_GRACE,
                limit,
            );
            Ok(std::process::Output {
                status: st,
                stdout: out,
                stderr: err,
            })
        }
        None => {
            // Timed out — kill the whole process group (git + its ssh child) and
            // reap it; the group kill closes the pipe write-ends.
            kill_process_group(child);
            let _ = child.wait();
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("timed out after {}s", timeout.as_secs()),
            ))
        }
    }
}

/// Poll whichever of stdout/stderr is still open for up to `timeout_ms` and
/// read one chunk from each ready descriptor. Returns `true` if `poll` returned
/// an event (or `EINTR`), `false` on timeout or unrecoverable poll error.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn poll_and_read_once(
    stdout: Option<&mut std::process::ChildStdout>,
    stderr: Option<&mut std::process::ChildStderr>,
    done: &mut [bool; 2],
    out: &mut Vec<u8>,
    err: &mut Vec<u8>,
    chunk: &mut [u8],
    limit: usize,
    timeout_ms: i32,
) -> bool {
    use std::io::Read;
    use std::os::fd::AsRawFd;

    let mut fds = [
        libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        },
        libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        },
    ];
    if !done[0]
        && let Some(o) = stdout.as_deref()
    {
        fds[0].fd = o.as_raw_fd();
        fds[0].events = libc::POLLIN;
    }
    if !done[1]
        && let Some(e) = stderr.as_deref()
    {
        fds[1].fd = e.as_raw_fd();
        fds[1].events = libc::POLLIN;
    }
    let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout_ms) };
    if rc < 0 {
        return std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR);
    }
    if rc == 0 {
        return false;
    }
    if fds[0].revents != 0 && !done[0] {
        if fds[0].revents & libc::POLLNVAL != 0 {
            done[0] = true;
        } else {
            match stdout.map(|o| o.read(chunk)) {
                Some(Ok(0)) | None => done[0] = true,
                Some(Ok(n)) => {
                    out.extend_from_slice(&chunk[..n.min(limit.saturating_sub(out.len()))])
                }
                Some(Err(e)) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Some(Err(_)) => done[0] = true,
            }
        }
    }
    if fds[1].revents != 0 && !done[1] {
        if fds[1].revents & libc::POLLNVAL != 0 {
            done[1] = true;
        } else {
            match stderr.map(|e| e.read(chunk)) {
                Some(Ok(0)) | None => done[1] = true,
                Some(Ok(n)) => {
                    err.extend_from_slice(&chunk[..n.min(limit.saturating_sub(err.len()))])
                }
                Some(Err(e)) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Some(Err(_)) => done[1] = true,
            }
        }
    }
    true
}

/// Drain a child's stdout and stderr pipes (polling both together) until `grace`
/// elapses or both hit EOF, appending directly into `out` and `err`. A git child
/// that exits cleanly can leave a descendant holding a pipe write-end; a plain
/// `read_to_end` would block forever, and draining one then the other can starve
/// the second (losing stderr's error message). Polling both in one loop bounds
/// the wait and avoids starving either; the pipes are not killed.
#[cfg(unix)]
fn drain_pipes(
    mut stdout: Option<&mut std::process::ChildStdout>,
    mut stderr: Option<&mut std::process::ChildStderr>,
    mut done: [bool; 2],
    out: &mut Vec<u8>,
    err: &mut Vec<u8>,
    grace: std::time::Duration,
    limit: usize,
) {
    done[0] |= stdout.is_none();
    done[1] |= stderr.is_none();
    if done[0] && done[1] {
        return;
    }
    let deadline = std::time::Instant::now() + grace;
    let mut chunk = [0u8; 8192];
    loop {
        if done[0] && done[1] {
            break;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        if !poll_and_read_once(
            stdout.as_deref_mut(),
            stderr.as_deref_mut(),
            &mut done,
            out,
            err,
            &mut chunk,
            limit,
            timeout_ms,
        ) {
            break;
        }
    }
}

/// Kill the child and everything in its process group.
///
/// On unix the child was spawned by [`spawn_killable`] with `process_group(0)`,
/// so its pgid equals its pid and this takes `git fetch` and its `ssh` child down
/// together. Non-unix has no reliable process-group kill for the ssh grandchild,
/// so it falls back to killing only the direct child (previous behavior); the
/// orphan-ssh fix is therefore unix-scoped.
#[cfg(unix)]
pub(crate) fn kill_process_group(child: &mut std::process::Child) {
    // SAFETY: child.id() is the pgid because spawn_killable spawned it with
    // process_group(0). A race where the group already exited is harmless
    // (ESRCH). Any other failure (rare, e.g. EPERM) falls back to killing the
    // direct child so a still-running git is not left unkilled; a surviving ssh
    // grandchild in that exceptional case is accepted.
    let pgid = child.id() as i32;
    if unsafe { libc::killpg(pgid, libc::SIGKILL) } != 0
        && std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    {
        let _ = child.kill();
    }
}

#[cfg(not(unix))]
pub(crate) fn kill_process_group(child: &mut std::process::Child) {
    let _ = child.kill();
}

#[cfg(test)]
mod tests;

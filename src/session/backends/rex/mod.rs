//! Rex session backend (`rex 1.0+`, API rev 31).
//!
//! All CLI invocations pass `--autostart=false` so probing never launches a
//! stopped local server, and every liveness and detection check verifies
//! `block.host_id == server.host_id` so remote/paired blocks never leak into
//! local workspace indicators.

pub(crate) mod events;
pub(crate) mod parse;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::session::backends::{FocusError, LivePane, canonicalize_panes_best_effort};
use crate::session::liveness;

use parse::{
    BlockInfo, MAX_BLOCKS, RexContext, ServerStatus, SessionInspect, build_focus_argv,
    build_launch_argv, build_placement_choices, parse_blob_read_reply, parse_format_reply,
    parse_process, parse_program_status, parse_server_status, parse_session_inspect,
    parse_sessions, resolve_focused_block_id, valid_id,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENCY: usize = 8;

/// One Rex launcher choice with its pinned server/session/window/block identity.
#[derive(Clone, Debug)]
pub(crate) struct RexLauncherChoice {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) placement: String,
    pub(crate) identity: String,
}

fn rex_command(args: &[&str]) -> Command {
    let mut command = Command::new("rex");
    // Rex scopes `block call` and `block focus` to `$REX_BLOCK`'s session
    // unless `REX_BLOCK` is unset or `-s` is explicit. Internal probes always
    // pass explicit targets, so strip `REX_BLOCK` on child invocations.
    command.env_remove("REX_BLOCK");
    command.arg("--autostart=false");
    command.args(args);
    command
}

fn run_rex_checked(args: &[&str]) -> Result<std::process::Output, String> {
    run_rex(args).map_err(|detail| rex_failure(args, &detail))
}

fn rex_failure(args: &[&str], detail: &str) -> String {
    format!("rex {} failed: {detail}", args.join(" "))
}

fn run_rex(args: &[&str]) -> Result<std::process::Output, String> {
    let mut command = rex_command(args);
    let output = liveness::probe_output(&mut command, PROBE_TIMEOUT)
        .map_err(|error| format!("rex unavailable: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("command failed");
        return Err(detail.to_owned());
    }
    Ok(output)
}

pub(super) fn server_status() -> Result<ServerStatus, String> {
    let output = run_rex_checked(&["api", "call", "server.status"])?;
    parse_server_status(&output.stdout)
}

/// Fast single-session focus query used by the real-time `rex events` watcher.
/// Runs only one `rex session inspect` (~50ms) instead of probing every block.
pub(super) fn probe_focused_block_for_session_with_host(
    session_id: &str,
    local_host_id: &str,
    own_block_id: Option<&str>,
) -> Option<Option<String>> {
    if !valid_id(session_id) {
        return None;
    }
    let out = run_rex_checked(&["session", "inspect", session_id, "--json"]).ok()?;
    let inspected = parse_session_inspect(&out.stdout).ok()?;
    Some(resolve_focused_block_id(
        std::slice::from_ref(&inspected),
        local_host_id,
        own_block_id,
    ))
}

fn inspect_all_sessions() -> Result<(ServerStatus, Vec<SessionInspect>), String> {
    let status = server_status()?;
    let ls = run_rex_checked(&["ls", "--json"])?;
    let sessions = parse_sessions(&ls.stdout)?;
    let inspected = inspect_listed_sessions(&sessions, |args| run_rex(args).map(|out| out.stdout))?;
    Ok((status, inspected))
}

fn inspect_listed_sessions(
    sessions: &[parse::SessionSummary],
    run: impl Fn(&[&str]) -> Result<Vec<u8>, String> + Sync,
) -> Result<Vec<SessionInspect>, String> {
    let inspected = run_bounded_parallel(sessions, |summary| {
        let id = &summary.session_id;
        let args = ["session", "inspect", id, "--json"];
        match run(&args) {
            Ok(bytes) => Some(parse_session_inspect(&bytes)),
            // A session can close between `rex ls` and its inspection.
            Err(detail) if detail == format!(r#"Error: session target "{id}" not found"#) => None,
            Err(detail) => Some(Err(rex_failure(&args, &detail))),
        }
    });
    inspected.into_iter().flatten().collect()
}

fn run_bounded_parallel<T, R, F>(items: &[T], f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if items.len() <= 1 {
        return items.iter().map(f).collect();
    }
    let workers = items.len().min(MAX_CONCURRENCY);
    let next = AtomicUsize::new(0);
    let slots: Vec<std::sync::Mutex<Option<R>>> = (0..items.len())
        .map(|_| std::sync::Mutex::new(None))
        .collect();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    let value = f(item);
                    *slots[index].lock().expect("worker slot lock") = Some(value);
                }
            });
        }
    });
    slots
        .into_iter()
        .map(|slot| {
            slot.into_inner()
                .expect("slot unwrap")
                .expect("slot filled")
        })
        .collect()
}

fn find_block_context(
    status: &ServerStatus,
    sessions: &[SessionInspect],
    block_id: &str,
) -> Option<RexContext> {
    for session in sessions {
        for window in &session.windows {
            for block in &window.blocks {
                if block.block_id == block_id && block.is_local_terminal(&status.host_id) {
                    return Some(RexContext {
                        instance_id: status.instance_id.clone(),
                        host_id: status.host_id.clone(),
                        session_id: session.session_id.clone(),
                        window_id: window.window_id.clone(),
                        block_id: block.block_id.clone(),
                    });
                }
            }
        }
    }
    None
}

/// Reachability-gated detection for `auto` mode. Treats missing `rex`,
/// unsupported platforms, stopped local server, or a stale `$REX_BLOCK` as
/// unavailable (`Ok(None)`) rather than aborting startup.
pub(crate) fn probe_detect_context() -> Result<Option<RexContext>, String> {
    let Some(block_id) = std::env::var("REX_BLOCK").ok().filter(|id| valid_id(id)) else {
        return Ok(None);
    };
    let mut cmd = rex_command(&["api", "call", "server.status"]);
    let output = match liveness::probe_output(&mut cmd, PROBE_TIMEOUT) {
        Ok(out) if out.status.success() => out,
        Ok(_) => return Ok(None),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::Unsupported
            ) =>
        {
            return Ok(None);
        }
        Err(_) => return Ok(None),
    };
    let status = parse_server_status(&output.stdout)?;
    let Ok(ls) = run_rex_checked(&["ls", "--json"]) else {
        return Ok(None);
    };
    let sessions = parse_sessions(&ls.stdout)?;
    for summary in &sessions {
        let Ok(out) = run_rex_checked(&["session", "inspect", &summary.session_id, "--json"])
        else {
            continue;
        };
        let inspected = parse_session_inspect(&out.stdout)?;
        if let Some(ctx) = find_block_context(&status, &[inspected], &block_id) {
            return Ok(Some(ctx));
        }
    }
    Ok(None)
}

/// Strict context lookup for launches and bridge choices when Rex is active.
pub(crate) fn current_context() -> Result<RexContext, String> {
    let block_id = std::env::var("REX_BLOCK")
        .ok()
        .filter(|id| valid_id(id))
        .ok_or_else(|| {
            "REX_BLOCK is not set; run gitpane inside a local Rex terminal".to_string()
        })?;
    let (status, sessions) = inspect_all_sessions()?;
    find_block_context(&status, &sessions, &block_id)
        .ok_or_else(|| format!("Rex block '{block_id}' was not found on the local Rex server"))
}

/// Root PTY child PID for nested-tmux ancestry disambiguation.
pub(crate) fn current_block_child_pid(block_id: &str) -> Option<u32> {
    if !valid_id(block_id) {
        return None;
    }
    let out = run_rex_checked(&["block", "call", "-b", block_id, "process"]).ok()?;
    parse_process(&out.stdout).ok()?.child_pid
}

/// Strict liveness probe for Rex (used by the VS Code bridge and TUI).
pub(crate) fn pane_sessions() -> Result<Vec<LivePane>, String> {
    let own_block_id = std::env::var("REX_BLOCK").ok().filter(|id| valid_id(id));
    pane_sessions_for(own_block_id.as_deref())
}

pub(crate) fn pane_sessions_for(target: Option<&str>) -> Result<Vec<LivePane>, String> {
    let (status, sessions) = inspect_all_sessions()?;
    let focused_block_id = resolve_focused_block_id(&sessions, &status.host_id, target);
    let mut local_blocks: Vec<BlockInfo> = Vec::new();
    for session in sessions {
        for window in session.windows {
            for block in window.blocks {
                if block.is_local_terminal(&status.host_id) {
                    local_blocks.push(block);
                    if local_blocks.len() >= MAX_BLOCKS {
                        break;
                    }
                }
            }
            if local_blocks.len() >= MAX_BLOCKS {
                break;
            }
        }
        if local_blocks.len() >= MAX_BLOCKS {
            break;
        }
    }
    if local_blocks.is_empty() {
        return Ok(Vec::new());
    }
    let probed = run_bounded_parallel(&local_blocks, |block| {
        let proc_out = run_rex_checked(&[
            "block",
            "call",
            "-s",
            &block.session_id,
            "-w",
            &block.window_id,
            "-b",
            &block.block_id,
            "process",
        ])
        .ok()?;
        let proc_info = parse_process(&proc_out.stdout).ok()?;
        let cwd = proc_info.cwd?;
        let status = run_rex_checked(&[
            "block",
            "call",
            "-s",
            &block.session_id,
            "-w",
            &block.window_id,
            "-b",
            &block.block_id,
            "program_status",
        ])
        .ok()
        .and_then(|out| parse_program_status(&out.stdout).ok())
        .flatten();
        Some(LivePane {
            focused: focused_block_id.as_deref() == Some(block.block_id.as_str()),
            handle: block.block_id.clone(),
            cwd,
            label: block.display_label(),
            status,
        })
    });
    Ok(probed.into_iter().flatten().collect())
}

/// Best-effort canonicalized live panes for TUI polling.
pub(crate) fn probe_live_panes() -> Result<Vec<LivePane>, String> {
    Ok(canonicalize_panes_best_effort(pane_sessions()?))
}

/// Capture the foreground command name and last ~4 KiB of visible plain text
/// from a single Rex terminal block. Bounded by `PROBE_TIMEOUT` and capped at
/// 4096 bytes so large scrollback buffers stay instant.
pub(crate) fn capture_pane_activity(
    block_id: &str,
) -> Option<crate::session::activity::PaneActivityProbe> {
    if !valid_id(block_id) {
        return None;
    }
    let foreground_command = run_rex_checked(&["block", "call", "-b", block_id, "process"])
        .ok()
        .and_then(|out| parse_process(&out.stdout).ok())
        .and_then(|info| info.foreground_name);

    const TAIL_BYTES: u64 = 4096;
    let format_args =
        format!(r#"{{"format":"text","trim":true,"unwrap":true,"max_bytes":{TAIL_BYTES}}}"#);
    let screen_tail = run_rex_checked(&["block", "call", "-b", block_id, "format", &format_args])
        .ok()
        .and_then(|out| parse_format_reply(&out.stdout).ok())
        .map(|reply| {
            if let (Some(id), Some(total)) = (reply.id, reply.total)
                && total > TAIL_BYTES
            {
                let offset = total.saturating_sub(TAIL_BYTES);
                let read_args =
                    format!(r#"{{"id":{id},"offset":{offset},"max_bytes":{TAIL_BYTES}}}"#);
                if let Ok(blob) =
                    run_rex_checked(&["block", "call", "-b", block_id, "blob_read", &read_args])
                    && let Ok(tail) = parse_blob_read_reply(&blob.stdout)
                {
                    return tail;
                }
            }
            reply.content
        });

    if foreground_command.is_none() && screen_tail.is_none() {
        return None;
    }
    Some(crate::session::activity::PaneActivityProbe {
        foreground_command,
        screen_tail,
    })
}

/// Placement picker choices for TUI `placement = "ask"`.
pub(crate) fn placement_choices() -> Result<Vec<(String, String)>, String> {
    let (status, sessions) = inspect_all_sessions()?;
    let env_block = std::env::var("REX_BLOCK").ok().filter(|id| valid_id(id));
    let current_session = env_block
        .as_deref()
        .and_then(|id| find_block_context(&status, &sessions, id))
        .map(|ctx| ctx.session_id);
    let mut blocks = Vec::new();
    for session in &sessions {
        for window in &session.windows {
            for block in &window.blocks {
                if block.is_local_terminal(&status.host_id) {
                    blocks.push(block.clone());
                    if blocks.len() >= MAX_BLOCKS {
                        break;
                    }
                }
            }
            if blocks.len() >= MAX_BLOCKS {
                break;
            }
        }
        if blocks.len() >= MAX_BLOCKS {
            break;
        }
    }
    Ok(build_placement_choices(&blocks, current_session.as_deref()))
}

/// Bridge launcher choices with pinned server/session/window/block identities.
pub(crate) fn launcher_choices(placement: &str) -> Result<Vec<RexLauncherChoice>, String> {
    let trimmed = placement.trim();
    let (status, sessions) = inspect_all_sessions()?;
    let env_block = std::env::var("REX_BLOCK").ok().filter(|id| valid_id(id));
    let current_ctx = env_block
        .as_deref()
        .and_then(|id| find_block_context(&status, &sessions, id));
    let mut blocks = Vec::new();
    for session in &sessions {
        for window in &session.windows {
            for block in &window.blocks {
                if block.is_local_terminal(&status.host_id) {
                    blocks.push(block.clone());
                    if blocks.len() >= MAX_BLOCKS {
                        break;
                    }
                }
            }
            if blocks.len() >= MAX_BLOCKS {
                break;
            }
        }
        if blocks.len() >= MAX_BLOCKS {
            break;
        }
    }
    let session_identity =
        |session_id: &str| format!("{}\0{}\0{session_id}", status.instance_id, status.host_id);
    let block_identity = |block: &BlockInfo| {
        RexContext {
            instance_id: status.instance_id.clone(),
            host_id: status.host_id.clone(),
            session_id: block.session_id.clone(),
            window_id: block.window_id.clone(),
            block_id: block.block_id.clone(),
        }
        .identity_string()
    };
    if trimmed == "ask" {
        let mut out = Vec::new();
        if let Some(ctx) = &current_ctx {
            out.push(RexLauncherChoice {
                id: format!("new-window:{}", ctx.session_id),
                label: "New window in current session".into(),
                placement: format!("new-window -t {}", ctx.session_id),
                identity: session_identity(&ctx.session_id),
            });
        } else if let Some(first) = sessions.first() {
            let label = first
                .label
                .as_deref()
                .map(|l| format!("New window in {l}"))
                .unwrap_or_else(|| "New window".into());
            out.push(RexLauncherChoice {
                id: format!("new-window:{}", first.session_id),
                label,
                placement: format!("new-window -t {}", first.session_id),
                identity: session_identity(&first.session_id),
            });
        }
        out.push(RexLauncherChoice {
            id: "new-session".into(),
            label: "New Rex session".into(),
            placement: "new-session".into(),
            identity: format!("{}\0{}", status.instance_id, status.host_id),
        });
        for block in &blocks {
            let label = block
                .display_label()
                .unwrap_or_else(|| block.block_id.clone());
            let identity = block_identity(block);
            out.push(RexLauncherChoice {
                id: format!("split-h:{}", block.block_id),
                label: format!("Right of {label}"),
                placement: format!("split-window -h -t {}", block.block_id),
                identity: identity.clone(),
            });
            out.push(RexLauncherChoice {
                id: format!("split-v:{}", block.block_id),
                label: format!("Below {label}"),
                placement: format!("split-window -v -t {}", block.block_id),
                identity,
            });
        }
        return Ok(out);
    }

    validate_placement(trimmed)?;
    let normalized = crate::session::launcher::normalize_placement_str(trimmed);
    if normalized == "new-session" {
        return Ok(vec![RexLauncherChoice {
            id: "configured".into(),
            label: "New Rex session".into(),
            placement: "new-session".into(),
            identity: format!("{}\0{}", status.instance_id, status.host_id),
        }]);
    }
    let target = extract_target(&normalized);
    if normalized.starts_with("new-window") {
        let sid = target
            .map(str::to_owned)
            .or_else(|| current_ctx.as_ref().map(|c| c.session_id.clone()))
            .or_else(|| sessions.first().map(|s| s.session_id.clone()))
            .ok_or_else(|| "no local Rex session found".to_string())?;
        if !sessions.iter().any(|s| s.session_id == sid) {
            return Err(format!("Rex session '{sid}' was not found"));
        }
        return Ok(vec![RexLauncherChoice {
            id: "configured".into(),
            label: format!("New window in {sid}"),
            placement: format!("new-window -t {sid}"),
            identity: session_identity(&sid),
        }]);
    }
    let block_id = target
        .map(str::to_owned)
        .or_else(|| current_ctx.as_ref().map(|c| c.block_id.clone()))
        .ok_or_else(|| {
            "Launch from a Rex terminal or specify -t <block-id> for Rex split placement"
                .to_string()
        })?;
    let block = blocks
        .iter()
        .find(|b| b.block_id == block_id)
        .ok_or_else(|| format!("Rex block '{block_id}' was not found on the local server"))?;
    let label = block
        .display_label()
        .unwrap_or_else(|| block.block_id.clone());
    let resolved_placement = if target.is_some() {
        normalized
    } else {
        format!("{normalized} -t {block_id}")
    };
    Ok(vec![RexLauncherChoice {
        id: "configured".into(),
        label: format!("Configured target: {label}"),
        placement: resolved_placement,
        identity: block_identity(block),
    }])
}

fn extract_target(normalized: &str) -> Option<&str> {
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    tokens
        .windows(2)
        .find_map(|pair| (pair[0] == "-t").then_some(pair[1]))
}

pub(crate) fn validate_placement(placement: &str) -> Result<(), String> {
    build_launch_argv(placement, "/tmp", None, None).map(|_| ())
}

pub(crate) fn prepare_launch(
    placement: &str,
    dir: &Path,
    command: Option<&str>,
    context: Option<&RexContext>,
) -> Result<Vec<String>, String> {
    let dir_str = dir
        .to_str()
        .ok_or_else(|| "target directory is not valid UTF-8".to_string())?;
    build_launch_argv(placement, dir_str, command, context)
}

pub(crate) fn launch(placement: &str, dir: &Path, command: Option<&str>) -> Result<(), String> {
    let context = current_context().ok();
    let argv = prepare_launch(placement, dir, command, context.as_ref())?;
    let mut cmd = Command::new(&argv[0]);
    if argv.iter().any(|arg| arg == "-b" || arg == "-s") {
        cmd.env_remove("REX_BLOCK");
    }
    cmd.args(&argv[1..]).current_dir(dir);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("failed to launch Rex: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("rex failed");
        return Err(detail.to_owned());
    }
    Ok(())
}

pub(crate) fn focus(block_id: &str, repo: Option<&Path>) -> Result<(), FocusError> {
    let argv = build_focus_argv(block_id).map_err(FocusError::Failed)?;
    let mut cmd = Command::new(&argv[0]);
    cmd.env_remove("REX_BLOCK");
    cmd.args(&argv[1..]);
    if let Some(dir) = repo {
        cmd.current_dir(dir);
    }
    let output = liveness::bounded_output(&mut cmd).map_err(|error| {
        if matches!(
            error.kind(),
            std::io::ErrorKind::NotFound
                | std::io::ErrorKind::PermissionDenied
                | std::io::ErrorKind::Unsupported
        ) {
            FocusError::Failed(format!("Could not focus Rex block: {error}"))
        } else {
            FocusError::Unknown(format!("Could not focus Rex block: {error}"))
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("rex block focus failed");
        return Err(FocusError::Failed(format!(
            "Could not focus Rex block: {detail}"
        )));
    }
    Ok(())
}

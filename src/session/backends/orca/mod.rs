//! Orca session backend (`orca 1.4+`).
//!
//! Security invariants:
//! - Uses fixed bare binary names (`orca` on macOS/Windows, `orca-ide` with
//!   `orca` fallback on Linux); never executes arbitrary paths from
//!   `$ORCA_CLI_COMMAND`.
//! - Always passes `--environment local` so paired remote environments
//!   (`ORCA_ENVIRONMENT` / `ORCA_PAIRING_CODE`) cannot hijack local probes.
//! - Filters terminals and worktree agents to the local execution host only.

pub(crate) mod parse;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use crate::session::backends::{FocusError, LivePane, canonicalize_panes_best_effort};
use crate::session::liveness;

use parse::{
    OrcaTerminal, build_focus_argv, build_launch_argv, build_placement_choices, cli_candidates,
    merge_live_panes, parse_status, parse_terminal_list, parse_worktree_ps, paths_match,
    valid_handle,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub(crate) struct OrcaLauncherChoice {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) placement: String,
    pub(crate) identity: String,
}

fn run_orca_raw(args: &[&str], timeout: Duration) -> std::io::Result<(&'static str, Output)> {
    let candidates = cli_candidates();
    let mut last_err: Option<std::io::Error> = None;
    for &bin in candidates {
        let mut command = Command::new(bin);
        command.args(["--environment", "local"]).args(args);
        match liveness::probe_output(&mut command, timeout) {
            Ok(output) => return Ok((bin, output)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                last_err = Some(error);
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_err
        .unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "orca CLI not found")))
}

fn run_orca_checked(args: &[&str]) -> Result<(&'static str, Output), String> {
    let (bin, output) =
        run_orca_raw(args, PROBE_TIMEOUT).map_err(|error| format!("orca unavailable: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("command failed");
        return Err(format!("{bin} {} failed: {detail}", args.join(" ")));
    }
    Ok((bin, output))
}

fn resolve_cli_binary() -> Result<&'static str, String> {
    let (bin, _) = run_orca_checked(&["status", "--json"])?;
    Ok(bin)
}

/// Reachability-gated detection for `auto` mode. Returns `Ok(false)` when
/// Orca is not installed, unsupported, or not running/reachable locally.
pub(crate) fn probe_detect_ready() -> Result<bool, String> {
    let output = match run_orca_raw(&["status", "--json"], PROBE_TIMEOUT) {
        Ok((_, output)) if output.status.success() => output,
        Ok(_) => return Ok(false),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::Unsupported
            ) =>
        {
            return Ok(false);
        }
        Err(_) => return Ok(false),
    };
    let status = parse_status(&output.stdout)?;
    Ok(status.runtime_reachable)
}

fn list_local_terminals() -> Result<(&'static str, Vec<OrcaTerminal>), String> {
    let (bin, out) = run_orca_checked(&["terminal", "list", "--json"])?;
    Ok((bin, parse_terminal_list(&out.stdout)?))
}

/// Strict liveness probe for Orca (used by the VS Code bridge and TUI).
pub(crate) fn pane_sessions() -> Result<Vec<LivePane>, String> {
    let (_, terminals) = list_local_terminals()?;
    if terminals.is_empty() {
        return Ok(Vec::new());
    }
    let agents = match run_orca_checked(&["worktree", "ps", "--json"]) {
        Ok((_, out)) => parse_worktree_ps(&out.stdout)?,
        Err(error) => {
            tracing::debug!("orca worktree ps unavailable during liveness: {error}");
            parse::OrcaAgentMap::default()
        }
    };
    Ok(merge_live_panes(terminals, &agents))
}

/// Best-effort canonicalized live panes for TUI polling.
pub(crate) fn probe_live_panes() -> Result<Vec<LivePane>, String> {
    Ok(canonicalize_panes_best_effort(pane_sessions()?))
}

/// Placement picker choices for TUI `placement = "ask"`.
pub(crate) fn placement_choices() -> Result<Vec<(String, String)>, String> {
    let (_, terminals) = list_local_terminals()?;
    Ok(build_placement_choices(&terminals))
}

fn extract_target(normalized: &str) -> Option<&str> {
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    tokens
        .windows(2)
        .find_map(|pair| (pair[0] == "-t").then_some(pair[1]))
}

/// Bridge launcher choices with pinned `{handle, worktreePath, executionHostId}`.
pub(crate) fn launcher_choices(
    placement: &str,
    repo: &Path,
) -> Result<Vec<OrcaLauncherChoice>, String> {
    let trimmed = placement.trim();
    let (_, terminals) = list_local_terminals()?;
    let env_handle = std::env::var("ORCA_TERMINAL_HANDLE")
        .ok()
        .filter(|h| valid_handle(h));
    let current_term = env_handle
        .as_deref()
        .and_then(|h| terminals.iter().find(|t| t.handle == h));

    if trimmed == "ask" {
        let mut out = vec![OrcaLauncherChoice {
            id: "new-tab".into(),
            label: "New Orca terminal tab in worktree".into(),
            placement: "new-window".into(),
            identity: format!("local\0{}", repo.display()),
        }];
        for term in terminals
            .iter()
            .filter(|t| paths_match(&t.worktree_path, repo))
        {
            let label = term.display_label().unwrap_or_else(|| term.handle.clone());
            let identity = term.identity_string();
            out.push(OrcaLauncherChoice {
                id: format!("split-h:{}", term.handle),
                label: format!("Right of {label}"),
                placement: format!("split-window -h -t {}", term.handle),
                identity: identity.clone(),
            });
            out.push(OrcaLauncherChoice {
                id: format!("split-v:{}", term.handle),
                label: format!("Below {label}"),
                placement: format!("split-window -v -t {}", term.handle),
                identity,
            });
        }
        return Ok(out);
    }

    let normalized = crate::session::launcher::normalize_placement_str(trimmed);
    if normalized == "new-session" {
        return Err(
            "Orca does not support new-workspace placement; use new-tab or split-right".into(),
        );
    }
    if normalized == "new-window" {
        return Ok(vec![OrcaLauncherChoice {
            id: "configured".into(),
            label: "New Orca terminal tab in worktree".into(),
            placement: "new-window".into(),
            identity: format!("local\0{}", repo.display()),
        }]);
    }
    let target = extract_target(&normalized);
    let term = match target {
        Some(handle) => terminals
            .iter()
            .find(|t| t.handle == handle)
            .ok_or_else(|| format!("Orca terminal '{handle}' was not found locally"))?,
        None => current_term.ok_or_else(|| {
            "Launch from an Orca terminal or use new-tab placement for Orca".to_string()
        })?,
    };
    // Validate directory match and flags eagerly before offering the choice.
    build_launch_argv("orca", trimmed, repo, None, Some(term))?;
    let label = term.display_label().unwrap_or_else(|| term.handle.clone());
    let resolved_placement = if target.is_some() {
        normalized
    } else {
        format!("{normalized} -t {}", term.handle)
    };
    Ok(vec![OrcaLauncherChoice {
        id: "configured".into(),
        label: format!("Configured target: {label}"),
        placement: resolved_placement,
        identity: term.identity_string(),
    }])
}

pub(crate) fn validate_placement(placement: &str) -> Result<(), String> {
    let normalized = crate::session::launcher::normalize_placement_str(placement);
    let dummy = OrcaTerminal {
        handle: "term_placeholder".into(),
        worktree_path: Path::new("/tmp").to_path_buf(),
        title: None,
        pane_title: None,
        execution_host_id: "local".into(),
    };
    build_launch_argv("orca", &normalized, Path::new("/tmp"), None, Some(&dummy)).map(|_| ())
}

pub(crate) fn prepare_launch(
    placement: &str,
    dir: &Path,
    command: Option<&str>,
) -> Result<Vec<String>, String> {
    let normalized = crate::session::launcher::normalize_placement_str(placement);
    if normalized == "new-window" {
        let bin = resolve_cli_binary()?;
        return build_launch_argv(bin, &normalized, dir, command, None);
    }
    let (bin, terminals) = list_local_terminals()?;
    let target = extract_target(&normalized);
    let env_handle = std::env::var("ORCA_TERMINAL_HANDLE")
        .ok()
        .filter(|h| valid_handle(h));
    let handle = target.map(str::to_owned).or(env_handle).ok_or_else(|| {
        "Orca split requires an active Orca terminal or -t <handle>; use new-tab placement"
            .to_string()
    })?;
    let term = terminals
        .iter()
        .find(|t| t.handle == handle)
        .ok_or_else(|| format!("Orca terminal '{handle}' was not found locally"))?;
    build_launch_argv(bin, &normalized, dir, command, Some(term))
}

pub(crate) fn launch(placement: &str, dir: &Path, command: Option<&str>) -> Result<(), String> {
    let argv = prepare_launch(placement, dir, command)?;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(dir);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("failed to launch Orca terminal: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("orca failed");
        return Err(detail.to_owned());
    }
    Ok(())
}

pub(crate) fn focus(handle: &str, repo: Option<&Path>) -> Result<(), FocusError> {
    let bin = resolve_cli_binary().map_err(FocusError::Failed)?;
    let argv = build_focus_argv(bin, handle).map_err(FocusError::Failed)?;
    let mut cmd = Command::new(&argv[0]);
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
            FocusError::Failed(format!("Could not focus Orca terminal: {error}"))
        } else {
            FocusError::Unknown(format!("Could not focus Orca terminal: {error}"))
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("orca terminal switch failed");
        return Err(FocusError::Failed(format!(
            "Could not focus Orca terminal: {detail}"
        )));
    }
    Ok(())
}

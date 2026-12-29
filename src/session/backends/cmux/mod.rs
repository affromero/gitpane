//! cmux session backend (`cmux` CLI over verified local Unix socket).
//!
//! Reachability-gated in `auto` mode. When `$CMUX_SOCKET_PATH` is set, verifies
//! it is a real local Unix domain socket before invoking `cmux`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

use crate::i18n::t;
use crate::session::backends::types::{AgentStatus, clean_single_line};
use crate::session::backends::{FocusError, LivePane, canonicalize_panes_best_effort};
use crate::session::{launcher, liveness};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CmuxWorkspace {
    pub(crate) id: String,
    pub(crate) label: Option<String>,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) status: Option<AgentStatus>,
}

pub(crate) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('-')
        && !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == ';')
}

/// Verify `$CMUX_SOCKET_PATH` when present and return `(socket_path, identity)`.
pub(crate) fn verified_socket() -> Result<Option<(String, String)>, String> {
    let Ok(raw) = std::env::var("CMUX_SOCKET_PATH") else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|ch| ch.is_control()) {
        return Err("CMUX_SOCKET_PATH is invalid".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let meta = std::fs::metadata(trimmed)
            .map_err(|e| format!("cmux socket '{trimmed}' is unavailable: {e}"))?;
        if !meta.file_type().is_socket() {
            return Err(format!("cmux socket '{trimmed}' is not a Unix socket"));
        }
        Ok(Some((
            trimmed.to_string(),
            format!("{trimmed}:{}:{}", meta.dev(), meta.ino()),
        )))
    }
    #[cfg(not(unix))]
    {
        Err("cmux Unix socket control is not supported on this platform".into())
    }
}

fn cmux_command(socket: Option<&str>, args: &[&str]) -> Command {
    let mut cmd = Command::new("cmux");
    if let Some(sock) = socket {
        cmd.args(["--socket", sock]);
    }
    cmd.args(args);
    cmd
}

pub(crate) fn parse_workspaces(bytes: &[u8]) -> Result<Vec<CmuxWorkspace>, String> {
    #[derive(Deserialize)]
    struct RawStatus {
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default, alias = "msg")]
        message: Option<String>,
        #[serde(default)]
        progress: Option<u8>,
    }
    #[derive(Deserialize)]
    struct RawWorkspace {
        #[serde(default, alias = "workspace_id", alias = "ref")]
        id: Option<String>,
        #[serde(default, alias = "name")]
        title: Option<String>,
        #[serde(default, alias = "current_directory", alias = "directory")]
        cwd: Option<String>,
        #[serde(default)]
        status: Option<RawStatus>,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Payload {
        List(Vec<RawWorkspace>),
        Wrapped { workspaces: Vec<RawWorkspace> },
    }

    let parsed: Payload = serde_json::from_slice(bytes)
        .map_err(|e| format!("invalid cmux list-workspaces JSON: {e}"))?;
    let rows = match parsed {
        Payload::List(list) | Payload::Wrapped { workspaces: list } => list,
    };
    let mut out = Vec::new();
    for row in rows {
        let Some(id) = row.id.filter(|v| valid_id(v)) else {
            continue;
        };
        let cwd = row.cwd.filter(|c| !c.is_empty()).map(PathBuf::from);
        let status = row.status.and_then(|s| {
            AgentStatus::from_osc7501(
                s.state.as_deref()?,
                s.kind.as_deref(),
                s.app.as_deref(),
                s.title.as_deref(),
                s.message.as_deref(),
                s.progress,
            )
        });
        out.push(CmuxWorkspace {
            id,
            label: clean_single_line(row.title.as_deref(), 64),
            cwd,
            status,
        });
    }
    Ok(out)
}

pub(crate) fn list_workspaces() -> Result<(String, Vec<CmuxWorkspace>), String> {
    let socket = verified_socket()?;
    let sock_arg = socket.as_ref().map(|(path, _)| path.as_str());
    let sock_id = socket
        .as_ref()
        .map(|(_, id)| id.clone())
        .unwrap_or_else(|| "default".into());
    let mut cmd = cmux_command(sock_arg, &["list-workspaces", "--json"]);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("cmux unavailable: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("cmux list-workspaces failed");
        return Err(detail.to_owned());
    }
    Ok((sock_id, parse_workspaces(&output.stdout)?))
}

pub(crate) fn probe_detect_ready() -> Result<bool, String> {
    let Ok(socket) = verified_socket() else {
        return Ok(false);
    };
    let sock_arg = socket.as_ref().map(|(path, _)| path.as_str());
    let mut cmd = cmux_command(sock_arg, &["list-workspaces", "--json"]);
    let output = match liveness::probe_output(&mut cmd, PROBE_TIMEOUT) {
        Ok(out) if out.status.success() => out,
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
    Ok(parse_workspaces(&output.stdout).is_ok())
}

pub(crate) fn pane_sessions() -> Result<Vec<LivePane>, String> {
    let (_, workspaces) = list_workspaces()?;
    Ok(workspaces
        .into_iter()
        .filter_map(|ws| {
            let cwd = ws.cwd?;
            Some(LivePane {
                handle: ws.id,
                cwd,
                label: ws.label,
                status: ws.status,
                focused: false,
            })
        })
        .collect())
}

pub(crate) fn probe_live_panes() -> Result<Vec<LivePane>, String> {
    Ok(canonicalize_panes_best_effort(pane_sessions()?))
}

pub(crate) fn build_launch_argv(
    socket: Option<&str>,
    placement: &str,
    dir: &str,
    command: Option<&str>,
    default_workspace: Option<&str>,
) -> Result<Vec<String>, String> {
    let normalized = launcher::normalize_placement_str(placement);
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    let Some(&head) = tokens.first() else {
        return Err("empty cmux placement".into());
    };
    let mut argv = vec!["cmux".to_string()];
    if let Some(sock) = socket {
        argv.push("--socket".into());
        argv.push(sock.into());
    }
    match head {
        "split-window" => {
            let mut direction = "right";
            let mut target: Option<&str> = None;
            let mut extra = Vec::new();
            let mut i = 1;
            while i < tokens.len() {
                match tokens[i] {
                    "-h" => direction = "right",
                    "-v" => direction = "down",
                    "-t" => {
                        let Some(val) = tokens.get(i + 1).copied() else {
                            return Err("placement '-t' needs a cmux workspace id".into());
                        };
                        if !valid_id(val) {
                            return Err(format!("invalid cmux workspace id '{val}'"));
                        }
                        target = Some(val);
                        i += 1;
                    }
                    other => extra.push(other),
                }
                i += 1;
            }
            if !extra.is_empty() {
                return Err(format!(
                    "placement flags {extra:?} are not supported under cmux (use -h, -v, -t <workspace>)"
                ));
            }
            argv.push("new-split".into());
            argv.push(direction.into());
            if let Some(ws) = target.or(default_workspace) {
                argv.push("--workspace".into());
                argv.push(ws.into());
            }
            argv.push("--cwd".into());
            argv.push(dir.into());
            if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
                argv.push("--command".into());
                argv.push(cmd.into());
            }
        }
        "new-window" | "new-session" => {
            if tokens.len() > 1 {
                return Err(format!("placement '{head}' takes no flags under cmux"));
            }
            argv.push("new-workspace".into());
            argv.push("--cwd".into());
            argv.push(dir.into());
            if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
                argv.push("--command".into());
                argv.push(cmd.into());
            }
        }
        other => return Err(format!("invalid placement '{other}' under cmux")),
    }
    Ok(argv)
}

pub(crate) fn validate_placement(placement: &str) -> Result<(), String> {
    build_launch_argv(None, placement, "/tmp", None, None).map(|_| ())
}

pub(crate) fn placement_choices() -> Result<Vec<(String, String)>, String> {
    let (_, workspaces) = list_workspaces()?;
    let mut out = vec![(t!("placement.new_workspace").into(), "new-session".into())];
    for ws in workspaces {
        let label = ws.label.unwrap_or_else(|| ws.id.clone());
        out.push((
            t!("placement.right_of", target = label),
            format!("split-window -h -t {}", ws.id),
        ));
        out.push((
            t!("placement.below", target = label),
            format!("split-window -v -t {}", ws.id),
        ));
    }
    Ok(out)
}

pub(crate) fn prepare_launch(
    placement: &str,
    dir: &Path,
    command: Option<&str>,
) -> Result<Vec<String>, String> {
    let socket = verified_socket()?;
    let dir_str = dir
        .to_str()
        .ok_or_else(|| "target directory is not valid UTF-8".to_string())?;
    let default_ws = std::env::var("CMUX_WORKSPACE_ID")
        .ok()
        .filter(|id| valid_id(id));
    build_launch_argv(
        socket.as_ref().map(|(p, _)| p.as_str()),
        placement,
        dir_str,
        command,
        default_ws.as_deref(),
    )
}

pub(crate) fn launch(placement: &str, dir: &Path, command: Option<&str>) -> Result<(), String> {
    let argv = prepare_launch(placement, dir, command)?;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(dir);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("failed to launch in cmux: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("cmux command failed");
        return Err(detail.to_owned());
    }
    Ok(())
}

pub(crate) fn focus(workspace_id: &str, repo: Option<&Path>) -> Result<(), FocusError> {
    if !valid_id(workspace_id) {
        return Err(FocusError::Failed(format!(
            "Invalid cmux workspace id '{workspace_id}'"
        )));
    }
    let socket = verified_socket().map_err(FocusError::Failed)?;
    let mut cmd = cmux_command(
        socket.as_ref().map(|(p, _)| p.as_str()),
        &["select-workspace", "--workspace", workspace_id],
    );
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
            FocusError::Failed(format!("Could not focus cmux workspace: {error}"))
        } else {
            FocusError::Unknown(format!("Could not focus cmux workspace: {error}"))
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("cmux select-workspace failed");
        return Err(FocusError::Failed(format!(
            "Could not focus cmux workspace: {detail}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::backends::AgentState;

    #[test]
    fn parses_workspaces_wrapped_or_array_and_optional_status() {
        let wrapped = parse_workspaces(
            br#"{"workspaces":[
                {"id":"workspace:1","title":"api","cwd":"/code/api","status":{"state":"working","app":"claude-code"}},
                {"id":"-bad","cwd":"/code/bad"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(wrapped.len(), 1);
        assert_eq!(wrapped[0].id, "workspace:1");
        assert_eq!(wrapped[0].label.as_deref(), Some("api"));
        assert_eq!(wrapped[0].cwd, Some(PathBuf::from("/code/api")));
        assert_eq!(
            wrapped[0].status.as_ref().unwrap().state,
            AgentState::Working
        );

        let array =
            parse_workspaces(br#"[{"ref":"workspace:2","name":"web","directory":"/code/web"}]"#)
                .unwrap();
        assert_eq!(array.len(), 1);
        assert_eq!(array[0].id, "workspace:2");
        assert_eq!(array[0].cwd, Some(PathBuf::from("/code/web")));
    }

    #[test]
    fn builds_cmux_split_and_workspace_argvs() {
        assert_eq!(
            build_launch_argv(
                Some("/tmp/cmux.sock"),
                "split-right",
                "/code/app",
                Some("codex"),
                Some("workspace:1")
            )
            .unwrap(),
            vec![
                "cmux",
                "--socket",
                "/tmp/cmux.sock",
                "new-split",
                "right",
                "--workspace",
                "workspace:1",
                "--cwd",
                "/code/app",
                "--command",
                "codex",
            ]
        );
        assert_eq!(
            build_launch_argv(None, "new-workspace", "/code/app", None, None).unwrap(),
            vec!["cmux", "new-workspace", "--cwd", "/code/app"]
        );
    }
}

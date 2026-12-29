//! WezTerm session backend (`wezterm cli`).
//!
//! Reachability-gated in `auto` mode so macOS GUI WezTerm installs without
//! `wezterm` on PATH fall through to `Multiplexer::None`. Only local-domain
//! panes (`domain_name == "local"`) are included in liveness and launcher lists.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

use crate::i18n::t;
use crate::session::backends::types::clean_single_line;
use crate::session::backends::{FocusError, LivePane, canonicalize_panes_best_effort};
use crate::session::{launcher, liveness};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WezTermPane {
    pub(crate) pane_id: u64,
    pub(crate) tab_id: u64,
    pub(crate) window_id: u64,
    pub(crate) workspace: String,
    pub(crate) label: Option<String>,
    pub(crate) cwd: PathBuf,
    pub(crate) domain_name: String,
}

impl WezTermPane {
    pub(crate) fn identity_string(&self, socket_id: &str) -> String {
        format!(
            "{socket_id}\0{}\0{}\0{}\0{}",
            self.window_id, self.tab_id, self.pane_id, self.domain_name
        )
    }
}

pub(crate) fn valid_pane_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit())
}

/// Safely decode a WezTerm `file://host/path` URI or raw filesystem path.
/// Rejects NUL bytes (`%00`) and invalid percent escapes.
pub(crate) fn decode_cwd_uri(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path_part = if let Some(rest) = trimmed.strip_prefix("file://") {
        // Strip authority (`hostname` or empty for `file:///...`).
        let slash = rest.find('/')?;
        let candidate = &rest[slash..];
        // On Windows, `file:///C:/foo` has a leading slash before drive letter.
        #[cfg(windows)]
        let candidate = candidate
            .strip_prefix('/')
            .filter(|s| s.as_bytes().get(1) == Some(&b':'))
            .unwrap_or(candidate);
        candidate
    } else {
        trimmed
    };
    let bytes = path_part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex_nibble(*bytes.get(i + 1)?)?;
            let lo = hex_nibble(*bytes.get(i + 2)?)?;
            let decoded = (hi << 4) | lo;
            if decoded == 0 {
                return None;
            }
            out.push(decoded);
            i += 3;
        } else if bytes[i] == 0 {
            return None;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    if decoded.is_empty() {
        None
    } else {
        Some(PathBuf::from(decoded))
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn parse_panes(bytes: &[u8]) -> Result<Vec<WezTermPane>, String> {
    #[derive(Deserialize)]
    struct RawPane {
        pane_id: u64,
        #[serde(default)]
        tab_id: u64,
        #[serde(default)]
        window_id: u64,
        #[serde(default)]
        workspace: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        tab_title: Option<String>,
        #[serde(default)]
        cwd: String,
        #[serde(default)]
        domain_name: Option<String>,
    }
    let raw: Vec<RawPane> = serde_json::from_slice(bytes)
        .map_err(|e| format!("invalid wezterm cli list output: {e}"))?;
    let mut out = Vec::new();
    for item in raw {
        let domain = item.domain_name.unwrap_or_else(|| "local".into());
        if domain != "local" {
            continue;
        }
        let Some(cwd) = decode_cwd_uri(&item.cwd) else {
            continue;
        };
        let mut parts: Vec<String> = Vec::new();
        if let Some(ws) = clean_single_line(Some(&item.workspace), 32)
            && ws != "default"
        {
            parts.push(ws);
        }
        if let Some(tab) = clean_single_line(item.tab_title.as_deref(), 48) {
            parts.push(tab);
        }
        if let Some(title) = clean_single_line(item.title.as_deref(), 48)
            && parts.last().map(String::as_str) != Some(title.as_str())
        {
            parts.push(title);
        }
        let label = (!parts.is_empty()).then(|| parts.join(" / "));
        out.push(WezTermPane {
            pane_id: item.pane_id,
            tab_id: item.tab_id,
            window_id: item.window_id,
            workspace: item.workspace,
            label,
            cwd,
            domain_name: domain,
        });
    }
    Ok(out)
}

pub(crate) fn list_local_panes() -> Result<Vec<WezTermPane>, String> {
    let mut cmd = Command::new("wezterm");
    cmd.args(["cli", "list", "--format", "json"]);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("wezterm cli unavailable: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("wezterm cli list failed");
        return Err(detail.to_owned());
    }
    parse_panes(&output.stdout)
}

/// Reachability-gated detection for `auto` mode: confirms `wezterm cli list`
/// works and `$WEZTERM_PANE` belongs to the local domain.
pub(crate) fn probe_detect_ready() -> Result<bool, String> {
    let Some(pane_id) = std::env::var("WEZTERM_PANE")
        .ok()
        .filter(|id| valid_pane_id(id))
        .and_then(|id| id.parse::<u64>().ok())
    else {
        return Ok(false);
    };
    let mut cmd = Command::new("wezterm");
    cmd.args(["cli", "list", "--format", "json"]);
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
    let panes = parse_panes(&output.stdout)?;
    Ok(panes.iter().any(|p| p.pane_id == pane_id))
}

pub(crate) fn pane_sessions() -> Result<Vec<LivePane>, String> {
    Ok(list_local_panes()?
        .into_iter()
        .map(|pane| LivePane {
            handle: pane.pane_id.to_string(),
            cwd: pane.cwd,
            label: pane.label,
            status: None,
            focused: false,
        })
        .collect())
}

pub(crate) fn probe_live_panes() -> Result<Vec<LivePane>, String> {
    Ok(canonicalize_panes_best_effort(pane_sessions()?))
}

pub(crate) fn build_launch_argv(
    placement: &str,
    dir: &str,
    command: Option<&str>,
    default_pane_id: Option<&str>,
) -> Result<Vec<String>, String> {
    let normalized = launcher::normalize_placement_str(placement);
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    let Some(&head) = tokens.first() else {
        return Err("empty WezTerm placement".into());
    };
    let mut argv = vec!["wezterm".to_string(), "cli".to_string()];
    match head {
        "split-window" => {
            let mut direction = "--right";
            let mut target: Option<&str> = None;
            let mut extra = Vec::new();
            let mut i = 1;
            while i < tokens.len() {
                match tokens[i] {
                    "-h" => direction = "--right",
                    "-v" => direction = "--bottom",
                    "-t" => {
                        let Some(val) = tokens.get(i + 1).copied() else {
                            return Err("placement '-t' needs a WezTerm pane id".into());
                        };
                        if !valid_pane_id(val) {
                            return Err(format!("invalid WezTerm pane id '{val}'"));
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
                    "placement flags {extra:?} are not supported under WezTerm (use -h, -v, -t <pane-id>)"
                ));
            }
            argv.push("split-pane".into());
            argv.push(direction.into());
            if let Some(pane) = target.or(default_pane_id) {
                argv.push("--pane-id".into());
                argv.push(pane.into());
            }
            argv.push("--cwd".into());
            argv.push(dir.into());
        }
        "new-window" => {
            if tokens.len() > 1 {
                return Err("placement 'new-window' takes no flags under WezTerm".into());
            }
            argv.push("spawn".into());
            if let Some(pane) = default_pane_id {
                argv.push("--pane-id".into());
                argv.push(pane.into());
            }
            argv.push("--cwd".into());
            argv.push(dir.into());
        }
        "new-session" => {
            if tokens.len() > 1 {
                return Err("placement 'new-session' takes no flags under WezTerm".into());
            }
            argv.push("spawn".into());
            argv.push("--new-window".into());
            argv.push("--cwd".into());
            argv.push(dir.into());
        }
        other => return Err(format!("invalid placement '{other}' under WezTerm")),
    }
    if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
        argv.push("--".into());
        argv.push("sh".into());
        argv.push("-c".into());
        argv.push(cmd.into());
    }
    Ok(argv)
}

pub(crate) fn validate_placement(placement: &str) -> Result<(), String> {
    build_launch_argv(placement, "/tmp", None, None).map(|_| ())
}

pub(crate) fn placement_choices() -> Result<Vec<(String, String)>, String> {
    let panes = list_local_panes()?;
    let mut out = vec![
        (t!("placement.new_tab").into(), "new-window".into()),
        (t!("placement.new_window").into(), "new-session".into()),
    ];
    for pane in panes {
        let label = pane
            .label
            .unwrap_or_else(|| format!("pane {}", pane.pane_id));
        out.push((
            t!("placement.right_of", target = label),
            format!("split-window -h -t {}", pane.pane_id),
        ));
        out.push((
            t!("placement.below", target = label),
            format!("split-window -v -t {}", pane.pane_id),
        ));
    }
    Ok(out)
}

pub(crate) fn prepare_launch(
    placement: &str,
    dir: &Path,
    command: Option<&str>,
) -> Result<Vec<String>, String> {
    let dir_str = dir
        .to_str()
        .ok_or_else(|| "target directory is not valid UTF-8".to_string())?;
    let default_pane = std::env::var("WEZTERM_PANE")
        .ok()
        .filter(|id| valid_pane_id(id));
    build_launch_argv(placement, dir_str, command, default_pane.as_deref())
}

pub(crate) fn launch(placement: &str, dir: &Path, command: Option<&str>) -> Result<(), String> {
    let argv = prepare_launch(placement, dir, command)?;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(dir);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("failed to launch in WezTerm: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("wezterm cli failed");
        return Err(detail.to_owned());
    }
    Ok(())
}

pub(crate) fn focus(pane_id: &str, repo: Option<&Path>) -> Result<(), FocusError> {
    if !valid_pane_id(pane_id) {
        return Err(FocusError::Failed(format!(
            "Invalid WezTerm pane id '{pane_id}'"
        )));
    }
    let mut cmd = Command::new("wezterm");
    cmd.args(["cli", "activate-pane", "--pane-id", pane_id]);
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
            FocusError::Failed(format!("Could not focus WezTerm pane: {error}"))
        } else {
            FocusError::Unknown(format!("Could not focus WezTerm pane: {error}"))
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("wezterm cli activate-pane failed");
        return Err(FocusError::Failed(format!(
            "Could not focus WezTerm pane: {detail}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_uris_and_rejects_nul_or_remote_domains() {
        assert_eq!(
            decode_cwd_uri("file://macbook/Users/a/my%20repo"),
            Some(PathBuf::from("/Users/a/my repo"))
        );
        assert_eq!(
            decode_cwd_uri("/plain/path"),
            Some(PathBuf::from("/plain/path"))
        );
        assert_eq!(decode_cwd_uri("file://host/bad%00path"), None);
        assert_eq!(decode_cwd_uri("file://host/bad%ZZ"), None);

        let panes = parse_panes(
            br#"[
                {"pane_id":1,"tab_id":2,"window_id":3,"workspace":"work","tab_title":"api","title":"zsh","cwd":"file://localhost/code/api","domain_name":"local"},
                {"pane_id":2,"tab_id":2,"window_id":3,"workspace":"work","title":"ssh","cwd":"file://remote/srv","domain_name":"SSHMUX:prod"}
            ]"#,
        )
        .unwrap();
        assert_eq!(panes.len(), 1);
        assert_eq!(panes[0].pane_id, 1);
        assert_eq!(panes[0].cwd, PathBuf::from("/code/api"));
        assert_eq!(panes[0].label.as_deref(), Some("work / api / zsh"));
    }

    #[test]
    fn builds_wezterm_split_tab_and_window_argvs() {
        assert_eq!(
            build_launch_argv("split-right", "/code/app", Some("git status"), Some("4")).unwrap(),
            vec![
                "wezterm",
                "cli",
                "split-pane",
                "--right",
                "--pane-id",
                "4",
                "--cwd",
                "/code/app",
                "--",
                "sh",
                "-c",
                "git status",
            ]
        );
        assert_eq!(
            build_launch_argv("new-tab", "/code/app", None, Some("4")).unwrap(),
            vec![
                "wezterm",
                "cli",
                "spawn",
                "--pane-id",
                "4",
                "--cwd",
                "/code/app"
            ]
        );
        assert_eq!(
            build_launch_argv("new-workspace", "/code/app", None, None).unwrap(),
            vec![
                "wezterm",
                "cli",
                "spawn",
                "--new-window",
                "--cwd",
                "/code/app"
            ]
        );
        assert!(build_launch_argv("split-window -t bad", "/code/app", None, None).is_err());
    }
}

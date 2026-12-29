//! Zellij session backend (`zellij --session <name> action ...`).
//!
//! Always targets an explicit `--session <name>` so multi-session setups never
//! act on the wrong session. Reachability-gated in `auto` mode.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::i18n::t;
use crate::session::backends::types::clean_single_line;
use crate::session::backends::{FocusError, LivePane, canonicalize_panes_best_effort};
use crate::session::{launcher, liveness};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn valid_session_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('-')
        && !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == ';' || ch == ':')
}

/// Extract a KDL string attribute like `name="..."` or `cwd="..."` from one
/// line, handling `\"` and `\\` escapes cleanly.
fn extract_kdl_attr(line: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let mut offset = 0;
    while let Some(pos) = line[offset..].find(&needle) {
        let start = offset + pos;
        let boundary_ok = start == 0
            || line[..start]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_whitespace() || ch == '{' || ch == ';');
        if !boundary_ok {
            offset = start + 1;
            continue;
        }
        let mut chars = line[start + needle.len()..].chars();
        let mut value = String::new();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => {
                    let escaped = chars.next()?;
                    match escaped {
                        '\\' => value.push('\\'),
                        '"' => value.push('"'),
                        'n' => value.push('\n'),
                        't' => value.push('\t'),
                        other => value.push(other),
                    }
                }
                '"' => return Some(value),
                other => value.push(other),
            }
        }
        return None;
    }
    None
}

/// Parse `zellij action dump-layout` KDL output into live panes keyed by
/// `<session>:<1-based-tab-index>`.
pub(crate) fn parse_dump_layout(session: &str, kdl: &str) -> Vec<LivePane> {
    let mut panes = Vec::new();
    let mut tab_index: usize = 0;
    let mut tab_name: Option<String> = None;
    let mut tab_cwd: Option<PathBuf> = None;
    let mut tab_depth: i32 = 0;

    for raw_line in kdl.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let opens = line.chars().filter(|&c| c == '{').count() as i32;
        let closes = line.chars().filter(|&c| c == '}').count() as i32;

        if (line.starts_with("tab ") || line == "tab {" || line.starts_with("tab{"))
            && tab_depth == 0
        {
            tab_index += 1;
            tab_name = extract_kdl_attr(line, "name")
                .as_deref()
                .and_then(|n| clean_single_line(Some(n), 48));
            tab_cwd = extract_kdl_attr(line, "cwd")
                .filter(|c| !c.is_empty())
                .map(PathBuf::from);
            tab_depth = opens - closes;
            if tab_depth <= 0 {
                if let Some(cwd) = tab_cwd.take() {
                    panes.push(make_pane(session, tab_index, tab_name.as_deref(), cwd));
                }
                tab_depth = 0;
            }
            continue;
        }

        if tab_depth > 0 {
            if line.starts_with("pane")
                && line[4..]
                    .chars()
                    .next()
                    .is_none_or(|ch| ch.is_whitespace() || ch == '{')
            {
                let cwd = extract_kdl_attr(line, "cwd")
                    .filter(|c| !c.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| tab_cwd.clone());
                if let Some(cwd) = cwd {
                    let pane_title = extract_kdl_attr(line, "name")
                        .as_deref()
                        .and_then(|n| clean_single_line(Some(n), 48));
                    let label_part = pane_title.as_deref().or(tab_name.as_deref());
                    panes.push(make_pane(session, tab_index, label_part, cwd));
                }
            }
            tab_depth = (tab_depth + opens - closes).max(0);
            if tab_depth == 0 {
                tab_name = None;
                tab_cwd = None;
            }
        }
    }
    panes
}

fn make_pane(session: &str, tab_index: usize, name: Option<&str>, cwd: PathBuf) -> LivePane {
    let label = match name {
        Some(n) => Some(format!("{session} / {n}")),
        None => Some(format!("{session} / tab {tab_index}")),
    };
    LivePane {
        handle: format!("{session}:{tab_index}"),
        cwd,
        label,
        status: None,
        focused: false,
    }
}

pub(crate) fn current_session() -> Result<String, String> {
    std::env::var("ZELLIJ_SESSION_NAME")
        .ok()
        .filter(|name| valid_session_name(name))
        .ok_or_else(|| "ZELLIJ_SESSION_NAME is not set; run gitpane inside Zellij".to_string())
}

fn list_active_sessions() -> Result<Vec<String>, String> {
    if let Ok(session) = current_session() {
        return Ok(vec![session]);
    }
    let mut cmd = Command::new("zellij");
    cmd.args(["list-sessions", "--short", "--no-formatting"]);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("zellij unavailable: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("zellij list-sessions failed");
        return Err(detail.to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|name| valid_session_name(name))
        .map(str::to_owned)
        .collect())
}

fn dump_session_layout(session: &str) -> Result<String, String> {
    let mut cmd = Command::new("zellij");
    cmd.args(["--session", session, "action", "dump-layout"]);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("zellij unavailable: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("zellij dump-layout failed");
        return Err(detail.to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) fn probe_detect_ready() -> Result<bool, String> {
    let Ok(session) = current_session() else {
        return Ok(false);
    };
    let mut cmd = Command::new("zellij");
    cmd.args(["--session", &session, "action", "dump-layout"]);
    match liveness::probe_output(&mut cmd, PROBE_TIMEOUT) {
        Ok(out) => Ok(out.status.success()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::Unsupported
            ) =>
        {
            Ok(false)
        }
        Err(_) => Ok(false),
    }
}

pub(crate) fn pane_sessions() -> Result<Vec<LivePane>, String> {
    let sessions = list_active_sessions()?;
    let mut out = Vec::new();
    for session in sessions {
        let layout = dump_session_layout(&session)?;
        out.extend(parse_dump_layout(&session, &layout));
    }
    Ok(out)
}

pub(crate) fn probe_live_panes() -> Result<Vec<LivePane>, String> {
    Ok(canonicalize_panes_best_effort(pane_sessions()?))
}

fn kdl_escape(value: &str) -> Result<String, String> {
    if value.contains('\0') {
        return Err("command contains NUL byte".into());
    }
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    Ok(out)
}

pub(crate) fn build_launch_argv(
    session: &str,
    placement: &str,
    dir: &str,
    command: Option<&str>,
) -> Result<Vec<String>, String> {
    if !valid_session_name(session) {
        return Err(format!("invalid Zellij session name '{session}'"));
    }
    let normalized = launcher::normalize_placement_str(placement);
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    let Some(&head) = tokens.first() else {
        return Err("empty Zellij placement".into());
    };
    let mut argv = vec![
        "zellij".to_string(),
        "--session".to_string(),
        session.to_string(),
        "action".to_string(),
    ];
    match head {
        "split-window" => {
            let mut direction = "right";
            let mut extra = Vec::new();
            for &tok in &tokens[1..] {
                match tok {
                    "-h" => direction = "right",
                    "-v" => direction = "down",
                    other => extra.push(other),
                }
            }
            if !extra.is_empty() {
                return Err(format!(
                    "placement flags {extra:?} are not supported under Zellij (use -h or -v)"
                ));
            }
            argv.push("new-pane".into());
            argv.push("--direction".into());
            argv.push(direction.into());
            argv.push("--cwd".into());
            argv.push(dir.into());
            if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
                argv.push("--".into());
                argv.push("sh".into());
                argv.push("-c".into());
                argv.push(cmd.into());
            }
        }
        "new-window" => {
            if tokens.len() > 1 {
                return Err("placement 'new-window' takes no flags under Zellij".into());
            }
            argv.push("new-tab".into());
            argv.push("--cwd".into());
            argv.push(dir.into());
            if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
                let escaped = kdl_escape(cmd)?;
                argv.push("--layout-string".into());
                argv.push(format!(
                    "layout {{ tab {{ pane command=\"sh\" {{ args \"-c\" \"{escaped}\" }} }} }}"
                ));
            }
        }
        "new-session" => {
            return Err(
                "Zellij does not create detached sessions from a background launcher; use new-tab or split-right"
                    .into(),
            );
        }
        other => return Err(format!("invalid placement '{other}' under Zellij")),
    }
    Ok(argv)
}

pub(crate) fn validate_placement(placement: &str) -> Result<(), String> {
    build_launch_argv("session", placement, "/tmp", None).map(|_| ())
}

pub(crate) fn placement_choices() -> Vec<(String, String)> {
    vec![
        (t!("placement.new_tab").into(), "new-window".into()),
        (
            t!("placement.right_of_current").into(),
            "split-window -h".into(),
        ),
        (
            t!("placement.below_current").into(),
            "split-window -v".into(),
        ),
    ]
}

pub(crate) fn prepare_launch(
    placement: &str,
    dir: &Path,
    command: Option<&str>,
) -> Result<Vec<String>, String> {
    let session = current_session()?;
    let dir_str = dir
        .to_str()
        .ok_or_else(|| "target directory is not valid UTF-8".to_string())?;
    build_launch_argv(&session, placement, dir_str, command)
}

pub(crate) fn launch(placement: &str, dir: &Path, command: Option<&str>) -> Result<(), String> {
    let argv = prepare_launch(placement, dir, command)?;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(dir);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("failed to launch in Zellij: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("zellij action failed");
        return Err(detail.to_owned());
    }
    Ok(())
}

pub(crate) fn parse_focus_handle(handle: &str) -> Result<(&str, u32), String> {
    let (session, tab) = handle
        .split_once(':')
        .ok_or_else(|| format!("invalid Zellij tab handle '{handle}'"))?;
    if !valid_session_name(session) {
        return Err(format!("invalid Zellij session name '{session}'"));
    }
    let index: u32 = tab
        .parse()
        .map_err(|_| format!("invalid Zellij tab index '{tab}'"))?;
    if index == 0 {
        return Err("Zellij tab index must be >= 1".into());
    }
    Ok((session, index))
}

pub(crate) fn focus(handle: &str, repo: Option<&Path>) -> Result<(), FocusError> {
    let (session, index) = parse_focus_handle(handle).map_err(FocusError::Failed)?;
    let mut cmd = Command::new("zellij");
    cmd.args([
        "--session",
        session,
        "action",
        "go-to-tab",
        &index.to_string(),
    ]);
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
            FocusError::Failed(format!("Could not focus Zellij tab: {error}"))
        } else {
            FocusError::Unknown(format!("Could not focus Zellij tab: {error}"))
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("zellij go-to-tab failed");
        return Err(FocusError::Failed(format!(
            "Could not focus Zellij tab: {detail}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kdl_dump_layout_tabs_and_pane_cwds() {
        let kdl = r#"
layout {
    tab name="dev" focus=true {
        pane cwd="/code/api" name="server"
        pane cwd="/code/web"
    }
    tab name="logs" cwd="/code/logs" {
        pane
    }
}
"#;
        let panes = parse_dump_layout("work", kdl);
        assert_eq!(panes.len(), 3);
        assert_eq!(panes[0].handle, "work:1");
        assert_eq!(panes[0].cwd, PathBuf::from("/code/api"));
        assert_eq!(panes[0].label.as_deref(), Some("work / server"));
        assert_eq!(panes[1].handle, "work:1");
        assert_eq!(panes[1].cwd, PathBuf::from("/code/web"));
        assert_eq!(panes[2].handle, "work:2");
        assert_eq!(panes[2].cwd, PathBuf::from("/code/logs"));
        assert_eq!(panes[2].label.as_deref(), Some("work / logs"));
    }

    #[test]
    fn builds_zellij_argvs_with_explicit_session_and_kdl_escaping() {
        assert_eq!(
            build_launch_argv("dev", "split-right", "/code/app", Some("git diff")).unwrap(),
            vec![
                "zellij",
                "--session",
                "dev",
                "action",
                "new-pane",
                "--direction",
                "right",
                "--cwd",
                "/code/app",
                "--",
                "sh",
                "-c",
                "git diff",
            ]
        );
        let tab = build_launch_argv("dev", "new-tab", "/code/app", Some("echo \"hi\"")).unwrap();
        assert_eq!(
            tab[0..6],
            ["zellij", "--session", "dev", "action", "new-tab", "--cwd"]
        );
        assert!(tab.last().unwrap().contains("echo \\\"hi\\\""));
        assert!(build_launch_argv("dev", "new-workspace", "/code/app", None).is_err());
        assert_eq!(parse_focus_handle("dev:2").unwrap(), ("dev", 2));
        assert!(parse_focus_handle("dev:0").is_err());
    }
}

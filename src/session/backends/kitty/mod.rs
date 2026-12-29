//! Kitty remote-control session backend (`kitty @`).
//!
//! Security and reachability invariants:
//! - Requires a local `unix:` socket in `$KITTY_LISTEN_ON` (never `tcp:`).
//! - Reachability-gated in `auto` mode so default Kitty (`allow_remote_control
//!   no`) falls through cleanly to `Multiplexer::None`.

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
pub(crate) struct KittyWindow {
    pub(crate) os_window_id: u64,
    pub(crate) tab_id: u64,
    pub(crate) window_id: u64,
    pub(crate) label: Option<String>,
    pub(crate) cwd: PathBuf,
}

impl KittyWindow {
    pub(crate) fn identity_string(&self, socket_id: &str) -> String {
        format!(
            "{socket_id}\0{}\0{}\0{}",
            self.os_window_id, self.tab_id, self.window_id
        )
    }
}

pub(crate) fn valid_window_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit())
}

/// Validate `$KITTY_LISTEN_ON` as a local `unix:` endpoint, rejecting `tcp:` or
/// control/whitespace characters.
pub(crate) fn validate_local_listen_on(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("unix:") else {
        return Err("KITTY_LISTEN_ON must use a local unix: socket".into());
    };
    if rest.is_empty()
        || rest.len() > 512
        || rest.chars().any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err("KITTY_LISTEN_ON unix: socket path is invalid".into());
    }
    Ok(trimmed)
}

/// Verify that a `unix:/path` endpoint points to a real local Unix socket (or
/// allow abstract `unix:@name` on Linux).
pub(crate) fn verify_local_socket(listen_on: &str) -> Result<String, String> {
    let valid = validate_local_listen_on(listen_on)?;
    let path = &valid["unix:".len()..];
    #[cfg(target_os = "linux")]
    if path.starts_with('@') {
        return Ok(valid.to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let meta = std::fs::metadata(path)
            .map_err(|e| format!("Kitty socket '{path}' is unavailable: {e}"))?;
        if !meta.file_type().is_socket() {
            return Err(format!("Kitty socket '{path}' is not a Unix socket"));
        }
        Ok(format!("{path}:{}:{}", meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err("Kitty unix socket control is not supported on this platform".into())
    }
}

pub(crate) fn local_listen_on() -> Result<(String, String), String> {
    let raw = std::env::var("KITTY_LISTEN_ON").map_err(|_| {
        "KITTY_LISTEN_ON is not set (enable allow_remote_control and listen_on unix:...)"
            .to_string()
    })?;
    let socket_id = verify_local_socket(&raw)?;
    Ok((raw.trim().to_string(), socket_id))
}

pub(crate) fn parse_ls(bytes: &[u8]) -> Result<Vec<KittyWindow>, String> {
    #[derive(Deserialize)]
    struct FgProc {
        #[serde(default)]
        cwd: Option<String>,
    }
    #[derive(Deserialize)]
    struct RawWindow {
        id: u64,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        foreground_processes: Vec<FgProc>,
    }
    #[derive(Deserialize)]
    struct RawTab {
        id: u64,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        windows: Vec<RawWindow>,
    }
    #[derive(Deserialize)]
    struct RawOsWindow {
        id: u64,
        #[serde(default)]
        tabs: Vec<RawTab>,
    }

    let os_windows: Vec<RawOsWindow> =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid kitty @ ls output: {e}"))?;
    let mut out = Vec::new();
    for os in os_windows {
        for tab in os.tabs {
            let tab_title = clean_single_line(tab.title.as_deref(), 48);
            for win in tab.windows {
                let cwd = win
                    .foreground_processes
                    .iter()
                    .find_map(|p| p.cwd.as_deref().filter(|c| !c.is_empty()))
                    .or_else(|| win.cwd.as_deref().filter(|c| !c.is_empty()));
                let Some(cwd) = cwd else {
                    continue;
                };
                let mut parts: Vec<String> = Vec::new();
                if let Some(ref tt) = tab_title {
                    parts.push(tt.clone());
                }
                if let Some(wt) = clean_single_line(win.title.as_deref(), 48)
                    && parts.last().map(String::as_str) != Some(wt.as_str())
                {
                    parts.push(wt);
                }
                let label = (!parts.is_empty()).then(|| parts.join(" / "));
                out.push(KittyWindow {
                    os_window_id: os.id,
                    tab_id: tab.id,
                    window_id: win.id,
                    label,
                    cwd: PathBuf::from(cwd),
                });
            }
        }
    }
    Ok(out)
}

pub(crate) fn list_local_windows() -> Result<(String, String, Vec<KittyWindow>), String> {
    let (listen_on, socket_id) = local_listen_on()?;
    let mut cmd = Command::new("kitty");
    cmd.args(["@", "--to", &listen_on, "ls"]);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("kitty @ unavailable: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("kitty @ ls failed");
        return Err(detail.to_owned());
    }
    let windows = parse_ls(&output.stdout)?;
    Ok((listen_on, socket_id, windows))
}

/// Reachability-gated detection for `auto` mode. Returns `Ok(false)` when
/// `KITTY_LISTEN_ON` is unset/remote, remote control is disabled, or `kitty`
/// is missing/unsupported.
pub(crate) fn probe_detect_ready() -> Result<bool, String> {
    let Some(win_id) = std::env::var("KITTY_WINDOW_ID")
        .ok()
        .filter(|id| valid_window_id(id))
        .and_then(|id| id.parse::<u64>().ok())
    else {
        return Ok(false);
    };
    let Ok((listen_on, _)) = local_listen_on() else {
        return Ok(false);
    };
    let mut cmd = Command::new("kitty");
    cmd.args(["@", "--to", &listen_on, "ls"]);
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
    let windows = parse_ls(&output.stdout)?;
    Ok(windows.iter().any(|w| w.window_id == win_id))
}

pub(crate) fn pane_sessions() -> Result<Vec<LivePane>, String> {
    let (_, _, windows) = list_local_windows()?;
    Ok(windows
        .into_iter()
        .map(|w| LivePane {
            handle: w.window_id.to_string(),
            cwd: w.cwd,
            label: w.label,
            status: None,
            focused: false,
        })
        .collect())
}

pub(crate) fn probe_live_panes() -> Result<Vec<LivePane>, String> {
    Ok(canonicalize_panes_best_effort(pane_sessions()?))
}

pub(crate) fn build_launch_argv(
    listen_on: &str,
    placement: &str,
    dir: &str,
    command: Option<&str>,
    default_window_id: Option<&str>,
) -> Result<Vec<String>, String> {
    validate_local_listen_on(listen_on)?;
    let normalized = launcher::normalize_placement_str(placement);
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    let Some(&head) = tokens.first() else {
        return Err("empty Kitty placement".into());
    };
    let mut argv = vec![
        "kitty".to_string(),
        "@".to_string(),
        "--to".to_string(),
        listen_on.to_string(),
        "launch".to_string(),
    ];
    match head {
        "split-window" => {
            // In Kitty, `vsplit` places panes side-by-side (vertical divider);
            // `hsplit` stacks panes top-to-bottom (horizontal divider).
            let mut location = "--location=vsplit";
            let mut target: Option<&str> = None;
            let mut extra = Vec::new();
            let mut i = 1;
            while i < tokens.len() {
                match tokens[i] {
                    "-h" => location = "--location=vsplit",
                    "-v" => location = "--location=hsplit",
                    "-t" => {
                        let Some(val) = tokens.get(i + 1).copied() else {
                            return Err("placement '-t' needs a Kitty window id".into());
                        };
                        if !valid_window_id(val) {
                            return Err(format!("invalid Kitty window id '{val}'"));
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
                    "placement flags {extra:?} are not supported under Kitty (use -h, -v, -t <window-id>)"
                ));
            }
            argv.push("--type=window".into());
            argv.push(location.into());
            if let Some(win) = target.or(default_window_id) {
                argv.push("--match".into());
                argv.push(format!("id:{win}"));
            }
            argv.push(format!("--cwd={dir}"));
            argv.push("--keep-focus".into());
        }
        "new-window" => {
            if tokens.len() > 1 {
                return Err("placement 'new-window' takes no flags under Kitty".into());
            }
            argv.push("--type=tab".into());
            argv.push(format!("--cwd={dir}"));
            argv.push("--keep-focus".into());
        }
        "new-session" => {
            if tokens.len() > 1 {
                return Err("placement 'new-session' takes no flags under Kitty".into());
            }
            argv.push("--type=os-window".into());
            argv.push(format!("--cwd={dir}"));
        }
        other => return Err(format!("invalid placement '{other}' under Kitty")),
    }
    if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
        argv.push("sh".into());
        argv.push("-c".into());
        argv.push(cmd.into());
    }
    Ok(argv)
}

pub(crate) fn validate_placement(placement: &str) -> Result<(), String> {
    build_launch_argv("unix:/tmp/kitty", placement, "/tmp", None, None).map(|_| ())
}

pub(crate) fn placement_choices() -> Result<Vec<(String, String)>, String> {
    let (_, _, windows) = list_local_windows()?;
    let mut out = vec![
        (t!("placement.new_tab").into(), "new-window".into()),
        (t!("placement.new_os_window").into(), "new-session".into()),
    ];
    for win in windows {
        let label = win
            .label
            .unwrap_or_else(|| format!("window {}", win.window_id));
        out.push((
            t!("placement.right_of", target = label),
            format!("split-window -h -t {}", win.window_id),
        ));
        out.push((
            t!("placement.below", target = label),
            format!("split-window -v -t {}", win.window_id),
        ));
    }
    Ok(out)
}

pub(crate) fn prepare_launch(
    placement: &str,
    dir: &Path,
    command: Option<&str>,
) -> Result<Vec<String>, String> {
    let (listen_on, _) = local_listen_on()?;
    let dir_str = dir
        .to_str()
        .ok_or_else(|| "target directory is not valid UTF-8".to_string())?;
    let default_win = std::env::var("KITTY_WINDOW_ID")
        .ok()
        .filter(|id| valid_window_id(id));
    build_launch_argv(
        &listen_on,
        placement,
        dir_str,
        command,
        default_win.as_deref(),
    )
}

pub(crate) fn launch(placement: &str, dir: &Path, command: Option<&str>) -> Result<(), String> {
    let argv = prepare_launch(placement, dir, command)?;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(dir);
    let output = liveness::probe_output(&mut cmd, PROBE_TIMEOUT)
        .map_err(|error| format!("failed to launch in Kitty: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("kitty @ launch failed");
        return Err(detail.to_owned());
    }
    Ok(())
}

pub(crate) fn focus(window_id: &str, repo: Option<&Path>) -> Result<(), FocusError> {
    if !valid_window_id(window_id) {
        return Err(FocusError::Failed(format!(
            "Invalid Kitty window id '{window_id}'"
        )));
    }
    let (listen_on, _) = local_listen_on().map_err(FocusError::Failed)?;
    let mut cmd = Command::new("kitty");
    cmd.args([
        "@",
        "--to",
        &listen_on,
        "focus-window",
        "--match",
        &format!("id:{window_id}"),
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
            FocusError::Failed(format!("Could not focus Kitty window: {error}"))
        } else {
            FocusError::Unknown(format!("Could not focus Kitty window: {error}"))
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("kitty @ focus-window failed");
        return Err(FocusError::Failed(format!(
            "Could not focus Kitty window: {detail}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_local_unix_socket_and_parses_foreground_cwd() {
        assert!(validate_local_listen_on("unix:/tmp/mykitty").is_ok());
        assert!(validate_local_listen_on("tcp:localhost:9999").is_err());
        assert!(validate_local_listen_on("unix:").is_err());

        let windows = parse_ls(
            br#"[{
                "id": 1,
                "tabs": [{
                    "id": 2,
                    "title": "dev",
                    "windows": [
                        {
                            "id": 10,
                            "title": "zsh",
                            "cwd": "/code/root",
                            "foreground_processes": [{"cwd": "/code/root/sub"}]
                        },
                        {
                            "id": 11,
                            "title": "idle",
                            "cwd": "/code/other",
                            "foreground_processes": []
                        }
                    ]
                }]
            }]"#,
        )
        .unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].cwd, PathBuf::from("/code/root/sub"));
        assert_eq!(windows[0].label.as_deref(), Some("dev / zsh"));
        assert_eq!(windows[1].cwd, PathBuf::from("/code/other"));
    }

    #[test]
    fn builds_kitty_launch_argvs_with_explicit_to_socket() {
        assert_eq!(
            build_launch_argv(
                "unix:/tmp/kitty",
                "split-right",
                "/code/app",
                Some("git diff"),
                Some("10")
            )
            .unwrap(),
            vec![
                "kitty",
                "@",
                "--to",
                "unix:/tmp/kitty",
                "launch",
                "--type=window",
                "--location=vsplit",
                "--match",
                "id:10",
                "--cwd=/code/app",
                "--keep-focus",
                "sh",
                "-c",
                "git diff",
            ]
        );
        assert_eq!(
            build_launch_argv("unix:/tmp/kitty", "new-tab", "/code/app", None, None).unwrap(),
            vec![
                "kitty",
                "@",
                "--to",
                "unix:/tmp/kitty",
                "launch",
                "--type=tab",
                "--cwd=/code/app",
                "--keep-focus",
            ]
        );
    }
}

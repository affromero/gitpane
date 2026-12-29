//! Unified session backend registry and dispatch.
//!
//! Centralizes backend names, UI labels, liveness probing, and session focus so
//! adding a new multiplexer does not require duplicating `match mux` blocks
//! across the TUI, context menu, PR inbox, and VS Code bridge.

pub(crate) mod cmux;
pub(crate) mod kitty;
pub(crate) mod orca;
pub(crate) mod osc7501;
pub(crate) mod rex;
pub(crate) mod types;
pub(crate) mod wezterm;
pub(crate) mod zellij;

use crate::i18n::t;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::session::env::Multiplexer;
use crate::session::{herdr_app, herdr_core, launcher, liveness};

pub(crate) use types::{AgentState, AgentStatus, FocusError, LivePane, LiveSummary};

/// Every environment variable that identifies a supported or planned
/// multiplexer/terminal host. Used by tests to prevent host env contamination.
#[cfg(test)]
pub(crate) const ALL_MUX_ENV_VARS: &[&str] = &[
    "TMUX",
    "TMUX_PANE",
    "HERDR_ENV",
    "HERDR_PANE_ID",
    "HERDR_TAB_ID",
    "HERDR_WORKSPACE_ID",
    "HERDR_SOCKET_PATH",
    "HC_TERMINAL_ID",
    "REX_BLOCK",
    "REX_SESSION",
    "REX_SERVER",
    "REX_BIN_DIR",
    "ORCA_TERMINAL_HANDLE",
    "ORCA_PANE_KEY",
    "ORCA_WORKSPACE_ID",
    "ORCA_WORKTREE_ID",
    "ORCA_CLI_COMMAND",
    "ORCA_ENVIRONMENT",
    "ORCA_PAIRING_CODE",
    "CMUX_WORKSPACE_ID",
    "CMUX_SURFACE_ID",
    "CMUX_SOCKET_PATH",
    "ZELLIJ",
    "ZELLIJ_SESSION_NAME",
    "ZELLIJ_PANE_ID",
    "WEZTERM_PANE",
    "WEZTERM_UNIX_SOCKET",
    "KITTY_WINDOW_ID",
    "KITTY_LISTEN_ON",
];

/// Strip all multiplexer environment variables from a child test command so
/// tests stay deterministic regardless of the host multiplexer running them.
#[cfg(test)]
pub(crate) fn clear_mux_env(command: &mut std::process::Command) {
    for var in ALL_MUX_ENV_VARS {
        command.env_remove(var);
    }
}

/// Valid values accepted by `[session] backend` (excluding `"auto"`).
pub(crate) const BACKEND_NAMES: &[&str] = &[
    "tmux",
    "herdr",
    "herdr-core",
    "herdr-app",
    "rex",
    "orca",
    "cmux",
    "zellij",
    "wezterm",
    "kitty",
];

/// Caption for a `launcher::goto_placement` value.
fn placement_caption(placement: &str) -> &str {
    match placement {
        "new tab" => t!("session.placement_new_tab"),
        "new window" => t!("session.placement_new_window"),
        other => other,
    }
}

impl Multiplexer {
    /// Parse a backend name used by `[session] backend` and the VS Code bridge.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name.trim() {
            "tmux" => Some(Self::Tmux),
            "herdr" => Some(Self::Herdr),
            "herdr-core" => Some(Self::HerdrCore),
            "herdr-app" => Some(Self::HerdrApp),
            "rex" => Some(Self::Rex),
            "orca" => Some(Self::Orca),
            "cmux" => Some(Self::Cmux),
            "zellij" => Some(Self::Zellij),
            "wezterm" => Some(Self::WezTerm),
            "kitty" => Some(Self::Kitty),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    /// Resolve `[session] backend`: `"auto"` detects from the environment; any
    /// explicit backend name pins that backend without silent fallback.
    pub(crate) fn resolve(setting: &str) -> Result<Self, String> {
        let trimmed = setting.trim();
        if trimmed.is_empty() || trimmed == "auto" {
            return Self::detect();
        }
        Self::from_name(trimmed).ok_or_else(|| {
            format!(
                "unknown [session] backend '{trimmed}'; expected auto, none, or one of: {}",
                BACKEND_NAMES.join(", ")
            )
        })
    }

    /// Human-readable backend name for errors and status messages.
    pub(crate) fn display_name(self) -> &'static str {
        match self {
            Self::Tmux => "tmux",
            Self::Herdr => "herdr",
            Self::HerdrCore => "Herdr Core",
            Self::HerdrApp => "Herdr desktop",
            Self::Rex => "Rex",
            Self::Orca => "Orca",
            Self::Cmux => "cmux",
            Self::Zellij => "Zellij",
            Self::WezTerm => "WezTerm",
            Self::Kitty => "Kitty",
            Self::None => "session",
        }
    }

    /// Singular and plural nouns describing a live session target in menus.
    pub(crate) fn session_nouns(self) -> (&'static str, &'static str) {
        match self {
            Self::Herdr => (t!("session.noun_herdr_tab"), t!("session.noun_herdr_tabs")),
            Self::HerdrCore | Self::HerdrApp => (
                t!("session.noun_herdr_terminal"),
                t!("session.noun_herdr_terminals"),
            ),
            Self::Rex => (t!("session.noun_rex_block"), t!("session.noun_rex_blocks")),
            Self::Orca => (
                t!("session.noun_orca_terminal"),
                t!("session.noun_orca_terminals"),
            ),
            Self::Cmux => (
                t!("session.noun_cmux_workspace"),
                t!("session.noun_cmux_workspaces"),
            ),
            Self::Zellij => (
                t!("session.noun_zellij_tab"),
                t!("session.noun_zellij_tabs"),
            ),
            Self::WezTerm => (
                t!("session.noun_wezterm_pane"),
                t!("session.noun_wezterm_panes"),
            ),
            Self::Kitty => (
                t!("session.noun_kitty_window"),
                t!("session.noun_kitty_windows"),
            ),
            Self::Tmux | Self::None => (t!("session.noun_tmux"), t!("session.noun_tmux_sessions")),
        }
    }

    /// Suffix shown on context menu goto entries (e.g. `" (focus terminal)"`).
    pub(crate) fn focus_suffix(self, goto_command: &str) -> String {
        match self {
            Self::Herdr | Self::Zellij => t!("session.focus_tab").to_string(),
            Self::HerdrApp | Self::Orca => t!("session.focus_terminal").to_string(),
            Self::Rex => t!("session.focus_block").to_string(),
            Self::Cmux => t!("session.focus_workspace").to_string(),
            Self::WezTerm => t!("session.focus_pane").to_string(),
            Self::Kitty => t!("session.focus_window").to_string(),
            Self::HerdrCore => t!("session.attach_suffix").to_string(),
            Self::Tmux | Self::None => match launcher::goto_placement(goto_command) {
                Some(placement) => t!(
                    "session.placement_suffix",
                    placement = placement_caption(placement)
                ),
                None => String::new(),
            },
        }
    }

    /// Title for the `G` picker when multiple live sessions exist for a path.
    pub(crate) fn picker_title(self, goto_command: &str) -> String {
        match self {
            Self::HerdrApp | Self::HerdrCore => t!("session.title_herdr_terminal").to_string(),
            Self::Herdr => t!("session.title_herdr_tab").to_string(),
            Self::Rex => t!("session.title_rex_block").to_string(),
            Self::Orca => t!("session.title_orca_terminal").to_string(),
            Self::Cmux => t!("session.title_cmux_workspace").to_string(),
            Self::Zellij => t!("session.title_zellij_tab").to_string(),
            Self::WezTerm => t!("session.title_wezterm_pane").to_string(),
            Self::Kitty => t!("session.title_kitty_window").to_string(),
            Self::Tmux | Self::None => match launcher::goto_placement(goto_command) {
                Some(placement) => t!(
                    "session.title_session_placement",
                    placement = placement_caption(placement)
                ),
                None => t!("session.title_session").to_string(),
            },
        }
    }

    /// Message shown when pressing `G` on a repo/worktree with no live session.
    pub(crate) fn no_live_session_message(self) -> &'static str {
        match self {
            Self::HerdrApp | Self::HerdrCore => t!("session.none_herdr_terminal"),
            Self::Herdr => t!("session.none_herdr_tab"),
            Self::Rex => t!("session.none_rex"),
            Self::Orca => t!("session.none_orca"),
            Self::Cmux => t!("session.none_cmux"),
            Self::Zellij => t!("session.none_zellij"),
            Self::WezTerm => t!("session.none_wezterm"),
            Self::Kitty => t!("session.none_kitty"),
            Self::Tmux | Self::None => t!("session.none_tmux"),
        }
    }

    /// Best-effort TUI liveness probe for this backend.
    pub(crate) fn probe_live_panes(self) -> Result<Vec<LivePane>, String> {
        match self {
            Self::Tmux => Ok(liveness::tmux_pane_sessions()),
            Self::Herdr => Ok(liveness::herdr_live_panes()),
            Self::HerdrApp => liveness::herdr_app_live_panes(),
            Self::HerdrCore => herdr_core::pane_sessions(),
            Self::Rex => rex::probe_live_panes(),
            Self::Orca => orca::probe_live_panes(),
            Self::Cmux => cmux::probe_live_panes(),
            Self::Zellij => zellij::probe_live_panes(),
            Self::WezTerm => wezterm::probe_live_panes(),
            Self::Kitty => kitty::probe_live_panes(),
            Self::None => Ok(Vec::new()),
        }
    }

    /// Focus or attach to `handle` in this backend. `repo` is used as the
    /// child command's working directory when present (e.g. from the bridge).
    pub(crate) fn focus_session(
        self,
        handle: &str,
        repo: Option<&Path>,
        goto_command: &str,
    ) -> Result<(), FocusError> {
        match self {
            Self::HerdrCore => Err(FocusError::Unsupported(herdr_core::focus_error(handle))),
            Self::HerdrApp => {
                // When called from the bridge, `repo` is supplied and the
                // caller already verified the session list; focus directly via
                // `herdr-app do agent.focus` after checking display layout.
                if repo.is_none() {
                    return herdr_app::focus(handle).map_err(FocusError::Failed);
                }
                let args = vec![
                    "herdr-app".to_owned(),
                    "do".to_owned(),
                    "agent.focus".to_owned(),
                    json!({"terminal": handle}).to_string(),
                ];
                let output = run_focus_command(args, repo)?;
                if !output.status.success() {
                    return Err(FocusError::Failed(format!(
                        "Could not open session: {}",
                        herdr_app::error_detail(&output)
                    )));
                }
                let response: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
                    FocusError::Failed(format!("Invalid Herdr response: {error}"))
                })?;
                if let Some(error) = response.get("error") {
                    return Err(FocusError::Failed(format!(
                        "Could not focus terminal: {error}"
                    )));
                }
                Ok(())
            }
            Self::Herdr => {
                let args = vec![
                    "herdr".to_owned(),
                    "tab".to_owned(),
                    "focus".to_owned(),
                    handle.to_owned(),
                ];
                let output = run_focus_command(args, repo)?;
                if !output.status.success() {
                    return Err(FocusError::Failed(format!(
                        "Could not open session: {}",
                        first_stderr(&output.stderr, "herdr failed")
                    )));
                }
                Ok(())
            }
            Self::Rex => rex::focus(handle, repo),
            Self::Orca => orca::focus(handle, repo),
            Self::Cmux => cmux::focus(handle, repo),
            Self::Zellij => zellij::focus(handle, repo),
            Self::WezTerm => wezterm::focus(handle, repo),
            Self::Kitty => kitty::focus(handle, repo),
            Self::Tmux | Self::None => {
                let args = launcher::build_goto_argv(goto_command, handle);
                if args.is_empty() {
                    return Err(FocusError::Failed(
                        "Set [goto] command for your terminal before opening a session".into(),
                    ));
                }
                let output = run_focus_command(args, repo)?;
                if !output.status.success() {
                    return Err(FocusError::Failed(format!(
                        "Could not open session: {}",
                        first_stderr(&output.stderr, "command failed")
                    )));
                }
                Ok(())
            }
        }
    }
}

fn run_focus_command(
    mut args: Vec<String>,
    repo: Option<&Path>,
) -> Result<std::process::Output, FocusError> {
    let executable = args.remove(0);
    let mut command = std::process::Command::new(executable);
    command.args(args);
    if let Some(dir) = repo {
        command.current_dir(dir);
    }
    liveness::bounded_output(&mut command).map_err(|error| {
        if matches!(
            error.kind(),
            std::io::ErrorKind::NotFound
                | std::io::ErrorKind::PermissionDenied
                | std::io::ErrorKind::Unsupported
        ) {
            FocusError::Failed(format!("Could not open session: {error}"))
        } else {
            FocusError::Unknown(format!("Could not open session: {error}"))
        }
    })
}

impl Multiplexer {
    /// Capture the foreground command and recent visible screen text for a
    /// single live pane when the active backend supports bounded inspection.
    pub(crate) fn capture_pane_activity(
        self,
        handle: &str,
    ) -> Option<crate::session::activity::PaneActivityProbe> {
        match self {
            Self::Rex => rex::capture_pane_activity(handle),
            Self::Tmux => capture_tmux_pane_activity(handle),
            _ => None,
        }
    }

    /// Handle of the multiplexer pane hosting this gitpane instance, if known,
    /// so live activity views do not report gitpane itself.
    pub(crate) fn current_pane_handle(self) -> Option<String> {
        let var = match self {
            Self::Rex => "REX_BLOCK",
            Self::Tmux => "TMUX_PANE",
            Self::WezTerm => "WEZTERM_PANE",
            Self::Kitty => "KITTY_WINDOW_ID",
            Self::Zellij => "ZELLIJ_PANE_ID",
            Self::Herdr | Self::HerdrCore | Self::HerdrApp => "HERDR_PANE_ID",
            Self::Orca => "ORCA_PANE_KEY",
            Self::Cmux => "CMUX_SURFACE_ID",
            Self::None => return None,
        };
        std::env::var(var).ok().filter(|v| !v.trim().is_empty())
    }
}

fn capture_tmux_pane_activity(handle: &str) -> Option<crate::session::activity::PaneActivityProbe> {
    if handle.is_empty() || handle.starts_with('-') {
        return None;
    }
    let timeout = std::time::Duration::from_secs(2);
    let mut cmd_proc = std::process::Command::new("tmux");
    cmd_proc.args([
        "display-message",
        "-p",
        "-t",
        handle,
        "#{pane_current_command}",
    ]);
    let foreground_command = liveness::probe_output(&mut cmd_proc, timeout)
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| {
            let text = String::from_utf8_lossy(&out.stdout);
            types::clean_single_line(Some(text.as_ref()), 48)
        });

    let mut cap = std::process::Command::new("tmux");
    cap.args(["capture-pane", "-p", "-J", "-t", handle, "-S", "-40"]);
    let screen_tail = liveness::probe_output(&mut cap, timeout)
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned());

    if foreground_command.is_none() && screen_tail.is_none() {
        return None;
    }
    Some(crate::session::activity::PaneActivityProbe {
        foreground_command,
        screen_tail,
    })
}

fn first_stderr(stderr: &[u8], fallback: &str) -> String {
    let text = String::from_utf8_lossy(stderr);
    text.lines()
        .find(|line| !line.trim().is_empty())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

/// Canonicalize every pane's cwd, failing if any cannot be resolved.
pub(crate) fn canonicalize_checked_panes(
    panes: Vec<LivePane>,
) -> color_eyre::Result<Vec<LivePane>> {
    panes
        .into_iter()
        .map(|mut pane| {
            pane.cwd = pane
                .cwd
                .canonicalize()
                .map_err(|_| color_eyre::eyre::eyre!("Cannot resolve a session directory"))?;
            Ok(pane)
        })
        .collect()
}

/// Canonicalize each pane's cwd on a best-effort basis, keeping the raw path
/// when canonicalization fails (e.g. a directory deleted mid-poll).
pub(crate) fn canonicalize_panes_best_effort(panes: Vec<LivePane>) -> Vec<LivePane> {
    panes
        .into_iter()
        .map(|mut pane| {
            pane.cwd = pane.cwd.canonicalize().unwrap_or_else(|_| pane.cwd.clone());
            pane
        })
        .collect()
}

/// Helper to construct a canonicalized path list when only handles and cwds are
/// available (e.g. `tmux` or legacy `herdr`).
pub(crate) fn simple_panes(pairs: Vec<(String, PathBuf)>) -> Vec<LivePane> {
    pairs
        .into_iter()
        .map(|(handle, cwd)| LivePane::simple(handle, cwd))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_name_round_trips_and_rejects_unknown() {
        for name in BACKEND_NAMES {
            let mux = Multiplexer::from_name(name).expect("known backend");
            assert_eq!(mux.name(), *name);
        }
        assert_eq!(Multiplexer::from_name("none"), Some(Multiplexer::None));
        assert_eq!(Multiplexer::from_name("unknown"), None);
        assert!(Multiplexer::resolve("bogus").is_err());
        assert_eq!(Multiplexer::resolve("tmux").unwrap(), Multiplexer::Tmux);
        assert_eq!(Multiplexer::resolve("none").unwrap(), Multiplexer::None);
    }

    #[test]
    fn focus_on_herdr_core_returns_unsupported_with_attach_hint() {
        let error = Multiplexer::HerdrCore
            .focus_session("t7", None, "")
            .unwrap_err();
        assert!(matches!(error, FocusError::Unsupported(ref msg) if msg.contains("hc attach t7")));
    }
}

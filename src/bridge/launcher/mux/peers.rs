//! Bridge launcher choice builders for peer multiplexers (cmux, Zellij, WezTerm, Kitty).

use super::{Action, BridgeError, Choice, add_choice, error, requested_target, socket_identity};
use crate::session::backends::{cmux, kitty, wezterm, zellij};
use crate::session::launcher;

pub(super) fn cmux_choices(action: &Action, identity: &str) -> Result<Vec<Choice>, BridgeError> {
    let (sock_id, workspaces) =
        cmux::list_workspaces().map_err(|message| error("session_error", message))?;
    let trimmed = action.placement.trim();
    let mut out = Vec::new();
    if trimmed == "ask" {
        add_choice(
            &mut out,
            identity,
            action,
            "cmux",
            &sock_id,
            (
                "new-workspace".into(),
                "New cmux workspace".into(),
                "new-session".into(),
            ),
        );
        for ws in &workspaces {
            let label = ws.label.clone().unwrap_or_else(|| ws.id.clone());
            let ctx = format!("{sock_id}\0{}", ws.id);
            add_choice(
                &mut out,
                identity,
                action,
                "cmux",
                &ctx,
                (
                    format!("split-h:{}", ws.id),
                    format!("Right of {label}"),
                    format!("split-window -h -t {}", ws.id),
                ),
            );
            add_choice(
                &mut out,
                identity,
                action,
                "cmux",
                &ctx,
                (
                    format!("split-v:{}", ws.id),
                    format!("Below {label}"),
                    format!("split-window -v -t {}", ws.id),
                ),
            );
        }
        return Ok(out);
    }
    cmux::validate_placement(trimmed).map_err(|message| error("unsupported_placement", message))?;
    let normalized = launcher::normalize_placement_str(trimmed);
    if normalized == "new-window" || normalized == "new-session" {
        add_choice(
            &mut out,
            identity,
            action,
            "cmux",
            &sock_id,
            ("configured".into(), "New cmux workspace".into(), normalized),
        );
        return Ok(out);
    }
    let configured = requested_target(&normalized)?;
    let env_ws = std::env::var("CMUX_WORKSPACE_ID")
        .ok()
        .filter(|id| cmux::valid_id(id));
    let target = configured.or(env_ws.as_deref()).ok_or_else(|| {
        error(
            "unsupported_placement",
            "Launch from cmux or specify -t <workspace>.",
        )
    })?;
    let ws = workspaces.iter().find(|w| w.id == target).ok_or_else(|| {
        error(
            "stale_target",
            format!("cmux workspace '{target}' was not found."),
        )
    })?;
    let placement = if configured.is_some() {
        normalized
    } else {
        format!("{normalized} -t {}", ws.id)
    };
    let label = ws.label.clone().unwrap_or_else(|| ws.id.clone());
    add_choice(
        &mut out,
        identity,
        action,
        "cmux",
        &format!("{sock_id}\0{}", ws.id),
        (
            "configured".into(),
            format!("Configured target: {label}"),
            placement,
        ),
    );
    Ok(out)
}

pub(super) fn zellij_choices(action: &Action, identity: &str) -> Result<Vec<Choice>, BridgeError> {
    let session =
        zellij::current_session().map_err(|message| error("unsupported_placement", message))?;
    let trimmed = action.placement.trim();
    let mut out = Vec::new();
    if trimmed == "ask" {
        for (label, placement) in zellij::placement_choices() {
            add_choice(
                &mut out,
                identity,
                action,
                "zellij",
                &session,
                (placement.clone(), label, placement),
            );
        }
        return Ok(out);
    }
    zellij::validate_placement(trimmed)
        .map_err(|message| error("unsupported_placement", message))?;
    add_choice(
        &mut out,
        identity,
        action,
        "zellij",
        &session,
        (
            "configured".into(),
            format!("Zellij session {session}"),
            launcher::normalize_placement_str(trimmed),
        ),
    );
    Ok(out)
}

pub(super) fn wezterm_choices(action: &Action, identity: &str) -> Result<Vec<Choice>, BridgeError> {
    let socket_id = match std::env::var("WEZTERM_UNIX_SOCKET") {
        Ok(path) if !path.is_empty() => socket_identity(&path)?,
        _ => "default".into(),
    };
    let panes = wezterm::list_local_panes().map_err(|message| error("session_error", message))?;
    let trimmed = action.placement.trim();
    let mut out = Vec::new();
    if trimmed == "ask" {
        add_choice(
            &mut out,
            identity,
            action,
            "wezterm",
            &socket_id,
            (
                "new-tab".into(),
                "New WezTerm tab".into(),
                "new-window".into(),
            ),
        );
        add_choice(
            &mut out,
            identity,
            action,
            "wezterm",
            &socket_id,
            (
                "new-window".into(),
                "New WezTerm window".into(),
                "new-session".into(),
            ),
        );
        for pane in &panes {
            let label = pane
                .label
                .clone()
                .unwrap_or_else(|| format!("pane {}", pane.pane_id));
            let ctx = pane.identity_string(&socket_id);
            add_choice(
                &mut out,
                identity,
                action,
                "wezterm",
                &ctx,
                (
                    format!("split-h:{}", pane.pane_id),
                    format!("Right of {label}"),
                    format!("split-window -h -t {}", pane.pane_id),
                ),
            );
            add_choice(
                &mut out,
                identity,
                action,
                "wezterm",
                &ctx,
                (
                    format!("split-v:{}", pane.pane_id),
                    format!("Below {label}"),
                    format!("split-window -v -t {}", pane.pane_id),
                ),
            );
        }
        return Ok(out);
    }
    wezterm::validate_placement(trimmed)
        .map_err(|message| error("unsupported_placement", message))?;
    let normalized = launcher::normalize_placement_str(trimmed);
    if normalized == "new-window" || normalized == "new-session" {
        add_choice(
            &mut out,
            identity,
            action,
            "wezterm",
            &socket_id,
            ("configured".into(), "WezTerm".into(), normalized),
        );
        return Ok(out);
    }
    let configured = requested_target(&normalized)?;
    let env_pane = std::env::var("WEZTERM_PANE")
        .ok()
        .filter(|id| wezterm::valid_pane_id(id));
    let target = configured.or(env_pane.as_deref()).ok_or_else(|| {
        error(
            "unsupported_placement",
            "Launch from WezTerm or specify -t <pane-id>.",
        )
    })?;
    let pane_num: u64 = target
        .parse()
        .map_err(|_| error("invalid_request", "Invalid WezTerm pane id."))?;
    let pane = panes
        .iter()
        .find(|p| p.pane_id == pane_num)
        .ok_or_else(|| {
            error(
                "stale_target",
                format!("WezTerm pane '{target}' was not found locally."),
            )
        })?;
    let placement = if configured.is_some() {
        normalized
    } else {
        format!("{normalized} -t {}", pane.pane_id)
    };
    let label = pane
        .label
        .clone()
        .unwrap_or_else(|| format!("pane {}", pane.pane_id));
    add_choice(
        &mut out,
        identity,
        action,
        "wezterm",
        &pane.identity_string(&socket_id),
        (
            "configured".into(),
            format!("Configured target: {label}"),
            placement,
        ),
    );
    Ok(out)
}

pub(super) fn kitty_choices(action: &Action, identity: &str) -> Result<Vec<Choice>, BridgeError> {
    let (_, socket_id, windows) =
        kitty::list_local_windows().map_err(|message| error("session_error", message))?;
    let trimmed = action.placement.trim();
    let mut out = Vec::new();
    if trimmed == "ask" {
        add_choice(
            &mut out,
            identity,
            action,
            "kitty",
            &socket_id,
            (
                "new-tab".into(),
                "New Kitty tab".into(),
                "new-window".into(),
            ),
        );
        add_choice(
            &mut out,
            identity,
            action,
            "kitty",
            &socket_id,
            (
                "new-os-window".into(),
                "New Kitty OS window".into(),
                "new-session".into(),
            ),
        );
        for win in &windows {
            let label = win
                .label
                .clone()
                .unwrap_or_else(|| format!("window {}", win.window_id));
            let ctx = win.identity_string(&socket_id);
            add_choice(
                &mut out,
                identity,
                action,
                "kitty",
                &ctx,
                (
                    format!("split-h:{}", win.window_id),
                    format!("Right of {label}"),
                    format!("split-window -h -t {}", win.window_id),
                ),
            );
            add_choice(
                &mut out,
                identity,
                action,
                "kitty",
                &ctx,
                (
                    format!("split-v:{}", win.window_id),
                    format!("Below {label}"),
                    format!("split-window -v -t {}", win.window_id),
                ),
            );
        }
        return Ok(out);
    }
    kitty::validate_placement(trimmed)
        .map_err(|message| error("unsupported_placement", message))?;
    let normalized = launcher::normalize_placement_str(trimmed);
    if normalized == "new-window" || normalized == "new-session" {
        add_choice(
            &mut out,
            identity,
            action,
            "kitty",
            &socket_id,
            ("configured".into(), "Kitty".into(), normalized),
        );
        return Ok(out);
    }
    let configured = requested_target(&normalized)?;
    let env_win = std::env::var("KITTY_WINDOW_ID")
        .ok()
        .filter(|id| kitty::valid_window_id(id));
    let target = configured.or(env_win.as_deref()).ok_or_else(|| {
        error(
            "unsupported_placement",
            "Launch from Kitty or specify -t <window-id>.",
        )
    })?;
    let win_num: u64 = target
        .parse()
        .map_err(|_| error("invalid_request", "Invalid Kitty window id."))?;
    let win = windows
        .iter()
        .find(|w| w.window_id == win_num)
        .ok_or_else(|| {
            error(
                "stale_target",
                format!("Kitty window '{target}' was not found."),
            )
        })?;
    let placement = if configured.is_some() {
        normalized
    } else {
        format!("{normalized} -t {}", win.window_id)
    };
    let label = win
        .label
        .clone()
        .unwrap_or_else(|| format!("window {}", win.window_id));
    add_choice(
        &mut out,
        identity,
        action,
        "kitty",
        &win.identity_string(&socket_id),
        (
            "configured".into(),
            format!("Configured target: {label}"),
            placement,
        ),
    );
    Ok(out)
}

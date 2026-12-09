use serde_json::Value;

use super::{
    Action, BridgeError, Choice, add_choice, command, error, requested_target, socket_identity,
    stale,
};

/// A core offers one placement: a new tab in the space the calling terminal
/// sits in. The token binds both the terminal and that space, so choosing in a
/// space and executing after the terminal moved elsewhere is stale rather than
/// silently opening the tab in the wrong place.
pub(super) fn core_choices(action: &Action, identity: &str) -> Result<Vec<Choice>, BridgeError> {
    let terminal = crate::session::herdr_core::terminal_id().ok_or_else(|| {
        error(
            "unsupported_placement",
            "Run gitpane inside a herdr-core terminal to use this launcher.",
        )
    })?;
    let source = crate::session::herdr_core::source()
        .map_err(|message| error("unsupported_placement", message))?;
    // Bind the space and the tab into the token, so a terminal that moved
    // between choosing and executing is stale rather than opening elsewhere.
    let context = match &source.tab {
        Some(tab) => format!("{terminal}\0{}\0{tab}", source.space),
        None => format!("{terminal}\0{}", source.space),
    };
    let beside = source.tab.is_some();
    let mut result = Vec::new();
    add_choice(
        &mut result,
        identity,
        action,
        "herdr-core",
        &context,
        (
            "configured".into(),
            if beside {
                format!("Beside gitpane (from {terminal})")
            } else {
                format!("New tab in this space (from {terminal})")
            },
            action.placement.clone(),
        ),
    );
    Ok(result)
}

pub(super) fn herdr_choices(action: &Action, identity: &str) -> Result<Vec<Choice>, BridgeError> {
    let socket_path = std::env::var("HERDR_SOCKET_PATH").map_err(|_| {
        error(
            "unsupported_placement",
            "Launch VS Code from a Herdr pane to use this launcher.",
        )
    })?;
    let socket = socket_identity(&socket_path)?;
    let inherited = std::env::var("HERDR_PANE_ID").ok();
    let normalized = crate::session::launcher::normalize_placement_str(&action.placement);
    if normalized == "new-session" {
        return Err(error(
            "unsupported_placement",
            "Legacy herdr does not support new-workspace placement; use new-tab or split-right.",
        ));
    }
    let configured = requested_target(&normalized)?;
    let target = configured.or(inherited.as_deref()).ok_or_else(|| {
        error(
            "unsupported_placement",
            "A verified Herdr pane is required.",
        )
    })?;
    if target.is_empty()
        || target.len() > 128
        || target.starts_with('-')
        || target
            .chars()
            .any(|value| value.is_whitespace() || value.is_control())
        || target.contains(';')
    {
        return Err(error("invalid_request", "Invalid Herdr pane target."));
    }
    let output = command("herdr", &["pane", "list"])?;
    let parsed: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| error("session_error", "Invalid Herdr response."))?;
    let panes = parsed
        .pointer("/result/panes")
        .and_then(Value::as_array)
        .ok_or_else(|| error("session_error", "Invalid Herdr pane list."))?;
    let mut matching = panes
        .iter()
        .filter(|pane| pane.get("pane_id").and_then(Value::as_str) == Some(target));
    let pane = matching.next().ok_or_else(stale)?;
    if matching.next().is_some() {
        return Err(error("session_error", "Ambiguous Herdr pane target."));
    }
    let terminal = pane
        .get("terminal_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            error(
                "unsupported_placement",
                "Herdr did not provide a stable terminal identity.",
            )
        })?;
    let workspace = pane
        .get("workspace_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            error(
                "unsupported_placement",
                "Herdr did not provide a workspace identity.",
            )
        })?;
    if workspace.len() > 128
        || workspace.starts_with('-')
        || workspace
            .chars()
            .any(|value| value.is_control() || value.is_whitespace())
    {
        return Err(error(
            "session_error",
            "Herdr returned an invalid workspace identity.",
        ));
    }
    let context = format!("{socket}\0{target}\0{terminal}\0{workspace}");
    let existing_terminals = if normalized == "ask" || normalized == "new-window" {
        panes
            .iter()
            .map(|pane| {
                pane.get("terminal_id")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        error(
                            "unsupported_placement",
                            "Herdr did not provide stable terminal identities.",
                        )
                    })
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    let mut result = Vec::new();
    if normalized == "ask" {
        add_choice(
            &mut result,
            identity,
            action,
            "herdr",
            &context,
            (
                "new-tab".into(),
                "New tab in current workspace".into(),
                "new-window".into(),
            ),
        );
        result
            .last_mut()
            .expect("new-tab choice was added")
            .workspace = Some(workspace.into());
        result
            .last_mut()
            .expect("new-tab choice was added")
            .existing_terminals = existing_terminals.clone();
        for (direction, label) in [
            ("-h", "Right of current pane"),
            ("-v", "Below current pane"),
        ] {
            let placement = format!("split-window {direction} -t {target}");
            add_choice(
                &mut result,
                identity,
                action,
                "herdr",
                &context,
                (direction.into(), label.into(), placement),
            );
        }
    } else {
        let is_new_tab = normalized == "new-window";
        let placement = if configured.is_some() || is_new_tab {
            normalized.clone()
        } else {
            format!("{normalized} -t {target}")
        };
        add_choice(
            &mut result,
            identity,
            action,
            "herdr",
            &context,
            (
                "configured".into(),
                format!("Configured target: {target}"),
                placement,
            ),
        );
        if is_new_tab {
            result
                .last_mut()
                .expect("configured choice was added")
                .workspace = Some(workspace.into());
            result
                .last_mut()
                .expect("configured choice was added")
                .existing_terminals = existing_terminals;
        }
    }
    Ok(result)
}

pub(super) fn desktop_choices(action: &Action, identity: &str) -> Result<Vec<Choice>, BridgeError> {
    let values = crate::session::herdr_app::launcher_choices(&action.placement)
        .map_err(|message| error("session_error", message))?;
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        let id = if action.placement.trim() == "ask" {
            value.placement.clone()
        } else {
            "configured".into()
        };
        add_choice(
            &mut result,
            identity,
            action,
            "herdr-app",
            &value.identity,
            (id, value.label, value.placement),
        );
    }
    Ok(result)
}

pub(super) fn verified_created_tab(
    output: &[u8],
    workspace: &str,
    existing_terminals: &[String],
) -> Result<String, BridgeError> {
    let partial = || {
        error(
            "partial_completion",
            "Herdr created a tab, but its workspace or pane identity could not be verified.",
        )
    };
    let response: Value = serde_json::from_slice(output).map_err(|_| partial())?;
    let result = response.get("result").ok_or_else(partial)?;
    if result.get("type").and_then(Value::as_str) != Some("tab_created")
        || result.pointer("/tab/workspace_id").and_then(Value::as_str) != Some(workspace)
        || result
            .pointer("/root_pane/workspace_id")
            .and_then(Value::as_str)
            != Some(workspace)
    {
        return Err(partial());
    }
    let pane = result
        .pointer("/root_pane/pane_id")
        .and_then(Value::as_str)
        .ok_or_else(partial)?;
    let tab = result
        .pointer("/tab/tab_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(partial)?;
    if result.pointer("/root_pane/tab_id").and_then(Value::as_str) != Some(tab) {
        return Err(partial());
    }
    let terminal = result
        .pointer("/root_pane/terminal_id")
        .and_then(Value::as_str)
        .ok_or_else(partial)?;
    if pane.is_empty()
        || pane.len() > 128
        || pane.starts_with('-')
        || pane
            .chars()
            .any(|value| value.is_control() || value.is_whitespace())
        || terminal.is_empty()
        || existing_terminals
            .iter()
            .any(|existing| existing == terminal)
    {
        return Err(partial());
    }
    let current = command("herdr", &["pane", "list"]).map_err(|_| partial())?;
    let current: Value = serde_json::from_slice(&current.stdout).map_err(|_| partial())?;
    let panes = current
        .pointer("/result/panes")
        .and_then(Value::as_array)
        .ok_or_else(partial)?;
    let mut matching = panes
        .iter()
        .filter(|value| value.get("pane_id").and_then(Value::as_str) == Some(pane));
    let actual = matching.next().ok_or_else(partial)?;
    if matching.next().is_some()
        || actual.get("workspace_id").and_then(Value::as_str) != Some(workspace)
        || actual.get("terminal_id").and_then(Value::as_str) != Some(terminal)
        || actual.get("tab_id").and_then(Value::as_str) != Some(tab)
    {
        return Err(partial());
    }
    Ok(pane.to_owned())
}

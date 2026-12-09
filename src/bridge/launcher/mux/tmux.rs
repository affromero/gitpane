use super::{
    Action, BridgeError, Choice, add_choice, command, error, requested_target, socket_identity,
    stale, valid_id,
};

struct TmuxPane {
    context: String,
    socket: String,
    server_pid: String,
    pane: String,
    session: String,
    label: String,
}

const TMUX_FORMAT: &str = "#{pid}\t#{socket_path}\t#{session_id}\t#{window_id}\t#{pane_id}\t#{pane_pid}\t#{session_name}:#{window_index}.#{pane_index} #{window_name}";

fn parse_tmux_panes(output: &[u8]) -> Result<Vec<TmuxPane>, BridgeError> {
    let text = std::str::from_utf8(output)
        .map_err(|_| error("session_error", "Invalid tmux response."))?;
    let mut panes = Vec::new();
    for line in text.lines() {
        let fields = line.split('\t').collect::<Vec<_>>();
        if fields.len() != 7
            || !fields[0].bytes().all(|b| b.is_ascii_digit())
            || fields[0].is_empty()
            || !valid_id(fields[2], '$')
            || !valid_id(fields[3], '@')
            || !valid_id(fields[4], '%')
            || !fields[5].bytes().all(|b| b.is_ascii_digit())
            || fields[5].is_empty()
        {
            return Err(error("session_error", "Invalid tmux pane response."));
        }
        if panes.len() >= 128 {
            return Err(error(
                "session_error",
                "Too many tmux panes to choose safely.",
            ));
        }
        let socket = socket_identity(fields[1])?;
        let context = format!(
            "{}\0{}\0{}\0{}\0{}\0{}",
            fields[0], socket, fields[2], fields[3], fields[4], fields[5]
        );
        panes.push(TmuxPane {
            context,
            socket: fields[1].into(),
            server_pid: fields[0].into(),
            pane: fields[4].into(),
            session: fields[2].into(),
            label: fields[6].into(),
        });
    }
    if panes.is_empty() {
        return Err(error("session_error", "No tmux panes are available."));
    }
    Ok(panes)
}

fn tmux_panes() -> Result<Vec<TmuxPane>, BridgeError> {
    let output = command("tmux", &["list-panes", "-a", "-F", TMUX_FORMAT])?;
    parse_tmux_panes(&output.stdout)
}

fn resolve_tmux_target(target: &str) -> Result<TmuxPane, BridgeError> {
    if target.is_empty() || target.starts_with('-') || target.chars().any(char::is_control) {
        return Err(error("invalid_request", "Invalid tmux target."));
    }
    let output = command(
        "tmux",
        &["display-message", "-p", "-t", target, TMUX_FORMAT],
    )?;
    let mut panes = parse_tmux_panes(&output.stdout)?;
    if panes.len() != 1 {
        return Err(error("session_error", "Ambiguous tmux target."));
    }
    Ok(panes.remove(0))
}

fn replace_target(placement: &str, target: &str) -> Result<String, BridgeError> {
    let mut words = placement
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let index = words
        .iter()
        .position(|word| word == "-t")
        .ok_or_else(|| error("invalid_request", "Launcher target is missing."))?;
    let slot = words
        .get_mut(index + 1)
        .ok_or_else(|| error("invalid_request", "Launcher target is missing."))?;
    *slot = target.to_owned();
    Ok(words.join(" "))
}

pub(super) fn tmux_choices(action: &Action, identity: &str) -> Result<Vec<Choice>, BridgeError> {
    let panes = tmux_panes()?;
    let mut result = Vec::new();
    if action.placement.trim() == "ask" {
        for pane in &panes {
            let new = format!("new-window -t {}:", pane.session);
            add_choice(
                &mut result,
                identity,
                action,
                "tmux",
                &pane.context,
                (
                    format!("new:{}:{}", pane.session, pane.pane),
                    format!("New window in {}", pane.label),
                    new,
                ),
            );
            for (direction, label) in [("-h", "Right of"), ("-v", "Below")] {
                let placement = format!("split-window {direction} -t {}", pane.pane);
                add_choice(
                    &mut result,
                    identity,
                    action,
                    "tmux",
                    &pane.context,
                    (
                        format!("{}:{}:{}", direction, pane.session, pane.pane),
                        format!("{label} {}", pane.label),
                        placement,
                    ),
                );
            }
        }
        return Ok(result);
    }
    let normalized = crate::session::launcher::normalize_placement_str(&action.placement);
    if normalized == "new-session" {
        let first = panes.first().ok_or_else(stale)?;
        add_choice(
            &mut result,
            identity,
            action,
            "tmux",
            &format!("{}\0{}", first.server_pid, first.socket),
            ("configured".into(), "New tmux session".into(), normalized),
        );
        return Ok(result);
    }
    let configured = requested_target(&normalized)?;
    let inherited = std::env::var("TMUX_PANE").ok();
    let target = configured.or(inherited.as_deref()).ok_or_else(|| {
        error(
            "unsupported_placement",
            "Choose a configured tmux target or launch VS Code from a tmux pane.",
        )
    })?;
    let resolved = resolve_tmux_target(target)?;
    let pane = panes
        .iter()
        .find(|pane| pane.context == resolved.context)
        .ok_or_else(stale)?;
    let explicitly_targeted = configured.is_some();
    if !explicitly_targeted {
        let context = std::env::var("TMUX").map_err(|_| {
            error(
                "unsupported_placement",
                "The inherited tmux server is unavailable.",
            )
        })?;
        let mut parts = context.rsplitn(3, ',');
        let _session_index = parts.next();
        let pid = parts.next();
        let socket = parts.next();
        if pid != Some(pane.server_pid.as_str()) || socket != Some(pane.socket.as_str()) {
            return Err(error(
                "stale_target",
                "The inherited tmux pane belongs to another server.",
            ));
        }
    }
    let resolved_target = if normalized.starts_with("new-window") {
        if explicitly_targeted && target.contains(':') && !target.ends_with(':') {
            return Err(error(
                "unsupported_placement",
                "New-window placement with a specific index cannot be pinned safely.",
            ));
        }
        format!("{}:", pane.session)
    } else {
        pane.pane.clone()
    };
    let placement = if explicitly_targeted {
        replace_target(&normalized, &resolved_target)?
    } else {
        format!("{normalized} -t {resolved_target}")
    };
    add_choice(
        &mut result,
        identity,
        action,
        "tmux",
        &pane.context,
        (
            "configured".into(),
            format!("Configured target: {}", pane.label),
            placement,
        ),
    );
    Ok(result)
}

//! Decides how much background work this instance should do. Under tmux the
//! verdict combines pane visibility with recent client-wide activity; under
//! Rex and Herdr desktop, backend visibility keeps visible unfocused panes
//! `Awake` and drops hidden panes to `DeepSleep`; without a visibility probe
//! (when `sleep_when_hidden` is on), an input-idle probe in `tui.rs` drives
//! the state from input events alone, escalating idle straight to `DeepSleep`
//! since idleness is the only signal available there. Probe or parse failure
//! fails open to `Awake`.
use std::time::Duration;
/// How much background work the instance should do right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum PowerState {
    /// Pane visible and the user recently typed in the session: full polling.
    Awake,
    /// Pane visible but the session has been input-idle: no periodic polls or
    /// fetches, but filesystem-watcher refreshes still land so the display
    /// stays current when repos actually change.
    Doze,
    /// Pane hidden (detached session, background window, or zoomed away):
    /// nothing runs; one refresh fires on wake.
    DeepSleep,
}

/// tmux format string for [`parse_power_state`]:
/// `session_attached,window_active,pane_active,window_zoomed_flag,client_activity`.
pub(crate) const PROBE_FORMAT: &str =
    "#{session_attached},#{window_active},#{pane_active},#{window_zoomed_flag},#{client_activity}";

/// How long one probe may run before we kill it. A healthy tmux answers in
/// milliseconds; a wedged socket must not pile up stuck blocking threads.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// One `tmux display-message` roundtrip for `pane`. `None` when tmux is
/// absent, errors, or hangs past [`PROBE_TIMEOUT`] (the hung process is
/// killed). Blocking — call from `spawn_blocking`.
pub(crate) fn probe(pane: &str) -> Option<String> {
    use std::io::Read;
    use wait_timeout::ChildExt;

    let mut child = std::process::Command::new("tmux")
        .args(["display-message", "-p", "-t", pane, PROBE_FORMAT])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    match child.wait_timeout(PROBE_TIMEOUT) {
        Ok(Some(status)) if status.success() => {
            let mut out = String::new();
            child.stdout.take()?.read_to_string(&mut out).ok()?;
            Some(out.trim().to_string())
        }
        Ok(Some(_)) | Err(_) => None,
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// Interpret one probe output line. `now_epoch` is the current UNIX time in
/// seconds; `doze_after` is how long the session may go without input before a
/// visible pane drops to [`PowerState::Doze`]. `None` only when the four
/// server-side fields are malformed — the caller must fail open to `Awake` so
/// a tmux quirk never freezes the UI.
///
/// `client_activity` is client-scoped: with no client attached anywhere on
/// the server (the terminal app was quit) tmux expands it to empty. So the
/// visibility verdict must come first, from the server-side fields alone —
/// an invisible pane deep-sleeps no matter what the activity field holds,
/// and a visible pane with an unreadable activity stays awake.
pub(crate) fn parse_power_state(
    output: &str,
    now_epoch: u64,
    doze_after: Duration,
) -> Option<PowerState> {
    let mut fields = output.trim().split(',');
    let mut next = || fields.next()?.trim().parse::<u64>().ok();
    let session_attached = next()?;
    let window_active = next()?;
    let pane_active = next()?;
    let window_zoomed = next()?;

    let zoomed_away = window_zoomed == 1 && pane_active == 0;
    let visible = session_attached >= 1 && window_active == 1 && !zoomed_away;
    if !visible {
        return Some(PowerState::DeepSleep);
    }
    let idle = match next() {
        Some(client_activity) => now_epoch.saturating_sub(client_activity) >= doze_after.as_secs(),
        None => false,
    };
    Some(if idle {
        PowerState::Doze
    } else {
        PowerState::Awake
    })
}

/// Visibility verdict for backends (Rex, Herdr desktop) that expose pane/tab
/// visibility without a server-side client-activity clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackendVisibility {
    /// The pane is currently displayed in an active window/tab/space.
    Visible,
    /// The pane is hidden behind another tab/window/space, zoomed sibling, or detached.
    Hidden,
}

/// Evaluate whether `block_id` is currently visible in a parsed Rex session.
pub(crate) fn rex_visibility(
    session: &crate::session::backends::rex::parse::SessionInspect,
    block_id: &str,
) -> BackendVisibility {
    if !session.has_interactive_client {
        return BackendVisibility::Hidden;
    }
    let Some(window) = session
        .windows
        .iter()
        .find(|w| w.blocks.iter().any(|b| b.block_id == block_id))
    else {
        return BackendVisibility::Hidden;
    };
    if session.active_window_id.as_deref() != Some(window.window_id.as_str()) {
        return BackendVisibility::Hidden;
    }
    if window
        .zoomed_block_id
        .as_deref()
        .is_some_and(|zoomed| zoomed != block_id)
    {
        return BackendVisibility::Hidden;
    }
    BackendVisibility::Visible
}

/// Probe Rex visibility with a 2s timeout (`None` fails open to visible).
pub(crate) fn probe_rex(session_id: &str, block_id: &str) -> Option<BackendVisibility> {
    let output = run_bounded_probe(
        "rex",
        &[
            "--autostart=false",
            "session",
            "inspect",
            session_id,
            "--json",
        ],
    )?;
    let inspected = crate::session::backends::rex::parse::parse_session_inspect(&output).ok()?;
    Some(rex_visibility(&inspected, block_id))
}

/// Probe Rex visibility for `block_id`, lazily resolving and caching its
/// session id so startup does not block on a subprocess.
pub(crate) fn probe_rex_block(
    cached_session: &std::sync::Mutex<Option<String>>,
    block_id: &str,
) -> Option<BackendVisibility> {
    let cached = cached_session.lock().ok().and_then(|g| g.clone());
    if let Some(session_id) = cached
        && let Some(vis) = probe_rex(&session_id, block_id)
    {
        return Some(vis);
    }
    let ctx = crate::session::backends::rex::probe_detect_context()
        .ok()
        .flatten()?;
    if ctx.block_id != block_id {
        return None;
    }
    if let Ok(mut guard) = cached_session.lock() {
        *guard = Some(ctx.session_id.clone());
    }
    probe_rex(&ctx.session_id, block_id)
}

/// Parse `herdr-app ls` JSON for active space/tab flags around `terminal_id`.
/// Returns `None` when active flags are absent or malformed (caller fails open).
pub(crate) fn parse_herdr_app_visibility(
    bytes: &[u8],
    terminal_id: &str,
) -> Option<BackendVisibility> {
    #[derive(serde::Deserialize)]
    struct Pane {
        terminal: String,
    }
    #[derive(serde::Deserialize)]
    struct Tab {
        #[serde(default)]
        active: Option<bool>,
        #[serde(default)]
        terminals: Vec<Pane>,
    }
    #[derive(serde::Deserialize)]
    struct Space {
        #[serde(default)]
        active: Option<bool>,
        #[serde(default)]
        tabs: Vec<Tab>,
    }
    #[derive(serde::Deserialize)]
    struct Layout {
        spaces: Vec<Space>,
    }
    let layout: Layout = serde_json::from_slice(bytes).ok()?;
    for space in &layout.spaces {
        for tab in &space.tabs {
            if tab.terminals.iter().any(|p| p.terminal == terminal_id) {
                return match (space.active, tab.active) {
                    (Some(false), _) | (_, Some(false)) => Some(BackendVisibility::Hidden),
                    (Some(true), Some(true)) => Some(BackendVisibility::Visible),
                    _ => None,
                };
            }
        }
    }
    None
}

/// Probe Herdr desktop visibility with a 2s timeout (`None` fails open).
pub(crate) fn probe_herdr_app(terminal_id: &str) -> Option<BackendVisibility> {
    let output = run_bounded_probe("herdr-app", &["ls"])?;
    parse_herdr_app_visibility(&output, terminal_id)
}

fn run_bounded_probe(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    let output = crate::session::liveness::probe_output(&mut cmd, PROBE_TIMEOUT).ok()?;
    output.status.success().then_some(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOZE: Duration = Duration::from_secs(120);
    const NOW: u64 = 10_000;

    #[test]
    fn visible_with_recent_input_is_awake() {
        let s = parse_power_state("1,1,1,0,9990", NOW, DOZE);
        assert_eq!(s, Some(PowerState::Awake));
    }

    #[test]
    fn visible_but_input_idle_dozes() {
        // Last input exactly at the threshold counts as idle.
        let s = parse_power_state("1,1,0,0,9880", NOW, DOZE);
        assert_eq!(s, Some(PowerState::Doze));
    }

    #[test]
    fn detached_session_deep_sleeps_even_with_recent_input() {
        let s = parse_power_state("0,1,1,0,9999", NOW, DOZE);
        assert_eq!(s, Some(PowerState::DeepSleep));
    }

    #[test]
    fn background_window_deep_sleeps() {
        let s = parse_power_state("1,0,1,0,9999", NOW, DOZE);
        assert_eq!(s, Some(PowerState::DeepSleep));
    }

    #[test]
    fn zoomed_sibling_pane_hides_us() {
        // Window is current but another pane is zoomed over ours.
        let s = parse_power_state("1,1,0,1,9999", NOW, DOZE);
        assert_eq!(s, Some(PowerState::DeepSleep));
    }

    #[test]
    fn zoomed_self_stays_awake() {
        let s = parse_power_state("1,1,1,1,9999", NOW, DOZE);
        assert_eq!(s, Some(PowerState::Awake));
    }

    #[test]
    fn multiple_attached_clients_count_as_attached() {
        let s = parse_power_state("2,1,1,0,9999", NOW, DOZE);
        assert_eq!(s, Some(PowerState::Awake));
    }

    #[test]
    fn clock_skew_ahead_of_now_is_not_idle() {
        // client_activity in the future (clock skew) must not underflow.
        let s = parse_power_state("1,1,1,0,10500", NOW, DOZE);
        assert_eq!(s, Some(PowerState::Awake));
    }

    #[test]
    fn no_clients_anywhere_still_deep_sleeps() {
        // With zero clients on the server (terminal app quit), tmux expands
        // the client-scoped activity field to empty. The visibility verdict
        // must not depend on it.
        assert_eq!(
            parse_power_state("0,1,0,0,", NOW, DOZE),
            Some(PowerState::DeepSleep)
        );
    }

    #[test]
    fn visible_with_unreadable_activity_stays_awake() {
        // Fail open: never doze off the back of a field we could not read.
        assert_eq!(
            parse_power_state("1,1,1,0,", NOW, DOZE),
            Some(PowerState::Awake)
        );
        assert_eq!(
            parse_power_state("1,1,1,0", NOW, DOZE),
            Some(PowerState::Awake)
        );
    }

    #[test]
    fn garbage_server_fields_fail_open_to_none() {
        assert_eq!(parse_power_state("", NOW, DOZE), None);
        assert_eq!(parse_power_state("no tmux server", NOW, DOZE), None);
        assert_eq!(parse_power_state("1,x,1,0,9999", NOW, DOZE), None);
        assert_eq!(parse_power_state("1,1", NOW, DOZE), None);
    }

    #[test]
    fn rex_visibility_tracks_clients_active_window_and_zoom() {
        use crate::session::backends::rex::parse::parse_session_inspect;

        let visible = parse_session_inspect(
            br#"{
                "session_id": "s1",
                "active_window_id": "w1",
                "windows": [{
                    "window_id": "w1",
                    "layers": [{"blocks": [
                        {"block_id": "b1", "creator_name": "com.superlogical.terminal", "host_id": "h1"},
                        {"block_id": "b2", "creator_name": "com.superlogical.terminal", "host_id": "h1"}
                    ]}]
                }],
                "clients": [{"info": {"kind": "gui"}, "connection_state": "connected"}]
            }"#,
        )
        .unwrap();
        assert_eq!(rex_visibility(&visible, "b1"), BackendVisibility::Visible);

        // Background window hides the block.
        let mut bg = visible.clone();
        bg.active_window_id = Some("w2".into());
        assert_eq!(rex_visibility(&bg, "b1"), BackendVisibility::Hidden);

        // Zoomed sibling hides us; zoomed self stays visible.
        let mut zoomed = visible.clone();
        zoomed.windows[0].zoomed_block_id = Some("b2".into());
        assert_eq!(rex_visibility(&zoomed, "b1"), BackendVisibility::Hidden);
        assert_eq!(rex_visibility(&zoomed, "b2"), BackendVisibility::Visible);

        // Detached (no interactive client) hides us.
        let mut detached = visible;
        detached.has_interactive_client = false;
        assert_eq!(rex_visibility(&detached, "b1"), BackendVisibility::Hidden);
    }

    #[test]
    fn herdr_app_visibility_reads_active_space_and_tab_flags_and_fails_open() {
        let json = br#"{
            "spaces": [
                {
                    "id": "sp1",
                    "active": true,
                    "tabs": [
                        {"id": "tab1", "active": true, "terminals": [{"terminal": "t1"}]},
                        {"id": "tab2", "active": false, "terminals": [{"terminal": "t2"}]}
                    ]
                },
                {
                    "id": "sp2",
                    "active": false,
                    "tabs": [
                        {"id": "tab3", "active": true, "terminals": [{"terminal": "t3"}]}
                    ]
                }
            ]
        }"#;
        assert_eq!(
            parse_herdr_app_visibility(json, "t1"),
            Some(BackendVisibility::Visible)
        );
        assert_eq!(
            parse_herdr_app_visibility(json, "t2"),
            Some(BackendVisibility::Hidden)
        );
        assert_eq!(
            parse_herdr_app_visibility(json, "t3"),
            Some(BackendVisibility::Hidden)
        );
        // Older layouts without `active` flags fail open to None.
        let legacy =
            br#"{"spaces":[{"id":"sp1","tabs":[{"id":"tab1","terminals":[{"terminal":"t1"}]}]}]}"#;
        assert_eq!(parse_herdr_app_visibility(legacy, "t1"), None);
    }
}

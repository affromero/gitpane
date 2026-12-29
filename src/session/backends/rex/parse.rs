//! Pure JSON parsers and command/placement builders for Rex (`rex 1.0+`).

use std::path::PathBuf;

use serde::Deserialize;

use crate::i18n::t;
use crate::session::backends::types::{AgentStatus, clean_single_line};
use crate::session::launcher;

/// Maximum number of local terminal blocks queried per liveness poll.
pub(crate) const MAX_BLOCKS: usize = 128;

/// Verified local Rex calling context pinned into bridge tokens and launches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RexContext {
    pub(crate) instance_id: String,
    pub(crate) host_id: String,
    pub(crate) session_id: String,
    pub(crate) window_id: String,
    pub(crate) block_id: String,
}

impl RexContext {
    pub(crate) fn identity_string(&self) -> String {
        format!(
            "{}\0{}\0{}\0{}\0{}",
            self.instance_id, self.host_id, self.session_id, self.window_id, self.block_id
        )
    }
}

/// Output of `rex --autostart=false api call server.status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServerStatus {
    pub(crate) instance_id: String,
    pub(crate) host_id: String,
}

/// One session entry from `rex --autostart=false ls --json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionSummary {
    pub(crate) session_id: String,
    pub(crate) label: Option<String>,
}

/// One window inside `rex --autostart=false session inspect <id> --json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowInspect {
    pub(crate) window_id: String,
    pub(crate) label: Option<String>,
    pub(crate) focused_block_id: Option<String>,
    pub(crate) zoomed_block_id: Option<String>,
    pub(crate) blocks: Vec<BlockInfo>,
}

/// Parsed `rex --autostart=false session inspect <id> --json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionInspect {
    pub(crate) session_id: String,
    pub(crate) label: Option<String>,
    pub(crate) active_window_id: Option<String>,
    pub(crate) windows: Vec<WindowInspect>,
    /// True when at least one non-CLI interactive client is attached.
    pub(crate) has_interactive_client: bool,
}

/// One placed block extracted from `session inspect`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BlockInfo {
    pub(crate) session_id: String,
    pub(crate) session_label: Option<String>,
    pub(crate) window_id: String,
    pub(crate) window_label: Option<String>,
    pub(crate) block_id: String,
    pub(crate) block_label: Option<String>,
    pub(crate) creator_name: String,
    pub(crate) host_id: String,
}

impl BlockInfo {
    pub(crate) fn is_local_terminal(&self, local_host_id: &str) -> bool {
        self.creator_name == "com.superlogical.terminal" && self.host_id == local_host_id
    }

    /// Concise human-readable label (`session / window` or `session / block`).
    pub(crate) fn display_label(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if let Some(session) = clean_single_line(self.session_label.as_deref(), 48) {
            parts.push(session);
        }
        if let Some(window) = clean_single_line(self.window_label.as_deref(), 48)
            && !window.starts_with("Window ")
        {
            parts.push(window);
        }
        if let Some(block) = clean_single_line(self.block_label.as_deref(), 48)
            && block != "shell"
            && parts.last().map(String::as_str) != Some(block.as_str())
        {
            parts.push(block);
        }
        if parts.is_empty() {
            clean_single_line(self.window_label.as_deref(), 48)
        } else {
            Some(parts.join(" / "))
        }
    }
}

/// Parsed `rex --autostart=false block call -b <id> process`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProcessInfo {
    pub(crate) child_pid: Option<u32>,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) foreground_name: Option<String>,
}

/// Parsed `rex --autostart=false block call -b <id> format`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FormatReply {
    pub(crate) content: String,
    pub(crate) id: Option<u64>,
    pub(crate) total: Option<u64>,
}

/// Validate a Rex ID (`block:...`, `session:...`, `window:...`, or short label)
/// before passing it as a CLI argument.
pub(crate) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('-')
        && !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == ';')
}

pub(crate) fn parse_server_status(bytes: &[u8]) -> Result<ServerStatus, String> {
    #[derive(Deserialize)]
    struct Raw {
        instance_id: String,
        host_id: String,
    }
    let raw: Raw =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid Rex server.status: {e}"))?;
    if !valid_id(&raw.instance_id) || !valid_id(&raw.host_id) {
        return Err("Rex server.status missing valid instance_id or host_id".into());
    }
    Ok(ServerStatus {
        instance_id: raw.instance_id,
        host_id: raw.host_id,
    })
}

pub(crate) fn parse_sessions(bytes: &[u8]) -> Result<Vec<SessionSummary>, String> {
    #[derive(Deserialize)]
    struct RawSession {
        session_id: String,
        #[serde(default)]
        label: Option<String>,
    }
    #[derive(Deserialize)]
    struct Envelope {
        sessions: Vec<RawSession>,
    }
    let env: Envelope =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid Rex session list: {e}"))?;
    Ok(env
        .sessions
        .into_iter()
        .filter(|s| valid_id(&s.session_id))
        .map(|s| SessionSummary {
            session_id: s.session_id,
            label: s.label.filter(|l| !l.trim().is_empty()),
        })
        .collect())
}

pub(crate) fn parse_session_inspect(bytes: &[u8]) -> Result<SessionInspect, String> {
    #[derive(Deserialize)]
    struct RawBlock {
        block_id: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        creator_name: String,
        #[serde(default)]
        host_id: String,
    }
    #[derive(Deserialize)]
    struct RawLayer {
        #[serde(default)]
        blocks: Vec<RawBlock>,
    }
    #[derive(Deserialize)]
    struct RawWindow {
        window_id: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        focused_block_id: Option<String>,
        #[serde(default)]
        zoomed_block_id: Option<String>,
        #[serde(default)]
        layers: Vec<RawLayer>,
    }
    #[derive(Deserialize)]
    struct RawClientInfo {
        #[serde(default)]
        kind: String,
    }
    #[derive(Deserialize)]
    struct RawClient {
        #[serde(default)]
        info: Option<RawClientInfo>,
        #[serde(default)]
        connection_state: Option<String>,
    }
    #[derive(Deserialize)]
    struct RawSession {
        session_id: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        active_window_id: Option<String>,
        #[serde(default)]
        windows: Vec<RawWindow>,
        #[serde(default)]
        clients: Vec<RawClient>,
    }

    let raw: RawSession =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid Rex session inspect: {e}"))?;
    if !valid_id(&raw.session_id) {
        return Err("Rex session inspect returned an invalid session_id".into());
    }
    let session_label = raw.label.filter(|l| !l.trim().is_empty());
    let has_interactive_client = raw.clients.iter().any(|client| {
        let connected = client
            .connection_state
            .as_deref()
            .is_none_or(|state| state == "connected");
        let is_cli = client
            .info
            .as_ref()
            .is_some_and(|info| info.kind.eq_ignore_ascii_case("cli"));
        connected && !is_cli
    });
    let mut windows = Vec::with_capacity(raw.windows.len());
    for window in raw.windows {
        if !valid_id(&window.window_id) {
            continue;
        }
        let window_label = window.label.filter(|l| !l.trim().is_empty());
        let mut blocks = Vec::new();
        for layer in window.layers {
            for block in layer.blocks {
                if !valid_id(&block.block_id) {
                    continue;
                }
                blocks.push(BlockInfo {
                    session_id: raw.session_id.clone(),
                    session_label: session_label.clone(),
                    window_id: window.window_id.clone(),
                    window_label: window_label.clone(),
                    block_id: block.block_id,
                    block_label: block.label.filter(|l| !l.trim().is_empty()),
                    creator_name: block.creator_name,
                    host_id: block.host_id,
                });
            }
        }
        windows.push(WindowInspect {
            window_id: window.window_id,
            label: window_label,
            focused_block_id: window.focused_block_id.filter(|id| valid_id(id)),
            zoomed_block_id: window.zoomed_block_id.filter(|id| valid_id(id)),
            blocks,
        });
    }
    Ok(SessionInspect {
        session_id: raw.session_id,
        label: session_label,
        active_window_id: raw.active_window_id.filter(|id| valid_id(id)),
        windows,
        has_interactive_client,
    })
}

#[derive(Deserialize)]
pub(super) struct RawProcessEntry {
    #[serde(default)]
    pub(super) pid: Option<u32>,
    #[serde(default)]
    pub(super) cwd: Option<String>,
    #[serde(default)]
    pub(super) name: Option<String>,
}

/// Shared cwd and foreground process extraction used by both `block call process`
/// snapshots and real-time `process_changed` events so both paths follow one rule.
pub(super) fn extract_process_fields(
    foreground: Option<&RawProcessEntry>,
    child: Option<&RawProcessEntry>,
) -> (Option<PathBuf>, Option<String>) {
    let cwd = foreground
        .and_then(|p| p.cwd.as_deref())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            child
                .and_then(|p| p.cwd.as_deref())
                .filter(|s| !s.is_empty())
        })
        .map(PathBuf::from);
    let foreground_name = foreground
        .and_then(|p| clean_single_line(p.name.as_deref(), 48))
        .or_else(|| child.and_then(|p| clean_single_line(p.name.as_deref(), 48)));
    (cwd, foreground_name)
}

pub(crate) fn parse_process(bytes: &[u8]) -> Result<ProcessInfo, String> {
    #[derive(Deserialize)]
    struct Raw {
        #[serde(default)]
        child: Option<RawProcessEntry>,
        #[serde(default)]
        foreground: Option<RawProcessEntry>,
    }
    let raw: Raw =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid Rex process response: {e}"))?;
    let (cwd, foreground_name) =
        extract_process_fields(raw.foreground.as_ref(), raw.child.as_ref());
    let child_pid = raw.child.and_then(|p| p.pid).filter(|pid| *pid > 0);
    Ok(ProcessInfo {
        child_pid,
        cwd,
        foreground_name,
    })
}

pub(crate) fn parse_format_reply(bytes: &[u8]) -> Result<FormatReply, String> {
    #[derive(Deserialize)]
    struct Raw {
        content: String,
        #[serde(default)]
        id: Option<u64>,
        #[serde(default)]
        total: Option<u64>,
    }
    let raw: Raw =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid Rex format response: {e}"))?;
    Ok(FormatReply {
        content: raw.content,
        id: raw.id,
        total: raw.total,
    })
}

pub(crate) fn parse_blob_read_reply(bytes: &[u8]) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Raw {
        data: String,
    }
    let raw: Raw = serde_json::from_slice(bytes)
        .map_err(|e| format!("invalid Rex blob_read response: {e}"))?;
    Ok(raw.data)
}

pub(crate) fn parse_program_status(bytes: &[u8]) -> Result<Option<AgentStatus>, String> {
    #[derive(Deserialize)]
    struct Record {
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        effective_app: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        msg: Option<String>,
        #[serde(default)]
        progress: Option<u8>,
    }
    #[derive(Deserialize)]
    struct Raw {
        #[serde(default)]
        records: Vec<Record>,
    }
    let raw: Raw = serde_json::from_slice(bytes)
        .map_err(|e| format!("invalid Rex program_status response: {e}"))?;
    let mut best: Option<AgentStatus> = None;
    for rec in raw.records {
        let Some(state) = rec.state.as_deref() else {
            continue;
        };
        let app = rec
            .effective_app
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(rec.app.as_deref());
        let Some(status) = AgentStatus::from_osc7501(
            state,
            rec.kind.as_deref(),
            app,
            rec.title.as_deref(),
            rec.msg.as_deref(),
            rec.progress,
        ) else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some(current) => status.state.priority() > current.state.priority(),
        };
        if replace {
            best = Some(status);
        }
    }
    Ok(best)
}

/// Build the argv for a Rex launch. Always passes `--autostart=false`, and
/// passes `--shell=none -- sh -c <cmd>` when running a shell command so
/// non-POSIX login shells (`fish`, `nu`, `csh`) never mangle quoted arguments.
pub(crate) fn build_launch_argv(
    placement: &str,
    dir: &str,
    command: Option<&str>,
    context: Option<&RexContext>,
) -> Result<Vec<String>, String> {
    let normalized = launcher::normalize_placement_str(placement);
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    let Some(&head) = tokens.first() else {
        return Err("empty Rex placement".into());
    };
    let mut argv = vec!["rex".to_string(), "--autostart=false".to_string()];
    match head {
        "split-window" => {
            let mut direction = "right";
            let mut target: Option<&str> = None;
            let mut extra = Vec::new();
            let mut i = 1;
            while i < tokens.len() {
                match tokens[i] {
                    "-h" => direction = "right",
                    "-v" => direction = "below",
                    "-t" => {
                        let Some(val) = tokens.get(i + 1).copied() else {
                            return Err("placement '-t' needs a Rex block target".into());
                        };
                        if !valid_id(val) {
                            return Err(format!("invalid Rex block target '{val}'"));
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
                    "placement flags {extra:?} are not supported under Rex (use -h, -v, -t <block-id>)"
                ));
            }
            argv.push("split".into());
            argv.push(format!("--split={direction}"));
            if let Some(block) = target.or_else(|| context.map(|c| c.block_id.as_str())) {
                argv.push("-b".into());
                argv.push(block.into());
            }
            argv.push("-c".into());
            argv.push(dir.into());
            argv.push("--focus=false".into());
        }
        "new-window" => {
            let mut target_session: Option<&str> = None;
            let mut extra = Vec::new();
            let mut i = 1;
            while i < tokens.len() {
                match tokens[i] {
                    "-t" => {
                        let Some(val) = tokens.get(i + 1).copied() else {
                            return Err("placement '-t' needs a Rex session target".into());
                        };
                        if !valid_id(val) {
                            return Err(format!("invalid Rex session target '{val}'"));
                        }
                        target_session = Some(val);
                        i += 1;
                    }
                    other => extra.push(other),
                }
                i += 1;
            }
            if !extra.is_empty() {
                return Err(format!(
                    "placement flags {extra:?} are not supported for new-window under Rex"
                ));
            }
            argv.push("window".into());
            argv.push("new".into());
            if let Some(session) = target_session.or_else(|| context.map(|c| c.session_id.as_str()))
            {
                argv.push("-s".into());
                argv.push(session.into());
            }
            argv.push("-c".into());
            argv.push(dir.into());
            argv.push("--focus=false".into());
        }
        "new-session" => {
            if tokens.len() > 1 {
                return Err("placement 'new-session' takes no flags under Rex".into());
            }
            argv.push("new".into());
            argv.push("-c".into());
            argv.push(dir.into());
        }
        other => return Err(format!("invalid placement '{other}' under Rex")),
    }
    if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
        argv.push("--shell=none".into());
        argv.push("--".into());
        argv.push("sh".into());
        argv.push("-c".into());
        argv.push(cmd.into());
    }
    Ok(argv)
}

pub(crate) fn build_focus_argv(block_id: &str) -> Result<Vec<String>, String> {
    if !valid_id(block_id) {
        return Err(format!("invalid Rex block id '{block_id}'"));
    }
    Ok(vec![
        "rex".into(),
        "--autostart=false".into(),
        "block".into(),
        "focus".into(),
        block_id.into(),
    ])
}

/// Resolve the Rex block ID that should be treated as focused for GitPane's
/// live activity and repo auto-follow.
///
/// When GitPane is inside a Rex window that has peer terminal blocks (such as
/// a shell or 2x2 agent grid beside GitPane in the same tab), tracks that
/// window's `focused_block_id` so multiple tabs with their own GitPane do not
/// interfere with each other. When GitPane runs alone in a dedicated tab or
/// outside Rex, tracks the `focused_block_id` of the session's active window.
pub(crate) fn resolve_focused_block_id(
    sessions: &[SessionInspect],
    local_host_id: &str,
    own_block_id: Option<&str>,
) -> Option<String> {
    fn active_window_focused(session: &SessionInspect) -> Option<String> {
        let active = session
            .active_window_id
            .as_deref()
            .and_then(|wid| session.windows.iter().find(|w| w.window_id == wid))
            .or_else(|| session.windows.first())?;
        active.focused_block_id.clone()
    }

    if let Some(own_id) = own_block_id {
        for session in sessions {
            for window in &session.windows {
                let contains_own = window
                    .blocks
                    .iter()
                    .any(|b| b.block_id == own_id && b.is_local_terminal(local_host_id));
                if !contains_own {
                    continue;
                }
                let has_peer_terminal = window
                    .blocks
                    .iter()
                    .any(|b| b.block_id != own_id && b.is_local_terminal(local_host_id));
                if has_peer_terminal {
                    return window.focused_block_id.clone();
                }
                return active_window_focused(session);
            }
        }
        // When GitPane knows its own block ID but it is not present in the
        // inspected sessions, avoid latching onto an unrelated session.
        return None;
    }

    sessions
        .iter()
        .find(|s| s.has_interactive_client)
        .or_else(|| sessions.first())
        .and_then(active_window_focused)
}

/// Build picker choices from inspected sessions and local terminal blocks.
pub(crate) fn build_placement_choices(
    blocks: &[BlockInfo],
    current_session_id: Option<&str>,
) -> Vec<(String, String)> {
    let mut choices = Vec::new();
    let new_window = match current_session_id {
        Some(sid) => format!("new-window -t {sid}"),
        None => "new-window".into(),
    };
    choices.push((t!("placement.new_window").into(), new_window));
    choices.push((t!("placement.new_session").into(), "new-session".into()));
    for block in blocks {
        let label = block
            .display_label()
            .unwrap_or_else(|| block.block_id.clone());
        choices.push((
            t!("placement.right_of", target = label),
            format!("split-window -h -t {}", block.block_id),
        ));
        choices.push((
            t!("placement.below", target = label),
            format!("split-window -v -t {}", block.block_id),
        ));
    }
    choices
}

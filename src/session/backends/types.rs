//! Shared types for live multiplexer panes, OSC 7501 agent status, and focus
//! outcomes across all session backends.

use std::fmt;
use std::path::PathBuf;

use crate::i18n::t;

/// Operational state reported by a running program or coding agent (OSC 7501
/// Program Status Protocol and equivalent native backend statuses).
///
/// Ordered from highest to lowest human-attention priority so a repository or
/// worktree with several live panes surfaces the most urgent state first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AgentState {
    /// Waiting on user input (permission prompt, question, or authentication).
    Blocked,
    /// Program or agent turn failed.
    Error,
    /// Actively executing a turn or long-running task.
    Working,
    /// Finished a turn and ready for review or follow-up.
    Done,
    /// Present and idle at its prompt.
    Idle,
}

impl AgentState {
    /// Severity rank used when aggregating multiple panes in one repository.
    /// Higher values take precedence.
    pub(crate) const fn priority(self) -> u8 {
        match self {
            Self::Blocked => 5,
            Self::Error => 4,
            Self::Working => 3,
            Self::Done => 2,
            Self::Idle => 1,
        }
    }

    /// Whether this state warrants human attention when cycling with `A`.
    pub(crate) const fn needs_attention(self) -> bool {
        matches!(self, Self::Blocked | Self::Error | Self::Done)
    }

    /// Wire name serialized into the VS Code bridge and shown in status tags.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Error => "error",
            Self::Working => "working",
            Self::Done => "done",
            Self::Idle => "idle",
        }
    }

    /// Display caption; [`Self::as_str`] stays the wire value.
    pub(crate) fn caption(self) -> &'static str {
        match self {
            Self::Blocked => t!("session.state_blocked"),
            Self::Error => t!("session.state_error"),
            Self::Working => t!("session.state_working"),
            Self::Done => t!("session.state_done"),
            Self::Idle => t!("session.state_idle"),
        }
    }

    /// Parse an OSC 7501 or Orca/Herdr/Rex state word.
    ///
    /// Per the OSC 7501 specification, unrecognized values fall back to `Idle`
    /// only when parsing a known report; callers pass non-empty state strings.
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "blocked" | "waiting" => Some(Self::Blocked),
            "error" | "failed" => Some(Self::Error),
            "working" => Some(Self::Working),
            "done" | "finished" => Some(Self::Done),
            "idle" => Some(Self::Idle),
            _ => None,
        }
    }
}

/// Optional sub-kind for [`AgentState::Blocked`] (OSC 7501 `kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AgentBlockedKind {
    Permission,
    Question,
    Auth,
}

impl AgentBlockedKind {
    fn caption(self) -> &'static str {
        match self {
            Self::Permission => t!("session.kind_permission"),
            Self::Question => t!("session.kind_question"),
            Self::Auth => t!("session.kind_auth"),
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "permission" => Some(Self::Permission),
            "question" => Some(Self::Question),
            "auth" => Some(Self::Auth),
            _ => None,
        }
    }
}

/// Structured status reported by a program inside a live multiplexer pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AgentStatus {
    pub(crate) state: AgentState,
    pub(crate) kind: Option<AgentBlockedKind>,
    pub(crate) app: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) progress: Option<u8>,
}

impl AgentStatus {
    /// Build an [`AgentStatus`] from raw OSC 7501 fields, sanitizing display
    /// text to a single clean line.
    pub(crate) fn from_osc7501(
        state: &str,
        kind: Option<&str>,
        app: Option<&str>,
        title: Option<&str>,
        message: Option<&str>,
        progress: Option<u8>,
    ) -> Option<Self> {
        let state = AgentState::parse(state)?;
        let kind = if state == AgentState::Blocked {
            kind.and_then(AgentBlockedKind::parse)
        } else {
            None
        };
        let progress = if matches!(state, AgentState::Working | AgentState::Blocked) {
            progress.filter(|value| *value <= 100)
        } else {
            None
        };
        Some(Self {
            state,
            kind,
            app: clean_single_line(app, 64),
            title: clean_single_line(title, 80),
            message: clean_single_line(message, 140),
            progress,
        })
    }

    /// Short status tag such as `blocked: permission`, `working 60%`, or `done`.
    pub(crate) fn short_tag(&self) -> String {
        match (self.state, self.kind, self.progress) {
            (AgentState::Blocked, Some(kind), _) => {
                t!("session.tag_blocked_kind", kind = kind.caption())
            }
            (AgentState::Working, _, Some(pct)) => t!("session.tag_working_percent", percent = pct),
            (state, _, _) => state.caption().to_string(),
        }
    }
}

/// Strip control characters and collapse whitespace for safe single-line TUI
/// and QuickPick labels.
pub(crate) fn clean_single_line(raw: Option<&str>, max_chars: usize) -> Option<String> {
    let raw = raw?;
    let mut out = String::new();
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        out.push(ch);
        prev_space = false;
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return None;
    }
    let count = trimmed.chars().count();
    if count <= max_chars {
        Some(trimmed.to_string())
    } else {
        let kept: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        Some(format!("{kept}…"))
    }
}

/// One live pane, tab, block, or terminal reported by a session backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LivePane {
    /// Backend-specific target handle used by focus/goto (`session_name`,
    /// `tab_id`, `t7`, `block:...`, `term_...`).
    pub(crate) handle: String,
    /// Canonicalized local directory of the pane's foreground process (or label
    /// cwd when foreground inspection is unavailable).
    pub(crate) cwd: PathBuf,
    /// Optional human-readable name (e.g. `space / tab`, `session / window`, or
    /// pane title) shown alongside the handle in pickers and menus.
    pub(crate) label: Option<String>,
    /// Optional agent/program status reported by OSC 7501 or native telemetry.
    pub(crate) status: Option<AgentStatus>,
    /// True when this pane is currently focused in the user's active
    /// multiplexer window (or GitPane's own window).
    pub(crate) focused: bool,
}

impl LivePane {
    /// Construct a plain live pane with no extra label or agent status.
    pub(crate) fn simple(handle: impl Into<String>, cwd: PathBuf) -> Self {
        Self {
            handle: handle.into(),
            cwd,
            label: None,
            status: None,
            focused: false,
        }
    }

    /// Format a readable row for the `G` picker or VS Code QuickPick.
    pub(crate) fn format_picker_label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(status) = &self.status {
            let lead = match &status.app {
                Some(app) => format!("{app} [{}]", status.short_tag()),
                None => format!("[{}]", status.short_tag()),
            };
            parts.push(lead);
            if let Some(detail) = status.message.as_deref().or(status.title.as_deref()) {
                parts.push(detail.to_string());
            }
        }
        if let Some(label) = self.label.as_deref().filter(|l| *l != self.handle) {
            parts.push(label.to_string());
        }
        if parts.is_empty() {
            self.handle.clone()
        } else {
            format!("{} ({})", parts.join(" · "), self.handle)
        }
    }
}

/// Aggregated live-pane summary for a single repository or worktree row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LiveSummary {
    /// Highest-priority reported agent state across matching panes, or `None`
    /// when all matching panes are plain shells without reported status.
    pub(crate) state: Option<AgentState>,
    /// Number of matching live panes under this path.
    pub(crate) count: usize,
    /// Program/agent name from the winning status pane, when available.
    pub(crate) app: Option<String>,
    /// Short status detail from the winning status pane, when available.
    pub(crate) message: Option<String>,
}

impl LiveSummary {
    /// Whether the highest-priority pane in this summary warrants attention.
    pub(crate) fn needs_attention(&self) -> bool {
        self.state.is_some_and(AgentState::needs_attention)
    }

    /// Combine matching panes into one summary, prioritizing urgent agent
    /// states (`Blocked > Error > Working > Done > Idle > plain`).
    pub(crate) fn from_panes<'a>(mut panes: impl Iterator<Item = &'a LivePane>) -> Option<Self> {
        let first = panes.next()?;
        let mut count = 1usize;
        let mut best: Option<&AgentStatus> = first.status.as_ref();
        for pane in panes {
            count += 1;
            if let Some(candidate) = pane.status.as_ref() {
                let replace = match best {
                    None => true,
                    Some(current) => candidate.state.priority() > current.state.priority(),
                };
                if replace {
                    best = Some(candidate);
                }
            }
        }
        Some(Self {
            state: best.map(|s| s.state),
            count,
            app: best.and_then(|s| s.app.clone()),
            message: best.and_then(|s| s.message.clone().or_else(|| s.title.clone())),
        })
    }
}

/// Typed outcome for session focus/goto operations so callers (such as the VS
/// Code bridge) can preserve exact error codes (`unsupported_placement`,
/// `session_error`, `outcome_unknown`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FocusError {
    /// Backend or configuration cannot focus a window/pane directly.
    Unsupported(String),
    /// Focus command failed cleanly before completing.
    Failed(String),
    /// Focus command started or timed out with an indeterminate outcome.
    Unknown(String),
}

impl fmt::Display for FocusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(msg) | Self::Failed(msg) | Self::Unknown(msg) => f.write_str(msg),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_state_priority_orders_blocked_above_error_working_done_idle() {
        assert!(AgentState::Blocked.priority() > AgentState::Error.priority());
        assert!(AgentState::Error.priority() > AgentState::Working.priority());
        assert!(AgentState::Working.priority() > AgentState::Done.priority());
        assert!(AgentState::Done.priority() > AgentState::Idle.priority());
    }

    #[test]
    fn osc7501_status_sanitizes_control_chars_and_gates_kind_and_progress() {
        let blocked = AgentStatus::from_osc7501(
            "blocked",
            Some("permission"),
            Some("claude-code"),
            None,
            Some("Allow\x1b[31m\nbash?\u{202e}"),
            Some(42),
        )
        .unwrap();
        assert_eq!(blocked.state, AgentState::Blocked);
        assert_eq!(blocked.kind, Some(AgentBlockedKind::Permission));
        assert_eq!(blocked.progress, Some(42));
        assert_eq!(blocked.message.as_deref(), Some("Allow [31m bash?"));
        assert_eq!(blocked.short_tag(), "blocked: permission");

        // Kind only applies to blocked; progress > 100 or on done is dropped.
        let done = AgentStatus::from_osc7501(
            "done",
            Some("permission"),
            Some("codex"),
            Some("Finished"),
            None,
            Some(50),
        )
        .unwrap();
        assert_eq!(done.kind, None);
        assert_eq!(done.progress, None);

        let working =
            AgentStatus::from_osc7501("working", None, None, None, None, Some(150)).unwrap();
        assert_eq!(working.progress, None);
    }

    #[test]
    fn live_summary_picks_highest_priority_pane_state() {
        let plain = LivePane::simple("p1", PathBuf::from("/repo"));
        let working = LivePane {
            handle: "p2".into(),
            cwd: PathBuf::from("/repo"),
            label: Some("work".into()),
            status: AgentStatus::from_osc7501("working", None, Some("codex"), None, None, None),
            focused: false,
        };
        let blocked = LivePane {
            handle: "p3".into(),
            cwd: PathBuf::from("/repo/sub"),
            label: None,
            status: AgentStatus::from_osc7501(
                "blocked",
                Some("question"),
                Some("claude-code"),
                None,
                Some("Run tests?"),
                None,
            ),
            focused: false,
        };
        let summary = LiveSummary::from_panes([&plain, &working, &blocked].into_iter()).unwrap();
        assert_eq!(summary.state, Some(AgentState::Blocked));
        assert_eq!(summary.count, 3);
        assert_eq!(summary.app.as_deref(), Some("claude-code"));
        assert_eq!(summary.message.as_deref(), Some("Run tests?"));
    }

    #[test]
    fn picker_label_includes_agent_status_detail_label_and_handle() {
        let pane = LivePane {
            handle: "t17".into(),
            cwd: PathBuf::from("/repo"),
            label: Some("main / agent".into()),
            status: AgentStatus::from_osc7501(
                "blocked",
                Some("permission"),
                Some("claude-code"),
                None,
                Some("Allow bash?"),
                None,
            ),
            focused: false,
        };
        assert_eq!(
            pane.format_picker_label(),
            "claude-code [blocked: permission] · Allow bash? · main / agent (t17)"
        );
        assert_eq!(
            LivePane::simple("work", PathBuf::from("/repo")).format_picker_label(),
            "work"
        );
    }
}

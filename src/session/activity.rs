//! Pure activity summarization for live multiplexer panes: extracts the
//! current human-readable goal, 1-2 live lines of terminal output, and a
//! compact or vertical ASCII progress diagram of completed, active, and
//! upcoming steps.

use std::path::PathBuf;

use crate::session::backends::{AgentState, LivePane};
use crate::tasks::{TaskItem, TaskReadiness};

/// Snapshot captured asynchronously from one live multiplexer pane.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PaneActivityProbe {
    /// Foreground process name (e.g. `antigravity`, `claude`, `cargo`, `zsh`).
    pub(crate) foreground_command: Option<String>,
    /// Plain-text tail of the pane's visible screen / recent scrollback.
    pub(crate) screen_tail: Option<String>,
}

/// Execution state of one step in an agent checklist or task pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StepState {
    Done,
    Current,
    Blocked,
    Pending,
}

impl StepState {
    pub(crate) const fn glyph(self) -> &'static str {
        match self {
            Self::Done => "\u{2713}",    // ✓
            Self::Current => "\u{25d0}", // ◐
            Self::Blocked => "\u{2298}", // ⊘
            Self::Pending => "\u{25cb}", // ○
        }
    }
}

/// One step in a done -> current -> next progress pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProgressStep {
    pub(crate) state: StepState,
    pub(crate) label: String,
}

fn short_id(id: &str) -> String {
    // T3 also uses thread:project:<project UUID>:<thread UUID>. The
    // shared prefix cannot distinguish two cards with the same title.
    id.rsplit(':')
        .find(|part| !part.is_empty())
        .unwrap_or(id)
        .chars()
        .take(8)
        .collect()
}

/// Name and identity of the T3 Code thread behind a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThreadLabel {
    /// `None` when the source reported no usable name.
    pub(crate) title: Option<String>,
    pub(crate) id: String,
    /// Known only by id: T3 does not report project names.
    pub(crate) project_id: String,
    /// Another listed thread has the same title.
    pub(crate) ambiguous: bool,
}

impl ThreadLabel {
    pub(crate) fn name(&self) -> &str {
        self.title.as_deref().unwrap_or("(name unknown)")
    }

    /// ` #1a2b3c4d` when the name alone does not identify the thread.
    pub(crate) fn id_tag(&self) -> String {
        if self.ambiguous || self.title.is_none() {
            format!(" #{}", short_id(&self.id))
        } else {
            String::new()
        }
    }

    pub(crate) fn short_project(&self) -> String {
        format!("project #{} (name unknown)", short_id(&self.project_id))
    }

    pub(crate) fn full_project(&self) -> String {
        format!("project: {} (name unknown)", self.project_id)
    }
}

/// Human-readable summary of one live agent or foreground process running in
/// the selected repository (or one of its linked worktrees).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LiveActivity {
    pub(crate) handle: String,
    /// Worktree branch name or pane label identifying where this process lives.
    pub(crate) location: String,
    /// Agent or foreground process name (`antigravity`, `claude`, `cargo`, ...).
    pub(crate) app: String,
    /// The one T3 Code thread this card is about; `None` for everything else.
    pub(crate) thread: Option<ThreadLabel>,
    pub(crate) state: Option<AgentState>,
    /// Short state tag (`working`, `blocked: permission`, `running`, `done`, ...).
    pub(crate) state_tag: String,
    /// Final goal (bound task title, OSC 7501 title/message, or pane label).
    pub(crate) goal: Option<String>,
    /// 1-2 recent meaningful lines showing what the process is doing right now.
    pub(crate) now_lines: Vec<String>,
    /// Ordered checklist / task pipeline steps (done, current, pending).
    pub(crate) steps: Vec<ProgressStep>,
    /// Up to 12 clean recent output lines for the expanded detail view.
    pub(crate) recent_tail: Vec<String>,
    pub(crate) cwd: PathBuf,
    /// Whether `G` can jump to it. False for sources without a pane (T3 Code).
    pub(crate) can_focus: bool,
}

impl LiveActivity {
    /// False for notices that only report why something is unknown.
    pub(crate) fn is_live(&self) -> bool {
        self.can_focus || self.state.is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ParsedTail {
    pub(crate) now_lines: Vec<String>,
    pub(crate) steps: Vec<ProgressStep>,
    pub(crate) recent_tail: Vec<String>,
}

/// Strip ANSI CSI and OSC escape sequences from captured terminal text.
pub(crate) fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    let mut prev_esc = false;
                    for c in chars.by_ref() {
                        if c == '\x07' || (prev_esc && c == '\\') {
                            break;
                        }
                        prev_esc = c == '\x1b';
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => break,
            }
            continue;
        }
        if ch == '\r' || (ch.is_control() && ch != '\n' && ch != '\t') {
            continue;
        }
        out.push(ch);
    }
    out
}

fn clean_line(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_space = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn is_box_or_rule_line(line: &str) -> bool {
    if line.is_empty() {
        return true;
    }
    line.chars().all(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '─' | '━'
                    | '═'
                    | '│'
                    | '┃'
                    | '║'
                    | '┌'
                    | '┐'
                    | '└'
                    | '┘'
                    | '├'
                    | '┤'
                    | '┬'
                    | '┴'
                    | '┼'
                    | '╭'
                    | '╮'
                    | '╰'
                    | '╯'
                    | '-'
                    | '='
                    | '_'
                    | '*'
                    | '·'
                    | '•'
            )
    })
}

fn is_ui_chrome_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "$" | "%" | ">" | "❯" | "#" | "λ" | "›" | ">>"
    ) {
        return true;
    }
    lower.contains("? for help")
        || lower.contains("ctrl+c to")
        || lower.contains("ctrl+d to")
        || lower.contains("esc to cancel")
        || lower.contains("esc to interrupt")
        || lower.contains("shift+tab to")
        || lower.contains("enter to send")
        || lower.contains("type a message")
        || lower.contains("type your message")
        || lower.contains("bypass permissions")
        || lower.starts_with("tokens:")
}

fn parse_step_line(line: &str) -> Option<ProgressStep> {
    let trimmed = line.trim_start_matches(['│', '┃', ' ']);
    let (state, rest) = if let Some(r) = trimmed
        .strip_prefix("✓ ")
        .or_else(|| trimmed.strip_prefix("✔ "))
        .or_else(|| trimmed.strip_prefix("☑ "))
        .or_else(|| trimmed.strip_prefix("[x] "))
        .or_else(|| trimmed.strip_prefix("[X] "))
        .or_else(|| trimmed.strip_prefix("- [x] "))
        .or_else(|| trimmed.strip_prefix("- [X] "))
    {
        (StepState::Done, r)
    } else if let Some(r) = trimmed
        .strip_prefix("◐ ")
        .or_else(|| trimmed.strip_prefix("▶ "))
        .or_else(|| trimmed.strip_prefix("▸ "))
        .or_else(|| trimmed.strip_prefix("→ "))
        .or_else(|| trimmed.strip_prefix("➜ "))
        .or_else(|| trimmed.strip_prefix("[~] "))
        .or_else(|| trimmed.strip_prefix("[/] "))
        .or_else(|| trimmed.strip_prefix("- [~] "))
        .or_else(|| trimmed.strip_prefix("- [/] "))
    {
        (StepState::Current, r)
    } else if let Some(r) = trimmed
        .strip_prefix("⊘ ")
        .or_else(|| trimmed.strip_prefix("▲ "))
        .or_else(|| trimmed.strip_prefix("✕ "))
        .or_else(|| trimmed.strip_prefix("✗ "))
    {
        (StepState::Blocked, r)
    } else if let Some(r) = trimmed
        .strip_prefix("○ ")
        .or_else(|| trimmed.strip_prefix("☐ "))
        .or_else(|| trimmed.strip_prefix("[ ] "))
        .or_else(|| trimmed.strip_prefix("- [ ] "))
    {
        (StepState::Pending, r)
    } else {
        let mut chars = trimmed.chars();
        let first = chars.next()?;
        if matches!(
            first,
            '⠋' | '⠙' | '⠹' | '⠸' | '⠼' | '⠴' | '⠦' | '⠧' | '⠇' | '⠏'
        ) {
            (StepState::Current, chars.as_str().trim_start())
        } else {
            return None;
        }
    };

    let label = clean_line(rest.trim_end_matches(['│', '┃', ' ']));
    if label.is_empty() || is_box_or_rule_line(&label) || is_ui_chrome_line(&label) {
        return None;
    }
    Some(ProgressStep { state, label })
}

/// Extract clean recent output lines and any checklist steps from a pane's
/// captured terminal tail.
pub(crate) fn parse_terminal_tail(raw: &str) -> ParsedTail {
    let plain = strip_ansi(raw);
    let mut steps: Vec<ProgressStep> = Vec::new();
    let mut informative: Vec<String> = Vec::new();

    for raw_line in plain.lines() {
        let cleaned = clean_line(raw_line);
        if cleaned.is_empty() || is_box_or_rule_line(&cleaned) || is_ui_chrome_line(&cleaned) {
            continue;
        }
        if let Some(step) = parse_step_line(&cleaned) {
            if !steps
                .iter()
                .any(|existing| existing.label == step.label && existing.state == step.state)
            {
                steps.push(step);
            }
            continue;
        }
        let stripped = clean_line(cleaned.trim_matches(['│', '┃', ' ']));
        if stripped.is_empty() || is_box_or_rule_line(&stripped) || is_ui_chrome_line(&stripped) {
            continue;
        }
        if informative.last().map(String::as_str) != Some(stripped.as_str()) {
            informative.push(stripped);
        }
    }

    // Keep only the most recent checklist block (at most 12 steps).
    if steps.len() > 12 {
        steps = steps.split_off(steps.len() - 12);
    }

    let recent_tail: Vec<String> = informative
        .iter()
        .rev()
        .take(12)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();

    let now_lines: Vec<String> = recent_tail
        .iter()
        .rev()
        .take(2)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();

    ParsedTail {
        now_lines,
        steps,
        recent_tail,
    }
}

/// Build an ordered Done -> Current -> Pending/Blocked progress list from
/// repository tasks when the terminal itself did not expose a checklist.
pub(crate) fn tasks_to_steps(tasks: &[TaskItem]) -> Vec<ProgressStep> {
    let mut done = Vec::new();
    let mut current = Vec::new();
    let mut upcoming = Vec::new();

    for task in tasks {
        let label = format!("{} {}", task.id, task.title);
        match task.readiness {
            TaskReadiness::Closed => done.push(ProgressStep {
                state: StepState::Done,
                label,
            }),
            TaskReadiness::InProgress => current.push(ProgressStep {
                state: StepState::Current,
                label,
            }),
            TaskReadiness::Blocked => upcoming.push(ProgressStep {
                state: StepState::Blocked,
                label,
            }),
            TaskReadiness::Ready => upcoming.push(ProgressStep {
                state: StepState::Pending,
                label,
            }),
            TaskReadiness::Deferred | TaskReadiness::Other => {}
        }
    }

    let mut ordered = Vec::with_capacity(done.len() + current.len() + upcoming.len());
    ordered.extend(done);
    ordered.extend(current);
    ordered.extend(upcoming);
    ordered
}

/// Combine a live pane, optional captured tail/command probe, bound task, and
/// repository task list into one human-readable [`LiveActivity`].
pub(crate) fn build_live_activity(
    pane: &LivePane,
    probe: Option<&PaneActivityProbe>,
    worktree_label: Option<&str>,
    bound_task: Option<&TaskItem>,
    repo_tasks: &[TaskItem],
) -> LiveActivity {
    let parsed = probe
        .and_then(|p| p.screen_tail.as_deref())
        .map(parse_terminal_tail)
        .unwrap_or_default();

    let app = pane
        .status
        .as_ref()
        .and_then(|s| s.app.clone())
        .or_else(|| probe.and_then(|p| p.foreground_command.clone()))
        .unwrap_or_else(|| "shell".to_owned());

    let state = pane.status.as_ref().map(|s| s.state);
    let state_tag = pane
        .status
        .as_ref()
        .map(|s| s.short_tag())
        .unwrap_or_else(|| "live".to_owned());

    let location = worktree_label
        .map(str::to_owned)
        .or_else(|| pane.label.clone())
        .unwrap_or_else(|| pane.handle.clone());

    let osc_goal = pane.status.as_ref().and_then(|s| {
        s.title
            .as_deref()
            .or(s.message.as_deref())
            .map(str::to_owned)
    });

    let goal = bound_task
        .map(|t| format!("{}: {}", t.id, t.title))
        .or(osc_goal);

    let mut now_lines = parsed.now_lines;
    // If OSC 7501 carries both a title (used as Goal) and a distinct message,
    // prepend the message when no live terminal tail was captured yet.
    if now_lines.is_empty()
        && let Some(status) = &pane.status
        && let Some(msg) = status.message.as_deref()
        && goal.as_deref() != Some(msg)
    {
        now_lines.push(msg.to_owned());
    }

    let steps = if !parsed.steps.is_empty() {
        parsed.steps
    } else if !repo_tasks.is_empty() {
        tasks_to_steps(repo_tasks)
    } else {
        Vec::new()
    };

    LiveActivity {
        handle: pane.handle.clone(),
        location,
        app,
        thread: None,
        state,
        state_tag,
        goal,
        now_lines,
        steps,
        recent_tail: parsed.recent_tail,
        cwd: pane.cwd.clone(),
        can_focus: true,
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        text.to_owned()
    } else if max_chars == 1 {
        "\u{2026}".to_owned()
    } else {
        let kept: String = text.chars().take(max_chars - 1).collect();
        format!("{kept}\u{2026}")
    }
}

/// Format a compact single-line ASCII progress diagram showing what has been
/// done, what is running now, and what comes next within `max_width` cells.
pub(crate) fn format_ascii_progress(steps: &[ProgressStep], max_width: usize) -> String {
    if steps.is_empty() || max_width < 8 {
        return String::new();
    }

    let done_count = steps.iter().filter(|s| s.state == StepState::Done).count();
    let current = steps
        .iter()
        .find(|s| s.state == StepState::Current)
        .or_else(|| steps.iter().find(|s| s.state == StepState::Blocked));
    let pending_count = steps
        .iter()
        .filter(|s| matches!(s.state, StepState::Pending | StepState::Blocked))
        .count()
        .saturating_sub(usize::from(
            current.is_some_and(|c| c.state == StepState::Blocked),
        ));

    // When there are at most 3 steps and the width allows, render each node
    // directly as `✓ A ─▶ ◐ B ─▶ ○ C`.
    if steps.len() <= 3 && max_width >= 28 {
        let sep = " \u{2500}\u{25b6} "; // " ─▶ "
        let sep_total = 4 * (steps.len().saturating_sub(1));
        let per_node = max_width
            .saturating_sub(sep_total)
            .checked_div(steps.len())
            .unwrap_or(0);
        if per_node >= 8 {
            let nodes: Vec<String> = steps
                .iter()
                .map(|step| {
                    let label = truncate_chars(&step.label, per_node.saturating_sub(2));
                    format!("{} {label}", step.state.glyph())
                })
                .collect();
            return truncate_chars(&nodes.join(sep), max_width);
        }
    }

    // Compact summary pipeline for narrow panes or longer checklists:
    // `[✓ 2] ─▶ ◐ Current step ─▶ [○ 3]`
    let sep = " \u{2500}\u{25b6} ";
    let mut parts: Vec<String> = Vec::new();
    if done_count > 0 {
        parts.push(format!("[\u{2713} {done_count}]"));
    }
    let pending_tag = (pending_count > 0).then(|| format!("[\u{25cb} {pending_count}]"));
    if let Some(active) = current {
        let reserved = parts.iter().map(|p| p.chars().count() + 4).sum::<usize>()
            + pending_tag
                .as_ref()
                .map(|p| p.chars().count() + 4)
                .unwrap_or(0)
            + 2;
        let label_budget = max_width.saturating_sub(reserved).max(6);
        parts.push(format!(
            "{} {}",
            active.state.glyph(),
            truncate_chars(&active.label, label_budget)
        ));
    }
    if let Some(tag) = pending_tag {
        parts.push(tag);
    }

    truncate_chars(&parts.join(sep), max_width)
}

/// Format a full vertical ASCII flow diagram for the expanded detail view.
pub(crate) fn format_vertical_ascii_diagram(steps: &[ProgressStep]) -> Vec<String> {
    let mut lines = Vec::new();
    for (idx, step) in steps.iter().enumerate() {
        let marker = if step.state == StepState::Current {
            "  <-- NOW"
        } else {
            ""
        };
        lines.push(format!("[{}] {}{}", step.state.glyph(), step.label, marker));
        if idx + 1 < steps.len() {
            lines.push(" \u{2502}".to_owned());
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::backends::AgentStatus;

    #[test]
    fn strip_ansi_removes_csi_and_osc_sequences() {
        let raw = "\x1b[32m✓\x1b[0m \x1b]7501;state=working\x07Running cargo test";
        assert_eq!(strip_ansi(raw), "✓ Running cargo test");
    }

    #[test]
    fn parse_terminal_tail_separates_checklist_steps_from_live_now_lines() {
        let screen = "\
──────────────────────────
✓ Finish PR 357 and retag v0.23.0
◐ Implement live activity pane
○ Record demo GIF
──────────────────────────
Compiling gitpane v0.23.0
Running 1200 unit tests...
? for help · ctrl+c to exit
>
";
        let parsed = parse_terminal_tail(screen);
        assert_eq!(
            parsed.steps,
            vec![
                ProgressStep {
                    state: StepState::Done,
                    label: "Finish PR 357 and retag v0.23.0".into(),
                },
                ProgressStep {
                    state: StepState::Current,
                    label: "Implement live activity pane".into(),
                },
                ProgressStep {
                    state: StepState::Pending,
                    label: "Record demo GIF".into(),
                },
            ]
        );
        assert_eq!(
            parsed.now_lines,
            vec![
                "Compiling gitpane v0.23.0".to_owned(),
                "Running 1200 unit tests...".to_owned(),
            ]
        );
    }

    #[test]
    fn build_live_activity_prefers_bound_task_for_goal_and_falls_back_to_osc_status() {
        let pane = LivePane {
            handle: "block:1".into(),
            cwd: PathBuf::from("/repo-wt"),
            label: Some("desk / shell".into()),
            status: AgentStatus::from_osc7501(
                "working",
                None,
                Some("antigravity"),
                None,
                Some("CI Failure in Gitpane GitHub"),
                Some(60),
            ),
            focused: false,
        };
        let probe = PaneActivityProbe {
            foreground_command: Some("antigravity".into()),
            screen_tail: Some("Running cargo clippy --all-targets\n".into()),
        };

        let without_bound = build_live_activity(&pane, Some(&probe), Some("main"), None, &[]);
        assert_eq!(without_bound.app, "antigravity");
        assert_eq!(without_bound.state_tag, "working 60%");
        assert_eq!(
            without_bound.goal.as_deref(),
            Some("CI Failure in Gitpane GitHub")
        );
        assert_eq!(
            without_bound.now_lines,
            vec!["Running cargo clippy --all-targets".to_owned()]
        );

        let task = TaskItem {
            id: "gp-3aq".into(),
            title: "5-pane live activity".into(),
            status: "in_progress".into(),
            readiness: TaskReadiness::InProgress,
            priority: Some(1),
            issue_type: None,
            assignee: None,
            updated_at: String::new(),
            blocked_by: Vec::new(),
            dependency_count: 0,
            dependent_count: 0,
            comment_count: 0,
        };
        let with_bound = build_live_activity(
            &pane,
            Some(&probe),
            Some("feat/five-pane"),
            Some(&task),
            std::slice::from_ref(&task),
        );
        assert_eq!(
            with_bound.goal.as_deref(),
            Some("gp-3aq: 5-pane live activity")
        );
        assert_eq!(with_bound.steps.len(), 1);
        assert_eq!(with_bound.steps[0].state, StepState::Current);
    }

    #[test]
    fn ascii_progress_adapts_between_full_and_compact_and_vertical() {
        let steps = vec![
            ProgressStep {
                state: StepState::Done,
                label: "PR 357".into(),
            },
            ProgressStep {
                state: StepState::Current,
                label: "5-pane UI".into(),
            },
            ProgressStep {
                state: StepState::Pending,
                label: "Demo GIF".into(),
            },
        ];

        let wide = format_ascii_progress(&steps, 64);
        assert!(wide.contains("✓ PR 357"), "{wide}");
        assert!(wide.contains("◐ 5-pane UI"), "{wide}");
        assert!(wide.contains("○ Demo GIF"), "{wide}");
        assert!(wide.contains("─▶"), "{wide}");
        assert!(wide.chars().count() <= 64);

        let many = vec![
            ProgressStep {
                state: StepState::Done,
                label: "Step 1".into(),
            },
            ProgressStep {
                state: StepState::Done,
                label: "Step 2".into(),
            },
            ProgressStep {
                state: StepState::Current,
                label: "Step 3 active work".into(),
            },
            ProgressStep {
                state: StepState::Pending,
                label: "Step 4".into(),
            },
        ];
        let compact = format_ascii_progress(&many, 42);
        assert!(compact.contains("[✓ 2]"), "{compact}");
        assert!(compact.contains("◐ Step 3"), "{compact}");
        assert!(compact.contains("[○ 1]"), "{compact}");
        assert!(compact.chars().count() <= 42);

        let vertical = format_vertical_ascii_diagram(&steps);
        assert_eq!(
            vertical,
            vec![
                "[✓] PR 357",
                " │",
                "[◐] 5-pane UI  <-- NOW",
                " │",
                "[○] Demo GIF",
            ]
        );
    }
}

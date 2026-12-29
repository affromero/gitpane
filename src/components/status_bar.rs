use color_eyre::Result;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use std::sync::Arc;
use std::time::Instant;

use crate::app::{FocusPanel, SortOrder};
use crate::components::Component;
use crate::components::repo_list::HoverHint;
use crate::i18n::t;
use crate::theme::{RepoListTheme, StatusBarTheme, Theme};

const STATUS_WHEEL_STEP: u16 = 6;
const STATUS_ARROW_STEP: u16 = 12;

#[derive(PartialEq, Eq)]
struct HintKey {
    language: &'static str,
    focus: FocusPanel,
    sort_order: SortOrder,
    intro: bool,
    overlay: Option<String>,
}

pub(crate) struct StatusBar {
    // Keep formatted translations between frames. The theme setter also
    // invalidates these spans because they contain the current colors.
    hints: Option<(HintKey, Vec<Span<'static>>, u16)>,
    started_at: Instant,
    pub focus: FocusPanel,
    pub sort_order: SortOrder,
    pub error: Option<(String, Instant)>,
    pub success: Option<(String, Instant)>,
    pub inbox_hint: Option<usize>,
    /// When set (e.g. the graph filter picker is open), the repo-status
    /// legend on the left is replaced by this hint so key help stays visible
    /// in the most overlooked corner of the screen.
    pub overlay_hint: Option<String>,
    /// Symbol explanation shown across the status bar while hovering a glyph.
    pub hover_hint: Option<HoverHint>,
    scroll_x: u16,
    max_scroll: u16,
    content_area: Rect,
    left_arrow_x: Option<u16>,
    right_arrow_x: Option<u16>,
    drag_anchor_x: Option<u16>,
    theme: Arc<Theme>,
}

impl StatusBar {
    pub fn new(theme: Arc<Theme>) -> Self {
        Self {
            hints: None,
            started_at: Instant::now(),
            focus: FocusPanel::Repos,
            sort_order: SortOrder::Alphabetical,
            error: None,
            success: None,
            inbox_hint: None,
            overlay_hint: None,
            hover_hint: None,
            scroll_x: 0,
            max_scroll: 0,
            content_area: Rect::default(),
            left_arrow_x: None,
            right_arrow_x: None,
            drag_anchor_x: None,
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Arc<Theme>) {
        self.hints = None;
        self.theme = theme;
    }

    #[cfg(test)]
    pub fn scroll_x(&self) -> u16 {
        self.scroll_x
    }

    #[cfg(test)]
    pub fn max_scroll(&self) -> u16 {
        self.max_scroll
    }

    pub fn scroll_left(&mut self, cols: u16) -> bool {
        let next = self.scroll_x.saturating_sub(cols);
        let changed = next != self.scroll_x;
        self.scroll_x = next;
        changed
    }

    pub fn scroll_right(&mut self, cols: u16) -> bool {
        let next = self.scroll_x.saturating_add(cols).min(self.max_scroll);
        let changed = next != self.scroll_x;
        self.scroll_x = next;
        changed
    }

    pub fn is_dragging(&self) -> bool {
        self.drag_anchor_x.is_some()
    }

    pub fn cancel_drag(&mut self) {
        self.drag_anchor_x = None;
    }

    /// Handle mouse scroll, overflow-arrow clicks, and horizontal drag panning
    /// on the status bar. Returns `true` when the scroll offset changed.
    pub fn handle_mouse_event(&mut self, mouse: MouseEvent) -> bool {
        let pos = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollLeft | MouseEventKind::ScrollUp => {
                self.scroll_left(STATUS_WHEEL_STEP)
            }
            MouseEventKind::ScrollRight | MouseEventKind::ScrollDown => {
                self.scroll_right(STATUS_WHEEL_STEP)
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if self.left_arrow_x == Some(mouse.column) {
                    self.scroll_left(STATUS_ARROW_STEP)
                } else if self.right_arrow_x == Some(mouse.column) {
                    self.scroll_right(STATUS_ARROW_STEP)
                } else if self.content_area.contains(pos) && self.max_scroll > 0 {
                    self.drag_anchor_x = Some(mouse.column);
                    false
                } else {
                    false
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let Some(prev) = self.drag_anchor_x else {
                    return false;
                };
                self.drag_anchor_x = Some(mouse.column);
                let delta = i32::from(prev) - i32::from(mouse.column);
                let next =
                    (i32::from(self.scroll_x) + delta).clamp(0, i32::from(self.max_scroll)) as u16;
                let changed = next != self.scroll_x;
                self.scroll_x = next;
                changed
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.drag_anchor_x = None;
                false
            }
            _ => false,
        }
    }
}

/// Whether a toast is in the "on" half of its attention pulse: the style
/// flips every 150ms for the toast's whole lifetime, so it keeps drawing the
/// eye until it expires.
fn pulse_on(elapsed_ms: u128) -> bool {
    (elapsed_ms / 150).is_multiple_of(2)
}

/// Toast line with the pulse applied: while the pulse is on, the message
/// swaps fg/bg (REVERSED), which flashes it in the accent color.
fn toast_line(
    label: String,
    label_style: Style,
    msg: String,
    msg_style: Style,
    when: Instant,
) -> Line<'static> {
    let msg_style = if pulse_on(when.elapsed().as_millis()) {
        msg_style.add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        msg_style
    };
    Line::from(vec![
        Span::styled(label, label_style),
        Span::styled(msg, msg_style),
    ])
}

impl Component for StatusBar {
    fn draw(&mut self, frame: &mut Frame, area: Rect) -> Result<()> {
        let theme = self.theme.clone();
        let s = &theme.status_bar;
        let r = &theme.repo_list;
        let version_text = format!("v{} ", gitpane::VERSION);
        let version_len = version_text.len() as u16;
        let inbox = self.inbox_hint.map(|count| {
            let inbox = t!("status.inbox");
            let label = match count {
                0 => format!("{inbox}  "),
                50.. => format!("🔔 50+  {inbox}  "),
                count => format!("🔔 {count}  {inbox}  "),
            };
            Line::styled(
                label,
                Style::default().fg(if count > 0 { r.dirty_marker } else { s.version }),
            )
        });
        let inbox_len = inbox.as_ref().map_or(0, |line| line.width() as u16);
        let chunks = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(inbox_len),
            Constraint::Length(version_len),
        ])
        .split(area);
        let content_area = chunks[0];
        let version_area = chunks[2];
        if let Some(inbox) = inbox {
            frame.render_widget(Paragraph::new(inbox).right_aligned(), chunks[1]);
        }

        let version = Paragraph::new(version_text)
            .style(Style::default().fg(s.version))
            .right_aligned();
        frame.render_widget(version, version_area);

        self.reset_scroll_geometry();
        if let Some((ref msg, when)) = self.error {
            if when.elapsed().as_secs() < 5 {
                let error_bar = Paragraph::new(toast_line(
                    format!(" {} ", t!("status.error_label")),
                    Style::default()
                        .fg(s.error_label_fg)
                        .bg(s.error_label_bg)
                        .add_modifier(Modifier::BOLD),
                    format!(" {}", msg),
                    Style::default().fg(s.error_text),
                    when,
                ));
                frame.render_widget(error_bar, content_area);
                return Ok(());
            } else {
                self.error = None;
            }
        }

        if let Some((ref msg, when)) = self.success {
            if when.elapsed().as_secs() < 3 {
                let success_bar = Paragraph::new(toast_line(
                    format!(" {} ", t!("status.ok_label")),
                    Style::default()
                        .fg(s.success_label_fg)
                        .bg(s.success_label_bg)
                        .add_modifier(Modifier::BOLD),
                    format!(" {}", msg),
                    Style::default().fg(s.success_text),
                    when,
                ));
                frame.render_widget(success_bar, content_area);
                return Ok(());
            } else {
                self.success = None;
            }
        }

        // Hover explanation uses the full width of the status bar so symbol
        // descriptions stay readable even on narrow side panes.
        if let Some(hint) = &self.hover_hint {
            let hover_line = Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    hint.glyph.as_str(),
                    Style::default().fg(hint.color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(
                    hint.description.as_str(),
                    Style::default().fg(s.legend_text),
                ),
            ]);
            let bar = Paragraph::new(hover_line).style(Style::default().fg(s.bar_default));
            frame.render_widget(ratatui::widgets::Clear, area);
            frame.render_widget(bar, area);
            return Ok(());
        }

        let key = HintKey {
            language: crate::i18n::active_tag(),
            focus: self.focus,
            sort_order: self.sort_order,
            intro: self.started_at.elapsed().as_secs() < 60,
            overlay: self.overlay_hint.clone(),
        };
        self.hints.take_if(|(current, _, _)| *current != key);
        let (_, spans, width) = self.hints.get_or_insert_with(|| {
            let spans = hint_spans(&key, r, s);
            let width = spans.iter().map(Span::width).sum::<usize>() as u16;
            (key, spans, width)
        });
        let line_width = *width;
        let line = Line::from_iter(
            spans
                .iter()
                .map(|span| Span::styled(span.content.as_ref(), span.style)),
        );
        self.content_area = content_area;

        if line_width <= content_area.width || content_area.width < 3 {
            self.max_scroll = 0;
            self.scroll_x = 0;
            self.left_arrow_x = None;
            self.right_arrow_x = None;
            let bar = Paragraph::new(line).style(Style::default().fg(s.bar_default));
            frame.render_widget(bar, content_area);
            return Ok(());
        }

        let max_scroll = line_width.saturating_sub(content_area.width.saturating_sub(1));
        self.max_scroll = max_scroll;
        self.scroll_x = self.scroll_x.min(max_scroll);

        let show_left = self.scroll_x > 0;
        let show_right = self.scroll_x < max_scroll;
        self.left_arrow_x = show_left.then_some(content_area.x);
        self.right_arrow_x =
            show_right.then_some(content_area.x + content_area.width.saturating_sub(1));

        let arrow_style = Style::default()
            .fg(s.legend_text)
            .add_modifier(Modifier::BOLD);
        if show_left {
            let left_rect = Rect::new(content_area.x, content_area.y, 1, 1);
            frame.render_widget(
                Paragraph::new(Span::styled("\u{2039}", arrow_style)),
                left_rect,
            );
        }
        if show_right {
            let right_x = content_area.x + content_area.width.saturating_sub(1);
            let right_rect = Rect::new(right_x, content_area.y, 1, 1);
            frame.render_widget(
                Paragraph::new(Span::styled("\u{203a}", arrow_style)),
                right_rect,
            );
        }

        let inner_x = content_area.x + u16::from(show_left);
        let inner_w = content_area
            .width
            .saturating_sub(u16::from(show_left) + u16::from(show_right));
        let inner_rect = Rect::new(inner_x, content_area.y, inner_w, 1);
        let offset = char_boundary(&line, self.scroll_x);
        let bar = Paragraph::new(line)
            .style(Style::default().fg(s.bar_default))
            .scroll((0, offset));
        frame.render_widget(bar, inner_rect);
        Ok(())
    }
}

impl StatusBar {
    fn reset_scroll_geometry(&mut self) {
        self.content_area = Rect::default();
        self.left_arrow_x = None;
        self.right_arrow_x = None;
    }
}

/// First column at or after `column` where a character starts. Scrolling into
/// the middle of a two-cell character would push the end of the line out of view.
fn char_boundary(line: &Line<'_>, column: u16) -> u16 {
    let mut at = 0;
    for grapheme in line.styled_graphemes(Style::default()) {
        if at >= column {
            break;
        }
        at += crate::text_width::width(grapheme.symbol) as u16;
    }
    at
}

fn hint_spans(key: &HintKey, r: &RepoListTheme, s: &StatusBarTheme) -> Vec<Span<'static>> {
    if let Some(hint) = key.overlay.as_deref() {
        // Modal (e.g. graph filter picker) is open: replace the repo
        // legend with the picker hint, independent of the 60s legend
        // window so it never vanishes mid-filtering.
        let mut v = vec![
            Span::styled(hint.to_string(), Style::default().fg(s.legend_text)),
            dim_sep(s),
        ];
        v.extend(key_hint_spans(s, key.sort_order.label()));
        v
    } else if key.intro {
        let mut v: Vec<Span<'_>> = vec![
            key_span("p", s),
            Span::raw(format!(" {}  ", t!("status.pull"))),
            key_span("P", s),
            Span::raw(format!(" {}  ", t!("status.push"))),
            key_span("?", s),
            Span::raw(format!(" {}  ", t!("status.help"))),
            dim_sep(s),
        ];
        v.extend(symbol_legend_spans(r, s));
        v.push(dim_sep(s));
        v.extend(key_hint_spans(s, key.sort_order.label()));
        v
    } else {
        let focus_label = match key.focus {
            FocusPanel::Repos => t!("panel.repos"),
            FocusPanel::Changes => t!("panel.changes"),
            FocusPanel::Graph => t!("panel.graph"),
            FocusPanel::GitHub => t!("panel.github"),
            FocusPanel::Tasks => t!("panel.tasks"),
        };
        let mut v = vec![
            Span::styled(
                format!(" {} ", focus_label),
                Style::default()
                    .fg(s.focus_label_fg)
                    .bg(s.focus_label_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            key_span("p", s),
            Span::raw(format!(" {}  ", t!("status.pull"))),
            key_span("P", s),
            Span::raw(format!(" {}  ", t!("status.push"))),
            key_span("?", s),
            Span::raw(format!(" {}  ", t!("status.help"))),
            dim_sep(s),
        ];
        v.extend(symbol_legend_spans(r, s));
        v.push(dim_sep(s));
        v.extend([
            key_span("Tab", s),
            Span::raw(format!(" {}  ", t!("status.switch"))),
            key_span("Enter", s),
            Span::raw(format!(" {}  ", t!("status.diff"))),
            key_span("g", s),
            Span::raw(format!(" {}  ", t!("panel.graph"))),
            key_span("=", s),
            Span::raw(format!(" {}  ", t!("panel.github"))),
            key_span("T", s),
            Span::raw(format!(" {}  ", t!("panel.tasks"))),
            key_span("r", s),
            Span::raw(format!(" {}  ", t!("status.refresh"))),
            key_span("R", s),
            Span::raw(format!(" {}  ", t!("status.rescan"))),
            key_span("a", s),
            Span::raw(format!(" {}  ", t!("status.add"))),
            key_span("d", s),
            Span::raw(format!(" {}  ", t!("status.remove"))),
            key_span("y", s),
            Span::raw(format!(" {}  ", t!("status.copy"))),
            key_span("s", s),
            Span::raw(format!(
                " {}  ",
                t!("status.sort", order = key.sort_order.label())
            )),
            key_span("w", s),
            Span::raw(format!(" {}  ", t!("status.worktrees"))),
            key_span("m", s),
            Span::raw(format!(" {}  ", t!("status.submodules"))),
            key_span("S", s),
            Span::raw(format!(" {}  ", t!("status.stash"))),
            key_span("t", s),
            Span::raw(format!(" {}  ", t!("status.theme"))),
            key_span("q", s),
            Span::raw(format!(" {}", t!("status.quit"))),
        ]);
        v
    }
}

/// Compact symbol legend included in the scrollable status bar so every glyph
/// can be inspected directly by panning on narrow terminals.
fn symbol_legend_spans(r: &RepoListTheme, s: &StatusBarTheme) -> Vec<Span<'static>> {
    let label = |text: String| Span::styled(text, Style::default().fg(s.legend_text));
    vec![
        Span::styled("*", Style::default().fg(r.dirty_marker)),
        label(format!(" {} ", t!("status.legend_dirty"))),
        Span::styled("\u{2191}", Style::default().fg(r.ahead)),
        label(format!("{} ", t!("status.legend_push"))),
        Span::styled("\u{2193}", Style::default().fg(r.behind)),
        label(format!("{} ", t!("status.legend_pull"))),
        Span::styled("\u{25b2}", Style::default().fg(r.agent_blocked)),
        label(format!(" {} ", t!("status.legend_blocked"))),
        Span::styled("\u{2715}", Style::default().fg(r.agent_error)),
        label(format!(" {} ", t!("status.legend_error"))),
        Span::styled("\u{25d0}", Style::default().fg(r.agent_working)),
        label(format!(" {} ", t!("status.legend_working"))),
        Span::styled("\u{2713}", Style::default().fg(r.agent_done)),
        label(format!(" {} ", t!("status.legend_done"))),
        Span::styled("\u{25c9}", Style::default().fg(r.live)),
        label(format!(" {} ", t!("status.legend_live"))),
        Span::styled("\u{25bc}", Style::default().fg(r.worktree_count)),
        label(format!(" {} ", t!("status.legend_worktree"))),
        Span::styled("\u{25c8}", Style::default().fg(r.dirty_submodule)),
        label(format!(" {} ", t!("status.legend_submodule"))),
        Span::styled("\u{21e1}", Style::default().fg(r.unpushed_submodule)),
        label(format!(" {} ", t!("status.legend_unpushed"))),
        Span::styled("$", Style::default().fg(r.stash)),
        label(format!(" {} ", t!("status.legend_stash"))),
        Span::styled("\u{26a0}", Style::default().fg(r.fetch_failed)),
        label(format!(" {} ", t!("status.legend_fetch"))),
        Span::styled("[n]", Style::default().fg(r.file_count)),
        label(format!(" {}  ", t!("status.legend_files"))),
    ]
}

/// The always-on key help tail shared by the status bar variants.
fn key_hint_spans(s: &StatusBarTheme, sort_label: &str) -> Vec<Span<'static>> {
    vec![
        key_span("Tab", s),
        Span::raw(format!(" {}  ", t!("status.hint_switch"))),
        key_span("Enter", s),
        Span::raw(format!(" {}  ", t!("status.hint_diff"))),
        key_span("g", s),
        Span::raw(format!(" {}  ", t!("status.hint_reload_graph"))),
        key_span("r", s),
        Span::raw(format!(" {}  ", t!("status.hint_refresh"))),
        key_span("R", s),
        Span::raw(format!(" {}  ", t!("status.hint_rescan"))),
        key_span("a", s),
        Span::raw(format!(" {}  ", t!("status.hint_add"))),
        key_span("d", s),
        Span::raw(format!(" {}  ", t!("status.hint_remove"))),
        key_span("y", s),
        Span::raw(format!(" {}  ", t!("status.hint_copy"))),
        key_span("s", s),
        Span::raw(format!(" {}  ", t!("status.hint_sort", order = sort_label))),
        key_span("w", s),
        Span::raw(format!(" {}  ", t!("status.hint_worktrees"))),
        key_span("S", s),
        Span::raw(format!(" {}  ", t!("status.hint_stash_list"))),
        key_span("t", s),
        Span::raw(format!(" {}  ", t!("status.hint_theme"))),
        key_span("q", s),
        Span::raw(format!(" {}", t!("status.hint_quit"))),
    ]
}

fn dim_sep(theme: &StatusBarTheme) -> Span<'static> {
    Span::styled("│ ", Style::default().fg(theme.dim_separator))
}

fn key_span(key: &str, theme: &StatusBarTheme) -> Span<'static> {
    Span::styled(
        format!(" {} ", key),
        Style::default().fg(theme.key_hint_fg).bg(theme.key_hint_bg),
    )
}

#[cfg(test)]
mod tests {
    use super::{StatusBar, pulse_on};
    use crate::{components::Component, theme::Theme};
    use ratatui::{
        Terminal,
        backend::TestBackend,
        style::{Color, Modifier},
    };
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    #[test]
    fn key_hints_keep_black_text_distinct_from_bright_black_background() {
        for variant in 0..3 {
            let mut bar = StatusBar::new(Arc::new(Theme::default()));
            if variant == 1 {
                bar.overlay_hint = Some("Filter".to_string());
            } else if variant == 2 {
                bar.started_at = Instant::now() - Duration::from_secs(61);
            }
            let mut terminal = Terminal::new(TestBackend::new(300, 1)).unwrap();
            terminal
                .draw(|frame| bar.draw(frame, frame.area()).unwrap())
                .unwrap();
            let buffer = terminal.backend().buffer();
            let symbols: Vec<_> = (0..300).map(|x| buffer[(x, 0)].symbol()).collect();
            for key in ["Tab", "Enter"] {
                let letters: Vec<_> = key.chars().map(|ch| ch.to_string()).collect();
                let offset = symbols
                    .windows(letters.len())
                    .position(|slice| {
                        slice
                            .iter()
                            .zip(&letters)
                            .all(|(actual, expected)| *actual == expected)
                    })
                    .expect("key hint is visible");
                for x in offset..offset + key.len() {
                    let cell = &buffer[(x as u16, 0)];
                    assert_eq!(cell.fg, Color::Black);
                    assert_eq!(cell.bg, Color::DarkGray);
                    assert!(!cell.modifier.contains(Modifier::BOLD));
                }
            }
        }
    }

    #[test]
    fn inbox_hint_shows_shortcut_and_caps_review_count() {
        let mut bar = StatusBar::new(Arc::new(Theme::default()));
        let mut terminal = Terminal::new(TestBackend::new(140, 1)).unwrap();
        for (count, expected) in [
            (0, "F6 Inbox"),
            (3, "🔔 3  F6 Inbox"),
            (50, "🔔 50+  F6 Inbox"),
        ] {
            bar.inbox_hint = Some(count);
            terminal
                .draw(|frame| bar.draw(frame, frame.area()).unwrap())
                .unwrap();
            let buffer = terminal.backend().buffer();
            let line: String = (0..140)
                .filter(|&x| x == 0 || buffer[(x - 1, 0)].symbol() != "🔔")
                .map(|x| buffer[(x, 0)].symbol())
                .collect();
            assert!(line.contains(expected), "{line}");
            assert_eq!(line.contains('🔔'), count > 0);
        }
    }

    #[test]
    fn pull_and_push_hints_fit_beside_inbox_on_narrow_terminals() {
        let mut bar = StatusBar::new(Arc::new(Theme::default()));
        bar.inbox_hint = Some(3);
        let mut terminal = Terminal::new(TestBackend::new(80, 1)).unwrap();
        for elapsed in [0, 61] {
            bar.started_at = Instant::now() - Duration::from_secs(elapsed);
            terminal
                .draw(|frame| bar.draw(frame, frame.area()).unwrap())
                .unwrap();
            let line: String = (0..80)
                .map(|x| terminal.backend().buffer()[(x, 0)].symbol())
                .collect();
            assert!(line.contains("p  Pull"), "{line}");
            assert!(line.contains("P  Push"), "{line}");
            assert!(line.contains("F6 Inbox"), "{line}");
        }
    }

    #[test]
    fn pulse_alternates_for_the_whole_lifetime() {
        assert!(pulse_on(0));
        assert!(!pulse_on(150));
        assert!(pulse_on(300));
        assert!(!pulse_on(450));
        // No settle point: the pulse keeps going until the toast expires.
        assert!(pulse_on(1200));
        assert!(!pulse_on(4350));
    }

    #[test]
    fn narrow_status_bar_scrolls_horizontally_to_reveal_all_symbols() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let mut bar = StatusBar::new(Arc::new(Theme::default()));
        bar.started_at = Instant::now() - Duration::from_secs(61);
        bar.inbox_hint = Some(2);
        let mut terminal = Terminal::new(TestBackend::new(46, 1)).unwrap();

        let render_line = |bar: &mut StatusBar, term: &mut Terminal<TestBackend>| -> String {
            term.draw(|frame| bar.draw(frame, frame.area()).unwrap())
                .unwrap();
            let buf = term.backend().buffer();
            (0..46)
                .filter(|&x| x == 0 || buf[(x - 1, 0)].symbol() != "🔔")
                .map(|x| buf[(x, 0)].symbol())
                .collect()
        };

        let initial = render_line(&mut bar, &mut terminal);
        assert!(
            initial.contains("\u{203a}"),
            "expected right arrow: {initial:?}"
        );
        assert!(
            !initial.contains("\u{2039}"),
            "unexpected left arrow at 0: {initial:?}"
        );
        assert!(bar.max_scroll() > 0);

        // Scroll right with mouse wheel until we can see the agent glyphs in the legend.
        let mut saw_working = false;
        for _ in 0..40 {
            let ev = MouseEvent {
                kind: MouseEventKind::ScrollRight,
                column: 5,
                row: 0,
                modifiers: KeyModifiers::NONE,
            };
            bar.handle_mouse_event(ev);
            let line = render_line(&mut bar, &mut terminal);
            if line.contains("\u{25d0}") && line.contains("work") {
                saw_working = true;
                assert!(
                    line.contains("\u{2039}"),
                    "expected left arrow when scrolled: {line:?}"
                );
                break;
            }
        }
        assert!(
            saw_working,
            "scrolling right must reveal the agent working symbol"
        );

        // Dragging right pans back toward column 0.
        let before_drag = bar.scroll_x();
        bar.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 4,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        bar.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 10,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        bar.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: 10,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert!(bar.scroll_x() < before_drag);
    }

    #[test]
    fn hover_hint_uses_full_width_and_preserves_scroll_offset() {
        use crate::components::repo_list::HoverHint;

        let mut bar = StatusBar::new(Arc::new(Theme::default()));
        bar.inbox_hint = Some(2);
        let mut terminal = Terminal::new(TestBackend::new(46, 1)).unwrap();
        terminal
            .draw(|frame| bar.draw(frame, frame.area()).unwrap())
            .unwrap();
        bar.scroll_right(12);
        let saved_scroll = bar.scroll_x();
        assert!(saved_scroll > 0);

        bar.hover_hint = Some(HoverHint {
            glyph: "\u{25d0}".into(),
            color: Color::Cyan,
            description: "Agent working (claude): running tests".into(),
        });
        terminal
            .draw(|frame| bar.draw(frame, frame.area()).unwrap())
            .unwrap();
        let line: String = (0..46)
            .map(|x| terminal.backend().buffer()[(x, 0)].symbol())
            .collect();
        assert!(line.contains("\u{25d0} Agent working (claude)"), "{line:?}");
        assert!(
            !line.contains("F6 Inbox"),
            "hover should reclaim full width: {line:?}"
        );

        bar.hover_hint = None;
        terminal
            .draw(|frame| bar.draw(frame, frame.area()).unwrap())
            .unwrap();
        assert_eq!(bar.scroll_x(), saved_scroll);
    }
    #[test]
    fn traditional_chinese_hints_scroll_to_the_end_on_narrow_terminals() {
        crate::i18n::set_language("zh-TW");
        let mut bar = StatusBar::new(Arc::new(Theme::default()));
        bar.inbox_hint = Some(3);
        for width in [400, 45, 46] {
            let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
            let mut render = |bar: &mut StatusBar| -> String {
                terminal
                    .draw(|frame| bar.draw(frame, frame.area()).unwrap())
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let mut line = String::new();
                let mut x = 0;
                while x < width {
                    let symbol = buffer[(x, 0)].symbol();
                    line.push_str(symbol);
                    x += crate::text_width::width(symbol).max(1) as u16;
                }
                line
            };
            crate::i18n::set_language("en");
            assert!(render(&mut bar).contains("p  Pull  "));
            crate::i18n::set_language("zh-TW");
            let line = render(&mut bar);
            assert!(line.contains("p  拉取  "), "{line}");
            assert!(line.contains("F6 收件匣"), "{line}");
            bar.scroll_right(u16::MAX);
            let end = render(&mut bar);
            assert!(end.contains("結束"), "{end}");
            assert!(
                end.contains(concat!("v", env!("CARGO_PKG_VERSION"))),
                "{end}"
            );
            bar.scroll_left(u16::MAX);
            if width == 400 {
                bar.sort_order = crate::app::SortOrder::ReverseAlphabetical;
                assert!(render(&mut bar).contains("排序（Z-A）"));
                bar.started_at = Instant::now() - Duration::from_secs(61);
                bar.focus = crate::app::FocusPanel::Changes;
                assert!(render(&mut bar).contains("變更"));
                bar.overlay_hint = Some("Choose a filter".into());
                assert!(render(&mut bar).contains("Choose a filter"));
                bar.overlay_hint = None;
                bar.started_at = Instant::now();
            }
        }
    }
}

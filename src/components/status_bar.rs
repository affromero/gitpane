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
use crate::theme::{RepoListTheme, StatusBarTheme, Theme};

const STATUS_WHEEL_STEP: u16 = 6;
const STATUS_ARROW_STEP: u16 = 12;

pub(crate) struct StatusBar {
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
fn toast_line<'a>(
    label: &'a str,
    label_style: Style,
    msg: String,
    msg_style: Style,
    when: Instant,
) -> Line<'a> {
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
            let label = match count {
                0 => "F6 Inbox  ".to_owned(),
                50.. => "🔔 50+  F6 Inbox  ".to_owned(),
                count => format!("🔔 {count}  F6 Inbox  "),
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
                    " ERROR ",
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
                    " OK ",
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

        let elapsed = self.started_at.elapsed().as_secs();

        let spans: Vec<Span<'_>> = if let Some(hint) = self.overlay_hint.as_deref() {
            // Modal (e.g. graph filter picker) is open: replace the repo
            // legend with the picker hint, independent of the 60s legend
            // window so it never vanishes mid-filtering.
            let mut v = vec![
                Span::styled(hint.to_string(), Style::default().fg(s.legend_text)),
                dim_sep(s),
            ];
            v.extend(key_hint_spans(s, self.sort_order.label()));
            v
        } else if elapsed < 60 {
            let mut v: Vec<Span<'_>> = vec![
                key_span("p", s),
                Span::raw(" Pull  "),
                key_span("P", s),
                Span::raw(" Push  "),
                key_span("?", s),
                Span::raw(" Help  "),
                dim_sep(s),
            ];
            v.extend(symbol_legend_spans(r, s));
            v.push(dim_sep(s));
            v.extend(key_hint_spans(s, self.sort_order.label()));
            v
        } else {
            let focus_label = match self.focus {
                FocusPanel::Repos => "Repos",
                FocusPanel::Changes => "Changes",
                FocusPanel::Graph => "Graph",
                FocusPanel::GitHub => "GitHub",
                FocusPanel::Tasks => "Tasks",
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
                Span::raw(" Pull  "),
                key_span("P", s),
                Span::raw(" Push  "),
                key_span("?", s),
                Span::raw(" Help  "),
                dim_sep(s),
            ];
            v.extend(symbol_legend_spans(r, s));
            v.push(dim_sep(s));
            v.extend([
                key_span("Tab", s),
                Span::raw(" Switch  "),
                key_span("Enter", s),
                Span::raw(" Diff  "),
                key_span("g", s),
                Span::raw(" Graph  "),
                key_span("=", s),
                Span::raw(" GitHub  "),
                key_span("T", s),
                Span::raw(" Tasks  "),
                key_span("r", s),
                Span::raw(" Refresh  "),
                key_span("R", s),
                Span::raw(" Rescan  "),
                key_span("a", s),
                Span::raw(" Add  "),
                key_span("d", s),
                Span::raw(" Remove  "),
                key_span("y", s),
                Span::raw(" Copy  "),
                key_span("s", s),
                Span::raw(format!(" Sort ({})  ", self.sort_order.label())),
                key_span("w", s),
                Span::raw(" Worktrees  "),
                key_span("m", s),
                Span::raw(" Submodules  "),
                key_span("S", s),
                Span::raw(" Stash  "),
                key_span("t", s),
                Span::raw(" Theme  "),
                key_span("q", s),
                Span::raw(" Quit"),
            ]);
            v
        };

        let line = Line::from(spans);
        let line_width = line.width() as u16;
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
        let bar = Paragraph::new(line)
            .style(Style::default().fg(s.bar_default))
            .scroll((0, self.scroll_x));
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

/// Compact symbol legend included in the scrollable status bar so every glyph
/// can be inspected directly by panning on narrow terminals.
fn symbol_legend_spans<'a>(r: &'a RepoListTheme, s: &'a StatusBarTheme) -> Vec<Span<'a>> {
    let label = |text: &'static str| Span::styled(text, Style::default().fg(s.legend_text));
    vec![
        Span::styled("*", Style::default().fg(r.dirty_marker)),
        label(" dirty "),
        Span::styled("\u{2191}", Style::default().fg(r.ahead)),
        label("push "),
        Span::styled("\u{2193}", Style::default().fg(r.behind)),
        label("pull "),
        Span::styled("\u{25b2}", Style::default().fg(r.agent_blocked)),
        label(" blocked "),
        Span::styled("\u{2715}", Style::default().fg(r.agent_error)),
        label(" err "),
        Span::styled("\u{25d0}", Style::default().fg(r.agent_working)),
        label(" work "),
        Span::styled("\u{2713}", Style::default().fg(r.agent_done)),
        label(" done "),
        Span::styled("\u{25c9}", Style::default().fg(r.live)),
        label(" live "),
        Span::styled("\u{25bc}", Style::default().fg(r.worktree_count)),
        label(" wt "),
        Span::styled("\u{25c8}", Style::default().fg(r.dirty_submodule)),
        label(" sub "),
        Span::styled("\u{21e1}", Style::default().fg(r.unpushed_submodule)),
        label(" sub\u{2191} "),
        Span::styled("$", Style::default().fg(r.stash)),
        label(" stash "),
        Span::styled("\u{26a0}", Style::default().fg(r.fetch_failed)),
        label(" fetch "),
        Span::styled("[n]", Style::default().fg(r.file_count)),
        label(" files  "),
    ]
}

/// The always-on key help tail shared by the status bar variants.
fn key_hint_spans<'a>(s: &'a StatusBarTheme, sort_label: &'a str) -> Vec<Span<'a>> {
    vec![
        key_span("Tab", s),
        Span::raw(" switch  "),
        key_span("Enter", s),
        Span::raw(" diff  "),
        key_span("g", s),
        Span::raw(" reload graph  "),
        key_span("r", s),
        Span::raw(" refresh  "),
        key_span("R", s),
        Span::raw(" rescan  "),
        key_span("a", s),
        Span::raw(" add  "),
        key_span("d", s),
        Span::raw(" remove  "),
        key_span("y", s),
        Span::raw(" copy  "),
        key_span("s", s),
        Span::raw(format!(" sort ({})  ", sort_label)),
        key_span("w", s),
        Span::raw(" worktrees  "),
        key_span("S", s),
        Span::raw(" stash list  "),
        key_span("t", s),
        Span::raw(" theme  "),
        key_span("q", s),
        Span::raw(" quit"),
    ]
}

fn dim_sep(theme: &StatusBarTheme) -> Span<'static> {
    Span::styled("│ ", Style::default().fg(theme.dim_separator))
}

fn key_span<'a>(key: &'a str, theme: &StatusBarTheme) -> Span<'a> {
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
}

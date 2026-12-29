use super::*;
use crate::i18n::t;
use crate::text_width::{pad_end, width as cell_width};

impl App {
    pub(super) fn visible_panel_areas(&self) -> Vec<Rect> {
        let mut areas = Vec::with_capacity(5);
        areas.push(self.repo_area);
        areas.push(self.changes_area);
        if self.github_visible {
            areas.push(self.github_area);
        }
        if self.tasks.visible {
            areas.push(self.tasks_area);
        }
        areas.push(self.graph_area);
        areas
    }

    pub(super) fn normalize_panel_borders(&mut self, axis: u16, panels: u16) {
        if axis == 0 || panels < 2 {
            return;
        }
        let gap = 3.min(axis / panels);
        let mut previous = 0;
        for index in 0..panels - 1 {
            let upper = axis - gap * (panels - index - 1);
            let cell = ((self.border_frac[index as usize] * f64::from(axis)).round() as u16)
                .clamp(previous + gap, upper);
            self.border_frac[index as usize] = f64::from(cell) / f64::from(axis);
            previous = cell;
        }
    }

    pub(super) fn resize_panel_border(&mut self, axis: u16, position: u16, index: u8) {
        if axis == 0 {
            return;
        }
        let panels = self.visible_panel_count();
        self.normalize_panel_borders(axis, panels);
        let panels = usize::from(panels);
        let index = usize::from(index);
        if index >= panels - 1 {
            return;
        }
        let gap = 3.min(axis / panels as u16);
        let cell = |i: usize| (self.border_frac[i] * f64::from(axis)).round() as u16;
        let lower = if index == 0 { 0 } else { cell(index - 1) } + gap;
        let upper = if index == panels - 2 {
            axis
        } else {
            cell(index + 1)
        } - gap;
        self.border_frac[index] = f64::from(position.clamp(lower, upper)) / f64::from(axis);
    }

    pub(super) fn clear_expired_messages(&mut self) -> bool {
        let had_error = self.error_message.is_some();
        let had_success = self.success_message.is_some();

        if let Some((_, when)) = &self.error_message
            && when.elapsed().as_secs() >= 5
        {
            self.error_message = None;
        }
        if let Some((_, when)) = &self.success_message
            && when.elapsed().as_secs() >= 3
        {
            self.success_message = None;
        }

        had_error != self.error_message.is_some() || had_success != self.success_message.is_some()
    }
    pub(super) fn draw(&mut self, frame: &mut ratatui::Frame) -> Result<()> {
        let area = frame.area();

        // Vertical: main area + status bar
        let outer = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(3), Constraint::Length(1)])
            .split(area);

        let main_area = outer[0];
        let status_area = outer[1];

        // Three-panel base layout plus independent optional GitHub and Tasks
        // panels (up to 5 panes). Every border drags to resize in both modes.
        self.horizontal_layout = main_area.width >= 100;
        self.github_visible = self.wants_github_panel();
        self.tasks.visible = self.wants_tasks_panel();
        // Never leave focus on a panel that isn't drawn this frame.
        if (!self.github_visible && self.focus == FocusPanel::GitHub)
            || (!self.tasks.visible && self.focus == FocusPanel::Tasks)
        {
            self.focus = FocusPanel::Graph;
        }

        let panels = self.visible_panel_count();
        let axis = if self.horizontal_layout {
            main_area.width
        } else {
            main_area.height
        };
        self.normalize_panel_borders(axis, panels);

        // Panel order: Repos | Changes | [GitHub] | [Tasks] | Git Graph (always last).
        let axis_f = f64::from(axis);
        let mut constraints = Vec::with_capacity(usize::from(panels));
        let mut prev_frac = 0.0;
        for &frac in self.border_frac.iter().take(usize::from(panels - 1)) {
            let size = ((frac - prev_frac) * axis_f).round().max(0.0) as u16;
            constraints.push(Constraint::Length(size));
            prev_frac = frac;
        }
        constraints.push(Constraint::Min(if self.horizontal_layout { 8 } else { 3 }));
        let chunks = Layout::default()
            .direction(if self.horizontal_layout {
                Direction::Horizontal
            } else {
                Direction::Vertical
            })
            .constraints(constraints)
            .split(main_area);

        let repo_area = chunks[0];
        let changes_area = chunks[1];
        let mut next = 2;
        let github_area = if self.github_visible {
            let rect = chunks[next];
            next += 1;
            rect
        } else {
            Rect::default()
        };
        let tasks_area = if self.tasks.visible {
            let rect = chunks[next];
            next += 1;
            rect
        } else {
            Rect::default()
        };
        let graph_area = chunks[next];

        self.repo_area = repo_area;
        self.changes_area = changes_area;
        self.graph_area = graph_area;
        self.github_area = github_area;
        self.tasks_area = tasks_area;
        self.status_area = status_area;

        self.repo_list.focused = self.focus == FocusPanel::Repos;
        self.file_list.focused = self.focus == FocusPanel::Changes;
        self.git_graph.focused = self.focus == FocusPanel::Graph;
        self.github_panel.focused = self.focus == FocusPanel::GitHub;
        self.tasks.panel.focused = self.focus == FocusPanel::Tasks;

        self.file_list.horizontal_layout = self.horizontal_layout;
        self.git_graph.horizontal_layout = self.horizontal_layout;
        self.github_panel.horizontal_layout = self.horizontal_layout;
        self.tasks.panel.horizontal_layout = self.horizontal_layout;

        // Start each render from a blank buffer. Split panels can collapse,
        // logs may have written into the terminal before raw mode, and shorter
        // list/detail content must overwrite old longer content deterministically.
        frame.buffer_mut().reset();

        self.repo_list.pr_worktree_highlight = self.workflow.highlighted_worktree();
        self.repo_list.draw(frame, repo_area)?;
        self.file_list.draw(frame, changes_area)?;
        if self.github_visible {
            self.github_panel.draw(frame, github_area)?;
        }
        if self.tasks.visible {
            self.tasks
                .panel
                .set_github_switch_hint(!self.github_visible && self.has_github_panel_hint());
            self.tasks.panel.draw(frame, tasks_area)?;
        }
        self.git_graph.draw(frame, graph_area)?;

        // Tint both adjoining borders without replacing their lines or corners.
        if self.horizontal_layout {
            use ratatui::style::Style;

            let buf = frame.buffer_mut();
            for (idx, pair) in chunks.windows(2).enumerate() {
                let dragging = self.dragging_border == Some(idx as u8);
                let x_a = pair[0].x + pair[0].width.saturating_sub(1);
                let x_b = pair[1].x;
                let color = if dragging {
                    self.theme.overlay.border_drag_active
                } else {
                    self.theme.overlay.border_drag_idle
                };
                let style = Style::default().fg(color);
                for x in [x_a, x_b] {
                    for y in repo_area.y..repo_area.y + repo_area.height {
                        if let Some(cell) = buf.cell_mut(ratatui::layout::Position::new(x, y)) {
                            cell.set_style(style);
                        }
                    }
                }
            }
        } else if self.dragging_border.is_some() {
            use ratatui::style::Style;
            let style = Style::default().fg(self.theme.overlay.border_drag_active);
            let buf = frame.buffer_mut();
            for (idx, pair) in chunks.windows(2).enumerate() {
                if self.dragging_border != Some(idx as u8) {
                    continue;
                }
                let y = pair[1].y;
                for x in repo_area.x..repo_area.x + repo_area.width {
                    if let Some(cell) = buf.cell_mut(ratatui::layout::Position::new(x, y)) {
                        cell.set_style(style);
                    }
                }
            }
        }

        self.clear_expired_messages();

        self.status_bar.focus = self.focus;
        self.status_bar.sort_order = self.sort_order;
        self.status_bar.error = self.error_message.clone();
        self.status_bar.success = self.success_message.clone();
        let inbox_key = self.active_inbox_key();
        self.status_bar.inbox_hint = self
            .inbox_enabled()
            .then(|| self.workflow.review_count(inbox_key.as_ref()));
        // Only inside a filter category does the status bar swap its repo
        // legend for the picker hint; the root screen keeps the legend.
        self.status_bar.overlay_hint = if self.graph_filter_picker.is_filtering() {
            self.graph_filter_picker.hint_text()
        } else {
            None
        };
        self.status_bar.hover_hint = self.hover_hint.clone();
        self.status_bar.draw(frame, status_area)?;

        // Overlays rendered last
        self.context_menu.draw(frame, area)?;
        self.path_input.draw(frame, area);
        self.commit_box.draw(frame, area);
        self.confirm_dialog.draw(frame, area);
        self.theme_picker.draw(frame, area);
        self.graph_context_menu.draw(frame, area);
        self.graph_filter_picker.draw(frame, area);
        self.picker.draw(frame, area);

        // Update notification overlay
        if let Some(ref version) = self.update_version {
            self.draw_update_notification(frame, main_area, version);
        }

        // Snapshot and highlight the cells actually visible above the panes.
        self.draw_text_selection(frame)?;

        // Help overlay (rendered last so it's on top of everything)
        if let Some(panel) = &self.fetch_diagnostics {
            panel.draw(frame, main_area, &self.theme);
        } else if self.workflow.is_open() {
            self.draw_workflow(frame, main_area);
        } else if self.show_help {
            self.draw_help(frame, main_area);
        }
        self.repo_list.draw_popup(frame, main_area);

        Ok(())
    }
    pub(super) fn draw_update_notification(
        &self,
        frame: &mut ratatui::Frame,
        area: Rect,
        version: &str,
    ) {
        use ratatui::style::Style;
        use ratatui::text::{Line, Span};
        use ratatui::widgets::{Block, Borders, Paragraph};

        let t = &self.theme.overlay;
        let text = format!(" \u{2191} v{version} \u{00b7} gitpane update ");
        let width = text.len() as u16 + 2;
        let height = 3;

        if area.width < width || area.height < height {
            return;
        }

        let x = match self.update_position {
            UpdatePosition::TopRight => area.x + area.width.saturating_sub(width + 1),
            UpdatePosition::TopLeft => area.x + 1,
        };
        let y = area.y;

        let rect = Rect::new(x, y, width, height);

        let line = Line::from(vec![
            Span::styled(" \u{2191} ", Style::default().fg(t.update_toast_arrow)),
            Span::styled(
                format!("v{version}"),
                Style::default().fg(t.update_toast_version),
            ),
            Span::styled(
                " \u{00b7} gitpane update ",
                Style::default().fg(t.update_toast_install),
            ),
        ]);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.update_toast_border));

        let paragraph = Paragraph::new(line).block(block);

        frame.render_widget(ratatui::widgets::Clear, rect);
        frame.render_widget(paragraph, rect);
    }
    pub(super) fn draw_help(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        use ratatui::style::{Modifier, Style};
        use ratatui::text::{Line, Span};
        use ratatui::widgets::{Block, Borders, Paragraph};

        let overlay = &self.theme.overlay;
        let r = &self.theme.repo_list;
        let compact = area.width < 52;
        let col_w = if compact { 9 } else { 12 };
        let key = |k: &str| {
            Span::styled(
                format!("  {} ", pad_end(k, col_w)),
                Style::default().fg(overlay.help_key),
            )
        };
        let sym = |glyph: &str, color: ratatui::style::Color| {
            let pad = col_w.saturating_sub(Span::raw(glyph).width());
            vec![
                Span::raw("  "),
                Span::styled(
                    glyph.to_string(),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!("{:pad$} ", "")),
            ]
        };
        let desc = |d: &str| Span::raw(d.to_string());
        let section = |title: &str| {
            Line::from(Span::styled(
                format!(" {title}"),
                Style::default().add_modifier(Modifier::BOLD),
            ))
        };
        let sym_line = |glyph: &str, color: ratatui::style::Color, d: &str| {
            let mut spans = sym(glyph, color);
            spans.push(desc(d));
            Line::from(spans)
        };

        let mut lines = vec![
            section(t!("help.section_symbols")),
            sym_line("\u{25d0}", r.agent_working, t!("help.symbol_agent_working")),
            sym_line("\u{25b2}", r.agent_blocked, t!("help.symbol_agent_blocked")),
            sym_line("\u{2715}", r.agent_error, t!("help.symbol_agent_error")),
            sym_line("\u{2713}", r.agent_done, t!("help.symbol_agent_done")),
            sym_line("\u{25c9}", r.live, t!("help.symbol_live_session")),
            sym_line("*", r.dirty_marker, t!("help.symbol_dirty")),
            sym_line("~", r.git_op_marker, t!("help.symbol_git_op")),
            sym_line(
                "\u{2191}N / \u{2193}N",
                r.ahead,
                t!("help.symbol_ahead_behind"),
            ),
            sym_line("\u{2193}N main", r.behind, t!("help.symbol_behind_base")),
            sym_line(
                "\u{25b6}N / \u{25bc}N",
                r.worktree_count,
                t!("help.symbol_worktrees"),
            ),
            sym_line(
                "\u{25b8}\u{25c8}N / \u{25be}\u{25c8}N",
                r.dirty_submodule,
                t!("help.symbol_submodules"),
            ),
            sym_line(
                "\u{25c8}",
                r.dirty_submodule,
                t!("help.symbol_dirty_submodule"),
            ),
            sym_line(
                "\u{21e1}",
                r.unpushed_submodule,
                t!("help.symbol_unpushed_submodule"),
            ),
            sym_line("\u{25b6}$N / \u{25bc}$N", r.stash, t!("help.symbol_stash")),
            sym_line("\u{26a0}", r.fetch_failed, t!("help.symbol_fetch_failed")),
            sym_line("[N]", r.file_count, t!("help.symbol_file_count")),
            sym_line(
                "\u{2387} / \u{21b3}",
                r.worktree_subtree_icon,
                t!("help.symbol_subtree_row"),
            ),
            Line::from(""),
            section(t!("help.section_global")),
            Line::from(vec![key("?"), desc(t!("help.toggle_help"))]),
            Line::from(vec![key("Tab"), desc(t!("help.focus_next"))]),
            Line::from(vec![key("Shift+Tab"), desc(t!("help.focus_prev"))]),
            Line::from(vec![key("Esc"), desc(t!("help.escape"))]),
            Line::from(vec![key("r"), desc(t!("help.refresh_all"))]),
        ];
        if self.inbox_enabled() {
            lines.push(Line::from(vec![key("F6"), desc(t!("help.open_inbox"))]));
        }
        lines.extend([
            Line::from(vec![key("F7"), desc(t!("help.fetch_diagnostics"))]),
            Line::from(vec![key("t"), desc(t!("help.theme_picker"))]),
            Line::from(vec![key("L"), desc(t!("help.language_picker"))]),
            Line::from(vec![key("o"), desc(t!("help.open_repo"))]),
            Line::from(vec![key("v"), desc(t!("help.review_changes"))]),
            Line::from(vec![key("G"), desc(t!("help.attach_session"))]),
            Line::from(vec![key("A"), desc(t!("help.next_attention"))]),
            Line::from(vec![key("Menu"), desc(t!("help.context_menu"))]),
            Line::from(vec![key("p / P"), desc(t!("help.pull_push"))]),
            Line::from(vec![key("="), desc(t!("help.toggle_github"))]),
            Line::from(vec![key("T"), desc(t!("help.toggle_tasks"))]),
            Line::from(vec![
                key(t!("help.key_drag_text")),
                desc(t!("help.drag_select")),
            ]),
            Line::from(vec![key("y"), desc(t!("help.copy_item"))]),
            Line::from(vec![key("Ctrl+C"), desc(t!("help.copy_or_quit"))]),
            Line::from(vec![key("q"), desc(t!("help.quit"))]),
        ]);

        match self.focus {
            FocusPanel::Repos => {
                lines.push(Line::from(""));
                lines.push(section(t!("panel.repos")));
                lines.push(Line::from(vec![key("j / k"), desc(t!("help.move"))]));
                lines.push(Line::from(vec![key("a"), desc(t!("help.add_repo"))]));
                lines.push(Line::from(vec![key("d"), desc(t!("help.remove_repo"))]));
                lines.push(Line::from(vec![key("s"), desc(t!("help.cycle_sort"))]));
                lines.push(Line::from(vec![
                    key("w"),
                    desc(t!("help.toggle_worktrees")),
                ]));
                lines.push(Line::from(vec![
                    key("D"),
                    desc(t!("help.show_worktree_date")),
                ]));
                lines.push(Line::from(vec![
                    key("z"),
                    desc(t!("help.show_worktree_size")),
                ]));
                lines.push(Line::from(vec![
                    key("i"),
                    desc(t!("help.worktree_details")),
                ]));
                lines.push(Line::from(vec![
                    key("Z"),
                    desc(t!("help.remeasure_worktree")),
                ]));
                lines.push(Line::from(vec![
                    key("m"),
                    desc(t!("help.toggle_submodules")),
                ]));
                lines.push(Line::from(vec![key("S"), desc(t!("help.toggle_stashes"))]));
                lines.push(Line::from(vec![key("f"), desc(t!("help.focus_mode"))]));
                lines.push(Line::from(vec![
                    key(t!("help.key_right_click")),
                    desc(t!("help.repo_menu")),
                ]));
                lines.push(Line::from(vec![key("R"), desc(t!("help.rescan"))]));
                lines.push(Line::from(vec![key("g"), desc(t!("help.open_graph"))]));
                lines.push(Line::from(vec![key("c"), desc(t!("help.commit"))]));
            }
            FocusPanel::Changes => {
                lines.push(Line::from(""));
                lines.push(section(t!("panel.changes")));
                lines.push(Line::from(vec![key("j / k"), desc(t!("help.move"))]));
                lines.push(Line::from(vec![
                    key("h / l"),
                    desc(t!("help.scroll_horizontal")),
                ]));
                lines.push(Line::from(vec![key("Enter"), desc(t!("help.open_diff"))]));
                lines.push(Line::from(vec![
                    key("Esc / h"),
                    desc(t!("help.close_diff")),
                ]));
                lines.push(Line::from(vec![key("c"), desc(t!("help.commit"))]));
            }
            FocusPanel::Graph => {
                lines.push(Line::from(""));
                lines.push(section(t!("panel.graph")));
                lines.push(Line::from(vec![key("j / k"), desc(t!("help.move"))]));
                lines.push(Line::from(vec![
                    key("h / l"),
                    desc(t!("help.scroll_horizontal")),
                ]));
                lines.push(Line::from(vec![
                    key("Enter"),
                    desc(t!("help.open_commit_files")),
                ]));
                lines.push(Line::from(vec![
                    key(t!("help.key_right_click_or_x")),
                    desc(t!("help.filter_graph")),
                ]));
                lines.push(Line::from(""));
                lines.push(section(t!("help.section_search")));
                lines.push(Line::from(vec![key("/"), desc(t!("help.search_commits"))]));
                lines.push(Line::from(vec![key("n / N"), desc(t!("help.next_match"))]));
                lines.push(Line::from(""));
                lines.push(section(t!("help.section_view")));
                lines.push(Line::from(vec![key("f"), desc(t!("help.first_parent"))]));
                lines.push(Line::from(vec![key("c"), desc(t!("help.toggle_branch"))]));
                lines.push(Line::from(vec![key("H"), desc(t!("help.expand_all"))]));
            }
            FocusPanel::GitHub => {
                lines.push(Line::from(""));
                lines.push(section(t!("panel.github")));
                lines.push(Line::from(vec![key("j / k"), desc(t!("help.move_scroll"))]));
                lines.push(Line::from(vec![
                    key("h / l"),
                    desc(t!("help.scroll_horizontal")),
                ]));
                lines.push(Line::from(vec![
                    key("Enter"),
                    desc(t!("help.preview_open")),
                ]));
                lines.push(Line::from(vec![key("Esc"), desc(t!("help.close_preview"))]));
                lines.push(Line::from(vec![key("c"), desc(t!("help.cycle_pr_state"))]));
                lines.push(Line::from(vec![key("="), desc(t!("help.hide_panel"))]));
            }
            FocusPanel::Tasks => {
                lines.push(Line::from(""));
                lines.push(section(t!("panel.tasks")));
                lines.push(Line::from(vec![key("j / k"), desc(t!("help.move_scroll"))]));
                lines.push(Line::from(vec![
                    key("h / l"),
                    desc(t!("help.scroll_horizontal")),
                ]));
                lines.push(Line::from(vec![key("Enter"), desc(t!("help.task_detail"))]));
                lines.push(Line::from(vec![key("w"), desc(t!("help.claim_task"))]));
                lines.push(Line::from(vec![key("Esc"), desc(t!("help.close_detail"))]));
                lines.push(Line::from(vec![
                    key("c"),
                    desc(t!("help.cycle_task_state")),
                ]));
                lines.push(Line::from(vec![key("T"), desc(t!("help.hide_panel"))]));
            }
        }

        if !self.config.keybindings.is_empty() {
            lines.push(Line::from(""));
            lines.push(section(t!("help.section_custom")));
            for kb in &self.config.keybindings {
                let label = kb.desc.as_deref().unwrap_or(&kb.command);
                lines.push(Line::from(vec![key(&kb.key), desc(label)]));
            }
        }

        let total_lines = lines.len() as u16;
        let height = (total_lines + 2).min(area.height);
        let inner_height = height.saturating_sub(2);
        let max_scroll = total_lines.saturating_sub(inner_height);
        self.help_max_scroll = max_scroll;
        self.help_scroll = self.help_scroll.min(max_scroll);

        let panel_name = match self.focus {
            FocusPanel::Repos => t!("panel.repos"),
            FocusPanel::Changes => t!("panel.changes"),
            FocusPanel::Graph => t!("panel.graph"),
            FocusPanel::GitHub => t!("panel.github"),
            FocusPanel::Tasks => t!("panel.tasks"),
        };
        let footer = if max_scroll > 0 {
            let pct = ((u32::from(self.help_scroll) * 100) / u32::from(max_scroll)).min(100);
            format!(" {} ", t!("help.footer_scroll", pct = pct))
        } else {
            format!(" {} ", t!("help.footer_close"))
        };
        let title = format!(" {} ", t!("help.title", panel = panel_name));
        // Size the popup to its widest line (+2 borders, +2 right padding), title
        // or footer so nothing gets clipped when space allows.
        let content_width = lines.iter().map(|l| l.width()).max().unwrap_or(0) as u16;
        let chrome_width = cell_width(&title).max(cell_width(&footer)) as u16;
        let width = (content_width + 4).max(chrome_width + 2).min(area.width);
        let x = area.x + (area.width.saturating_sub(width)) / 2;
        let y = area.y + (area.height.saturating_sub(height)) / 2;
        let help_area = Rect::new(x, y, width, height);
        self.help_area = help_area;

        let block = Block::default()
            .title(title)
            .title_bottom(footer)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(overlay.help_border))
            .style(Style::default().bg(overlay.help_bg));

        frame.render_widget(ratatui::widgets::Clear, help_area);
        let paragraph = Paragraph::new(lines)
            .block(block)
            .scroll((self.help_scroll, 0));
        frame.render_widget(paragraph, help_area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn traditional_chinese_help_overlay_stays_boxed_on_wide_and_narrow_terminals() {
        crate::i18n::set_language("zh-TW");
        let mut app = App::new(Config {
            root_dirs: vec![],
            ..Config::default()
        })
        .unwrap();
        app.show_help = true;
        for width in [100, 40] {
            let mut terminal = Terminal::new(TestBackend::new(width, 80)).unwrap();
            terminal.draw(|frame| app.draw(frame).unwrap()).unwrap();
            let area = app.help_area;
            let buffer = terminal.backend().buffer();
            let mut text = String::new();
            for y in area.top()..area.bottom() {
                let mut x = area.left();
                while x < area.right() {
                    let symbol = buffer[(x, y)].symbol();
                    text.push_str(symbol);
                    x += cell_width(symbol).max(1) as u16;
                }
                // A split wide character would push the walk past the border.
                assert_eq!(x, area.right());
                assert!(text.ends_with(['│', '┐', '┘']), "{text}");
                text.push('\n');
            }
            for expected in ["說明與符號 · 儲存庫", "選擇介面語言", "拖曳文字"] {
                assert!(text.contains(expected), "{text}");
            }
        }
    }
}

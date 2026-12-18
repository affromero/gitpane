use super::*;

impl App {
    pub(super) fn normalize_panel_borders(&mut self, axis: u16, show_github: bool) {
        if axis == 0 {
            return;
        }
        let panels = if show_github { 4 } else { 3 };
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
        self.normalize_panel_borders(axis, self.aux_panel_visible());
        let panels = if self.aux_panel_visible() { 4 } else { 3 };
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

        // Three-panel layout (plus an optional 4th GitHub or Tasks panel).
        // Every border drags to resize in both orientations.
        self.horizontal_layout = main_area.width >= 100;
        let active_aux = self.active_aux_panel();
        let show_aux = active_aux.is_some();
        self.github_visible = active_aux == Some(AuxPanel::GitHub);
        self.tasks.visible = active_aux == Some(AuxPanel::Tasks);
        // Never leave focus on a panel that isn't drawn this frame.
        if (!self.github_visible && self.focus == FocusPanel::GitHub)
            || (!self.tasks.visible && self.focus == FocusPanel::Tasks)
        {
            self.focus = FocusPanel::Graph;
        }

        let axis = if self.horizontal_layout {
            main_area.width
        } else {
            main_area.height
        };
        self.normalize_panel_borders(axis, show_aux);

        // Panel order: Repos | Changes | [Tasks / GitHub] | Git Graph (always last).
        let (repo_area, changes_area, graph_area, github_area) = if self.horizontal_layout {
            let w = main_area.width as f64;
            let c1 = (self.border_frac[0] * w).round() as u16;
            let c2 = ((self.border_frac[1] - self.border_frac[0]) * w).round() as u16;
            if show_aux {
                // Aux panel (Tasks or GitHub) sits in slot 3; Git Graph stays last
                // and takes the remainder so dragging border 2 resizes them together.
                let c3 = ((self.border_frac[2] - self.border_frac[1]) * w).round() as u16;
                let chunks = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([
                        Constraint::Length(c1),
                        Constraint::Length(c2),
                        Constraint::Length(c3),
                        Constraint::Min(8),
                    ])
                    .split(main_area);
                (chunks[0], chunks[1], chunks[3], chunks[2])
            } else {
                let chunks = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([
                        Constraint::Length(c1),
                        Constraint::Length(c2),
                        Constraint::Min(8),
                    ])
                    .split(main_area);
                (chunks[0], chunks[1], chunks[2], Rect::default())
            }
        } else {
            let h = main_area.height as f64;
            let r1 = (self.border_frac[0] * h).round() as u16;
            let r2 = ((self.border_frac[1] - self.border_frac[0]) * h).round() as u16;
            if show_aux {
                let r3 = ((self.border_frac[2] - self.border_frac[1]) * h).round() as u16;
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(r1),
                        Constraint::Length(r2),
                        Constraint::Length(r3),
                        Constraint::Min(3),
                    ])
                    .split(main_area);
                (chunks[0], chunks[1], chunks[3], chunks[2])
            } else {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(r1),
                        Constraint::Length(r2),
                        Constraint::Min(3),
                    ])
                    .split(main_area);
                (chunks[0], chunks[1], chunks[2], Rect::default())
            }
        };

        self.repo_area = repo_area;
        self.changes_area = changes_area;
        self.graph_area = graph_area;
        self.github_area = github_area;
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
        match active_aux {
            Some(AuxPanel::GitHub) => self.github_panel.draw(frame, github_area)?,
            Some(AuxPanel::Tasks) => self.tasks.panel.draw(frame, github_area)?,
            None => {}
        }
        self.git_graph.draw(frame, graph_area)?;

        // Paint thick seam borders in horizontal mode to signal "draggable".
        // Vertical mode doesn't need this — the full-width horizontal borders
        // are already easy grab targets, and painting over them destroys titles.
        if self.horizontal_layout {
            use ratatui::style::Style;

            let buf = frame.buffer_mut();
            let third_x = if show_aux {
                github_area.x
            } else {
                graph_area.x
            };
            let mut seams = vec![
                (
                    self.dragging_border == Some(0),
                    repo_area.x + repo_area.width.saturating_sub(1),
                    changes_area.x,
                ),
                (
                    self.dragging_border == Some(1),
                    changes_area.x + changes_area.width.saturating_sub(1),
                    third_x,
                ),
            ];
            if show_aux {
                seams.push((
                    self.dragging_border == Some(2),
                    github_area.x + github_area.width.saturating_sub(1),
                    graph_area.x,
                ));
            }
            for (dragging, x_a, x_b) in seams {
                let color = if dragging {
                    self.theme.overlay.border_drag_active
                } else {
                    self.theme.overlay.border_drag_idle
                };
                let style = Style::default().fg(color);
                for x in [x_a, x_b] {
                    for y in repo_area.y..repo_area.y + repo_area.height {
                        if let Some(cell) = buf.cell_mut(ratatui::layout::Position::new(x, y)) {
                            cell.set_symbol("█");
                            cell.set_style(style);
                        }
                    }
                }
            }
        } else if self.dragging_border.is_some() {
            use ratatui::style::Style;
            let style = Style::default().fg(self.theme.overlay.border_drag_active);
            let buf = frame.buffer_mut();
            let third_y = if show_aux {
                github_area.y
            } else {
                graph_area.y
            };
            let mut seams = vec![
                (self.dragging_border == Some(0), changes_area.y),
                (self.dragging_border == Some(1), third_y),
            ];
            if show_aux {
                seams.push((self.dragging_border == Some(2), graph_area.y));
            }
            for (dragging, y) in seams {
                if !dragging {
                    continue;
                }
                // Paint just the border characters (skip first col = title area preserved)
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

        let t = &self.theme.overlay;
        let r = &self.theme.repo_list;
        let compact = area.width < 52;
        let col_w = if compact { 9 } else { 12 };
        let key =
            |k: &str| Span::styled(format!("  {k:<col_w$} "), Style::default().fg(t.help_key));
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
            section("Symbols"),
            sym_line("\u{25d0}", r.agent_working, "Agent working"),
            sym_line("\u{25b2}", r.agent_blocked, "Agent blocked (needs input)"),
            sym_line("\u{2715}", r.agent_error, "Agent error"),
            sym_line("\u{2713}", r.agent_done, "Agent done"),
            sym_line("\u{25c9}", r.live, "Live terminal session"),
            sym_line("*", r.dirty_marker, "Uncommitted changes"),
            sym_line("~", r.git_op_marker, "Git operation running"),
            sym_line(
                "\u{2191}N / \u{2193}N",
                r.ahead,
                "Commits ahead / behind upstream",
            ),
            sym_line(
                "\u{2193}N main",
                r.behind,
                "Commits behind default/base branch",
            ),
            sym_line(
                "\u{25b6}N / \u{25bc}N",
                r.worktree_count,
                "Collapsed / expanded worktrees",
            ),
            sym_line(
                "\u{25b8}\u{25c8}N / \u{25be}\u{25c8}N",
                r.dirty_submodule,
                "Collapsed / expanded submodules",
            ),
            sym_line("\u{25c8}", r.dirty_submodule, "Dirty submodule"),
            sym_line(
                "\u{21e1}",
                r.unpushed_submodule,
                "Unpushed submodule commits",
            ),
            sym_line("\u{25b6}$N / \u{25bc}$N", r.stash, "Stashed changes"),
            sym_line("\u{26a0}", r.fetch_failed, "Remote fetch failed (F7)"),
            sym_line("[N]", r.file_count, "Changed file count"),
            sym_line(
                "\u{2387} / \u{21b3}",
                r.worktree_subtree_icon,
                "Worktree / submodule row",
            ),
            Line::from(""),
            section("Global"),
            Line::from(vec![key("?"), desc("Toggle this help")]),
            Line::from(vec![key("Tab"), desc("Cycle focus forward")]),
            Line::from(vec![key("Shift+Tab"), desc("Cycle focus backward")]),
            Line::from(vec![key("Esc"), desc("Clear selection / close / go back")]),
            Line::from(vec![key("r"), desc("Refresh all repos")]),
        ];
        if self.inbox_enabled() {
            lines.push(Line::from(vec![key("F6"), desc("Open PR inbox")]));
        }
        lines.extend([
            Line::from(vec![
                key("F7"),
                desc("Fetch selected repo with diagnostics"),
            ]),
            Line::from(vec![key("t"), desc("Theme picker")]),
            Line::from(vec![key("o"), desc("Open repo/worktree")]),
            Line::from(vec![key("v"), desc("Review changes (new window)")]),
            Line::from(vec![key("G"), desc("Attach live session")]),
            Line::from(vec![
                key("A"),
                desc("Jump to next session needing attention"),
            ]),
            Line::from(vec![
                key("Menu"),
                desc("Context menu (right-click fallback)"),
            ]),
            Line::from(vec![key("p / P"), desc("Pull / push repo/worktree")]),
            Line::from(vec![key("="), desc("Toggle GitHub panel")]),
            Line::from(vec![key("T"), desc("Toggle Tasks panel")]),
            Line::from(vec![key("Drag text"), desc("Select text; release copies")]),
            Line::from(vec![key("y"), desc("Copy selection or current item")]),
            Line::from(vec![key("Ctrl+C"), desc("Copy selection, otherwise quit")]),
            Line::from(vec![key("q"), desc("Quit")]),
        ]);

        match self.focus {
            FocusPanel::Repos => {
                lines.push(Line::from(""));
                lines.push(section("Repos"));
                lines.push(Line::from(vec![key("j / k"), desc("Move up / down")]));
                lines.push(Line::from(vec![key("a"), desc("Add repo")]));
                lines.push(Line::from(vec![
                    key("d"),
                    desc("Remove repo / worktree (confirm)"),
                ]));
                lines.push(Line::from(vec![key("s"), desc("Cycle sort order")]));
                lines.push(Line::from(vec![key("w"), desc("Toggle worktrees")]));
                lines.push(Line::from(vec![key("m"), desc("Toggle submodules")]));
                lines.push(Line::from(vec![key("S"), desc("Toggle stashes")]));
                lines.push(Line::from(vec![
                    key("f"),
                    desc("Focus mode (dim unselected)"),
                ]));
                lines.push(Line::from(vec![
                    key("Right-click"),
                    desc("Menu: new worktree, push/pull, \u{2026}"),
                ]));
                lines.push(Line::from(vec![key("R"), desc("Rescan repos")]));
                lines.push(Line::from(vec![key("g"), desc("Open git graph")]));
                lines.push(Line::from(vec![key("c"), desc("Commit")]));
            }
            FocusPanel::Changes => {
                lines.push(Line::from(""));
                lines.push(section("Changes"));
                lines.push(Line::from(vec![key("j / k"), desc("Move up / down")]));
                lines.push(Line::from(vec![key("Enter"), desc("Open diff view")]));
                lines.push(Line::from(vec![key("Esc / h"), desc("Close diff view")]));
                lines.push(Line::from(vec![key("c"), desc("Commit")]));
            }
            FocusPanel::Graph => {
                lines.push(Line::from(""));
                lines.push(section("Graph"));
                lines.push(Line::from(vec![key("j / k"), desc("Move up / down")]));
                lines.push(Line::from(vec![key("h / l"), desc("Scroll left / right")]));
                lines.push(Line::from(vec![key("Enter"), desc("Open commit files")]));
                lines.push(Line::from(vec![
                    key("Right-click / x"),
                    desc("Filter graph"),
                ]));
                lines.push(Line::from(""));
                lines.push(section("Search"));
                lines.push(Line::from(vec![key("/"), desc("Search commits")]));
                lines.push(Line::from(vec![key("n / N"), desc("Next / prev match")]));
                lines.push(Line::from(""));
                lines.push(section("View"));
                lines.push(Line::from(vec![key("f"), desc("First-parent mode")]));
                lines.push(Line::from(vec![key("c"), desc("Collapse / expand branch")]));
                lines.push(Line::from(vec![key("H"), desc("Expand all collapsed")]));
            }
            FocusPanel::GitHub => {
                lines.push(Line::from(""));
                lines.push(section("GitHub"));
                lines.push(Line::from(vec![key("j / k"), desc("Move / scroll")]));
                lines.push(Line::from(vec![
                    key("Enter"),
                    desc("Preview, then open in browser"),
                ]));
                lines.push(Line::from(vec![key("Esc"), desc("Close preview")]));
                lines.push(Line::from(vec![
                    key("c"),
                    desc("Cycle open / all / closed"),
                ]));
                lines.push(Line::from(vec![key("="), desc("Hide panel")]));
            }
            FocusPanel::Tasks => {
                lines.push(Line::from(""));
                lines.push(section("Tasks"));
                lines.push(Line::from(vec![key("j / k"), desc("Move / scroll")]));
                lines.push(Line::from(vec![key("Enter"), desc("Toggle task detail")]));
                lines.push(Line::from(vec![
                    key("w"),
                    desc("Claim, create worktree & launch agent"),
                ]));
                lines.push(Line::from(vec![key("Esc"), desc("Close detail")]));
                lines.push(Line::from(vec![
                    key("c"),
                    desc("Cycle active / ready / all / closed"),
                ]));
                lines.push(Line::from(vec![key("T"), desc("Hide panel")]));
            }
        }

        if !self.config.keybindings.is_empty() {
            lines.push(Line::from(""));
            lines.push(section("Custom"));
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

        // Size the popup to its widest line (+2 borders, +2 right padding) so
        // no description gets clipped when space allows.
        let content_width = lines.iter().map(|l| l.width()).max().unwrap_or(0) as u16;
        let width = (content_width + 4).min(area.width);
        let x = area.x + (area.width.saturating_sub(width)) / 2;
        let y = area.y + (area.height.saturating_sub(height)) / 2;
        let help_area = Rect::new(x, y, width, height);
        self.help_area = help_area;

        let panel_name = match self.focus {
            FocusPanel::Repos => "Repos",
            FocusPanel::Changes => "Changes",
            FocusPanel::Graph => "Graph",
            FocusPanel::GitHub => "GitHub",
            FocusPanel::Tasks => "Tasks",
        };
        let footer = if max_scroll > 0 {
            let pct = ((u32::from(self.help_scroll) * 100) / u32::from(max_scroll)).min(100);
            format!(" j/k scroll ({pct}%) \u{00b7} Esc close ")
        } else {
            " ? / Esc close ".to_string()
        };
        let block = Block::default()
            .title(format!(" Help & Symbols \u{00b7} {panel_name} "))
            .title_bottom(footer)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.help_border))
            .style(Style::default().bg(t.help_bg));

        frame.render_widget(ratatui::widgets::Clear, help_area);
        let paragraph = Paragraph::new(lines)
            .block(block)
            .scroll((self.help_scroll, 0));
        frame.render_widget(paragraph, help_area);
    }
}

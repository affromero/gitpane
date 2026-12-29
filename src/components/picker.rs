use color_eyre::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState},
};
use std::sync::Arc;

use crate::action::Action;
use crate::components::fit_wide_text;
use crate::i18n::t;
use crate::theme::Theme;

/// Generic single-choice list overlay used for "ask" placement and "go to
/// session". Each choice is `(label, value)`; on Enter it emits the chosen
/// `value` via [`Action::PickerChose`], routed by the caller's pending state.
pub(crate) struct Picker {
    pub visible: bool,
    title: String,
    choices: Vec<(String, String)>,
    state: ListState,
    theme: Arc<Theme>,
}

impl Picker {
    pub fn new(theme: Arc<Theme>) -> Self {
        Self {
            visible: false,
            title: String::new(),
            choices: Vec::new(),
            state: ListState::default(),
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Arc<Theme>) {
        self.theme = theme;
    }

    pub fn show(&mut self, title: &str, choices: Vec<(String, String)>) {
        self.title = title.to_string();
        self.choices = choices;
        self.state.select(Some(0));
        self.visible = true;
    }

    /// Move the highlight to the choice with this value, if it is listed.
    pub fn select_value(&mut self, value: &str) {
        if let Some(index) = self.choices.iter().position(|(_, v)| v == value) {
            self.state.select(Some(index));
        }
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.choices.clear();
        self.state.select(None);
    }

    fn select_next(&mut self) {
        if self.choices.is_empty() {
            return;
        }
        let next = match self.state.selected() {
            Some(i) => (i + 1).min(self.choices.len() - 1),
            None => 0,
        };
        self.state.select(Some(next));
    }

    fn select_prev(&mut self) {
        let prev = match self.state.selected() {
            Some(i) => i.saturating_sub(1),
            None => 0,
        };
        self.state.select(Some(prev));
    }

    pub fn handle_key_event(&mut self, key: KeyEvent) -> Result<Option<Action>> {
        if !self.visible {
            return Ok(None);
        }
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.select_next();
                Ok(None)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.select_prev();
                Ok(None)
            }
            KeyCode::Enter => {
                if let Some(i) = self.state.selected()
                    && let Some((_, value)) = self.choices.get(i)
                {
                    return Ok(Some(Action::PickerChose(value.clone())));
                }
                Ok(None)
            }
            KeyCode::Esc | KeyCode::Char('q') => Ok(Some(Action::PickerCancel)),
            _ => Ok(None),
        }
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect) {
        if !self.visible {
            return;
        }

        let t = &self.theme.overlay;
        let inner_height = (self.choices.len() as u16).max(1);
        let height = (inner_height + 2).min(area.height.saturating_sub(4)).max(5);
        let title = t!("picker.title", title = self.title);
        let width = self
            .choices
            .iter()
            .fold(fit_wide_text(44, &title, 2), |width, (label, _)| {
                fit_wide_text(width, label, 4)
            })
            .min(area.width.saturating_sub(4));

        let [vert] = Layout::vertical([Constraint::Length(height)])
            .flex(Flex::Center)
            .areas(area);
        let [rect] = Layout::horizontal([Constraint::Length(width)])
            .flex(Flex::Center)
            .areas(vert);

        frame.render_widget(Clear, rect);

        let items: Vec<ListItem> = self
            .choices
            .iter()
            .map(|(label, _)| ListItem::new(Line::from(Span::raw(format!(" {label} ")))))
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(t.context_menu_border)),
            )
            .highlight_style(
                Style::default()
                    .bg(t.context_menu_selection_bg)
                    .add_modifier(Modifier::BOLD),
            );

        frame.render_stateful_widget(list, rect, &mut self.state);
    }
}

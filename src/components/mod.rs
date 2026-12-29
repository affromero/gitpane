pub(crate) mod commit_box;
pub(crate) mod confirm_dialog;
pub(crate) mod context_menu;
pub(crate) mod file_list;
pub(crate) mod git_graph;
pub(crate) mod github_panel;
pub(crate) mod graph_menu;
#[cfg(test)]
mod i18n_tests;
pub(crate) mod path_input;
pub(crate) mod picker;
pub(crate) mod repo_list;
pub(crate) mod scroll_pane;
pub(crate) mod status_bar;
pub(crate) mod tasks_panel;
pub(crate) mod theme_picker;

use color_eyre::Result;
use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;
use tokio::sync::mpsc::UnboundedSender;

use crate::action::Action;

/// Rendered rows. The cell covered by a wide character is dropped, and every
/// row is checked to still occupy exactly `width` cells.
#[cfg(test)]
pub(crate) fn test_screen(width: u16, height: u16, draw: impl FnOnce(&mut Frame)) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(draw).unwrap();
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            let symbol = buffer[(x, y)].symbol();
            text.push_str(symbol);
            x += crate::text_width::width(symbol).max(1) as u16;
        }
        assert_eq!(x, width, "a wide character crosses the edge in row {y}");
        text.push('\n');
    }
    text
}

pub(crate) trait Component {
    fn register_action_handler(&mut self, _tx: UnboundedSender<Action>) -> Result<()> {
        Ok(())
    }

    fn init(&mut self) -> Result<()> {
        Ok(())
    }

    fn handle_key_event(&mut self, _key: KeyEvent) -> Result<Option<Action>> {
        Ok(None)
    }

    fn handle_mouse_event(&mut self, _mouse: MouseEvent) -> Result<Option<Action>> {
        Ok(None)
    }

    fn update(&mut self, _action: Action) -> Result<Option<Action>> {
        Ok(None)
    }

    fn draw(&mut self, frame: &mut Frame, area: Rect) -> Result<()>;

    /// Drop any in-flight mouse drag. The app calls this on every press: mouse
    /// events are routed by pointer position, so a drag released outside the panel
    /// that started it is never delivered to that panel and would otherwise stay
    /// armed for the next drag that wanders in.
    fn cancel_drag(&mut self) {}
}

/// Popup width: `base`, widened when text with wide (East Asian) characters
/// needs more. `chrome` is the cells taken by borders and padding.
pub(crate) fn fit_wide_text(base: u16, text: &str, chrome: u16) -> u16 {
    let cells = crate::text_width::width(text);
    if cells == text.chars().count() {
        return base;
    }
    base.max(u16::try_from(cells).map_or(u16::MAX, |cells| cells.saturating_add(chrome)))
}

/// Case-insensitive substring filter over a list of item strings.
/// Tracks the underlying indices that match the current query so callers can
/// either render a filtered view or jump/highlight within the full list.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListFilter {
    query: String,
    /// Underlying indices matching the query (all indices when empty).
    matches: Vec<usize>,
}

impl ListFilter {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn is_active(&self) -> bool {
        !self.query.is_empty()
    }

    pub fn clear(&mut self) {
        self.query.clear();
        self.matches.clear();
    }

    pub fn push(&mut self, c: char) {
        self.query.push(c);
    }

    pub fn pop(&mut self) {
        self.query.pop();
    }

    /// Rebuild `matches` against `items`. Call after any query or item change.
    pub fn rebuild(&mut self, items: &[String]) {
        let q = self.query.to_lowercase();
        self.matches = if q.is_empty() {
            (0..items.len()).collect()
        } else {
            items
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.to_lowercase().contains(&q).then_some(i))
                .collect()
        };
    }

    pub fn count(&self) -> usize {
        self.matches.len()
    }

    pub fn matches(&self) -> &[usize] {
        &self.matches
    }

    /// The underlying index of the n-th matching item, or `None` out of range.
    pub fn visible_at(&self, filtered_pos: usize) -> Option<usize> {
        self.matches.get(filtered_pos).copied()
    }

    /// Position (0-based) of an underlying index within the matches, if it
    /// currently matches.
    pub fn position_of(&self, idx: usize) -> Option<usize> {
        self.matches.binary_search(&idx).ok()
    }

    pub fn selected_match(&self, selected: Option<usize>) -> Option<usize> {
        selected
            .filter(|&i| self.position_of(i).is_some())
            .or_else(|| self.visible_at(0))
    }

    pub fn step(&self, selected: Option<usize>, delta: isize) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        let pos = selected.and_then(|i| self.position_of(i));
        let next = match pos {
            Some(pos) => (pos as isize + delta).rem_euclid(self.count() as isize) as usize,
            None if delta > 0 => 0,
            None => self.count() - 1,
        };
        self.visible_at(next)
    }
}

/// Split `text` into spans with the (first) case-insensitive occurrence of
/// `query` styled as `match_style` and the rest as `base`. Map lowercase byte
/// offsets back to the original characters, including expanding case folds.
pub(crate) fn highlight_matches<'a>(
    text: &'a str,
    query: &str,
    base: Style,
    match_style: Style,
) -> Vec<Span<'a>> {
    if query.is_empty() {
        return vec![Span::styled(text, base)];
    }
    let q = query.to_lowercase();
    highlight_matches_lower(text, &q, base, match_style)
}

/// Like [`highlight_matches`], taking a pre-lowercased query so callers rendering
/// many rows avoid lowercasing the query per row.
pub(crate) fn highlight_matches_lower<'a>(
    text: &'a str,
    query_lower: &str,
    base: Style,
    match_style: Style,
) -> Vec<Span<'a>> {
    if query_lower.is_empty() {
        return vec![Span::styled(text, base)];
    }
    let lower = text.to_lowercase();
    match lower.find(query_lower) {
        Some(start) => {
            let end = start + query_lower.len();
            let mut folded_offset = 0;
            let mut original_start = None;
            let mut original_end = None;
            for (offset, ch) in text.char_indices() {
                let next = folded_offset + ch.to_lowercase().map(char::len_utf8).sum::<usize>();
                if folded_offset <= start && start < next {
                    original_start = Some(offset);
                }
                if folded_offset < end && end <= next {
                    original_end = Some(offset + ch.len_utf8());
                    break;
                }
                folded_offset = next;
            }
            if let (Some(start), Some(end)) = (original_start, original_end) {
                vec![
                    Span::styled(&text[..start], base),
                    Span::styled(&text[start..end], match_style),
                    Span::styled(&text[end..], base),
                ]
            } else {
                vec![Span::styled(text, base)]
            }
        }
        None => vec![Span::styled(text, base)],
    }
}

/// Compute the visible item range `(start..end)` and windowed `ListState` for a
/// uniform single-row ratatui `List`, updating `state` identically to
/// `List::render` so callers only allocate `ListItem`s for visible rows.
pub(crate) fn list_viewport_window(
    total: usize,
    list_area: Rect,
    state: &mut ratatui::widgets::ListState,
) -> (std::ops::Range<usize>, ratatui::widgets::ListState) {
    list_viewport_window_by(total, |_| 1, list_area, state)
}

/// [`list_viewport_window`] for items of differing heights, following
/// `List::render` with no scroll padding.
pub(crate) fn list_viewport_window_by(
    total: usize,
    height_of: impl Fn(usize) -> usize,
    list_area: Rect,
    state: &mut ratatui::widgets::ListState,
) -> (std::ops::Range<usize>, ratatui::widgets::ListState) {
    if list_area.is_empty() {
        return (0..0, ratatui::widgets::ListState::default());
    }
    if total == 0 {
        state.select(None);
        return (0..0, ratatui::widgets::ListState::default());
    }
    if state.selected().is_some_and(|s| s >= total) {
        state.select(Some(total - 1));
    }
    let max_height = usize::from(list_area.height);
    let offset = state.offset().min(total - 1);
    let mut first = offset;
    let mut last = offset;
    let mut height = 0;
    while last < total && height + height_of(last) <= max_height {
        height += height_of(last);
        last += 1;
    }
    let index_to_display = state.selected().unwrap_or(offset);
    while index_to_display >= last {
        height += height_of(last);
        last += 1;
        while height > max_height {
            height = height.saturating_sub(height_of(first));
            first += 1;
        }
    }
    while index_to_display < first {
        first -= 1;
        height += height_of(first);
        while height > max_height {
            last -= 1;
            height = height.saturating_sub(height_of(last));
        }
    }
    *state.offset_mut() = first;
    let local_selected = state
        .selected()
        .filter(|s| (first..last).contains(s))
        .map(|s| s - first);
    (
        first..last,
        ratatui::widgets::ListState::default()
            .with_offset(0)
            .with_selected(local_selected),
    )
}

#[cfg(test)]
mod list_filter_tests {
    use super::ListFilter;

    #[test]
    fn highlight_uses_original_offsets_after_expanding_case_fold() {
        use ratatui::style::{Modifier, Style};
        let base = Style::default();
        let marked = base.add_modifier(Modifier::BOLD);
        let spans = super::highlight_matches("İxx", "x", base, marked);
        assert_eq!(
            spans.iter().map(|s| s.content.as_ref()).collect::<String>(),
            "İxx"
        );
        assert_eq!(spans[0].content, "İ");
        assert_eq!(spans[1].content, "x");
        assert_eq!(spans[1].style, marked);
    }

    #[test]
    fn matches_are_case_insensitive_substrings() {
        let items: Vec<String> = ["Hello", "world", "hello!", ""]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut f = ListFilter::default();
        f.rebuild(&items);
        assert_eq!(f.count(), 4);
        f.push('h');
        f.push('e');
        f.rebuild(&items);
        assert_eq!(f.matches(), &[0, 2]);
        assert_eq!(f.visible_at(1), Some(2));
        assert_eq!(f.position_of(0), Some(0));
        // no matches
        f.clear();
        f.push('z');
        f.rebuild(&items);
        assert_eq!(f.count(), 0);
        assert_eq!(f.visible_at(0), None);
    }

    #[test]
    fn pop_and_clear_restore_full_list() {
        let items: Vec<String> = ["abc", "def"].iter().map(|s| s.to_string()).collect();
        let mut f = ListFilter::default();
        f.rebuild(&items);
        f.push('a');
        f.rebuild(&items);
        assert_eq!(f.count(), 1);
        f.pop();
        f.rebuild(&items);
        assert_eq!(f.matches(), &[0, 1]);
        f.push('d');
        f.rebuild(&items);
        assert_eq!(f.matches(), &[1]);
        f.clear();
        assert_eq!(f.query(), "");
        assert!(f.matches().is_empty());
        f.rebuild(&items);
        assert_eq!(f.matches(), &[0, 1]);
        assert!(!f.is_active());
    }

    #[test]
    fn windowing_by_height_matches_ratatui_for_multi_line_items() {
        use ratatui::layout::Rect;
        use ratatui::widgets::{List, ListItem, ListState, StatefulWidget};

        let height_of = |index: usize| [1, 2, 3, 1, 1, 2][index % 6];
        let item = |index: usize| ListItem::new(format!("row {index}\n").repeat(height_of(index)));
        for total in [1usize, 3, 13] {
            for height in [1u16, 2, 4, 7, 40] {
                for selected in [None, Some(0), Some(2), Some(5), Some(12), Some(20)] {
                    for offset in [0usize, 1, 4, 12, 30] {
                        let area = Rect::new(0, 0, 10, height);
                        let case =
                            format!("total={total} height={height} sel={selected:?} off={offset}");
                        let start = ListState::default()
                            .with_offset(offset)
                            .with_selected(selected);

                        let mut expected = start;
                        let mut full = ratatui::buffer::Buffer::empty(area);
                        let items: Vec<ListItem> = (0..total).map(item).collect();
                        StatefulWidget::render(List::new(items), area, &mut full, &mut expected);

                        let mut actual = start;
                        let (range, mut local) =
                            super::list_viewport_window_by(total, height_of, area, &mut actual);
                        let mut windowed = ratatui::buffer::Buffer::empty(area);
                        let items: Vec<ListItem> = range.map(item).collect();
                        StatefulWidget::render(List::new(items), area, &mut windowed, &mut local);

                        assert_eq!(actual.offset(), expected.offset(), "{case}");
                        assert_eq!(actual.selected(), expected.selected(), "{case}");
                        assert_eq!(full, windowed, "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn list_viewport_window_matches_ratatui_list_state() {
        use ratatui::layout::Rect;
        use ratatui::widgets::{List, ListItem, ListState, StatefulWidget};

        for total in [0usize, 1, 3, 20] {
            for height in [0u16, 1, 5, 25] {
                for selected in [None, Some(0), Some(2), Some(10), Some(19), Some(25)] {
                    for offset in [0usize, 1, 5, 18, 30] {
                        let area = Rect::new(0, 0, 10, height);
                        let mut expected = ListState::default()
                            .with_offset(offset)
                            .with_selected(selected);
                        let items: Vec<ListItem> = (0..total)
                            .map(|i| ListItem::new(format!("row {i}")))
                            .collect();
                        let mut buf = ratatui::buffer::Buffer::empty(area);
                        StatefulWidget::render(List::new(items), area, &mut buf, &mut expected);

                        let mut actual = ListState::default()
                            .with_offset(offset)
                            .with_selected(selected);
                        let (range, mut local_state) =
                            super::list_viewport_window(total, area, &mut actual);
                        let windowed: Vec<ListItem> = range
                            .clone()
                            .map(|i| ListItem::new(format!("row {i}")))
                            .collect();
                        let mut buf2 = ratatui::buffer::Buffer::empty(area);
                        StatefulWidget::render(
                            List::new(windowed),
                            area,
                            &mut buf2,
                            &mut local_state,
                        );

                        assert_eq!(
                            actual.offset(),
                            expected.offset(),
                            "offset mismatch for total={total} height={height} sel={selected:?} off={offset}"
                        );
                        assert_eq!(
                            actual.selected(),
                            expected.selected(),
                            "selected mismatch for total={total} height={height} sel={selected:?} off={offset}"
                        );
                        assert_eq!(
                            buf, buf2,
                            "buffer mismatch for total={total} height={height} sel={selected:?} off={offset}"
                        );
                    }
                }
            }
        }
    }
}

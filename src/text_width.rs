//! Measure labels in terminal cells and clip only between rendered graphemes.

use ratatui::{style::Style, text::Span};

pub(crate) fn width(text: &str) -> usize {
    Span::raw(text).width()
}

pub(crate) fn cells(text: &str) -> u16 {
    u16::try_from(width(text)).unwrap_or(u16::MAX)
}

pub(crate) fn prefix(text: &str, mut budget: usize) -> String {
    let mut out = String::new();
    for grapheme in Span::raw(text).styled_graphemes(Style::default()) {
        if budget == 0 {
            break;
        }
        let Some(remaining) = budget.checked_sub(width(grapheme.symbol)) else {
            break;
        };
        budget = remaining;
        out.push_str(grapheme.symbol);
    }
    out
}

pub(crate) fn truncate(text: &str, budget: usize) -> String {
    if budget == 0 {
        return String::new();
    }
    if width(text) <= budget {
        return text.to_owned();
    }
    let mut result = prefix(text, budget - 1);
    result.push('…');
    result
}

/// Keep the newest input next to the caret when a search outgrows its panel.
pub(crate) fn search_prompt(query: &str, available: u16) -> String {
    let budget = usize::from(available);
    if budget < 4 {
        return prefix("▏", budget);
    }
    let mut excess = width(query).saturating_sub(budget - 4);
    if excess == 0 {
        return format!(" /{query}▏ ");
    }
    let mut prompt = String::from(" /");
    for grapheme in Span::raw(query).styled_graphemes(Style::default()) {
        if excess > 0 {
            excess = excess.saturating_sub(width(grapheme.symbol));
        } else {
            prompt.push_str(grapheme.symbol);
        }
    }
    prompt.push_str("▏ ");
    prompt
}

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

/// Pad `text` with trailing spaces to `cells`. Longer text is left unchanged.
/// `format!("{text:<cells$}")` counts characters and misaligns wide text.
pub(crate) fn pad_end(text: &str, cells: usize) -> String {
    let mut out = text.to_string();
    out.extend(std::iter::repeat_n(' ', cells.saturating_sub(width(text))));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_text_is_measured_cut_and_padded_in_cells() {
        assert_eq!(width("變更 a"), 6);
        // (text, cells, prefix, truncated): an odd boundary never splits a
        // two-cell character or overflows.
        for (text, max, cut, short) in [
            ("繁體中文", 8, "繁體中文", "繁體中文"),
            ("繁體中文", 7, "繁體中", "繁體中…"),
            ("繁體中文", 6, "繁體中", "繁體…"),
            ("a繁體", 2, "a", "a…"),
            ("繁體", 1, "", "…"),
            ("繁體", 0, "", ""),
            ("abc", 2, "ab", "a…"),
        ] {
            assert_eq!(prefix(text, max), cut, "prefix of {text} at {max}");
            let truncated = truncate(text, max);
            assert_eq!(truncated, short, "truncation of {text} at {max}");
            assert!(width(&truncated) <= max);
        }
        assert_eq!(pad_end("分支", 6), "分支  ");
        assert_eq!(pad_end("分支", 3), "分支");
    }
}

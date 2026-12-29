//! Terminal cell widths. East Asian characters occupy two cells, so layout code
//! must measure and cut text by cells rather than by `char` count.

use ratatui::text::Span;

const ELLIPSIS: char = '…';

/// Number of terminal cells `text` occupies.
pub(crate) fn width(text: &str) -> usize {
    Span::raw(text).width()
}

/// Longest prefix of `text` that fits in `max` cells without splitting a
/// character.
pub(crate) fn prefix(text: &str, max: usize) -> &str {
    let mut used = 0;
    for (index, ch) in text.char_indices() {
        let end = index + ch.len_utf8();
        used += width(&text[index..end]);
        if used > max {
            return &text[..index];
        }
    }
    text
}

/// Shorten `text` to at most `max` cells, ending in `…` when anything is cut.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    if width(text) <= max {
        return text.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = prefix(text, max - 1).to_string();
    out.push(ELLIPSIS);
    out
}

/// Pad `text` with trailing spaces to `cells`; longer text is left unchanged.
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

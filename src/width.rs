//! Unicode-Zellbreiten auf Basis der gepflegten Unicode-Tabellen von unicode-width.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Breite eines Zeichens in Terminalzellen (0, 1 oder 2).
pub fn char_width(c: char) -> usize {
    UnicodeWidthChar::width(c).unwrap_or(0)
}

/// Zeichen, wie es tatsächlich gezeichnet wird: Steuerzeichen werden ersetzt.
pub fn display_char(c: char) -> char {
    if c.is_control() { '·' } else { c }
}

/// Breite eines Strings in Terminalzellen. Emoji-Sequenzen werden von
/// unicode-width als Sequenzen behandelt, statt jede Codepoint-Breite zu addieren.
pub fn str_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Kürzt `s` am Ende auf höchstens `max` Zellen und hängt dabei `…` an.
pub fn truncate(s: &str, max: usize) -> String {
    if str_width(s) <= max {
        return s.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for grapheme in s.graphemes(true) {
        let width = UnicodeWidthStr::width(grapheme);
        if used + width > max - 1 {
            break;
        }
        out.push_str(grapheme);
        used += width;
    }
    out.push('…');
    out
}

/// Kürzt `s` am Anfang auf höchstens `max` Zellen und stellt `…` voran.
pub fn truncate_start(s: &str, max: usize) -> String {
    if str_width(s) <= max {
        return s.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut kept = Vec::new();
    let mut used = 0;
    for grapheme in s.graphemes(true).rev() {
        let width = UnicodeWidthStr::width(grapheme);
        if used + width > max - 1 {
            break;
        }
        kept.push(grapheme);
        used += width;
    }
    kept.push("…");
    kept.iter().rev().copied().collect()
}

/// Längstes Ende von `s`, das in `max` Zellen passt (ohne Auslassungszeichen).
pub fn tail(s: &str, max: usize) -> String {
    let mut kept = Vec::new();
    let mut used = 0;
    for grapheme in s.graphemes(true).rev() {
        let width = UnicodeWidthStr::width(grapheme);
        if used + width > max {
            break;
        }
        kept.push(grapheme);
        used += width;
    }
    kept.iter().rev().copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_keeps_the_end_that_fits() {
        assert_eq!(tail("abcdef", 3), "def");
        assert_eq!(tail("abc", 10), "abc");
        assert_eq!(tail("a日本", 3), "本");
        assert_eq!(tail("abc", 0), "");
    }

    #[test]
    fn ascii_is_one_cell() {
        assert_eq!(str_width("hello"), 5);
    }

    #[test]
    fn cjk_is_two_cells() {
        assert_eq!(str_width("日本語"), 6);
        assert_eq!(char_width('한'), 2);
    }

    #[test]
    fn combining_marks_take_no_space() {
        assert_eq!(str_width("e\u{0301}"), 1);
    }

    #[test]
    fn control_chars_are_replaced_before_rendering() {
        assert_eq!(display_char('\t'), '·');
        assert_eq!(display_char('a'), 'a');
    }

    #[test]
    fn truncate_keeps_short_strings() {
        assert_eq!(truncate("abc", 3), "abc");
        assert_eq!(truncate("abc", 10), "abc");
    }

    #[test]
    fn truncate_adds_ellipsis_within_budget() {
        let cut = truncate("abcdefgh", 5);
        assert_eq!(cut, "abcd…");
        assert_eq!(str_width(&cut), 5);
    }

    #[test]
    fn truncate_never_splits_wide_chars() {
        let cut = truncate("日本語テキスト", 6);
        assert!(str_width(&cut) <= 6);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn truncate_with_zero_budget_is_empty() {
        assert_eq!(truncate("abc", 0), "");
        assert_eq!(truncate_start("abc", 0), "");
    }

    #[test]
    fn truncate_start_keeps_the_tail() {
        assert_eq!(truncate_start("/home/user/projects", 9), "…projects");
        assert_eq!(truncate_start("short", 9), "short");
    }

    #[test]
    fn truncation_keeps_emoji_graphemes_intact() {
        let family = "👨‍👩‍👧‍👦";
        assert_eq!(str_width(family), 2);
        assert_eq!(truncate(&format!("{family}x"), 2), "…");
        assert_eq!(truncate(&format!("{family}x"), 3), format!("{family}x"));
        assert_eq!(truncate(&format!("{family}xy"), 3), format!("{family}…"));
    }
}

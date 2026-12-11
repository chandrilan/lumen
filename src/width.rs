//! Anzeigebreite von Zeichen in Terminalzellen.
//!
//! Eine bewusst kleine Näherung ohne externe Unicode-Tabellen: Kombinierende
//! Zeichen und Steuerzeichen für Formatierung haben Breite 0, die wichtigsten
//! CJK- und Emoji-Bereiche Breite 2, alles andere Breite 1. Steuerzeichen
//! werden als Platzhalter (`·`) gezeichnet und zählen daher als Breite 1.

/// Zeichen, die keine eigene Zelle belegen.
const ZERO_WIDTH: &[(u32, u32)] = &[
    (0x0300, 0x036F),
    (0x1AB0, 0x1AFF),
    (0x1DC0, 0x1DFF),
    (0x200B, 0x200F),
    (0x2028, 0x202E),
    (0x2060, 0x2064),
    (0x20D0, 0x20FF),
    (0xFE00, 0xFE0F),
    (0xFE20, 0xFE2F),
    (0xFEFF, 0xFEFF),
    (0xE0100, 0xE01EF),
];

/// Zeichen, die zwei Zellen belegen.
const WIDE: &[(u32, u32)] = &[
    (0x1100, 0x115F),
    (0x2E80, 0x303E),
    (0x3041, 0x33FF),
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xA000, 0xA4CF),
    (0xAC00, 0xD7A3),
    (0xF900, 0xFAFF),
    (0xFE10, 0xFE19),
    (0xFE30, 0xFE6F),
    (0xFF01, 0xFF60),
    (0xFFE0, 0xFFE6),
    (0x1F300, 0x1F64F),
    (0x1F680, 0x1F6FF),
    (0x1F900, 0x1F9FF),
    (0x1FA70, 0x1FAFF),
    (0x2_0000, 0x3_FFFD),
];

fn in_ranges(code: u32, ranges: &[(u32, u32)]) -> bool {
    ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&code))
}

/// Breite eines Zeichens in Zellen (0, 1 oder 2).
pub fn char_width(c: char) -> usize {
    let code = u32::from(c);
    if in_ranges(code, ZERO_WIDTH) {
        0
    } else if in_ranges(code, WIDE) {
        2
    } else {
        1
    }
}

/// Zeichen, wie es tatsächlich gezeichnet wird: Steuerzeichen werden ersetzt.
pub fn display_char(c: char) -> char {
    if c.is_control() { '·' } else { c }
}

/// Breite eines Strings in Zellen.
pub fn str_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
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
    for c in s.chars() {
        let width = char_width(c);
        if used + width > max - 1 {
            break;
        }
        out.push(c);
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
    for c in s.chars().rev() {
        let width = char_width(c);
        if used + width > max - 1 {
            break;
        }
        kept.push(c);
        used += width;
    }
    kept.push('…');
    kept.iter().rev().collect()
}

/// Längstes Ende von `s`, das in `max` Zellen passt (ohne Auslassungszeichen).
pub fn tail(s: &str, max: usize) -> String {
    let mut kept = Vec::new();
    let mut used = 0;
    for c in s.chars().rev() {
        let width = char_width(c);
        if used + width > max {
            break;
        }
        kept.push(c);
        used += width;
    }
    kept.iter().rev().collect()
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
    fn control_chars_count_as_placeholder() {
        assert_eq!(char_width('\t'), 1);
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
}

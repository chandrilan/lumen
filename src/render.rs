//! Zellenpuffer mit Diff-Ausgabe: Es wird nur neu gezeichnet, was sich
//! gegenüber dem letzten Frame geändert hat.

use std::fmt::Write as _;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::width::{char_width, display_char};

/// Truecolor-Farbe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Farben und Auszeichnung einer Zelle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
}

impl Style {
    pub const fn new(fg: Rgb, bg: Rgb) -> Self {
        Self {
            fg,
            bg,
            bold: false,
            italic: false,
        }
    }

    pub const fn bold(self) -> Self {
        Self { bold: true, ..self }
    }

    pub const fn italic(self) -> Self {
        Self {
            italic: true,
            ..self
        }
    }

    /// Vertauscht Vorder- und Hintergrund (für den Textcursor).
    pub const fn inverted(self) -> Self {
        Self {
            fg: self.bg,
            bg: self.fg,
            ..self
        }
    }
}

/// Ein Rechteck in Zellkoordinaten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Rect {
    /// Das Rechteck innerhalb eines einzeiligen Rahmens.
    pub fn inner(self) -> Self {
        Self {
            x: self.x + 1,
            y: self.y + 1,
            w: self.w.saturating_sub(2),
            h: self.h.saturating_sub(2),
        }
    }

    pub fn right(self) -> usize {
        self.x + self.w
    }

    pub fn bottom(self) -> usize {
        self.y + self.h
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cell {
    symbol: String,
    style: Style,
    /// 1 = normal, 2 = breites Zeichen, 0 = rechte Hälfte eines breiten Zeichens.
    width: u8,
}

impl Cell {
    fn blank(style: Style) -> Self {
        Self {
            symbol: " ".to_owned(),
            style,
            width: 1,
        }
    }
}

/// Raster aus Zellen.
#[derive(Clone, Debug)]
pub struct Buffer {
    width: usize,
    height: usize,
    cells: Vec<Cell>,
}

impl Buffer {
    pub fn new(width: usize, height: usize, style: Style) -> Self {
        Self {
            width,
            height,
            cells: vec![Cell::blank(style); width * height],
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Füllt den ganzen Puffer mit Leerzeichen im gegebenen Stil.
    pub fn clear(&mut self, style: Style) {
        self.cells.fill(Cell::blank(style));
    }

    /// Füllt ein Rechteck mit Leerzeichen im gegebenen Stil.
    pub fn fill(&mut self, rect: Rect, style: Style) {
        for y in rect.y..rect.bottom().min(self.height) {
            for x in rect.x..rect.right().min(self.width) {
                self.set(x, y, " ".to_owned(), style, 1);
            }
        }
    }

    /// Schreibt `text` ab `(x, y)` und schneidet bei `max_width` Zellen ab.
    /// Gibt die belegte Breite zurück.
    pub fn put_str(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        style: Style,
        max_width: usize,
    ) -> usize {
        let mut used = 0;
        for grapheme in text.graphemes(true) {
            let symbol: String = grapheme.chars().map(display_char).collect();
            let width = UnicodeWidthStr::width(symbol.as_str());
            if width == 0 {
                continue;
            }
            if used + width > max_width {
                break;
            }
            self.set(x + used, y, symbol, style, width);
            used += width;
        }
        used
    }

    /// Setzt ein einzelnes Zeichen; passt es nicht mehr in die Zeile, passiert nichts.
    pub fn put_char(&mut self, x: usize, y: usize, c: char, style: Style) {
        let c = display_char(c);
        let width = char_width(c);
        if width > 0 {
            self.set(x, y, c.to_string(), style, width);
        }
    }

    fn set(&mut self, x: usize, y: usize, symbol: String, style: Style, width: usize) {
        if x + width > self.width || y >= self.height {
            return;
        }
        let row = y * self.width;
        // Überschreiben wir Teile eines breiten Zeichens, bleibt die andere Hälfte
        // nicht als Halbzeichen zurück.
        for pos in x..x + width {
            let Some(cell) = self.cells.get(row + pos).cloned() else {
                continue;
            };
            if cell.width == 0 && pos == x && x > 0 {
                if let Some(head) = self.cells.get_mut(row + pos - 1) {
                    *head = Cell::blank(head.style);
                }
            } else if cell.width == 2 && pos + 1 == x + width {
                if let Some(tail) = self.cells.get_mut(row + pos + 1) {
                    *tail = Cell::blank(tail.style);
                }
            }
        }
        if let Some(cell) = self.cells.get_mut(row + x) {
            *cell = Cell {
                symbol,
                style,
                width: u8::try_from(width).unwrap_or(1),
            };
        }
        if width == 2 {
            if let Some(tail) = self.cells.get_mut(row + x + 1) {
                *tail = Cell {
                    symbol: " ".to_owned(),
                    style,
                    width: 0,
                };
            }
        }
    }

    #[cfg(test)]
    pub fn text_at(&self, y: usize) -> String {
        self.cells
            .iter()
            .skip(y * self.width)
            .take(self.width)
            .filter(|cell| cell.width != 0)
            .map(|cell| cell.symbol.as_str())
            .collect()
    }

    #[cfg(test)]
    pub fn text_lines(&self) -> Vec<String> {
        (0..self.height).map(|y| self.text_at(y)).collect()
    }
}

/// Hält den zuletzt ausgegebenen Frame und erzeugt die minimalen Änderungen.
#[derive(Debug)]
pub struct Screen {
    front: Buffer,
    back: Buffer,
    force: bool,
}

impl Screen {
    pub fn new(width: usize, height: usize, style: Style) -> Self {
        Self {
            front: Buffer::new(width, height, style),
            back: Buffer::new(width, height, style),
            force: true,
        }
    }

    /// Passt die Größe an und erzwingt beim nächsten Frame ein komplettes Neuzeichnen.
    pub fn resize(&mut self, width: usize, height: usize, style: Style) {
        *self = Self::new(width, height, style);
    }

    /// Erzwingt nach externer Terminalnutzung ein vollständiges Neuzeichnen.
    pub fn invalidate(&mut self) {
        self.force = true;
    }

    /// Der Puffer, in den der nächste Frame gezeichnet wird.
    pub fn back_mut(&mut self) -> &mut Buffer {
        &mut self.back
    }

    /// Erzeugt die Escape-Sequenzen für den nächsten Frame (leer, wenn sich nichts geändert hat).
    pub fn flush(&mut self) -> String {
        let mut body = String::new();
        let mut cursor: Option<(usize, usize)> = None;
        let mut current: Option<Style> = None;
        let width = self.back.width;

        for (index, cell) in self.back.cells.iter().enumerate() {
            if cell.width == 0 {
                continue;
            }
            if !self.force && self.front.cells.get(index) == Some(cell) {
                continue;
            }
            let (x, y) = (index % width, index / width);
            // Schreiben in einen String kann nicht fehlschlagen.
            if cursor != Some((x, y)) {
                let _ = write!(body, "\x1b[{};{}H", y + 1, x + 1);
            }
            if current != Some(cell.style) {
                push_style(&mut body, cell.style);
                current = Some(cell.style);
            }
            body.push_str(&cell.symbol);
            cursor = Some((x + usize::from(cell.width), y));
        }

        self.front.cells.clone_from(&self.back.cells);
        let clear = if self.force { "\x1b[2J" } else { "" };
        self.force = false;

        if body.is_empty() {
            return String::new();
        }
        // Synchronisiertes Update (DEC 2026): verhindert Flackern, wo unterstützt.
        format!("\x1b[?2026h{clear}{body}\x1b[0m\x1b[?2026l")
    }
}

fn push_style(out: &mut String, style: Style) {
    out.push_str("\x1b[0");
    if style.bold {
        out.push_str(";1");
    }
    if style.italic {
        out.push_str(";3");
    }
    let (Rgb(fr, fg, fb), Rgb(br, bg, bb)) = (style.fg, style.bg);
    // Schreiben in einen String kann nicht fehlschlagen.
    let _ = write!(out, ";38;2;{fr};{fg};{fb};48;2;{br};{bg};{bb}m");
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Style = Style::new(Rgb(255, 255, 255), Rgb(0, 0, 0));
    const OTHER: Style = Style::new(Rgb(255, 0, 0), Rgb(0, 0, 0));

    #[test]
    fn put_str_clips_to_max_width() {
        let mut buf = Buffer::new(10, 1, PLAIN);
        let used = buf.put_str(0, 0, "abcdef", PLAIN, 4);
        assert_eq!(used, 4);
        assert_eq!(buf.text_at(0), "abcd      ");
    }

    #[test]
    fn wide_chars_take_two_cells() {
        let mut buf = Buffer::new(6, 1, PLAIN);
        let used = buf.put_str(0, 0, "日本", PLAIN, 6);
        assert_eq!(used, 4);
        assert_eq!(buf.text_at(0), "日本  ");
    }

    #[test]
    fn wide_char_that_does_not_fit_is_dropped() {
        let mut buf = Buffer::new(3, 1, PLAIN);
        buf.put_str(2, 0, "日", PLAIN, 5);
        assert_eq!(buf.text_at(0), "   ");
    }

    #[test]
    fn overwriting_half_of_wide_char_blanks_the_rest() {
        let mut buf = Buffer::new(4, 1, PLAIN);
        buf.put_str(0, 0, "日", PLAIN, 2);
        buf.put_char(1, 0, 'x', PLAIN);
        assert_eq!(buf.text_at(0), " x  ");

        let mut buf = Buffer::new(4, 1, PLAIN);
        buf.put_str(0, 0, "日", PLAIN, 2);
        buf.put_char(0, 0, 'x', PLAIN);
        assert_eq!(buf.text_at(0), "x   ");
    }

    #[test]
    fn first_flush_draws_everything_second_is_empty() {
        let mut screen = Screen::new(5, 2, PLAIN);
        screen.back_mut().put_str(0, 0, "hi", OTHER, 5);
        let first = screen.flush();
        assert!(first.contains("hi"));
        assert!(first.contains("\x1b[2J"));
        assert!(screen.flush().is_empty());
    }

    #[test]
    fn flush_emits_only_changed_cells() {
        let mut screen = Screen::new(8, 2, PLAIN);
        screen.back_mut().put_str(0, 0, "aaaa", PLAIN, 8);
        let _ = screen.flush();
        screen.back_mut().put_char(2, 0, 'b', PLAIN);
        let diff = screen.flush();
        assert!(diff.contains("\x1b[1;3H"));
        assert!(diff.contains('b'));
        assert!(!diff.contains('a'));
    }

    #[test]
    fn contiguous_changes_share_one_cursor_move() {
        let mut screen = Screen::new(8, 1, PLAIN);
        let _ = screen.flush();
        screen.back_mut().put_str(1, 0, "xyz", PLAIN, 8);
        let diff = screen.flush();
        assert_eq!(diff.matches('H').count(), 1);
        assert!(diff.contains("xyz"));
    }

    #[test]
    fn resize_forces_full_redraw() {
        let mut screen = Screen::new(4, 1, PLAIN);
        let _ = screen.flush();
        screen.resize(6, 1, PLAIN);
        screen.back_mut().put_str(0, 0, "ab", PLAIN, 6);
        assert!(screen.flush().contains("\x1b[2J"));
    }

    #[test]
    fn invalidation_forces_full_redraw_after_external_programs() {
        let mut screen = Screen::new(6, 2, PLAIN);
        let _ = screen.flush();
        assert!(screen.flush().is_empty());
        screen.invalidate();
        assert!(screen.flush().contains("\x1b[2J"));
    }

    #[test]
    fn grapheme_clusters_are_written_as_one_terminal_glyph() {
        let mut buf = Buffer::new(4, 1, PLAIN);
        let family = "👨‍👩‍👧‍👦";
        let used = buf.put_str(0, 0, family, PLAIN, 4);
        assert_eq!(used, 2);
        assert_eq!(buf.text_at(0), format!("{family}  "));
    }
}

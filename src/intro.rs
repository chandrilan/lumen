//! Einführung beim ersten Start: fünf kurze Seiten zum Durchblättern.

use std::time::{Duration, Instant};

use crate::input::Key;
use crate::render::{Buffer, Rect, Rgb, Style};
use crate::theme::{
    BASE, BLUE, CRUST, GREEN, LAVENDER, MAUVE, OVERLAY0, PEACH, PINK, SUBTEXT0, SURFACE0, SURFACE1,
    SURFACE2, TEAL, TEXT, YELLOW, mix,
};
use crate::width::{str_width, truncate};

pub const PAGES: usize = 5;
/// So lange baut sich der Schriftzug auf; danach ruht das Bild.
const REVEAL: Duration = Duration::from_millis(900);

const LOGO: [&str; 5] = [
    "██       ██    ██  ███    ███  ███████  ███    ██",
    "██       ██    ██  ████  ████  ██       ████   ██",
    "██       ██    ██  ██ ████ ██  █████    ██ ██  ██",
    "██       ██    ██  ██  ██  ██  ██       ██  ██ ██",
    "███████   ██████   ██      ██  ███████  ██   ████",
];

/// Einträge der Übungsliste mit ihrer Vorschau.
const DEMO: [(&str, Rgb, [&str; 3]); 4] = [
    ("▸ Bilder/", BLUE, ["  · strand.jpg", "  · berge.png", ""]),
    ("▸ Texte/", BLUE, ["  · brief.md", "  · ideen.txt", ""]),
    ("· einkauf.txt", TEXT, ["1 Äpfel", "2 Brot", "3 Kaffee"]),
    (
        "· urlaub.jpg",
        PINK,
        ["▀▀▀▀▀▀▀▀▀", "▀▀▀▀▀▀▀▀▀", "▀▀▀▀▀▀▀▀▀"],
    ),
];

type Keys = &'static [(&'static str, &'static str)];

const MOVE_KEYS: Keys = &[
    ("↑ ↓", "Eintrag auswählen – probier es gleich aus"),
    ("Enter", "Ordner öffnen, Text bearbeiten"),
    ("←", "Einen Ordner zurück"),
];
const COPY_KEYS: Keys = &[
    ("y", "Kopieren"),
    ("x", "Ausschneiden, zum Verschieben"),
    ("p", "Im Zielordner einfügen"),
];
const FILE_KEYS: Keys = &[
    ("Leertaste", "Mehrere Einträge markieren"),
    ("r", "Umbenennen"),
    ("d", "In den Papierkorb"),
    ("u", "Rückgängig machen"),
];
const FIND_KEYS: Keys = &[
    ("/", "Aktuelle Liste filtern"),
    ("Ctrl-P", "Dateinamen in allen Unterordnern suchen"),
    ("Ctrl-F", "Text in Dateien suchen"),
    ("J K", "Vorschau rechts blättern"),
];
const LAST_KEYS: Keys = &[
    ("?", "Alle Befehle zeigen, suchen und ausführen"),
    ("Esc", "Abbrechen oder zurück"),
    ("q", "Lumen beenden"),
];

#[derive(Debug)]
pub struct Intro {
    pub page: usize,
    /// Ausgewählte Zeile der Übungsliste.
    demo: usize,
    started: Instant,
}

impl Intro {
    pub fn new() -> Self {
        Self {
            page: 0,
            demo: 0,
            started: Instant::now(),
        }
    }

    /// Verarbeitet eine Taste; `false` beendet die Einführung.
    pub fn handle(&mut self, key: Key) -> bool {
        match key {
            Key::Esc | Key::Ctrl('c') | Key::Char('q') => return false,
            Key::Enter | Key::Right | Key::Char(' ' | 'l') | Key::PageDown => {
                self.page += 1;
                return self.page < PAGES;
            }
            Key::Left | Key::Backspace | Key::Char('h') | Key::PageUp => {
                self.page = self.page.saturating_sub(1);
            }
            Key::Down | Key::Char('j') => self.demo = (self.demo + 1).min(DEMO.len() - 1),
            Key::Up | Key::Char('k') => self.demo = self.demo.saturating_sub(1),
            _ => {}
        }
        true
    }

    /// Muss für den Aufbau des Schriftzugs weiter gezeichnet werden?
    pub fn is_animating(&self) -> bool {
        self.page == 0 && self.started.elapsed() < REVEAL + Duration::from_millis(150)
    }

    pub fn draw(&self, buf: &mut Buffer) {
        let (width, height) = (buf.width(), buf.height());
        buf.clear(Style::new(TEXT, BASE));
        let mut canvas = Canvas {
            area: Rect {
                x: width.saturating_sub(64) / 2,
                y: height.saturating_sub(20) / 2,
                w: width.min(64),
                h: height.saturating_sub(2).min(18),
            },
            buf,
            y: 0,
        };
        // Ohne Platz für Bilder bleibt je Seite Titel und Tastenliste.
        let roomy = width >= 64 && height >= 20;
        match self.page {
            0 => self.welcome(&mut canvas, roomy),
            1 => self.movement(&mut canvas, roomy),
            2 => files(&mut canvas, roomy),
            3 => finding(&mut canvas, roomy),
            _ => finish(&mut canvas, roomy),
        }
        self.footer(buf);
    }

    fn welcome(&self, canvas: &mut Canvas<'_>, roomy: bool) {
        if roomy {
            canvas.y = 2;
            let total = str_width(LOGO[0]);
            let share = self.started.elapsed().as_secs_f32() / REVEAL.as_secs_f32();
            let left = canvas.area.x + (canvas.area.w - total) / 2;
            for line in LOGO {
                for (column, c) in line.chars().enumerate() {
                    let position = column * 100 / total;
                    let color = mix(MAUVE, BLUE, u16::try_from(position).unwrap_or(100));
                    // Eine helle Kante läuft voran und zeichnet den Schriftzug.
                    let ahead = share * 115.0 - position as f32;
                    if c != ' ' && ahead >= 0.0 {
                        let color = if ahead < 12.0 { TEXT } else { color };
                        let y = canvas.area.y + canvas.y;
                        canvas
                            .buf
                            .put_char(left + column, y, c, Style::new(color, BASE));
                    }
                }
                canvas.y += 1;
            }
            canvas.y += 2;
        }
        canvas.center("Willkommen bei Lumen", Style::new(TEXT, BASE).bold());
        canvas.y += 1;
        let soft = Style::new(SUBTEXT0, BASE);
        canvas.center("Dateien ansehen, finden und verwalten –", soft);
        canvas.center("direkt im Terminal, ganz ohne Maus.", soft);
        canvas.y += 1;
        let quiet = Style::new(OVERLAY0, BASE).italic();
        canvas.center("Fünf kurze Seiten, dann kann es losgehen.", quiet);
    }

    fn movement(&self, canvas: &mut Canvas<'_>, roomy: bool) {
        canvas.title("Bewegen", "Links woher, Mitte wo, rechts was drin ist.");
        if roomy {
            let Rect { x, w, .. } = canvas.area;
            let y = canvas.area.y + canvas.y;
            let column = |x, w| Rect { x, y, w, h: 6 };
            canvas.frame(column(x, 16), "Darüber", SURFACE2);
            canvas.frame(column(x + 16, 24), "Hier bist du", LAVENDER);
            canvas.frame(column(x + 40, w - 40), "Vorschau", SURFACE2);
            for (row, name) in ["▸ Musik/", "▸ Privat/", "▸ Videos/"].iter().enumerate() {
                let bg = if row == 1 { SURFACE0 } else { BASE };
                canvas.bar(column(x, 16), row, bg);
                let style = Style::new(BLUE, bg);
                canvas.buf.put_str(x + 2, y + 1 + row, name, style, 12);
            }
            for (row, (name, color, _)) in DEMO.iter().enumerate() {
                let selected = row == self.demo;
                let bg = if selected { SURFACE1 } else { BASE };
                canvas.bar(column(x + 16, 24), row, bg);
                let mut style = Style::new(*color, bg);
                if selected {
                    canvas
                        .buf
                        .put_char(x + 17, y + 1 + row, '▌', Style::new(BLUE, bg));
                    style = style.bold();
                }
                canvas.buf.put_str(x + 19, y + 1 + row, name, style, 18);
            }
            let (name, _, lines) = DEMO[self.demo];
            for (row, line) in lines.iter().enumerate() {
                let picture = name.ends_with(".jpg");
                for (column, c) in line.chars().enumerate() {
                    let style = if picture {
                        let share = u16::try_from(column * 10).unwrap_or(0);
                        let sky = mix(PEACH, PINK, share);
                        let sea = mix(BLUE, TEAL, share);
                        match row {
                            0 => Style::new(mix(YELLOW, PINK, share), sky),
                            1 => Style::new(sky, sea),
                            _ => Style::new(sea, mix(sea, BASE, 30)),
                        }
                    } else {
                        Style::new(SUBTEXT0, BASE)
                    };
                    let at = x + 42 + if picture { column + 5 } else { column };
                    canvas.buf.put_char(at, y + 1 + row, c, style);
                }
            }
            canvas.y += 7;
        }
        canvas.keys(MOVE_KEYS);
    }

    fn footer(&self, buf: &mut Buffer) {
        let (width, y) = (buf.width(), buf.height() - 1);
        let dots = PAGES * 2 - 1;
        let start = width.saturating_sub(dots) / 2;
        for page in 0..PAGES {
            let (dot, color) = if page == self.page {
                ('●', MAUVE)
            } else {
                ('○', SURFACE2)
            };
            buf.put_char(start + page * 2, y - 1, dot, Style::new(color, BASE));
        }
        let next = if self.page + 1 == PAGES {
            "Los geht’s"
        } else {
            "Weiter"
        };
        let parts: [(&str, &str); 3] = [("Enter", next), ("←", "Zurück"), ("Esc", "Überspringen")];
        let shown = match self.page {
            0 => vec![parts[0], parts[2]],
            page if page + 1 == PAGES => vec![parts[0], parts[1]],
            _ => parts.to_vec(),
        };
        let length = |parts: &[(&str, &str)]| -> usize {
            parts
                .iter()
                .map(|(key, label)| str_width(key) + str_width(label) + 6)
                .sum::<usize>()
                .saturating_sub(3)
        };
        // Auf sehr schmalen Terminals bleibt nur die wichtigste Taste.
        let shown = if length(&shown) > width {
            &shown[..1]
        } else {
            &shown[..]
        };
        let mut x = width.saturating_sub(length(shown)) / 2;
        for (key, label) in shown {
            let style = Style::new(CRUST, LAVENDER).bold();
            x += buf.put_str(x, y, &format!(" {key} "), style, width.saturating_sub(x));
            let label = format!(" {label}   ");
            let style = Style::new(SUBTEXT0, BASE);
            x += buf.put_str(x, y, &label, style, width.saturating_sub(x));
        }
    }
}

fn files(canvas: &mut Canvas<'_>, roomy: bool) {
    canvas.title("Kopieren und Verschieben", "Merken, hingehen, einfügen.");
    if roomy {
        canvas.steps(&[("y", "merken"), ("Enter", "zum Ziel"), ("p", "einfügen")]);
    }
    canvas.keys(COPY_KEYS);
    canvas.y += usize::from(roomy);
    canvas.keys(FILE_KEYS);
    if roomy {
        canvas.y += 1;
        let safe = Style::new(GREEN, BASE);
        canvas.center("✓ Lumen überschreibt nichts, ohne zu fragen.", safe);
    }
}

fn finding(canvas: &mut Canvas<'_>, roomy: bool) {
    canvas.title("Finden und Ansehen", "Ein paar Buchstaben genügen.");
    if roomy {
        let area = canvas.area;
        let y = area.y + canvas.y;
        let field = Rect {
            x: area.x + 12,
            y,
            w: 40,
            h: 3,
        };
        canvas.frame(field, "Dateinamen suchen", MAUVE);
        let buf = &mut *canvas.buf;
        let used = buf.put_str(field.x + 2, y + 1, "urlaub", Style::new(TEXT, BASE), 20);
        buf.put_char(field.x + 2 + used, y + 1, ' ', Style::new(TEXT, TEXT));
        let hits = [
            ("Bilder/2025/", "urlaub", ".jpg"),
            ("Texte/", "urlaub", "splan.md"),
        ];
        for (row, (before, hit, after)) in hits.iter().enumerate() {
            let mut x = field.x + 2;
            for (text, color) in [(before, OVERLAY0), (hit, YELLOW), (after, TEXT)] {
                x += buf.put_str(x, y + 3 + row, text, Style::new(color, BASE), 40);
            }
        }
        canvas.y += 6;
    }
    canvas.keys(FIND_KEYS);
    if roomy {
        canvas.y += 1;
        let quiet = Style::new(OVERLAY0, BASE).italic();
        canvas.center(
            "Rechts erscheinen Texte in Farbe, Bilder und Ordner.",
            quiet,
        );
    }
}

fn finish(canvas: &mut Canvas<'_>, roomy: bool) {
    canvas.title("Eine Taste genügt", "Den Rest musst du dir nicht merken.");
    if roomy {
        let area = canvas.area;
        let y = area.y + canvas.y;
        let key = Rect {
            x: area.x + (area.w - 9) / 2,
            y,
            w: 9,
            h: 3,
        };
        canvas.frame(key, "", MAUVE);
        let style = Style::new(MAUVE, BASE).bold();
        canvas.buf.put_char(key.x + 4, y + 1, '?', style);
        canvas.y += 4;
    }
    canvas.keys(LAST_KEYS);
    if roomy {
        canvas.y += 1;
        let quiet = Style::new(OVERLAY0, BASE).italic();
        canvas.center("Unten stehen immer die Tasten, die gerade passen.", quiet);
        canvas.center("Diese Einführung findest du unter ? wieder.", quiet);
    }
}

/// Zeichenfläche einer Seite mit fortlaufender Zeile.
struct Canvas<'a> {
    buf: &'a mut Buffer,
    area: Rect,
    y: usize,
}

impl Canvas<'_> {
    fn center(&mut self, text: &str, style: Style) {
        if self.y < self.area.h {
            let text = truncate(text, self.area.w);
            let x = self.area.x + (self.area.w - str_width(&text)) / 2;
            let y = self.area.y + self.y;
            self.buf.put_str(x, y, &text, style, self.area.w);
        }
        self.y += 1;
    }

    fn title(&mut self, title: &str, subtitle: &str) {
        let tight = self.area.h < 12;
        self.y = usize::from(!tight);
        self.center(title, Style::new(MAUVE, BASE).bold());
        if !tight {
            self.center(subtitle, Style::new(SUBTEXT0, BASE));
        }
        self.y += 1;
    }

    /// Tasten als Kappen, daneben ihre Wirkung.
    fn keys(&mut self, keys: Keys) {
        let narrow = self.area.w < 50;
        let (indent, column) = if narrow { (0, 11) } else { (8, 13) };
        for (key, label) in keys {
            if self.y < self.area.h {
                let y = self.area.y + self.y;
                let x = self.area.x + indent;
                let cap = Style::new(LAVENDER, SURFACE0).bold();
                let width = str_width(key) + 2;
                let at = x + column - 2 - width.min(column - 2);
                self.buf.put_str(at, y, &format!(" {key} "), cap, width);
                let room = self.area.w.saturating_sub(indent + column);
                let label = truncate(label, room);
                let style = Style::new(TEXT, BASE);
                self.buf.put_str(x + column, y, &label, style, room);
            }
            self.y += 1;
        }
    }

    /// Schritte nebeneinander, mit Pfeilen verbunden.
    fn steps(&mut self, steps: &[(&str, &str)]) {
        let w = 18;
        let gap = 4;
        let total = steps.len() * w + (steps.len() - 1) * gap;
        let left = self.area.x + (self.area.w - total) / 2;
        let y = self.area.y + self.y;
        for (index, (key, label)) in steps.iter().enumerate() {
            let x = left + index * (w + gap);
            self.frame(Rect { x, y, w, h: 3 }, &(index + 1).to_string(), BLUE);
            let text = str_width(key) + 1 + str_width(label);
            let mut at = x + (w - text) / 2;
            let style = Style::new(LAVENDER, BASE).bold();
            at += self.buf.put_str(at, y + 1, key, style, w) + 1;
            let style = Style::new(TEXT, BASE);
            self.buf.put_str(at, y + 1, label, style, w);
            if index + 1 < steps.len() {
                let arrow = Style::new(OVERLAY0, BASE);
                self.buf.put_str(x + w + 1, y + 1, "─▸", arrow, 2);
            }
        }
        self.y += 4;
    }

    fn frame(&mut self, rect: Rect, title: &str, color: Rgb) {
        crate::ui::draw_frame(self.buf, rect, title, color);
    }

    /// Hinterlegt Zeile `row` innerhalb eines Rahmens.
    fn bar(&mut self, frame: Rect, row: usize, bg: Rgb) {
        let inner = frame.inner();
        let line = Rect {
            y: inner.y + row,
            h: 1,
            ..inner
        };
        self.buf.fill(line, Style::new(TEXT, bg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(intro: &Intro, width: usize, height: usize) -> String {
        let mut buf = Buffer::new(width, height, Style::new(TEXT, BASE));
        intro.draw(&mut buf);
        buf.text_lines().join("\n")
    }

    #[test]
    fn every_page_shows_its_keys_at_every_size() {
        for (width, height) in [(80, 24), (64, 20), (40, 12), (24, 8), (250, 70)] {
            let mut intro = Intro::new();
            for keys in [&[][..], MOVE_KEYS, COPY_KEYS, FIND_KEYS, LAST_KEYS] {
                let shown = text(&intro, width, height);
                assert!(shown.contains("Enter"), "{shown}");
                for (key, _) in keys.iter().take(3) {
                    assert!(shown.contains(&format!(" {key} ")), "{key}\n{shown}");
                }
                intro.handle(Key::Enter);
            }
            assert_eq!(intro.page, PAGES);
        }
        // Auf der üblichen Größe passt alles vollständig.
        let intro = Intro {
            page: 2,
            demo: 0,
            started: Instant::now(),
        };
        let shown = text(&intro, 80, 24);
        for part in ["Rückgängig machen", "ohne zu fragen", "zum Ziel"] {
            assert!(shown.contains(part), "{part}\n{shown}");
        }
    }

    #[test]
    fn pages_turn_both_ways_and_the_demo_reacts() {
        let mut intro = Intro::new();
        assert!(intro.is_animating());
        assert!(intro.handle(Key::Left));
        assert_eq!(intro.page, 0);
        assert!(intro.handle(Key::Enter));
        assert!(!intro.is_animating());
        assert!(text(&intro, 80, 24).contains("strand.jpg"));
        for _ in 0..2 {
            assert!(intro.handle(Key::Down));
        }
        assert!(text(&intro, 80, 24).contains("3 Kaffee"));
        assert!(!intro.handle(Key::Esc));
        intro.page = PAGES - 1;
        assert!(!intro.handle(Key::Enter));
    }
}

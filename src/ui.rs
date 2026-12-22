//! Zeichnet den Zustand der [`App`] in einen [`Buffer`].

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::app::{App, Confirm, ConflictDialog, Input, InputKind, Mode, SearchKind, count_label};
use crate::commands::{Menu, Row as MenuRow, SECTIONS};
use crate::fs_ops::{self, Entry};
use crate::image::Picture;
use crate::preview::Preview;
use crate::render::{Buffer, Rect, Rgb, Style};
use crate::syntax::{Span, Token};
use crate::theme::{
    BASE, BLUE, CRUST, GREEN, LAVENDER, MANTLE, MAUVE, OVERLAY0, PEACH, PINK, RED, SUBTEXT0,
    SURFACE0, SURFACE1, SURFACE2, TEAL, TEXT, YELLOW, mix,
};
use crate::width::{str_width, tail, truncate, truncate_start};

const MIN_WIDTH: usize = 24;
const MIN_HEIGHT: usize = 8;
/// Ab dieser Breite erscheinen Größe und Alter neben dem Namen.
const DETAILS_MIN_INNER: usize = 32;
const DETAILS_WIDTH: usize = 16;

pub const BASE_STYLE: Style = Style::new(TEXT, BASE);

const BAR: Style = Style::new(MANTLE, MANTLE);

/// Anzahl der Listenzeilen bei Terminalhöhe `height`
/// (Kopfzeile, zwei Rahmenzeilen, Statuszeile und Eingabezeile abgezogen).
pub fn visible_rows(height: usize) -> usize {
    height.saturating_sub(5).max(1)
}

struct Panes {
    parent: Option<Rect>,
    main: Rect,
    preview: Option<Rect>,
}

fn layout(width: usize, height: usize) -> Panes {
    let pane_height = height.saturating_sub(3);
    let rect = |x, w| Rect {
        x,
        y: 1,
        w,
        h: pane_height,
    };
    if width >= 90 {
        let parent = width / 5;
        let main = width * 2 / 5;
        Panes {
            parent: Some(rect(0, parent)),
            main: rect(parent, main),
            preview: Some(rect(parent + main, width - parent - main)),
        }
    } else if width >= 50 {
        let main = width / 2;
        Panes {
            parent: None,
            main: rect(0, main),
            preview: Some(rect(main, width - main)),
        }
    } else {
        Panes {
            parent: None,
            main: rect(0, width),
            preview: None,
        }
    }
}

pub fn draw(app: &App, buf: &mut Buffer, now: SystemTime) {
    let (width, height) = (buf.width(), buf.height());
    buf.clear(BASE_STYLE);
    if width < MIN_WIDTH || height < MIN_HEIGHT {
        buf.put_str(0, 0, "Terminal zu klein", BASE_STYLE, width);
        return;
    }

    if let Mode::Intro(intro) = &app.mode {
        return intro.draw(buf);
    }

    draw_header(app, buf);
    let panes = layout(width, height);
    if let Some(rect) = panes.parent {
        draw_parent(app, buf, rect);
    }
    draw_main(app, buf, panes.main, now);
    if let Some(rect) = panes.preview {
        draw_preview(app, buf, rect);
    }
    draw_status(app, buf, height - 2);
    draw_prompt(app, buf, height - 1);
    if let Mode::Menu(menu) = &app.mode {
        draw_menu(buf, menu);
    }
    if let Mode::Conflict(dialog) = &app.mode {
        draw_conflict(buf, dialog, now);
    }
}

// ---- Bausteine ---------------------------------------------------------------

fn right_aligned(buf: &mut Buffer, right: usize, y: usize, text: &str, style: Style) -> usize {
    let width = str_width(text);
    let x = right.saturating_sub(width);
    buf.put_str(x, y, text, style, width)
}

fn draw_box(buf: &mut Buffer, rect: Rect, title: &str, focused: bool) {
    let (border, text) = if focused {
        (LAVENDER, LAVENDER)
    } else {
        (SURFACE2, SUBTEXT0)
    };
    draw_titled_frame(buf, rect, title, border, text);
}

pub fn draw_frame(buf: &mut Buffer, rect: Rect, title: &str, color: Rgb) {
    draw_titled_frame(buf, rect, title, color, SUBTEXT0);
}

fn draw_titled_frame(buf: &mut Buffer, rect: Rect, title: &str, color: Rgb, text: Rgb) {
    if rect.w < 3 || rect.h < 3 {
        return;
    }
    let border = Style::new(color, BASE);
    let (left, right, top, bottom) = (rect.x, rect.right() - 1, rect.y, rect.bottom() - 1);
    for x in left + 1..right {
        buf.put_char(x, top, '─', border);
        buf.put_char(x, bottom, '─', border);
    }
    for y in top + 1..bottom {
        buf.put_char(left, y, '│', border);
        buf.put_char(right, y, '│', border);
    }
    buf.put_char(left, top, '╭', border);
    buf.put_char(right, top, '╮', border);
    buf.put_char(left, bottom, '╰', border);
    buf.put_char(right, bottom, '╯', border);

    let room = rect.w.saturating_sub(6);
    if room > 0 && !title.is_empty() {
        let label = format!(" {} ", truncate(title, room));
        let style = Style::new(text, BASE).bold();
        buf.put_str(left + 2, top, &label, style, rect.w - 4);
    }
}

fn entry_color(entry: &Entry) -> Rgb {
    let color = if entry.is_broken {
        RED
    } else if entry.is_dir {
        BLUE
    } else if entry.is_symlink {
        TEAL
    } else if entry.is_executable {
        GREEN
    } else {
        let ext = Path::new(&entry.name)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some(
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif" | "mp3" | "flac"
                | "ogg" | "wav" | "mp4" | "mkv" | "webm" | "mov",
            ) => PINK,
            Some("zip" | "tar" | "gz" | "xz" | "bz2" | "zst" | "7z" | "rar") => PEACH,
            _ => TEXT,
        }
    };
    if entry.is_hidden() {
        mix(color, BASE, 45)
    } else {
        color
    }
}

fn entry_icon(entry: &Entry) -> (char, Rgb) {
    if entry.is_broken {
        ('✗', RED)
    } else if entry.is_symlink {
        ('↪', TEAL)
    } else if entry.is_dir {
        ('▸', BLUE)
    } else {
        ('·', OVERLAY0)
    }
}

/// Eine Zeile der Dateiliste.
struct Row<'a> {
    entry: &'a Entry,
    y: usize,
    selected: bool,
    focused: bool,
    marked: bool,
    details: Option<(String, String)>,
}

fn draw_row(buf: &mut Buffer, inner: Rect, row: &Row<'_>) {
    let bg = match (row.selected, row.focused) {
        (true, true) => SURFACE1,
        (true, false) => SURFACE0,
        (false, _) => BASE,
    };
    buf.fill(
        Rect {
            x: inner.x,
            y: row.y,
            w: inner.w,
            h: 1,
        },
        Style::new(TEXT, bg),
    );
    if inner.w < 6 {
        return;
    }

    let bar = if row.selected && row.focused {
        '▌'
    } else {
        ' '
    };
    buf.put_char(inner.x, row.y, bar, Style::new(BLUE, bg));
    if row.marked {
        buf.put_char(inner.x + 1, row.y, '●', Style::new(MAUVE, bg));
    }
    let (icon, icon_color) = entry_icon(row.entry);
    buf.put_char(inner.x + 2, row.y, icon, Style::new(icon_color, bg));

    let details_width = if row.details.is_some() {
        DETAILS_WIDTH
    } else {
        0
    };
    let name_width = inner.w.saturating_sub(4 + details_width + 1);
    let mut name = row.entry.name.clone();
    if row.entry.is_dir {
        name.push('/');
    }
    let mut style = Style::new(entry_color(row.entry), bg);
    if row.selected || row.entry.is_dir {
        style = style.bold();
    }
    buf.put_str(
        inner.x + 4,
        row.y,
        &truncate(&name, name_width),
        style,
        name_width,
    );

    if let Some((size, age)) = &row.details {
        let muted = Style::new(OVERLAY0, bg);
        let right = inner.right();
        let age_x = right.saturating_sub(1 + 4);
        right_aligned(buf, age_x + 4, row.y, age, muted);
        right_aligned(buf, age_x.saturating_sub(1), row.y, size, muted);
    }
}

fn compact_count(count: usize) -> String {
    if count > 9_999 {
        format!("{}k", count / 1_000)
    } else {
        count.to_string()
    }
}

fn centered_offset(len: usize, rows: usize, selected: usize) -> usize {
    selected
        .saturating_sub(rows / 2)
        .min(len.saturating_sub(rows))
}

fn tilde(path: &Path, home: Option<&PathBuf>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn dir_title(path: &Path) -> String {
    path.file_name().map_or_else(
        || "/".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn centered_note(buf: &mut Buffer, inner: Rect, text: &str, style: Style) {
    let text = truncate(text, inner.w);
    let x = inner.x + inner.w.saturating_sub(str_width(&text)) / 2;
    buf.put_str(x, inner.y + inner.h / 2, &text, style, inner.w);
}

// ---- Bereiche ----------------------------------------------------------------

fn draw_header(app: &App, buf: &mut Buffer) {
    let width = buf.width();
    buf.fill(
        Rect {
            x: 0,
            y: 0,
            w: width,
            h: 1,
        },
        BAR,
    );
    let pill = Style::new(CRUST, BLUE).bold();
    let used = buf.put_str(1, 0, " lumen ", pill, width);
    let tab_label = format!(" {}:{} ", app.active_tab + 1, app.tabs.len());
    let tab_x = used + 1;
    let tab_style = Style::new(CRUST, SURFACE1).bold();
    let after_tab = buf.put_str(tab_x, 0, &tab_label, tab_style, width.saturating_sub(tab_x));

    let mut right = width;
    // Der Pfad behält auch auf schmalen Terminals mindestens die Hälfte der Zeile.
    let badge = (width / 4).clamp(3, 26);
    if let Some(search) = &app.search {
        let what = match search.kind {
            SearchKind::Content => "Inhalt",
            SearchKind::Names => "Name",
        };
        let label = format!(" {what}: {} ", truncate(&search.query, badge));
        let used = right_aligned(buf, right, 0, &label, Style::new(CRUST, TEAL).bold());
        right = right.saturating_sub(used + 1);
    }
    if !app.filter.is_empty() {
        let label = format!(" / {} ", truncate(&app.filter, badge));
        let used = right_aligned(buf, right, 0, &label, Style::new(CRUST, YELLOW).bold());
        right = right.saturating_sub(used + 1);
    }
    let path_x = tab_x + after_tab + 1;
    let room = right.saturating_sub(path_x + 1);
    let display_path = app.display_cwd();
    let path = if display_path.contains("::/") {
        display_path
    } else {
        tilde(Path::new(&display_path), app.home.as_ref())
    };
    let path = truncate_start(&path, room);
    buf.put_str(path_x, 0, &path, Style::new(TEXT, MANTLE).bold(), room);
}

fn draw_parent(app: &App, buf: &mut Buffer, rect: Rect) {
    // In einem geöffneten Archiv zählt dessen Ort, nicht das temporäre Verzeichnis.
    let here = app.shown_path(&app.cwd);
    let title = here
        .parent()
        .map(|parent| dir_title(app.shown_path(parent)))
        .unwrap_or_default();
    draw_box(buf, rect, &title, false);
    let inner = rect.inner();
    let current = app.parent.iter().position(|entry| entry.path == here);
    let offset = centered_offset(app.parent.len(), inner.h, current.unwrap_or(0));
    for (row, entry) in app.parent.iter().skip(offset).take(inner.h).enumerate() {
        let selected = current == Some(offset + row);
        let line = Row {
            entry,
            y: inner.y + row,
            selected,
            focused: false,
            marked: false,
            details: None,
        };
        draw_row(buf, inner, &line);
    }
}

fn draw_main(app: &App, buf: &mut Buffer, rect: Rect, now: SystemTime) {
    draw_box(buf, rect, &dir_title(app.shown_path(&app.cwd)), true);
    let inner = rect.inner();
    if app.len() == 0 {
        let note = if app.filter.is_empty() && app.search.is_none() {
            "Leerer Ordner"
        } else {
            "Keine Treffer"
        };
        centered_note(buf, inner, note, Style::new(OVERLAY0, BASE).italic());
        return;
    }
    let show_details = inner.w >= DETAILS_MIN_INNER;
    for row in 0..inner.h {
        let index = app.scroll + row;
        let Some(entry) = app.entry_at(index) else {
            break;
        };
        let details = show_details.then(|| {
            let size = if entry.is_dir && !entry.is_symlink {
                entry.directory_items.map_or_else(
                    || "–".to_owned(),
                    |count| {
                        format!(
                            "{}·{}",
                            fs_ops::human_size(entry.size),
                            compact_count(count)
                        )
                    },
                )
            } else {
                fs_ops::human_size(entry.size)
            };
            (size, fs_ops::relative_age(entry.modified, now))
        });
        let line = Row {
            entry,
            y: inner.y + row,
            selected: index == app.selected,
            focused: true,
            marked: app.marks.contains(&entry.path),
            details,
        };
        draw_row(buf, inner, &line);
    }
}

fn draw_preview(app: &App, buf: &mut Buffer, rect: Rect) {
    let title = app
        .current()
        .map(|entry| entry.name.clone())
        .unwrap_or_default();
    draw_box(buf, rect, &title, false);
    let inner = rect.inner();
    let muted = Style::new(OVERLAY0, BASE).italic();
    if app.current().is_some_and(|entry| entry.is_broken) {
        centered_note(buf, inner, "Defekter Symlink", Style::new(RED, BASE));
        return;
    }
    let scroll = app.preview_scroll;
    match &app.preview {
        Preview::None => {}
        Preview::Empty => {
            let dir = app.current().is_some_and(|entry| entry.is_dir);
            centered_note(
                buf,
                inner,
                if dir { "Leerer Ordner" } else { "Leere Datei" },
                muted,
            );
        }
        Preview::Image(picture) => {
            let (width, height) = picture.size;
            let title = format!("{} · {width}×{height}", picture.format);
            centered_note(buf, Rect { h: 1, ..inner }, &title, muted);
            draw_picture(buf, below_title(inner), picture);
        }
        Preview::Loading => centered_note(buf, inner, "Vorschau wird geladen …", muted),
        Preview::Hex { lines, size } => {
            let title = format!("Hexdump · {}", fs_ops::human_size(*size));
            centered_note(buf, Rect { h: 1, ..inner }, &title, muted);
            for (index, line) in lines
                .iter()
                .enumerate()
                .skip(scroll)
                .take(inner.h.saturating_sub(1))
            {
                buf.put_str(
                    inner.x + 1,
                    inner.y + index - scroll + 1,
                    line,
                    Style::new(TEXT, BASE),
                    inner.w.saturating_sub(2),
                );
            }
        }
        Preview::Error(reason) => centered_note(buf, inner, reason, Style::new(RED, BASE)),
        Preview::Archive { entries, .. } => {
            for (index, entry) in entries.iter().enumerate().skip(scroll).take(inner.h) {
                let y = inner.y + index - scroll;
                buf.put_str(inner.x + 1, y, "·", Style::new(PEACH, BASE), 1);
                buf.put_str(
                    inner.x + 3,
                    y,
                    &truncate(entry, inner.w.saturating_sub(4)),
                    Style::new(TEXT, BASE),
                    inner.w.saturating_sub(4),
                );
            }
        }
        Preview::Dir { entries, .. } => {
            for (index, entry) in entries.iter().enumerate().skip(scroll).take(inner.h) {
                let line = Row {
                    entry,
                    y: inner.y + index - scroll,
                    selected: false,
                    focused: false,
                    marked: false,
                    details: None,
                };
                draw_row(buf, inner, &line);
            }
        }
        Preview::Structured {
            title,
            lines,
            spans,
        } => {
            centered_note(buf, Rect { h: 1, ..inner }, title, muted);
            draw_lines(buf, below_title(inner), lines, spans, scroll);
        }
        Preview::Metadata { title, lines } => {
            centered_note(buf, Rect { h: 1, ..inner }, title, muted);
            draw_lines(buf, below_title(inner), lines, &[], scroll);
        }
        Preview::Text { lines, spans } => draw_lines(buf, inner, lines, spans, scroll),
    }
}

fn below_title(inner: Rect) -> Rect {
    Rect {
        y: inner.y + 1,
        h: inner.h.saturating_sub(1),
        ..inner
    }
}

/// Zwei Bildpunkte je Zelle: oben die Schriftfarbe von `▀`, unten der Hintergrund.
fn draw_picture(buf: &mut Buffer, area: Rect, picture: &Picture) {
    let (width, height, pixels) = picture.scaled(area.w, area.h * 2);
    let left = area.x + (area.w - width) / 2;
    let top = area.y + (area.h - height.div_ceil(2)) / 2;
    for (index, upper) in pixels.iter().enumerate() {
        let (x, y) = (index % width, index / width);
        if y % 2 == 0 {
            let lower = pixels.get(index + width).copied().unwrap_or(BASE);
            buf.put_char(left + x, top + y / 2, '▀', Style::new(*upper, lower));
        }
    }
}

fn token_style(token: Token) -> Style {
    let color = match token {
        Token::Plain => TEXT,
        Token::Keyword => MAUVE,
        Token::Type => YELLOW,
        Token::Function | Token::Tag | Token::Key => BLUE,
        Token::String => GREEN,
        Token::Number => PEACH,
        Token::Comment => return Style::new(OVERLAY0, BASE).italic(),
        Token::Meta => PINK,
        Token::Heading => return Style::new(PEACH, BASE).bold(),
        Token::Emphasis => return Style::new(RED, BASE).bold(),
    };
    Style::new(color, BASE)
}

/// Textzeilen mit Zeilennummern; ohne `spans` einfarbig.
fn draw_lines(buf: &mut Buffer, area: Rect, lines: &[String], spans: &[Vec<Span>], scroll: usize) {
    let gutter = lines.len().to_string().len();
    let text_x = area.x + gutter + 2;
    let text_width = area.w.saturating_sub(gutter + 3);
    for (index, line) in lines.iter().enumerate().skip(scroll).take(area.h) {
        let y = area.y + index - scroll;
        let number = format!("{:>gutter$}", index + 1);
        buf.put_str(area.x + 1, y, &number, Style::new(SURFACE2, BASE), gutter);
        let Some(spans) = spans.get(index) else {
            buf.put_str(text_x, y, line, Style::new(TEXT, BASE), text_width);
            continue;
        };
        let (mut at, mut used) = (0, 0);
        for (len, token) in spans {
            let part = line.get(at..at + len).unwrap_or("");
            at += len;
            let written = buf.put_str(
                text_x + used,
                y,
                part,
                token_style(*token),
                text_width - used,
            );
            used += written;
            // Passt ein Abschnitt nicht ganz, darf danach nichts mehr folgen.
            if written < str_width(part) || used >= text_width {
                break;
            }
        }
    }
}

fn draw_status(app: &App, buf: &mut Buffer, y: usize) {
    let width = buf.width();
    buf.fill(
        Rect {
            x: 0,
            y,
            w: width,
            h: 1,
        },
        BAR,
    );
    let text = Style::new(SUBTEXT0, MANTLE);

    let mut right = width.saturating_sub(1);
    if app.len() > 0 {
        let position = format!(" {}/{} ", app.selected + 1, app.len());
        let used = right_aligned(buf, right, y, &position, Style::new(CRUST, LAVENDER).bold());
        right = right.saturating_sub(used + 1);
    }
    let mut segments = Vec::new();
    if !app.marks.is_empty() {
        segments.push(format!("● {} markiert", app.marks.len()));
    }
    if let Some(clipboard) = &app.clipboard {
        let verb = if clipboard.cut {
            "ausgeschnitten"
        } else {
            "kopiert"
        };
        segments.push(format!("{} {verb}", clipboard.paths.len()));
    }
    if app.show_hidden {
        segments.push("versteckte an".to_owned());
    }
    if app.stats_enabled {
        segments.push("Ordnerstatistik an".to_owned());
    }
    if let Some(progress) = app.background_progress() {
        segments.push(progress);
    }
    if !segments.is_empty() {
        let line = truncate(&segments.join("  ·  "), right);
        let used = right_aligned(buf, right, y, &line, Style::new(MAUVE, MANTLE));
        right = right.saturating_sub(used + 2);
    }

    let Some(entry) = app.current() else { return };
    let detail = if entry.is_dir && !entry.is_symlink && !app.stats_enabled {
        "Ordnerstatistik aus".to_owned()
    } else if app.stats_pending(&entry.path) {
        "wird berechnet …".to_owned()
    } else if entry.is_dir && !entry.is_symlink {
        entry.directory_items.map_or_else(
            || "Größe/Anzahl nicht vollständig lesbar".to_owned(),
            |count| {
                format!(
                    "{} · {}",
                    fs_ops::human_size(entry.size),
                    count_label(count)
                )
            },
        )
    } else {
        match &app.preview {
            Preview::Dir { total, .. } if entry.is_dir => count_label(*total),
            Preview::Archive { total, .. } => format!("Archiv · {}", count_label(*total)),
            Preview::Empty if entry.is_dir => "leer".to_owned(),
            _ => fs_ops::human_size(entry.size),
        }
    };
    let line = format!(" {}  {}", entry.mode_string(), detail);
    buf.put_str(1, y, &line, text, right.saturating_sub(1));
}

fn draw_prompt(app: &App, buf: &mut Buffer, y: usize) {
    let width = buf.width();
    match &app.mode {
        Mode::Input(input) => draw_input(buf, y, input),
        Mode::Confirm(confirm) => draw_confirm(buf, y, confirm),
        Mode::Conflict(_) => draw_keys(
            buf,
            1,
            y,
            &[
                ("s", "überspringen"),
                ("u", "umbenennen"),
                ("e", "ersetzen"),
                ("Esc", "abbrechen"),
            ],
        ),
        _ => match &app.message {
            Some(message) => {
                let color = if message.is_error { RED } else { GREEN };
                let glyph = if message.is_error { "✗ " } else { "✓ " };
                let used = buf.put_str(1, y, glyph, Style::new(color, BASE).bold(), width);
                buf.put_str(
                    1 + used,
                    y,
                    &message.text,
                    Style::new(color, BASE),
                    width.saturating_sub(used + 2),
                );
            }
            None => draw_hints(app, buf, y),
        },
    }
}

/// Die Tasten, die in der aktuellen Lage weiterhelfen. Der Weg zur Übersicht
/// steht immer vorn und verschwindet auch auf schmalen Terminals nicht.
fn draw_hints(app: &App, buf: &mut Buffer, y: usize) {
    let width = buf.width();
    let pill = Style::new(CRUST, LAVENDER).bold();
    let x = 1 + buf.put_str(1, y, " ? Alle Befehle ", pill, width) + 2;
    let hints: &[(&str, &str)] = if app.marks.len() > 1 {
        &[
            ("y", "kopieren"),
            ("x", "ausschneiden"),
            ("r", "umbenennen"),
            ("d", "löschen"),
            ("Esc", "aufheben"),
        ]
    } else if app.clipboard.is_some() {
        &[
            ("p", "hier einfügen"),
            ("Enter", "Ordner öffnen"),
            ("←", "zurück"),
            ("Esc", "verwerfen"),
        ]
    } else if app.search.is_some() || !app.filter.is_empty() {
        &[
            ("↑↓", "wählen"),
            ("Enter", "öffnen"),
            ("Esc", "Suche beenden"),
        ]
    } else if app.is_read_only() {
        &[
            ("↑↓", "wählen"),
            ("Enter", "öffnen"),
            ("y", "herauskopieren"),
            ("←", "zurück"),
        ]
    } else {
        &[
            ("↑↓", "wählen"),
            ("Enter", "öffnen"),
            ("←", "zurück"),
            ("y", "kopieren"),
            ("q", "beenden"),
            ("d", "löschen"),
        ]
    };
    draw_keys(buf, x, y, hints);
}

fn draw_keys(buf: &mut Buffer, mut x: usize, y: usize, keys: &[(&str, &str)]) {
    let width = buf.width();
    for (key, label) in keys {
        let needed = str_width(key) + 1 + str_width(label);
        if x + needed > width {
            break;
        }
        x += buf.put_str(x, y, key, Style::new(LAVENDER, BASE).bold(), width);
        x += buf.put_str(
            x,
            y,
            &format!(" {label}   "),
            Style::new(OVERLAY0, BASE),
            width,
        );
    }
}

fn draw_input(buf: &mut Buffer, y: usize, input: &Input) {
    let width = buf.width();
    let label = match input.kind {
        InputKind::Rename(_) => " Umbenennen ",
        InputKind::NewFile => " Neue Datei ",
        InputKind::NewDir => " Neuer Ordner ",
        InputKind::Filter => " Filter ",
        InputKind::GoTo => " Pfad öffnen ",
        InputKind::Search(SearchKind::Content) => " Inhalte suchen ",
        InputKind::Search(SearchKind::Names) => " Dateinamen suchen ",
        InputKind::ArchiveCreate(_) => " Archiv erstellen ",
        InputKind::Permissions(_) => " Berechtigungen (Oktal) ",
    };
    let used = buf.put_str(1, y, label, Style::new(CRUST, MAUVE).bold(), width);
    let x = 1 + used + 1;
    let room = width.saturating_sub(x + 1);
    if room < 2 {
        return;
    }

    let before: String = input.text.iter().take(input.cursor).collect();
    let after: String = input.text.iter().skip(input.cursor).collect();
    let before = tail(&before, room - 1);
    let text_style = Style::new(TEXT, BASE);
    let mut at = x + buf.put_str(x, y, &before, text_style, room - 1);

    let under = after.chars().next().unwrap_or(' ');
    buf.put_char(at, y, under, text_style.inverted());
    at += crate::width::char_width(under).max(1);
    let rest: String = after.chars().skip(1).collect();
    buf.put_str(at, y, &rest, text_style, (x + room).saturating_sub(at));
}

fn delete_question(paths: &[PathBuf], permanent: bool, elsewhere: bool) -> (String, Rgb) {
    let mut subject = match paths {
        [single] => format!(
            "„{}“",
            single
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
        ),
        many => format!("{} Einträge", many.len()),
    };
    if elsewhere {
        subject.push_str(" (auch aus anderen Ordnern)");
    }
    if permanent {
        (format!("{subject} endgültig löschen?"), RED)
    } else {
        (format!("{subject} in den Papierkorb verschieben?"), YELLOW)
    }
}

fn draw_confirm(buf: &mut Buffer, y: usize, confirm: &Confirm) {
    let width = buf.width();
    let (question, color) = match confirm {
        Confirm::Delete {
            permanent,
            paths,
            elsewhere,
        } => delete_question(paths, *permanent, *elsewhere),
        Confirm::Undo(label) => (format!("Rückgängig machen – {label}?"), YELLOW),
        Confirm::Quit => (
            "Eine Operation läuft noch. Abbrechen und beenden?".to_owned(),
            RED,
        ),
    };
    let used = buf.put_str(1, y, " ! ", Style::new(CRUST, color).bold(), width);
    let room = width.saturating_sub(used + 22);
    let shown = truncate(&question, room);
    let mut x = 1 + used + 1;
    x += buf.put_str(x, y, &shown, Style::new(color, BASE).bold(), room);
    x += buf.put_str(x + 2, y, "[j]", Style::new(GREEN, BASE).bold(), width) + 2;
    x += buf.put_str(x + 1, y, "Ja", Style::new(OVERLAY0, BASE), width) + 1;
    x += buf.put_str(x + 2, y, "[n]", Style::new(RED, BASE).bold(), width) + 2;
    buf.put_str(
        x + 1,
        y,
        "Nein",
        Style::new(OVERLAY0, BASE),
        width.saturating_sub(x + 1),
    );
}

/// Rückfrage bei einem bereits vergebenen Namen.
fn draw_conflict(buf: &mut Buffer, dialog: &ConflictDialog, now: SystemTime) {
    const KEYS: [(&str, &str); 3] = [
        ("s/S", "Überspringen"),
        ("u/U", "Umbenennen („… (copy)“)"),
        ("e/E", "Ersetzen, Vorgänger in den Papierkorb"),
    ];
    let describe = |entry: &Option<Entry>| {
        entry.as_ref().map_or_else(
            || "unbekannt".to_owned(),
            |entry| {
                let age = fs_ops::relative_age(entry.modified, now);
                if entry.is_symlink {
                    format!("Symlink · {age}")
                } else if entry.is_dir {
                    format!("Ordner · {age}")
                } else {
                    format!("{} · {age}", fs_ops::human_size(entry.size))
                }
            },
        )
    };
    let (width, height) = (buf.width(), buf.height());
    let w = 60.min(width.saturating_sub(2));
    // Auf niedrigen Terminals haben die Tasten Vorrang vor den Details.
    let details = height >= 13;
    let h = if details { 11 } else { 6 };
    let rect = Rect {
        x: (width - w) / 2,
        y: (height.saturating_sub(1 + h)) / 2,
        w,
        h,
    };
    let (position, total) = dialog.progress();
    buf.fill(rect, BASE_STYLE);
    draw_box(
        buf,
        rect,
        &format!("Name schon vergeben · {position} von {total}"),
        true,
    );
    let inner = rect.inner();
    let (x, room) = (inner.x + 1, inner.w.saturating_sub(2));
    let mut y = inner.y;
    let name = truncate(&dialog.name, room);
    buf.put_str(x, y, &name, Style::new(YELLOW, BASE).bold(), room);
    y += 1;
    if details {
        let muted = Style::new(SUBTEXT0, BASE);
        for (label, entry) in [
            ("Vorhanden: ", &dialog.existing),
            ("Neu:       ", &dialog.incoming),
        ] {
            let line = format!("{label}{}", describe(entry));
            buf.put_str(x, y, &truncate(&line, room), muted, room);
            y += 1;
        }
        y += 1;
    }
    for (keys, label) in KEYS {
        buf.put_str(x, y, keys, Style::new(LAVENDER, BASE).bold(), room);
        let room = room.saturating_sub(5);
        let label = truncate(label, room);
        buf.put_str(x + 5, y, &label, Style::new(TEXT, BASE), room);
        y += 1;
    }
    if details {
        let note = "Großbuchstabe: auch für alle weiteren Konflikte";
        let note = truncate(note, room);
        buf.put_str(x, y + 1, &note, Style::new(OVERLAY0, BASE), room);
    }
}

/// Übersicht aller Befehle mit Suchfeld.
fn draw_menu(buf: &mut Buffer, menu: &Menu) {
    let (width, height) = (buf.width(), buf.height());
    let rows = menu.rows();
    let w = 72.min(width.saturating_sub(2));
    // Die Höhe richtet sich nach der vollen Liste, damit beim Tippen nichts springt.
    let all: usize = SECTIONS
        .iter()
        .map(|(_, commands)| commands.len() + 1)
        .sum();
    let h = (all + 5).min(height.saturating_sub(2));
    let rect = Rect {
        x: (width - w) / 2,
        y: (height - h) / 2,
        w,
        h,
    };
    buf.fill(rect, BASE_STYLE);
    draw_box(buf, rect, "Alle Befehle", true);
    let inner = rect.inner();
    let (x, room) = (inner.x + 1, inner.w.saturating_sub(2));

    let field = Style::new(TEXT, SURFACE0);
    buf.fill(
        Rect {
            x,
            w: room,
            h: 1,
            ..inner
        },
        field,
    );
    if menu.query.is_empty() {
        let note = truncate(
            "Tippen zum Suchen, z. B. „kopieren“",
            room.saturating_sub(3),
        );
        buf.put_str(
            x + 2,
            inner.y,
            &note,
            Style::new(OVERLAY0, SURFACE0).italic(),
            room,
        );
        buf.put_char(x + 1, inner.y, ' ', field.inverted());
    } else {
        let shown = tail(&menu.query, room.saturating_sub(3));
        let used = buf.put_str(x + 1, inner.y, &shown, field, room.saturating_sub(2));
        buf.put_char(x + 1 + used, inner.y, ' ', field.inverted());
    }

    let list = Rect {
        y: inner.y + 1,
        h: inner.h.saturating_sub(2),
        ..inner
    };
    if rows.is_empty() {
        centered_note(
            buf,
            list,
            "Kein passender Befehl",
            Style::new(OVERLAY0, BASE).italic(),
        );
    }
    let mut number = 0;
    let numbered: Vec<(Option<usize>, &MenuRow)> = rows
        .iter()
        .map(|row| match row {
            MenuRow::Section(_) => (None, row),
            MenuRow::Command(_) => {
                number += 1;
                (Some(number - 1), row)
            }
        })
        .collect();
    let current = numbered
        .iter()
        .position(|(index, _)| *index == Some(menu.selected))
        .unwrap_or(0);
    let offset = centered_offset(rows.len(), list.h, current);
    for (line, (index, row)) in numbered.iter().skip(offset).take(list.h).enumerate() {
        let y = list.y + line;
        match row {
            MenuRow::Section(name) => {
                buf.put_str(x, y, name, Style::new(MAUVE, BASE).bold(), room);
            }
            MenuRow::Command(command) => {
                let selected = *index == Some(menu.selected);
                let bg = if selected { SURFACE1 } else { BASE };
                buf.fill(Rect { y, h: 1, ..inner }, Style::new(TEXT, bg));
                if selected {
                    buf.put_char(inner.x, y, '▌', Style::new(BLUE, bg));
                }
                let keys = Style::new(LAVENDER, bg).bold();
                buf.put_str(x + 1, y, command.keys, keys, 10);
                let room = room.saturating_sub(12);
                let label = truncate(command.label, room);
                buf.put_str(x + 12, y, &label, Style::new(TEXT, bg), room);
            }
        }
    }
    let footer = [
        ("Enter", "ausführen"),
        ("↑↓", "wählen"),
        ("Esc", "schließen"),
    ];
    let mut at = x;
    for (key, label) in footer {
        let needed = str_width(key) + 1 + str_width(label);
        if at + needed > x + room {
            break;
        }
        let y = inner.bottom() - 1;
        at += buf.put_str(at, y, key, Style::new(LAVENDER, BASE).bold(), room);
        let label = format!(" {label}   ");
        at += buf.put_str(
            at,
            y,
            &label,
            Style::new(OVERLAY0, BASE),
            (x + room).saturating_sub(at),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Key;
    use crate::render::Screen;
    use crate::testutil::TempDir;
    use std::fs;
    use std::io;

    fn rendered(app: &App, width: usize, height: usize) -> Vec<String> {
        let mut screen = Screen::new(width, height, BASE_STYLE);
        draw(app, screen.back_mut(), SystemTime::now());
        screen.back_mut().text_lines()
    }

    fn sample() -> io::Result<(TempDir, App)> {
        let tmp = TempDir::new()?;
        fs::create_dir(tmp.path().join("docs"))?;
        fs::write(tmp.path().join("hello.txt"), "erste Zeile\nzweite Zeile")?;
        fs::write(tmp.path().join("日本語.txt"), "")?;
        let app = App::new(tmp.path())?;
        Ok((tmp, app))
    }

    #[test]
    fn visible_rows_matches_layout() {
        for height in MIN_HEIGHT..60 {
            let pane = layout(100, height).main;
            assert_eq!(pane.inner().h, visible_rows(height), "Höhe {height}");
        }
    }

    #[test]
    fn layout_adapts_to_width() {
        assert!(layout(120, 30).parent.is_some());
        let medium = layout(70, 30);
        assert!(medium.parent.is_none() && medium.preview.is_some());
        let narrow = layout(40, 30);
        assert!(narrow.preview.is_none());
        assert_eq!(narrow.main.w, 40);
    }

    #[test]
    fn three_pane_screen_shows_entries_and_preview() -> io::Result<()> {
        let (_tmp, mut app) = sample()?;
        app.set_rows(visible_rows(24));
        app.handle_key(Key::Char('j'));
        let screen = rendered(&app, 110, 24).join("\n");
        assert!(screen.contains("lumen"));
        assert!(screen.contains("docs/"));
        assert!(screen.contains("hello.txt"));
        assert!(screen.contains("日本語.txt"));
        assert!(screen.contains("erste Zeile"));
        assert!(screen.contains("╭") && screen.contains("╯"));
        assert!(screen.contains("2/3"));
        Ok(())
    }

    #[test]
    fn tiny_terminal_shows_notice() -> io::Result<()> {
        let (_tmp, app) = sample()?;
        assert!(rendered(&app, 10, 4)[0].starts_with("Terminal z"));
        assert!(rendered(&app, 40, 4)[0].starts_with("Terminal zu klein"));
        Ok(())
    }

    #[test]
    fn command_menu_lists_searches_and_fits_every_size() -> io::Result<()> {
        let (_tmp, mut app) = sample()?;
        app.handle_key(Key::Char('?'));
        let screen = rendered(&app, 100, 70).join("\n");
        for (section, commands) in SECTIONS {
            assert!(screen.contains(section));
            for command in *commands {
                assert!(screen.contains(command.label), "{}", command.label);
            }
        }
        // Der ausgewählte Befehl bleibt auf jeder Höhe sichtbar.
        for height in MIN_HEIGHT..30 {
            for width in [MIN_WIDTH, 50, 80] {
                assert!(rendered(&app, width, height).join("\n").contains("Öffne"));
            }
        }
        app.handle_key(Key::Up);
        assert!(rendered(&app, 80, 24).join("\n").contains("Beenden"));
        for c in "papierk".chars() {
            app.handle_key(Key::Char(c));
        }
        let screen = rendered(&app, 80, 24).join("\n");
        assert!(screen.contains("In den Papierkorb") && !screen.contains("Beenden"));
        Ok(())
    }

    #[test]
    fn hints_match_the_situation_and_always_name_the_menu() -> io::Result<()> {
        let (_tmp, mut app) = sample()?;
        let last = |app: &App, width| rendered(app, width, 24).pop().unwrap_or_default();
        for width in [MIN_WIDTH, 80] {
            assert!(last(&app, width).contains("? Alle Befehle"));
        }
        assert!(last(&app, 80).contains("q beenden"));
        app.handle_key(Key::Char('y'));
        app.message = None;
        assert!(last(&app, 80).contains("p hier einfügen"));
        app.handle_key(Key::Char('a'));
        assert!(last(&app, 80).contains("r umbenennen"));
        Ok(())
    }

    #[test]
    fn prompts_render_their_state() -> io::Result<()> {
        let (_tmp, mut app) = sample()?;
        app.handle_key(Key::Char('n'));
        app.handle_key(Key::Char('x'));
        let lines = rendered(&app, 80, 24);
        assert!(
            lines
                .last()
                .is_some_and(|line| line.contains("Neue Datei") && line.contains('x'))
        );

        app.handle_key(Key::Esc);
        app.handle_key(Key::Char('D'));
        let lines = rendered(&app, 80, 24);
        assert!(
            lines
                .last()
                .is_some_and(|line| line.contains("endgültig löschen"))
        );
        Ok(())
    }

    #[test]
    fn conflict_dialog_shows_all_choices_at_every_size() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let name = "ein-sehr-langer-dateiname-".repeat(5);
        for dir in ["a", "b"] {
            fs::create_dir(tmp.path().join(dir))?;
            fs::write(tmp.path().join(dir).join(&name), dir)?;
        }
        let mut app = App::new(&tmp.path().join("a"))?;
        for key in ['y', 'h', 'j', 'l', 'p'] {
            app.handle_key(Key::Char(key));
        }
        assert!(matches!(app.mode, Mode::Conflict(_)));
        for (width, height) in [(80, 24), (MIN_WIDTH, MIN_HEIGHT), (200, 60), (40, 13)] {
            let text = rendered(&app, width, height).join("\n");
            for label in ["s/S", "u/U", "e/E", "Überspringen", "Ersetzen"] {
                assert!(text.contains(label), "{width}x{height}: {label}\n{text}");
            }
        }
        Ok(())
    }

    #[test]
    fn pictures_are_drawn_with_half_blocks_and_leave_nothing_behind() -> io::Result<()> {
        let tmp = TempDir::new()?;
        fs::write(
            tmp.path().join("a.png"),
            include_bytes!("../tests/fixtures/transparent.png"),
        )?;
        fs::write(tmp.path().join("b.png"), "kein Bild")?;
        let mut app = App::new(tmp.path())?;
        let wait = |app: &mut App| {
            while matches!(app.preview, Preview::Loading) {
                app.poll_tasks();
            }
        };
        wait(&mut app);
        for (width, height) in [(80, 24), (50, 8), (200, 50)] {
            let text = rendered(&app, width, height).join("\n");
            assert!(text.contains("PNG · 16×8"), "{text}");
            let blocks = text.matches('▀').count();
            // 16×8 Bildpunkte füllen 16×4 Zellen; bei 50×8 bleiben zwei Zeilen.
            assert_eq!(blocks, if height == 8 { 8 * 2 } else { 16 * 4 }, "{text}");
        }
        app.handle_key(Key::Down);
        wait(&mut app);
        let text = rendered(&app, 80, 24).join("\n");
        assert!(text.contains("Kein lesbares Bild") && !text.contains('▀'));
        Ok(())
    }

    #[test]
    fn crowded_header_and_status_fit_every_width() -> io::Result<()> {
        let (_tmp, mut app) = sample()?;
        for key in [Key::Char('a'), Key::Char('y'), Key::Char('a')] {
            app.handle_key(key);
        }
        app.show_hidden = true;
        app.stats_enabled = true;
        app.search = Some(crate::app::Search {
            kind: SearchKind::Content,
            query: "ein recht langer Suchbegriff".to_owned(),
        });
        app.filter = "ein ebenso langer Filter".to_owned();
        for width in MIN_WIDTH..140 {
            rendered(&app, width, 24);
        }
        Ok(())
    }

    #[test]
    fn centered_offset_keeps_selection_in_the_middle() {
        assert_eq!(centered_offset(100, 10, 0), 0);
        assert_eq!(centered_offset(100, 10, 50), 45);
        assert_eq!(centered_offset(100, 10, 99), 90);
        assert_eq!(centered_offset(5, 10, 3), 0);
    }

    #[test]
    fn tilde_replaces_home() {
        let home = PathBuf::from("/home/me");
        assert_eq!(tilde(Path::new("/home/me"), Some(&home)), "~");
        assert_eq!(tilde(Path::new("/home/me/src"), Some(&home)), "~/src");
        assert_eq!(tilde(Path::new("/etc"), Some(&home)), "/etc");
        assert_eq!(tilde(Path::new("/home/me"), None), "/home/me");
    }
}

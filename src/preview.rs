//! Vorschau für die rechte Spalte: Ordnerinhalt oder Textanfang.

#[cfg(test)]
use std::fs;
use std::path::Path;

use crate::fs_ops::{self, Entry, Progress};
use crate::image::{self, Picture};
use crate::syntax::{self, Language, Span};
use crate::width::{str_width, truncate};

const MAX_BYTES: u64 = 64 * 1024;
const MAX_LINES: usize = 400;
const MAX_ENTRIES: usize = 300;
/// Größte Spaltenbreite der CSV/TSV-Tabelle.
const MAX_CELL: usize = 32;
const TAB: &str = "    ";

/// Was in der Vorschauspalte angezeigt wird.
#[derive(Debug)]
pub enum Preview {
    None,
    /// Wird gerade im Hintergrund erzeugt.
    Loading,
    Dir {
        entries: Vec<Entry>,
        total: usize,
    },
    Archive {
        entries: Vec<String>,
        total: usize,
    },
    Text {
        lines: Vec<String>,
        /// Farbabschnitte je Zeile; leer bei unbekanntem Dateityp.
        spans: Vec<Vec<Span>>,
    },
    Structured {
        title: String,
        lines: Vec<String>,
        spans: Vec<Vec<Span>>,
    },
    Metadata {
        title: String,
        lines: Vec<String>,
    },
    Hex {
        lines: Vec<String>,
        size: u64,
    },
    Image(Picture),
    Empty,
    Error(String),
}

impl Preview {
    /// Zeilenzahl für das Verschieben der Vorschau.
    pub fn len(&self) -> usize {
        match self {
            Self::None | Self::Loading | Self::Image(_) | Self::Empty | Self::Error(_) => 0,
            Self::Dir { entries, .. } => entries.len(),
            Self::Archive { entries, .. } => entries.len(),
            Self::Text { lines, .. } => lines.len(),
            // Diese Ansichten beginnen mit einer Titelzeile.
            Self::Structured { lines, .. }
            | Self::Metadata { lines, .. }
            | Self::Hex { lines, .. } => lines.len() + 1,
        }
    }

    /// Benötigt die Vorschau ein externes Programm oder muss ein Bild dekodiert
    /// werden? Dann kann sie spürbar
    /// dauern und darf die Oberfläche nicht aufhalten.
    pub fn is_slow(entry: &Entry) -> bool {
        !entry.is_dir
            && !entry.is_broken
            && entry.size > 0
            && entry.mode & 0o170000 == 0o100000
            && (fs_ops::archive_kind(&entry.path).is_some()
                || image::is_image(&entry.path)
                || metadata_tool(&entry.path).is_some())
    }

    /// Lädt die Vorschau direkt aus den Metadaten eines Verzeichniseintrags.
    /// So kann ein bereits privilegiert gelisteter Eintrag auch dann angezeigt
    /// werden, wenn der unprivilegierte Prozess ihn nicht erneut statten kann.
    pub fn load_entry(entry: &Entry, show_hidden: bool, progress: &Progress) -> Self {
        if entry.is_broken {
            return Self::Error("Symlinkziel fehlt".to_owned());
        }
        if entry.is_dir {
            Self::load_dir(&entry.path, show_hidden)
        } else if entry.mode & 0o170000 != 0o100000 {
            Self::Error("Keine reguläre Datei".to_owned())
        } else if fs_ops::archive_kind(&entry.path).is_some() {
            Self::load_archive(&entry.path, progress)
        } else if entry.size == 0 {
            Self::Empty
        } else if image::is_image(&entry.path) {
            Self::load_image(&entry.path, entry.size, progress)
        } else {
            Self::load_text(&entry.path, entry.size, progress)
        }
    }

    /// Lädt die Vorschau für `path`. Nur reguläre Dateien werden geöffnet
    /// (ein Lesen von FIFOs oder Geräten würde blockieren).
    #[cfg(test)]
    pub fn load(path: &Path, show_hidden: bool) -> Self {
        let meta = match fs::metadata(path) {
            Ok(meta) => meta,
            Err(error) => return Self::Error(fs_ops::describe(&error)),
        };
        if meta.is_dir() {
            Self::load_dir(path, show_hidden)
        } else if !meta.is_file() {
            Self::Error("Keine reguläre Datei".to_owned())
        } else if fs_ops::archive_kind(path).is_some() {
            Self::load_archive(path, &Progress::default())
        } else if meta.len() == 0 {
            Self::Empty
        } else if image::is_image(path) {
            Self::load_image(path, meta.len(), &Progress::default())
        } else {
            Self::load_text(path, meta.len(), &Progress::default())
        }
    }

    fn load_dir(path: &Path, show_hidden: bool) -> Self {
        match fs_ops::read_dir(path, show_hidden) {
            Ok(entries) if entries.is_empty() => Self::Empty,
            Ok(mut entries) => {
                let total = entries.len();
                entries.truncate(MAX_ENTRIES);
                Self::Dir { entries, total }
            }
            Err(error) => Self::Error(fs_ops::describe(&error)),
        }
    }

    fn load_archive(path: &Path, progress: &Progress) -> Self {
        match fs_ops::list_archive(path, progress) {
            Ok(mut entries) => {
                let total = entries.len();
                entries.truncate(MAX_ENTRIES);
                Self::Archive { entries, total }
            }
            Err(error) => Self::Error(fs_ops::describe(&error)),
        }
    }

    fn load_image(path: &Path, size: u64, progress: &Progress) -> Self {
        Picture::load(path, size, progress).map_or_else(Self::Error, Self::Image)
    }

    fn load_text(path: &Path, len: u64, progress: &Progress) -> Self {
        if let Some(preview) = metadata_preview(path, progress) {
            return preview;
        }
        let (actual_len, buf) = match fs_ops::read_file_prefix(path, MAX_BYTES) {
            Ok(result) => result,
            Err(error) => return Self::Error(fs_ops::describe(&error)),
        };
        if buf.contains(&0) {
            return Self::Hex {
                lines: hex_dump(&buf, MAX_LINES),
                size: actual_len.max(len),
            };
        }
        let text = decode(&buf, actual_len > MAX_BYTES);
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase);
        let plain = || -> Vec<String> {
            text.lines()
                .take(MAX_LINES)
                .map(|line| line.replace('\t', TAB))
                .collect()
        };
        let (title, lines) = match extension.as_deref() {
            Some("json") => ("JSON", pretty_json(&text).unwrap_or_else(plain)),
            Some("csv") => ("CSV", format_delimited(&text, ',')),
            Some("tsv") => ("TSV", format_delimited(&text, '\t')),
            Some("toml") => ("TOML", plain()),
            Some("yaml" | "yml") => ("YAML", plain()),
            _ => ("", plain()),
        };
        // Höchstens 400 Zeilen aus 64 KiB: Das dauert weit unter einer Millisekunde
        // und braucht deshalb keinen Hintergrund-Thread.
        let spans = Language::detect(path, lines.first().map_or("", String::as_str))
            .map(|language| syntax::highlight(language, &lines))
            .unwrap_or_default();
        if title.is_empty() {
            Self::Text { lines, spans }
        } else {
            Self::Structured {
                title: title.to_owned(),
                lines,
                spans,
            }
        }
    }
}

/// Titel, Programm und Argumente des Werkzeugs, das Metadaten zu `path` liefert.
fn metadata_tool(path: &Path) -> Option<(&'static str, &'static str, &'static [&'static str])> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => Some(("PDF-Metadaten", "pdfinfo", &[])),
        "mp3" | "m4a" | "flac" | "ogg" | "wav" | "opus" | "aac" => Some((
            "Audio-Metadaten",
            "ffprobe",
            &[
                "-v",
                "error",
                "-show_entries",
                "format=duration,bit_rate:format_tags=title,artist,album",
                "-of",
                "default=noprint_wrappers=1",
            ],
        )),
        "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" => Some((
            "Video-Metadaten",
            "ffprobe",
            &[
                "-v",
                "error",
                "-show_entries",
                "format=duration,bit_rate:stream=codec_type,codec_name,width,height",
                "-of",
                "default=noprint_wrappers=1",
            ],
        )),
        _ => None,
    }
}

/// Zeigt externe Metadaten an, sofern das passende optionale Systemwerkzeug vorhanden ist.
fn metadata_preview(path: &Path, progress: &Progress) -> Option<Preview> {
    let (title, program, args) = metadata_tool(path)?;
    let mut command = std::process::Command::new(program);
    command.args(args).arg(path);
    let output = fs_ops::run_tool(command, progress).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<String> = text.lines().take(MAX_LINES).map(str::to_owned).collect();
    (!lines.is_empty()).then_some(Preview::Metadata {
        title: title.to_owned(),
        lines,
    })
}

/// Einfache, begrenzte JSON-Einrückung; Zeichenketten und Escape-Sequenzen bleiben erhalten.
fn pretty_json(input: &str) -> Option<Vec<String>> {
    let mut out = String::new();
    let (mut depth, mut quoted, mut escaped, mut breaks) = (0usize, false, false, 0usize);
    for ch in input.chars() {
        if quoted {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            continue;
        }
        match ch {
            '"' => {
                quoted = true;
                out.push(ch);
            }
            '{' | '[' => {
                out.push(ch);
                depth += 1;
                breaks += 1;
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                // Leere Objekte und Listen bleiben kompakt: `{}` statt `{ … }`.
                let filled = out.trim_end().len();
                if out[..filled].ends_with(['{', '[']) {
                    out.truncate(filled);
                } else {
                    breaks += 1;
                    out.push('\n');
                    out.push_str(&"  ".repeat(depth));
                }
                out.push(ch);
            }
            ',' => {
                out.push(ch);
                breaks += 1;
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            _ => out.push(ch),
        }
        if breaks > MAX_LINES {
            break;
        }
    }
    let lines: Vec<String> = out.lines().take(MAX_LINES).map(str::to_owned).collect();
    (!quoted && !lines.is_empty()).then_some(lines)
}

/// CSV/TSV-Parser mit Unterstützung für doppelte Anführungszeichen.
fn parse_delimited(input: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut chars = input.chars().peekable();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == delimiter && !quoted => {
                row.push(std::mem::take(&mut cell));
            }
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
                if rows.len() >= MAX_LINES {
                    break;
                }
            }
            '\r' if !quoted => {}
            _ => cell.push(ch),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

fn format_delimited(input: &str, delimiter: char) -> Vec<String> {
    let rows = parse_delimited(input, delimiter);
    if rows.is_empty() {
        return Vec::new();
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0).min(12);
    let mut widths = vec![0usize; columns];
    for row in &rows {
        for (i, cell) in row.iter().take(columns).enumerate() {
            widths[i] = widths[i].max(str_width(cell).min(MAX_CELL));
        }
    }
    rows.iter()
        .take(MAX_LINES)
        .map(|row| {
            let mut line = row
                .iter()
                .take(columns)
                .enumerate()
                .map(|(i, cell)| {
                    let value = truncate(cell, MAX_CELL);
                    let padding = widths[i].saturating_sub(str_width(&value));
                    format!("{value}{}", " ".repeat(padding))
                })
                .collect::<Vec<_>>()
                .join(" │ ");
            if row.len() > columns {
                line.push_str(" │ …");
            }
            line
        })
        .collect()
}

/// Erzeugt einen begrenzten Hexdump mit Offset, Bytes und druckbarer ASCII-Spalte.
fn hex_dump(bytes: &[u8], max_lines: usize) -> Vec<String> {
    bytes
        .chunks(16)
        .take(max_lines)
        .enumerate()
        .map(|(index, chunk)| {
            let mut line = format!("{:08x}  ", index * 16);
            for column in 0..16 {
                if let Some(byte) = chunk.get(column) {
                    line.push_str(&format!("{byte:02x} "));
                } else {
                    line.push_str("   ");
                }
                if column == 7 {
                    line.push(' ');
                }
            }
            line.push_str(" |");
            for byte in chunk {
                line.push(if byte.is_ascii_graphic() || *byte == b' ' {
                    char::from(*byte)
                } else {
                    '.'
                });
            }
            line.push('|');
            line
        })
        .collect()
}

/// UTF-8-Dekodierung; ein am Leseende abgeschnittenes Zeichen wird verworfen.
fn decode(buf: &[u8], truncated: bool) -> String {
    match std::str::from_utf8(buf) {
        Ok(text) => text.to_owned(),
        Err(error) if truncated && error.error_len().is_none() => {
            String::from_utf8_lossy(buf.get(..error.valid_up_to()).unwrap_or(buf)).into_owned()
        }
        Err(_) => String::from_utf8_lossy(buf).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::io;

    #[test]
    fn json_preview_is_indented() {
        let lines = pretty_json(r#"{"name":"alpha","items":[1,2]}"#).expect("valid JSON");
        assert!(lines.len() > 1);
        assert!(lines.iter().any(|line| line.contains("\"name\": ")));
    }

    #[test]
    fn json_preview_keeps_empty_containers_compact() {
        let lines = pretty_json(r#"{"a":{},"b":[ ],"c":[{}]}"#).expect("valid JSON");
        assert_eq!(
            lines,
            [
                "{",
                "  \"a\": {},",
                "  \"b\": [],",
                "  \"c\": [",
                "    {}",
                "  ]",
                "}"
            ]
        );
    }

    #[test]
    fn delimited_columns_align_by_display_width() {
        let lines = format_delimited("日本,x\nab,y", ',');
        assert_eq!(lines, ["日本 │ x", "ab   │ y"]);
    }

    #[test]
    fn csv_preview_keeps_quoted_delimiters() {
        let lines = format_delimited("name,detail\nalpha,\"one,two\"\nbeta,end", ',');
        assert_eq!(lines.len(), 3);
        assert!(lines[1].contains("one,two"));
    }

    #[test]
    fn text_file_is_split_into_lines_with_tabs_expanded() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let file = tmp.path().join("a.txt");
        fs::write(&file, "eins\n\tzwei\r\ndrei")?;
        match Preview::load(&file, false) {
            Preview::Text { lines, .. } => assert_eq!(lines, ["eins", "    zwei", "drei"]),
            other => panic!("unerwartet: {other:?}"),
        }
        Ok(())
    }

    #[test]
    fn known_types_are_colored_and_unknown_ones_stay_plain() -> io::Result<()> {
        let tmp = TempDir::new()?;
        for (name, colored) in [("a.rs", true), ("a.txt", false), ("a.json", true)] {
            let file = tmp.path().join(name);
            fs::write(&file, "{\"a\": 1}\n\tfn")?;
            let (Preview::Text { lines, spans } | Preview::Structured { lines, spans, .. }) =
                Preview::load(&file, false)
            else {
                panic!("{name}: keine Textvorschau");
            };
            assert_eq!(spans.len(), if colored { lines.len() } else { 0 }, "{name}");
        }
        Ok(())
    }

    #[test]
    fn tar_archive_is_previewed_without_extraction() -> io::Result<()> {
        if std::process::Command::new("tar")
            .arg("--version")
            .output()
            .is_err()
        {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let source = tmp.path().join("source");
        fs::create_dir(&source)?;
        fs::write(source.join("inside.txt"), "archive content")?;
        let archive = tmp.path().join("sample.tar.gz");
        let output = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(tmp.path())
            .arg("source")
            .output()?;
        assert!(output.status.success());
        assert!(matches!(
            Preview::load(&archive, false),
            Preview::Archive { total: 2, .. }
        ));
        assert!(source.join("inside.txt").exists());
        Ok(())
    }

    #[test]
    fn binary_empty_and_dir_are_detected() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let bin = tmp.path().join("b.bin");
        fs::write(&bin, [1u8, 0, 2])?;
        assert!(matches!(
            Preview::load(&bin, false),
            Preview::Hex { size: 3, .. }
        ));

        let empty = tmp.path().join("e");
        fs::write(&empty, "")?;
        assert!(matches!(Preview::load(&empty, false), Preview::Empty));

        let dir = tmp.path().join("d");
        fs::create_dir(&dir)?;
        assert!(matches!(Preview::load(&dir, false), Preview::Empty));
        fs::write(dir.join("x"), "")?;
        assert!(matches!(
            Preview::load(&dir, false),
            Preview::Dir { total: 1, .. }
        ));
        Ok(())
    }

    #[test]
    fn large_files_are_cut_without_broken_characters() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let file = tmp.path().join("big.txt");
        // „ä“ belegt 2 Bytes; die 64-KiB-Grenze fällt mitten in ein Zeichen.
        let mut content = String::from("a");
        content.push_str(&"ä".repeat(40_000));
        fs::write(&file, content)?;
        match Preview::load(&file, false) {
            Preview::Text { lines, .. } => {
                assert_eq!(lines.len(), 1);
                assert!(lines.iter().all(|line| !line.contains('\u{FFFD}')));
            }
            other => panic!("unerwartet: {other:?}"),
        }
        Ok(())
    }

    #[test]
    fn binary_file_gets_bounded_hex_preview() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let file = tmp.path().join("bytes.bin");
        fs::write(&file, [0x41, 0x00, 0x7f, 0xff])?;
        match Preview::load(&file, false) {
            Preview::Hex { lines, size } => {
                assert_eq!(size, 4);
                assert_eq!(lines.len(), 1);
                assert!(lines[0].contains("41 00 7f ff"));
                assert!(lines[0].ends_with("|A...|"));
            }
            other => panic!("unerwartet: {other:?}"),
        }
        Ok(())
    }

    #[test]
    fn missing_path_is_an_error() {
        assert!(matches!(
            Preview::load(Path::new("/nonexistent/lumen"), false),
            Preview::Error(_)
        ));
    }
}

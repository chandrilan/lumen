//! Vorschau für die rechte Spalte: Ordnerinhalt oder Textanfang.

#[cfg(test)]
use std::fs;
use std::path::Path;

use crate::fs_ops::{self, Entry};

const MAX_BYTES: u64 = 64 * 1024;
const MAX_LINES: usize = 400;
const MAX_ENTRIES: usize = 300;
const TAB: &str = "    ";

/// Was in der Vorschauspalte angezeigt wird.
#[derive(Debug)]
pub enum Preview {
    None,
    Dir { entries: Vec<Entry>, total: usize },
    Archive { entries: Vec<String>, total: usize },
    Text { lines: Vec<String> },
    Binary { size: u64 },
    Hex { lines: Vec<String>, size: u64 },
    Empty,
    Error(String),
}

impl Preview {
    /// Lädt die Vorschau direkt aus den Metadaten eines Verzeichniseintrags.
    /// So kann ein bereits privilegiert gelisteter Eintrag auch dann angezeigt
    /// werden, wenn der unprivilegierte Prozess ihn nicht erneut statten kann.
    pub fn load_entry(entry: &Entry, show_hidden: bool) -> Self {
        if entry.is_broken {
            return Self::Error("Symlinkziel fehlt".to_owned());
        }
        if entry.is_dir {
            Self::load_dir(&entry.path, show_hidden)
        } else if entry.mode & 0o170000 != 0o100000 {
            Self::Error("Keine reguläre Datei".to_owned())
        } else if fs_ops::archive_kind(&entry.path).is_some() {
            Self::load_archive(&entry.path)
        } else if entry.size == 0 {
            Self::Empty
        } else {
            Self::load_text(&entry.path, entry.size)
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
            Self::load_archive(path)
        } else if meta.len() == 0 {
            Self::Empty
        } else {
            Self::load_text(path, meta.len())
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

    fn load_archive(path: &Path) -> Self {
        match fs_ops::list_archive(path) {
            Ok(mut entries) => {
                let total = entries.len();
                entries.truncate(MAX_ENTRIES);
                Self::Archive { entries, total }
            }
            Err(error) => Self::Error(fs_ops::describe(&error)),
        }
    }

    fn load_text(path: &Path, len: u64) -> Self {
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
        let lines = text
            .lines()
            .take(MAX_LINES)
            .map(|line| line.replace('\t', TAB))
            .collect();
        Self::Text { lines }
    }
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
    fn text_file_is_split_into_lines_with_tabs_expanded() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let file = tmp.path().join("a.txt");
        fs::write(&file, "eins\n\tzwei\r\ndrei")?;
        match Preview::load(&file, false) {
            Preview::Text { lines } => assert_eq!(lines, ["eins", "    zwei", "drei"]),
            other => panic!("unerwartet: {other:?}"),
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
            Preview::Binary { size: 3 }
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
            Preview::Text { lines } => {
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

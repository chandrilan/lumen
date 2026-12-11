//! Tastatureingabe: übersetzt rohe Terminal-Bytes in [`Key`]-Ereignisse.

/// Eine gedrückte Taste (Modifikatoren außer Strg werden ignoriert).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    /// Erkannte, aber nicht belegte Sequenz; wird verbraucht und ignoriert.
    Unknown,
}

/// Inkrementeller Parser. Bytes werden mit [`Parser::feed`] angehängt und
/// mit [`Parser::next_key`] als Tasten abgeholt.
#[derive(Debug, Default)]
pub struct Parser {
    buf: Vec<u8>,
}

impl Parser {
    pub fn feed(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Liefert die nächste vollständige Taste.
    ///
    /// Mit `flush = true` (nach einer Eingabepause) werden unvollständige
    /// Sequenzen aufgelöst: ein einzelnes ESC ist dann die Escape-Taste.
    pub fn next_key(&mut self, flush: bool) -> Option<Key> {
        let (key, used) = self.decode(flush)?;
        self.buf.drain(..used);
        Some(key)
    }

    fn decode(&self, flush: bool) -> Option<(Key, usize)> {
        let first = *self.buf.first()?;
        match first {
            0x1b => self.decode_escape(flush),
            b'\r' | b'\n' => Some((Key::Enter, 1)),
            b'\t' => Some((Key::Tab, 1)),
            0x7f | 0x08 => Some((Key::Backspace, 1)),
            0x01..=0x1a => Some((Key::Ctrl(char::from(b'a' + first - 1)), 1)),
            0x00 | 0x1c..=0x1f => Some((Key::Unknown, 1)),
            0x20..=0x7e => Some((Key::Char(char::from(first)), 1)),
            _ => self.decode_utf8(first, flush),
        }
    }

    fn decode_escape(&self, flush: bool) -> Option<(Key, usize)> {
        match self.buf.get(1) {
            None => flush.then_some((Key::Esc, 1)),
            Some(b'[') => self.decode_csi(flush),
            Some(b'O') => match self.buf.get(2) {
                Some(&byte) => Some((ss3_key(byte), 3)),
                None => flush.then_some((Key::Unknown, self.buf.len())),
            },
            // Alt+Taste o. Ä.: ESC einzeln, der Rest wird danach normal gelesen.
            Some(_) => Some((Key::Esc, 1)),
        }
    }

    fn decode_csi(&self, flush: bool) -> Option<(Key, usize)> {
        let body = self.buf.get(2..)?;
        match body.iter().position(|b| (0x40..=0x7e).contains(b)) {
            Some(end) => {
                let params = body.get(..end)?;
                let final_byte = *body.get(end)?;
                Some((csi_key(params, final_byte), 3 + end))
            }
            None => flush.then_some((Key::Unknown, self.buf.len())),
        }
    }

    fn decode_utf8(&self, first: u8, flush: bool) -> Option<(Key, usize)> {
        let len = match first {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Some((Key::Unknown, 1)),
        };
        let Some(bytes) = self.buf.get(..len) else {
            return flush.then_some((Key::Unknown, self.buf.len()));
        };
        match std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| s.chars().next())
        {
            Some(c) => Some((Key::Char(c), len)),
            None => Some((Key::Unknown, 1)),
        }
    }
}

fn ss3_key(byte: u8) -> Key {
    match byte {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' => Key::End,
        b'P'..=b'S' => Key::F(1 + byte - b'P'),
        _ => Key::Unknown,
    }
}

fn first_param(params: &[u8]) -> Option<u32> {
    let first = params.split(|&b| b == b';').next()?;
    std::str::from_utf8(first).ok()?.parse().ok()
}

fn csi_key(params: &[u8], final_byte: u8) -> Key {
    match final_byte {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' => Key::End,
        b'P'..=b'S' => Key::F(1 + final_byte - b'P'),
        b'~' => match first_param(params) {
            Some(1 | 7) => Key::Home,
            Some(3) => Key::Delete,
            Some(4 | 8) => Key::End,
            Some(5) => Key::PageUp,
            Some(6) => Key::PageDown,
            Some(n @ 11..=15) => Key::F(u8::try_from(n - 10).unwrap_or(0)),
            Some(n @ 17..=21) => Key::F(u8::try_from(n - 11).unwrap_or(0)),
            Some(n @ 23..=24) => Key::F(u8::try_from(n - 12).unwrap_or(0)),
            _ => Key::Unknown,
        },
        _ => Key::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_all(bytes: &[u8]) -> Vec<Key> {
        let mut parser = Parser::default();
        parser.feed(bytes);
        let mut keys = Vec::new();
        while let Some(key) = parser.next_key(true) {
            keys.push(key);
        }
        keys
    }

    #[test]
    fn plain_characters() {
        assert_eq!(
            parse_all(b"aZ~"),
            [Key::Char('a'), Key::Char('Z'), Key::Char('~')]
        );
    }

    #[test]
    fn utf8_characters() {
        assert_eq!(
            parse_all("äö€😀".as_bytes()),
            [
                Key::Char('ä'),
                Key::Char('ö'),
                Key::Char('€'),
                Key::Char('😀'),
            ]
        );
    }

    #[test]
    fn utf8_split_across_reads_waits_for_rest() {
        let bytes = "ä".as_bytes();
        let mut parser = Parser::default();
        parser.feed(&bytes[..1]);
        assert_eq!(parser.next_key(false), None);
        parser.feed(&bytes[1..]);
        assert_eq!(parser.next_key(false), Some(Key::Char('ä')));
    }

    #[test]
    fn control_keys() {
        assert_eq!(
            parse_all(&[0x03, 0x04, 0x15]),
            [Key::Ctrl('c'), Key::Ctrl('d'), Key::Ctrl('u')]
        );
        assert_eq!(parse_all(b"\r\n"), [Key::Enter, Key::Enter]);
        assert_eq!(parse_all(&[0x7f]), [Key::Backspace]);
        assert_eq!(parse_all(b"\t"), [Key::Tab]);
    }

    #[test]
    fn arrow_keys_csi_and_ss3() {
        assert_eq!(
            parse_all(b"\x1b[A\x1b[B\x1b[C\x1b[D"),
            [Key::Up, Key::Down, Key::Right, Key::Left]
        );
        assert_eq!(parse_all(b"\x1bOA\x1bOD"), [Key::Up, Key::Left]);
    }

    #[test]
    fn navigation_keys() {
        assert_eq!(
            parse_all(b"\x1b[H\x1b[F\x1b[3~\x1b[5~\x1b[6~"),
            [Key::Home, Key::End, Key::Delete, Key::PageUp, Key::PageDown,]
        );
        assert_eq!(parse_all(b"\x1b[1~\x1b[4~"), [Key::Home, Key::End]);
    }

    #[test]
    fn function_keys() {
        assert_eq!(parse_all(b"\x1bOQ"), [Key::F(2)]);
        assert_eq!(parse_all(b"\x1b[12~"), [Key::F(2)]);
        assert_eq!(
            parse_all(b"\x1b[15~\x1b[17~\x1b[24~"),
            [Key::F(5), Key::F(6), Key::F(12)]
        );
    }

    #[test]
    fn modifiers_are_ignored_for_arrows() {
        assert_eq!(parse_all(b"\x1b[1;5C"), [Key::Right]);
    }

    #[test]
    fn lone_escape_needs_flush() {
        let mut parser = Parser::default();
        parser.feed(b"\x1b");
        assert_eq!(parser.next_key(false), None);
        assert_eq!(parser.next_key(true), Some(Key::Esc));
        assert_eq!(parser.next_key(true), None);
    }

    #[test]
    fn split_csi_sequence_waits_for_rest() {
        let mut parser = Parser::default();
        parser.feed(b"\x1b[");
        assert_eq!(parser.next_key(false), None);
        parser.feed(b"A");
        assert_eq!(parser.next_key(false), Some(Key::Up));
    }

    #[test]
    fn unknown_sequences_are_consumed() {
        assert_eq!(parse_all(b"\x1b[99Zx"), [Key::Unknown, Key::Char('x')]);
    }

    #[test]
    fn invalid_utf8_does_not_stall() {
        assert_eq!(parse_all(&[0xff, b'a']), [Key::Unknown, Key::Char('a')]);
    }
}

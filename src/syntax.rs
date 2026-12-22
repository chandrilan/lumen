//! Kleiner Syntaxfärber für die Textvorschau.
//!
//! Er zerlegt zeilenweise und kennt nur, was für die Farben zählt. Der Aufwand
//! wächst linear mit der Textlänge; sehr lange Zeilen werden nur am Anfang gefärbt.

use std::path::Path;

/// So viele Bytes einer Zeile werden höchstens untersucht.
const MAX_LINE: usize = 4096;

/// Bedeutung eines Textabschnitts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Plain,
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
    /// Attribute, Präprozessor, Variablen der Shell.
    Meta,
    /// Schlüssel in Datenformaten, Eigenschaften in CSS.
    Key,
    Tag,
    Heading,
    Emphasis,
}

/// Abschnitt einer Zeile: Bytelänge und Bedeutung.
pub type Span = (usize, Token);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Shell,
    C,
    Html,
    Css,
    Json,
    Toml,
    Yaml,
    Markdown,
}

impl Language {
    /// Erkennt die Sprache an Dateiname oder `#!`-Zeile.
    pub fn detect(path: &Path, first_line: &str) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        let by_name = match name {
            ".bashrc" | ".bash_profile" | ".bash_aliases" | ".profile" | ".zshrc" | ".zprofile"
            | ".zshenv" | "PKGBUILD" => Some(Self::Shell),
            "Cargo.lock" | "poetry.lock" => Some(Self::Toml),
            _ => None,
        };
        by_name
            .or_else(|| {
                let extension = path.extension()?.to_str()?;
                Self::from_name(&extension.to_ascii_lowercase())
            })
            .or_else(|| {
                let command = first_line.strip_prefix("#!")?;
                // `/usr/bin/env -S python3 -u` → `python3`
                command
                    .split(['/', ' '])
                    .filter(|part| !part.is_empty() && !part.starts_with('-'))
                    .find_map(|part| {
                        Self::from_name(
                            part.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'),
                        )
                    })
            })
    }

    /// Dateiendung, Interpreter oder Kennung eines Markdown-Codeblocks.
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "rs" | "rust" => Self::Rust,
            "py" | "pyi" | "pyw" | "python" => Self::Python,
            "js" | "mjs" | "cjs" | "jsx" | "javascript" | "node" => Self::JavaScript,
            "ts" | "mts" | "cts" | "tsx" | "typescript" => Self::TypeScript,
            "sh" | "bash" | "zsh" | "ksh" | "dash" | "shell" | "console" => Self::Shell,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" | "c++" => Self::C,
            "html" | "htm" | "xhtml" | "xml" | "svg" => Self::Html,
            "css" | "scss" | "less" => Self::Css,
            "json" | "jsonc" | "json5" | "geojson" | "webmanifest" => Self::Json,
            "toml" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "md" | "markdown" => Self::Markdown,
            _ => return None,
        })
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &[
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
                "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match",
                "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super",
                "trait", "true", "type", "union", "unsafe", "use", "where", "while",
            ],
            Self::Python => &[
                "False", "None", "True", "and", "as", "assert", "async", "await", "break", "case",
                "class", "continue", "def", "del", "elif", "else", "except", "finally", "for",
                "from", "global", "if", "import", "in", "is", "lambda", "match", "nonlocal", "not",
                "or", "pass", "raise", "return", "try", "while", "with", "yield",
            ],
            Self::JavaScript | Self::TypeScript => &[
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "debugger",
                "default",
                "delete",
                "do",
                "else",
                "export",
                "extends",
                "false",
                "finally",
                "for",
                "from",
                "function",
                "if",
                "import",
                "in",
                "instanceof",
                "let",
                "new",
                "null",
                "of",
                "return",
                "static",
                "super",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "typeof",
                "undefined",
                "var",
                "void",
                "while",
                "yield",
            ],
            Self::Shell => &[
                "alias", "break", "case", "cd", "continue", "declare", "do", "done", "echo",
                "elif", "else", "esac", "eval", "exec", "exit", "export", "fi", "for", "function",
                "if", "in", "local", "readonly", "return", "select", "set", "shift", "source",
                "test", "then", "trap", "unset", "until", "while",
            ],
            Self::C => &[
                "alignas",
                "alignof",
                "auto",
                "break",
                "case",
                "catch",
                "class",
                "concept",
                "const",
                "constexpr",
                "continue",
                "decltype",
                "default",
                "delete",
                "do",
                "else",
                "enum",
                "explicit",
                "extern",
                "false",
                "final",
                "for",
                "friend",
                "goto",
                "if",
                "inline",
                "mutable",
                "namespace",
                "new",
                "noexcept",
                "nullptr",
                "operator",
                "override",
                "private",
                "protected",
                "public",
                "register",
                "requires",
                "restrict",
                "return",
                "sizeof",
                "static",
                "struct",
                "switch",
                "template",
                "this",
                "throw",
                "true",
                "try",
                "typedef",
                "typename",
                "union",
                "using",
                "virtual",
                "volatile",
                "while",
                "NULL",
            ],
            Self::Json => &["false", "null", "true"],
            Self::Toml => &["false", "inf", "nan", "true"],
            _ => &[],
        }
    }

    fn types(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &[
                "bool", "char", "f32", "f64", "i8", "i16", "i32", "i64", "i128", "isize", "str",
                "u8", "u16", "u32", "u64", "u128", "usize",
            ],
            Self::Python => &[
                "bool", "bytes", "dict", "float", "int", "list", "object", "set", "str", "tuple",
            ],
            Self::C => &[
                "bool", "char", "double", "float", "int", "long", "short", "signed", "unsigned",
                "void", "wchar_t",
            ],
            _ => &[],
        }
    }

    /// Schlüsselwörter, die nur TypeScript kennt.
    fn is_typescript_word(self, word: &str) -> Option<Token> {
        if self != Self::TypeScript {
            return None;
        }
        match word {
            "abstract" | "as" | "declare" | "enum" | "implements" | "infer" | "interface"
            | "keyof" | "namespace" | "private" | "protected" | "public" | "readonly"
            | "satisfies" | "type" => Some(Token::Keyword),
            "any" | "bigint" | "boolean" | "never" | "number" | "object" | "string" | "symbol"
            | "unknown" => Some(Token::Type),
            _ => None,
        }
    }

    fn is_script(self) -> bool {
        matches!(self, Self::JavaScript | Self::TypeScript)
    }
}

/// Färbt alle Zeilen. Jede Zeile wird von ihren Abschnitten lückenlos abgedeckt.
pub fn highlight(language: Language, lines: &[String]) -> Vec<Vec<Span>> {
    let mut lexer = Lexer::new(language);
    lines.iter().map(|line| lexer.line(line)).collect()
}

/// Was über das Zeilenende hinaus offen bleibt.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Normal,
    /// Blockkommentar mit Schachtelungstiefe (nur Rust schachtelt).
    Comment(usize),
    /// Mehrzeilige Zeichenkette bis `end`.
    Text {
        end: String,
        escapes: bool,
    },
    /// Here-Dokument bis zu einer Zeile, die nur aus der Marke besteht.
    Heredoc(String),
    /// Innerhalb eines HTML-Tags; gemerkt wird der Name für `script`/`style`.
    InTag(String),
    /// YAML-Blocktext, solange tiefer eingerückt als der Schlüssel.
    Block(usize),
}

#[derive(Debug)]
struct Lexer {
    language: Language,
    state: State,
    /// Klammertiefe für CSS-Blöcke und mehrzeilige TOML-Listen.
    depth: usize,
    /// Sprache in einem HTML-`script`/`style` oder Markdown-Codeblock und
    /// was sie beendet. Ohne bekannte Sprache bleibt der Block einfarbig.
    embedded: Option<(Option<Box<Lexer>>, String)>,
}

/// Schreibkopf für die Abschnitte einer Zeile.
struct Line<'a> {
    text: &'a str,
    at: usize,
    spans: Vec<Span>,
}

impl<'a> Line<'a> {
    fn rest(&self) -> &'a str {
        self.text.get(self.at..).unwrap_or("")
    }

    fn done(&self) -> bool {
        self.at >= self.text.len()
    }

    /// Übernimmt `len` Bytes; gleichartige Abschnitte wachsen zusammen.
    fn take(&mut self, len: usize, token: Token) {
        let len = len.min(self.text.len() - self.at);
        if len == 0 {
            return;
        }
        self.at += len;
        match self.spans.last_mut() {
            Some((last, kind)) if *kind == token => *last += len,
            _ => self.spans.push((len, token)),
        }
    }

    fn take_all(&mut self, token: Token) {
        self.take(self.text.len() - self.at, token);
    }

    fn take_char(&mut self, token: Token) {
        let len = self.rest().chars().next().map_or(0, char::len_utf8);
        self.take(len, token);
    }

    fn take_spaces(&mut self) {
        let rest = self.rest();
        self.take(rest.len() - rest.trim_start().len(), Token::Plain);
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Länge des Anfangs, dessen Zeichen alle `accept` erfüllen.
fn prefix_len(text: &str, accept: impl Fn(char) -> bool) -> usize {
    text.find(|c| !accept(c)).unwrap_or(text.len())
}

/// Bytes bis einschließlich `end`; `None`, wenn es in `text` nicht vorkommt.
fn find_end(text: &str, end: &str, escapes: bool) -> Option<usize> {
    if !escapes {
        return text.find(end).map(|at| at + end.len());
    }
    let mut skip = false;
    for (at, c) in text.char_indices() {
        if skip {
            skip = false;
        } else if c == '\\' {
            skip = true;
        } else if text[at..].starts_with(end) {
            return Some(at + end.len());
        }
    }
    None
}

fn number_len(text: &str) -> usize {
    let mut len = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied().unwrap_or(' ');
        let exponent = matches!(c, 'e' | 'E') && matches!(next, '+' | '-');
        let part = is_word(c)
            || (c == '.' && next.is_ascii_digit())
            || (c == '\'' && next.is_ascii_hexdigit())
            || (matches!(c, '+' | '-') && text[..len].ends_with(['e', 'E']));
        // `0xE+1` ist eine Rechnung, keine Hochzahl.
        if !part || (exponent && text.starts_with("0x")) {
            return if part { len + 1 } else { len };
        }
        len += c.len_utf8();
    }
    len
}

impl Lexer {
    fn new(language: Language) -> Self {
        Self {
            language,
            state: State::Normal,
            depth: 0,
            embedded: None,
        }
    }

    fn line(&mut self, text: &str) -> Vec<Span> {
        let mut limit = text.len().min(MAX_LINE);
        while !text.is_char_boundary(limit) {
            limit -= 1;
        }
        let mut line = Line {
            text: &text[..limit],
            at: 0,
            spans: Vec::new(),
        };
        self.run(&mut line);
        if limit < text.len() {
            line.spans.push((text.len() - limit, Token::Plain));
        }
        line.spans
    }

    fn run(&mut self, line: &mut Line<'_>) {
        match self.language {
            Language::Markdown => self.markdown(line),
            Language::Html => self.html(line),
            Language::Yaml => self.yaml(line),
            _ => self.code(line),
        }
    }

    /// Setzt eine offene Zeichenkette oder ein Kommentar der Vorzeile fort.
    fn continue_state(&mut self, line: &mut Line<'_>) {
        match &mut self.state {
            State::Comment(depth) => {
                // Kommentare in CSS und C schachteln nicht.
                let nested = self.language == Language::Rust;
                let rest = line.rest();
                let mut at = 0;
                while at < rest.len() {
                    let tail = &rest[at..];
                    if tail.starts_with("*/") {
                        at += 2;
                        *depth -= 1;
                        if *depth == 0 {
                            line.take(at, Token::Comment);
                            self.state = State::Normal;
                            return;
                        }
                    } else if nested && tail.starts_with("/*") {
                        at += 2;
                        *depth += 1;
                    } else {
                        at += tail.chars().next().map_or(1, char::len_utf8);
                    }
                }
                line.take_all(Token::Comment);
            }
            State::Text { end, escapes } => match find_end(line.rest(), end, *escapes) {
                Some(len) => {
                    line.take(len, Token::String);
                    self.state = State::Normal;
                }
                None => line.take_all(Token::String),
            },
            State::Heredoc(marker) => {
                let finished = line.text.trim() == marker;
                line.take_all(if finished { Token::Meta } else { Token::String });
                if finished {
                    self.state = State::Normal;
                }
            }
            State::Normal | State::InTag(_) | State::Block(_) => {}
        }
    }

    /// Beginnt eine Zeichenkette: `open` Bytes Anfang, dann bis `end`.
    fn string(&mut self, line: &mut Line<'_>, open: usize, end: &str, escapes: bool, multi: bool) {
        line.take(open, Token::String);
        match find_end(line.rest(), end, escapes) {
            Some(len) => line.take(len, Token::String),
            None => {
                line.take_all(Token::String);
                if multi {
                    self.state = State::Text {
                        end: end.to_owned(),
                        escapes,
                    };
                }
            }
        }
    }

    // ---- Programmiersprachen, CSS, JSON und TOML -------------------------------

    fn code(&mut self, line: &mut Line<'_>) {
        use Language as L;
        self.continue_state(line);
        let language = self.language;
        let mut heredoc = None;
        // Kein weiterer `/` in dieser Zeile: Die Suche nach Regex-Enden entfällt.
        let mut regex_possible = true;
        let mut previous = ' ';
        if line.at == 0 && language == L::Toml && self.depth == 0 {
            self.toml_start(line);
        }
        while !line.done() && self.state == State::Normal {
            let rest = line.rest();
            let c = rest.chars().next().unwrap_or(' ');
            let start = line.at;
            if c.is_whitespace() {
                line.take_char(Token::Plain);
                continue;
            }
            let gap = line.text[..start].ends_with(|c: char| c.is_whitespace()) || start == 0;
            let slash_comments =
                language.is_script() || matches!(language, L::Rust | L::C | L::Css | L::Json);
            if slash_comments && rest.starts_with("//") && language != L::Css {
                line.take_all(Token::Comment);
            } else if slash_comments && rest.starts_with("/*") {
                line.take(2, Token::Comment);
                self.state = State::Comment(1);
                self.continue_state(line);
            } else if c == '#' && self.hash(line, gap) {
            } else if matches!(c, '"' | '\'' | '`') {
                self.quote(line, c);
            } else if c.is_ascii_digit() {
                line.take(number_len(rest), Token::Number);
                if language == L::Css {
                    line.take(usize::from(line.rest().starts_with('%')), Token::Number);
                }
            } else if c == '$' && language == L::Shell {
                Self::shell_variable(line);
            } else if language == L::Shell && rest.starts_with("<<") {
                heredoc = self.heredoc_marker(line).or(heredoc);
            } else if c == '@' && matches!(language, L::Python | L::Css | L::TypeScript) {
                line.take(
                    1 + prefix_len(&rest[1..], |c| is_word(c) || matches!(c, '.' | '-')),
                    if language == L::Css {
                        Token::Keyword
                    } else {
                        Token::Meta
                    },
                );
            } else if c == '/'
                && language.is_script()
                && regex_possible
                && "(,=:[!&|?{};+ ".contains(previous)
            {
                match find_end(&rest[1..], "/", true) {
                    Some(len) => {
                        let flags = prefix_len(&rest[1 + len..], |c| c.is_ascii_alphabetic());
                        line.take(1 + len + flags, Token::String);
                    }
                    None => {
                        regex_possible = false;
                        line.take_char(Token::Plain);
                    }
                }
            } else if is_word(c) || (language == L::Css && matches!(c, '-' | '.')) {
                self.word(line, previous);
            } else {
                match c {
                    '{' | '[' => self.depth += 1,
                    '}' | ']' => self.depth = self.depth.saturating_sub(1),
                    _ => {}
                }
                line.take_char(Token::Plain);
            }
            previous = line.text[start..line.at]
                .chars()
                .next_back()
                .unwrap_or(previous);
        }
        if let (Some(marker), State::Normal) = (heredoc, &self.state) {
            self.state = State::Heredoc(marker);
        }
    }

    /// Behandelt `#` je nach Sprache; `false`, wenn es ein gewöhnliches Zeichen ist.
    fn hash(&mut self, line: &mut Line<'_>, gap: bool) -> bool {
        let rest = line.rest();
        match self.language {
            Language::Python | Language::Toml => line.take_all(Token::Comment),
            Language::Shell if gap => line.take_all(Token::Comment),
            Language::Rust if rest.starts_with("#[") || rest.starts_with("#![") => {
                let len = rest.find(']').map_or(rest.len(), |at| at + 1);
                line.take(len, Token::Meta);
            }
            Language::C if line.text[..line.at].trim().is_empty() => {
                let gap = prefix_len(&rest[1..], char::is_whitespace);
                let word = prefix_len(&rest[1 + gap..], is_word);
                line.take(1 + gap + word, Token::Meta);
                line.take_spaces();
                if line.rest().starts_with('<') {
                    let len = line.rest().find('>').map_or(0, |at| at + 1);
                    line.take(len, Token::String);
                }
            }
            Language::Css => {
                let len = 1 + prefix_len(&rest[1..], |c| is_word(c) || c == '-');
                let color = matches!(len, 4 | 5 | 7 | 9)
                    && rest[1..len].chars().all(|c| c.is_ascii_hexdigit());
                line.take(
                    len,
                    if color && self.depth > 0 {
                        Token::Number
                    } else {
                        Token::Type
                    },
                );
            }
            _ => return false,
        }
        true
    }

    fn quote(&mut self, line: &mut Line<'_>, quote: char) {
        use Language as L;
        let rest = line.rest();
        match (self.language, quote) {
            (L::Python | L::Toml, '"') if rest.starts_with("\"\"\"") => {
                self.string(line, 3, "\"\"\"", true, true);
            }
            (L::Python | L::Toml, '\'') if rest.starts_with("'''") => {
                self.string(line, 3, "'''", self.language == L::Python, true);
            }
            (L::Rust, '\'') => {
                // `'a'` und `'\n'` sind Zeichen, `'a` eine Lebensdauer.
                let mut chars = rest.chars().skip(1);
                let first = chars.next();
                if first == Some('\\') || chars.next() == Some('\'') {
                    self.string(line, 1, "'", true, false);
                } else {
                    line.take(1 + prefix_len(&rest[1..], is_word), Token::Meta);
                }
            }
            (L::Rust, '"') => self.string(line, 1, "\"", true, true),
            (L::Shell, '"') => self.string(line, 1, "\"", true, true),
            (L::Shell, '\'') => self.string(line, 1, "'", false, true),
            (L::Shell, _) => line.take_char(Token::Meta),
            (L::JavaScript | L::TypeScript, '`') => self.string(line, 1, "`", true, true),
            (L::Toml, '\'') => self.string(line, 1, "'", false, false),
            (L::Json, '"') => {
                let len = 1 + find_end(&rest[1..], "\"", true).unwrap_or(rest.len() - 1);
                let is_key = rest[len..].trim_start().starts_with(':');
                line.take(len, if is_key { Token::Key } else { Token::String });
            }
            (_, '`') => line.take_char(Token::Plain),
            (_, quote) => self.string(line, 1, quote.encode_utf8(&mut [0; 4]), true, false),
        }
    }

    fn word(&mut self, line: &mut Line<'_>, previous: char) {
        use Language as L;
        let language = self.language;
        let rest = line.rest();
        if language == L::Css {
            return self.css_word(line, previous);
        }
        let dashes = matches!(language, L::Shell | L::Toml);
        let len = prefix_len(rest, |c| is_word(c) || (dashes && c == '-'));
        let word = &rest[..len];
        let after = &rest[len..];

        // Vorsilben wie `f"…"`, `r#"…"#` oder `R"(…)"` gehören zur Zeichenkette.
        if len <= 3 && after.starts_with(['"', '\'', '#']) {
            match language {
                L::Python if word.chars().all(|c| "bBfFrRuU".contains(c)) => {
                    if let Some(quote) = after.chars().next().filter(|c| *c != '#') {
                        line.take(len, Token::String);
                        return self.quote(line, quote);
                    }
                }
                L::Rust if matches!(word, "r" | "br" | "cr") => {
                    let hashes = prefix_len(after, |c| c == '#');
                    if after[hashes..].starts_with('"') {
                        let end = format!("\"{}", "#".repeat(hashes));
                        return self.string(line, len + hashes + 1, &end, false, true);
                    }
                }
                L::Rust if matches!(word, "b" | "c") && !after.starts_with('#') => {
                    line.take(len, Token::String);
                    let quote = after.chars().next().unwrap_or('"');
                    return self.string(
                        line,
                        1,
                        quote.encode_utf8(&mut [0; 4]),
                        true,
                        quote == '"',
                    );
                }
                L::C if word.ends_with('R') && after.starts_with('"') => {
                    if let Some(open) = after.find('(') {
                        let end = format!("){}\"", &after[1..open]);
                        return self.string(line, len + open + 1, &end, false, true);
                    }
                }
                _ => {}
            }
        }

        // Bei `fn name<T>(` steht die Klammer nicht direkt hinter dem Namen.
        let defined = language == L::Rust && line.text[..line.at].ends_with("fn ");
        let called = after.starts_with('(') || defined;
        let member = previous == '.';
        let token = if member && language != L::Shell {
            if called {
                Token::Function
            } else {
                Token::Plain
            }
        } else if language.keywords().contains(&word) {
            Token::Keyword
        } else if language.types().contains(&word) {
            Token::Type
        } else if let Some(token) = language.is_typescript_word(word) {
            token
        } else if language == L::Rust && after.starts_with('!') && !after.starts_with("!=") {
            line.take(len + 1, Token::Function);
            return;
        } else if called && !matches!(language, L::Toml | L::Json) {
            Token::Function
        } else if language == L::Shell && after.starts_with('=') {
            Token::Meta
        } else if !matches!(language, L::Shell | L::Toml | L::Json)
            && word.starts_with(char::is_uppercase)
        {
            Token::Type
        } else {
            Token::Plain
        };
        line.take(len, token);
    }

    fn css_word(&mut self, line: &mut Line<'_>, previous: char) {
        let rest = line.rest();
        let skip = usize::from(rest.starts_with('.'));
        let len = skip + prefix_len(&rest[skip..], |c| is_word(c) || c == '-');
        let after = rest[len..].trim_start();
        let at_start =
            line.text[..line.at].trim().is_empty() || matches!(previous, '{' | ';' | '}');
        let token = if skip == 1 {
            Token::Type
        } else if self.depth > 0 && at_start && after.starts_with(':') {
            Token::Key
        } else if rest[len..].starts_with('(') {
            Token::Function
        } else if self.depth == 0 || (at_start && after.starts_with(['{', ',', '.', '>'])) {
            Token::Tag
        } else {
            Token::Plain
        };
        line.take(len.max(1), token);
    }

    fn shell_variable(line: &mut Line<'_>) {
        let rest = line.rest();
        let len = if rest.starts_with("${") {
            rest.find('}').map_or(rest.len(), |at| at + 1)
        } else {
            match prefix_len(&rest[1..], is_word) {
                // `$?`, `$#`, `$@` …; `$(` leitet dagegen einen Befehl ein.
                0 if rest[1..].starts_with(['?', '#', '@', '*', '$', '!', '-']) => 2,
                len => 1 + len,
            }
        };
        line.take(len, Token::Meta);
    }

    /// `<<EOF`, `<<-'EOF'`; `<<<` ist kein Here-Dokument.
    fn heredoc_marker(&mut self, line: &mut Line<'_>) -> Option<String> {
        let rest = line.rest();
        if rest.starts_with("<<<") {
            line.take(3, Token::Plain);
            return None;
        }
        let body = rest[2..].trim_start_matches(['-', ' ', '\'', '"', '\\']);
        let marker = &body[..prefix_len(body, is_word)];
        if marker.is_empty() || marker.starts_with(|c: char| c.is_ascii_digit()) {
            line.take(2, Token::Plain);
            return None;
        }
        let len = rest.len() - body.len() + marker.len();
        let closing = usize::from(rest[len..].starts_with(['\'', '"']));
        line.take(len + closing, Token::Meta);
        Some(marker.to_owned())
    }

    /// Tabellenkopf oder Schlüssel am Zeilenanfang.
    fn toml_start(&mut self, line: &mut Line<'_>) {
        line.take_spaces();
        let rest = line.rest();
        if rest.starts_with('[') {
            let len = rest.rfind(']').map_or(rest.len(), |at| at + 1);
            // Ein Kommentar mit `]` dahinter gehört nicht zum Kopf.
            let len = rest.find('#').map_or(len, |hash| len.min(hash));
            line.take(len, Token::Type);
        } else if !rest.starts_with('#') {
            if let Some(at) = rest.find('=') {
                line.take(rest[..at].trim_end().len(), Token::Key);
            }
        }
    }

    // ---- YAML --------------------------------------------------------------------

    fn yaml(&mut self, line: &mut Line<'_>) {
        let indent = prefix_len(line.text, |c| c == ' ');
        if let State::Block(parent) = self.state {
            if line.text.trim().is_empty() || indent > parent {
                return line.take_all(Token::String);
            }
            self.state = State::Normal;
        }
        if line.text.starts_with("---") || line.text.starts_with("...") {
            return line.take_all(Token::Meta);
        }
        line.take_spaces();
        while line.rest().starts_with("- ") || line.rest() == "-" {
            line.take(1, Token::Keyword);
            line.take_spaces();
        }
        let rest = line.rest();
        // Ein Schlüssel endet am ersten `:`, dem ein Leerzeichen oder nichts folgt.
        if !rest.starts_with(['#', '{', '[']) {
            let quoted = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
            let from = quoted
                .and_then(|c| find_end(&rest[1..], c.encode_utf8(&mut [0; 4]), c == '"'))
                .map_or(0, |len| len + 1);
            let key = rest[from..]
                .match_indices(':')
                .map(|(at, _)| from + at)
                .find(|at| rest[at + 1..].is_empty() || rest[at + 1..].starts_with(' '));
            let comment = rest.find(" #").unwrap_or(rest.len());
            if let Some(at) = key.filter(|at| *at < comment) {
                line.take(at, Token::Key);
                line.take(1, Token::Plain);
            }
        }
        self.yaml_value(line, indent);
    }

    fn yaml_value(&mut self, line: &mut Line<'_>, indent: usize) {
        line.take_spaces();
        let rest = line.rest();
        let end = if rest.starts_with('#') {
            0
        } else {
            let quoted = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
            let from = quoted
                .and_then(|c| find_end(&rest[1..], c.encode_utf8(&mut [0; 4]), c == '"'))
                .map_or(0, |len| len + 1);
            rest[from..].find(" #").map_or(rest.len(), |at| from + at)
        };
        let value = rest[..end].trim_end();
        let token = match value {
            "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off" | "True" | "False" => {
                Token::Keyword
            }
            _ if value.starts_with(['|', '>']) => {
                self.state = State::Block(indent);
                Token::Meta
            }
            _ if value.starts_with(['&', '*', '!']) => Token::Type,
            _ if value.starts_with(['"', '\'']) => Token::String,
            _ if value.parse::<f64>().is_ok() || value.starts_with("0x") => Token::Number,
            _ => Token::Plain,
        };
        line.take(end, token);
        line.take_all(Token::Comment);
    }

    // ---- HTML und XML --------------------------------------------------------------

    fn html(&mut self, line: &mut Line<'_>) {
        while !line.done() {
            if let Some((lexer, end)) = &mut self.embedded {
                let rest = line.rest();
                let stop = rest.to_ascii_lowercase().find(end.as_str());
                let part = &rest[..stop.unwrap_or(rest.len())];
                match lexer {
                    Some(lexer) => {
                        for (len, token) in lexer.line(part) {
                            line.take(len, token);
                        }
                    }
                    None => line.take(part.len(), Token::Plain),
                }
                if stop.is_none() {
                    return;
                }
                self.embedded = None;
                continue;
            }
            match &self.state {
                State::Text { end, .. } => {
                    // Kommentar: nutzt denselben Zustand wie mehrzeilige Texte.
                    let len = line.rest().find(end.as_str()).map(|at| at + end.len());
                    match len {
                        Some(len) => {
                            line.take(len, Token::Comment);
                            self.state = State::Normal;
                        }
                        None => line.take_all(Token::Comment),
                    }
                }
                State::InTag(name) => {
                    let name = name.clone();
                    self.html_tag(line, &name);
                }
                _ => self.html_text(line),
            }
        }
    }

    fn html_text(&mut self, line: &mut Line<'_>) {
        let rest = line.rest();
        if rest.starts_with("<!--") {
            line.take(4, Token::Comment);
            self.state = State::Text {
                end: "-->".to_owned(),
                escapes: false,
            };
        } else if rest.starts_with('<') {
            let open = prefix_len(rest, |c| matches!(c, '<' | '/' | '?' | '!'));
            let name = prefix_len(&rest[open..], |c| is_word(c) || matches!(c, '-' | ':'));
            if name == 0 {
                return line.take(open, Token::Plain);
            }
            line.take(open + name, Token::Tag);
            let closing = rest.starts_with("</");
            self.state = State::InTag(if closing {
                String::new()
            } else {
                rest[open..open + name].to_ascii_lowercase()
            });
        } else if let Some(entity) = rest.strip_prefix('&') {
            let len = 1 + prefix_len(entity, |c| is_word(c) || c == '#');
            if rest[len..].starts_with(';') {
                line.take(len + 1, Token::Number);
            } else {
                line.take(len, Token::Plain);
            }
        } else {
            let len = rest.find(['<', '&']).unwrap_or(rest.len());
            line.take(len, Token::Plain);
        }
    }

    fn html_tag(&mut self, line: &mut Line<'_>, name: &str) {
        let rest = line.rest();
        let c = rest.chars().next().unwrap_or(' ');
        if c == '>' || rest.starts_with("/>") || rest.starts_with("?>") {
            line.take(if c == '>' { 1 } else { 2 }, Token::Tag);
            self.state = State::Normal;
            let language = match name {
                "script" => Some(Language::JavaScript),
                "style" => Some(Language::Css),
                _ => None,
            };
            if let Some(language) = language.filter(|_| c == '>') {
                self.embedded = Some((Some(Box::new(Self::new(language))), format!("</{name}")));
            }
        } else if matches!(c, '"' | '\'') {
            // Attributwerte über mehrere Zeilen sind selten; sie enden hier am Zeilenende.
            self.string(line, 1, c.encode_utf8(&mut [0; 4]), false, false);
        } else if is_word(c) {
            let len = prefix_len(rest, |c| is_word(c) || matches!(c, '-' | ':' | '.'));
            line.take(len, Token::Key);
        } else {
            line.take_char(Token::Plain);
        }
    }

    // ---- Markdown --------------------------------------------------------------------

    fn markdown(&mut self, line: &mut Line<'_>) {
        let trimmed = line.text.trim_start();
        if let Some((lexer, end)) = &mut self.embedded {
            if trimmed.starts_with(end.as_str()) && trimmed.trim_matches(['`', '~', ' ']).is_empty()
            {
                line.take_all(Token::Comment);
                self.embedded = None;
                return;
            }
            return match lexer {
                Some(lexer) => line.spans = lexer.line(line.text),
                None => line.take_all(Token::String),
            };
        }
        for fence in ["```", "~~~"] {
            if trimmed.starts_with(fence) {
                let info = trimmed.trim_start_matches(['`', '~']).trim_start();
                let name = &info[..prefix_len(info, |c| is_word(c) || c == '+')];
                let lexer = Language::from_name(&name.to_ascii_lowercase())
                    .filter(|language| *language != Language::Markdown)
                    .map(|language| Box::new(Self::new(language)));
                let ticks = prefix_len(trimmed, |c| fence.starts_with(c));
                self.embedded = Some((lexer, trimmed[..ticks].to_owned()));
                return line.take_all(Token::Comment);
            }
        }
        let hashes = prefix_len(trimmed, |c| c == '#');
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            return line.take_all(Token::Heading);
        }
        let is_rule = |mark: char| trimmed.trim_matches([' ', mark]).is_empty();
        if trimmed.len() >= 3 && ['-', '=', '*'].into_iter().any(is_rule) {
            return line.take_all(Token::Meta);
        }
        line.take_spaces();
        while line.rest().starts_with('>') {
            line.take(1, Token::Comment);
            line.take_spaces();
        }
        let rest = line.rest();
        let digits = prefix_len(rest, |c| c.is_ascii_digit());
        if ["- ", "* ", "+ "]
            .iter()
            .any(|bullet| rest.starts_with(bullet))
        {
            line.take(1, Token::Keyword);
        } else if digits > 0 && rest[digits..].starts_with(". ") {
            line.take(digits + 1, Token::Keyword);
        }
        self.markdown_inline(line);
    }

    fn markdown_inline(&self, line: &mut Line<'_>) {
        // Fehlt ein Ende einmal, fehlt es auch weiter rechts; so bleibt es linear.
        let mut dead: Vec<&str> = Vec::new();
        while !line.done() {
            let rest = line.rest();
            let mut matched = false;
            for (open, end, token) in [
                ("`", "`", Token::String),
                ("**", "**", Token::Emphasis),
                ("__", "__", Token::Emphasis),
                ("<!--", "-->", Token::Comment),
                ("](", ")", Token::Meta),
            ] {
                if rest.starts_with(open) && !dead.contains(&open) {
                    match rest[open.len()..].find(end) {
                        Some(at) => {
                            line.take(open.len() + at + end.len(), token);
                            matched = true;
                        }
                        None => dead.push(open),
                    }
                    break;
                }
            }
            if matched {
                continue;
            }
            // Mindestens ein Zeichen, dann bis zum nächsten möglichen Anfang.
            let first = rest.chars().next().map_or(1, char::len_utf8);
            let more = rest[first..]
                .find(['`', '*', '_', '<', ']'])
                .unwrap_or(rest.len() - first);
            line.take(first + more, Token::Plain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const ALL: [Language; 12] = [
        Language::Rust,
        Language::Python,
        Language::JavaScript,
        Language::TypeScript,
        Language::Shell,
        Language::C,
        Language::Html,
        Language::Css,
        Language::Json,
        Language::Toml,
        Language::Yaml,
        Language::Markdown,
    ];

    fn colored(language: Language, text: &str) -> Vec<(String, Token)> {
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let mut out = Vec::new();
        for (line, spans) in lines.iter().zip(highlight(language, &lines)) {
            let mut at = 0;
            for (len, token) in spans {
                out.push((line[at..at + len].to_owned(), token));
                at += len;
            }
            assert_eq!(at, line.len(), "{language:?}: {line}");
        }
        out
    }

    #[track_caller]
    fn check(language: Language, text: &str, expected: &[(&str, Token)]) {
        let spans = colored(language, text);
        for (part, token) in expected {
            assert!(
                spans
                    .iter()
                    .any(|(text, kind)| text == part && kind == token),
                "{part:?} ist nicht {token:?} in {spans:#?}"
            );
        }
    }

    #[test]
    fn rust_is_colored() {
        check(
            Language::Rust,
            "#[derive(Debug)]\nfn main<'a>() { let x: u32 = 0xff_u32; }\n// Ende\nlet s = r#\"a\"b\"#; let c = '\\'';\n/* a /* b */ c\nweiter */ vec![1.5e-3, 1..2] Vec::new()",
            &[
                ("#[derive(Debug)]", Token::Meta),
                ("fn", Token::Keyword),
                ("main", Token::Function),
                ("'a", Token::Meta),
                ("u32", Token::Type),
                ("0xff_u32", Token::Number),
                ("// Ende", Token::Comment),
                ("r#\"a\"b\"#", Token::String),
                ("'\\''", Token::String),
                ("/* a /* b */ c", Token::Comment),
                ("weiter */", Token::Comment),
                ("vec!", Token::Function),
                ("1.5e-3", Token::Number),
                ("1", Token::Number),
                ("Vec", Token::Type),
            ],
        );
    }

    #[test]
    fn python_and_shell_are_colored() {
        check(
            Language::Python,
            "@cache\ndef f(x: int) -> None:\n    \"\"\"Doku\n    'hier' \"\"\"\n    return f'{x}' # k",
            &[
                ("@cache", Token::Meta),
                ("def", Token::Keyword),
                ("f", Token::Function),
                ("int", Token::Type),
                ("\"\"\"Doku", Token::String),
                ("    'hier' \"\"\"", Token::String),
                ("f'{x}'", Token::String),
                ("# k", Token::Comment),
            ],
        );
        check(
            Language::Shell,
            "if [ $# -gt 1 ]; then # los\n  NAME=\"a b\" echo ${x#y} a#b\n  cat <<'EOF' >x\nes ist's $x\nEOF\nfi",
            &[
                ("if", Token::Keyword),
                ("$#", Token::Meta),
                ("# los", Token::Comment),
                ("NAME", Token::Meta),
                ("\"a b\"", Token::String),
                ("${x#y}", Token::Meta),
                ("es ist's $x", Token::String),
                ("EOF", Token::Meta),
                ("fi", Token::Keyword),
            ],
        );
    }

    #[test]
    fn javascript_typescript_and_c_are_colored() {
        check(
            Language::JavaScript,
            "const a = /[\"']/g.test(`x\ny`); // k\nlet b = 4 / 2;",
            &[
                ("const", Token::Keyword),
                ("/[\"']/g", Token::String),
                ("test", Token::Function),
                ("`x", Token::String),
                ("y`", Token::String),
                ("// k", Token::Comment),
                ("2", Token::Number),
            ],
        );
        check(
            Language::TypeScript,
            "interface A { b: string }",
            &[
                ("interface", Token::Keyword),
                ("A", Token::Type),
                ("string", Token::Type),
            ],
        );
        check(
            Language::C,
            "#include <stdio.h>\n  # define X 1'000\nauto s = R\"x(a\"\n)x\"; int main(void) {}",
            &[
                ("#include", Token::Meta),
                ("<stdio.h>", Token::String),
                ("# define", Token::Meta),
                ("1'000", Token::Number),
                ("R\"x(a\"", Token::String),
                (")x\"", Token::String),
                ("int", Token::Type),
                ("main", Token::Function),
            ],
        );
    }

    #[test]
    fn web_formats_are_colored() {
        check(
            Language::Html,
            "<!-- a\nb --><p class=\"x\">Text &amp; mehr</p>\n<script>\nlet a = 1;\n</script><style>p { color: #fff; }</style>",
            &[
                ("<!-- a", Token::Comment),
                ("b -->", Token::Comment),
                ("<p", Token::Tag),
                ("class", Token::Key),
                ("\"x\"", Token::String),
                ("&amp;", Token::Number),
                ("let", Token::Keyword),
                ("color", Token::Key),
                ("#fff", Token::Number),
                ("</style>", Token::Tag),
            ],
        );
        check(
            Language::Css,
            "@media print {\n  .a, #kopf { margin: 1.5em; width: calc(50%); }\n}\nbody { }",
            &[
                ("@media", Token::Keyword),
                (".a", Token::Type),
                ("margin", Token::Key),
                ("1.5em", Token::Number),
                ("calc", Token::Function),
                ("50%", Token::Number),
                ("body", Token::Tag),
            ],
        );
    }

    #[test]
    fn data_formats_are_colored() {
        check(
            Language::Json,
            "{ \"a\": \"b:\", \"c\" : [1, -2.5, true] }",
            &[
                ("\"a\"", Token::Key),
                ("\"b:\"", Token::String),
                ("\"c\"", Token::Key),
                ("2.5", Token::Number),
                ("true", Token::Keyword),
            ],
        );
        check(
            Language::Toml,
            "[a.\"b\"] # k\nx.y = 'c:\\' # z\nl = [\n  [1, 2],\n]\nd = true",
            &[
                ("[a.\"b\"]", Token::Type),
                ("x.y", Token::Key),
                ("'c:\\'", Token::String),
                ("# z", Token::Comment),
                ("1", Token::Number),
                ("d", Token::Key),
                ("true", Token::Keyword),
            ],
        );
        check(
            Language::Yaml,
            "---\na: 1 # k\n- b: \"x # y\"\n  url: http://x.y\n  text: |\n    frei: 1\n\nc: it's\nd: true",
            &[
                ("---", Token::Meta),
                ("a", Token::Key),
                ("1", Token::Number),
                (" # k", Token::Comment),
                ("-", Token::Keyword),
                ("\"x # y\"", Token::String),
                ("url", Token::Key),
                ("    frei: 1", Token::String),
                ("c", Token::Key),
                ("true", Token::Keyword),
            ],
        );
    }

    #[test]
    fn markdown_is_colored_including_code_blocks() {
        check(
            Language::Markdown,
            "# Titel\n- **fett** und `code` [Link](ziel)\n1. eins\n```rust\nfn x() {}\n```\n~~~\nfrei\n~~~\n***\nText",
            &[
                ("# Titel", Token::Heading),
                ("-", Token::Keyword),
                ("**fett**", Token::Emphasis),
                ("`code`", Token::String),
                ("](ziel)", Token::Meta),
                ("1.", Token::Keyword),
                ("fn", Token::Keyword),
                ("frei", Token::String),
                ("***", Token::Meta),
                ("Text", Token::Plain),
            ],
        );
    }

    #[test]
    fn languages_are_detected() {
        let detect = |name: &str, line: &str| Language::detect(Path::new(name), line);
        assert_eq!(detect("a.RS", ""), Some(Language::Rust));
        assert_eq!(detect("x.tsx", ""), Some(Language::TypeScript));
        assert_eq!(detect(".bashrc", ""), Some(Language::Shell));
        assert_eq!(
            detect("run", "#!/usr/bin/env -S python3.12 -u"),
            Some(Language::Python)
        );
        assert_eq!(detect("run", "#!/bin/sh"), Some(Language::Shell));
        assert_eq!(detect("notiz.txt", "fn main"), None);
        assert_eq!(detect("run", "#!"), None);
    }

    /// `cargo test --release -- --ignored --nocapture bench` misst das Färben.
    #[test]
    #[ignore = "Messung, keine Prüfung"]
    fn bench_highlighting() {
        let lines: Vec<String> = include_str!("app.rs")
            .lines()
            .take(400)
            .map(str::to_owned)
            .collect();
        for _ in 0..3 {
            let started = Instant::now();
            let spans = highlight(Language::Rust, &lines).len();
            println!("{spans} Zeilen in {:?}", started.elapsed());
        }
    }

    /// Kaputte und bösartige Eingaben: lückenlose Abschnitte, lineare Laufzeit.
    #[test]
    fn hostile_input_is_covered_completely_and_quickly() {
        let snippets = [
            "[", "](", "`", "**", "\"", "'", "\\", "/", "/*", "*/", "<", "</", "<!--", "<script>",
            "${", "<<A ", "#[", "r#\"", "R\"", "ä", "日", "\u{301}", "'ä", "#", "$", "@", "&", "-",
            ": ", "=", "0xE+", "1e", "\"\"\"", "'''", "{", "}", " ", ".", "| ", "- ", "f\"", "b'",
        ];
        let started = Instant::now();
        for language in ALL {
            for a in snippets {
                for b in snippets {
                    colored(language, &format!("{a}{b}\n{b}{a}x\n{a}"));
                }
                let long = vec![a.repeat(65_536 / a.len()); 2];
                for (line, spans) in long.iter().zip(highlight(language, &long)) {
                    assert_eq!(spans.iter().map(|(len, _)| len).sum::<usize>(), line.len());
                }
            }
        }
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}

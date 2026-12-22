//! Alle Befehle an einer Stelle: für die durchsuchbare Übersicht (`?`).

use crate::input::Key;

/// Was ein Befehl der Übersicht auslöst.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    /// Dasselbe wie der Druck auf diese Taste.
    Press(Key),
    Intro,
}

#[derive(Debug)]
pub struct Command {
    /// Anzeige der Tasten.
    pub keys: &'static str,
    pub label: &'static str,
    /// Weitere Wörter, unter denen der Befehl gefunden wird.
    words: &'static str,
    pub run: Run,
}

const fn command(
    keys: &'static str,
    label: &'static str,
    words: &'static str,
    key: Key,
) -> Command {
    Command {
        keys,
        label,
        words,
        run: Run::Press(key),
    }
}

/// Befehle nach Themen, die gebräuchlichsten zuerst.
pub const SECTIONS: &[(&str, &[Command])] = &[
    (
        "Dateien",
        &[
            command(
                "Enter",
                "Öffnen; Text in nano bearbeiten",
                "edit open",
                Key::Enter,
            ),
            command("y", "Kopieren (merken)", "copy yank", Key::Char('y')),
            command(
                "x",
                "Ausschneiden (zum Verschieben merken)",
                "cut move",
                Key::Char('x'),
            ),
            command("p", "Gemerktes hier einfügen", "paste", Key::Char('p')),
            command(
                "r  F2",
                "Umbenennen, mehrere Markierte als Liste",
                "rename name ändern",
                Key::Char('r'),
            ),
            command(
                "d  Entf",
                "In den Papierkorb",
                "löschen delete trash",
                Key::Char('d'),
            ),
            command("D", "Endgültig löschen", "delete entfernen", Key::Char('D')),
            command(
                "u",
                "Letzte Aktion rückgängig machen",
                "undo zurück",
                Key::Char('u'),
            ),
            command(
                "n",
                "Neue Datei anlegen",
                "new file erstellen",
                Key::Char('n'),
            ),
            command(
                "N",
                "Neuen Ordner anlegen",
                "new folder verzeichnis erstellen",
                Key::Char('N'),
            ),
            command(
                "m",
                "Berechtigungen ändern",
                "chmod rechte oktal",
                Key::Char('m'),
            ),
        ],
    ),
    (
        "Markieren",
        &[
            command(
                "Leertaste",
                "Eintrag markieren",
                "space mark select auswählen",
                Key::Char(' '),
            ),
            command(
                "a",
                "Alle markieren",
                "all select auswählen",
                Key::Char('a'),
            ),
            command(
                "Esc",
                "Suche, Filter, Markierung oder Gemerktes aufheben",
                "clear abbrechen",
                Key::Esc,
            ),
        ],
    ),
    (
        "Finden",
        &[
            command(
                "/",
                "Liste nach Namen filtern",
                "filter suchen",
                Key::Char('/'),
            ),
            command(
                "Ctrl-P",
                "Dateinamen in allen Unterordnern suchen",
                "find rekursiv strg",
                Key::Ctrl('p'),
            ),
            command(
                "Ctrl-F",
                "In Dateiinhalten suchen (ripgrep)",
                "grep text find strg",
                Key::Ctrl('f'),
            ),
            command(
                ":",
                "Zu einem Pfad springen",
                "goto gehe adresse",
                Key::Char(':'),
            ),
        ],
    ),
    (
        "Bewegen",
        &[
            command("↑  k", "Vorheriger Eintrag", "hoch up", Key::Up),
            command("↓  j", "Nächster Eintrag", "runter down", Key::Down),
            command("←  h", "Ordner zurück", "übergeordnet up back", Key::Left),
            command(
                "→  l",
                "Öffnen (Ordner oder Standardanwendung)",
                "open xdg",
                Key::Right,
            ),
            command("PgUp", "Seite hoch", "bild", Key::PageUp),
            command("PgDn", "Seite runter", "bild", Key::PageDown),
            command("Ctrl-U", "Halbe Seite hoch", "strg", Key::Ctrl('u')),
            command("Ctrl-D", "Halbe Seite runter", "strg", Key::Ctrl('d')),
            command("g  Pos1", "Zum Anfang", "home top", Key::Home),
            command("G  Ende", "Zum Ende", "end bottom", Key::End),
            command("~", "Zum Home-Ordner", "benutzer", Key::Char('~')),
            command(
                "f",
                "Ordner als Favorit merken oder entfernen",
                "bookmark lesezeichen",
                Key::Char('f'),
            ),
            command(
                "F",
                "Zum nächsten Favoriten",
                "bookmark lesezeichen",
                Key::Char('F'),
            ),
        ],
    ),
    (
        "Tabs",
        &[
            command("Ctrl-T", "Neuer Tab", "strg open", Key::Ctrl('t')),
            command("Tab", "Nächster Tab", "wechseln switch", Key::Tab),
            command("Ctrl-W", "Tab schließen", "strg close", Key::Ctrl('w')),
        ],
    ),
    (
        "Ansicht",
        &[
            command(
                "J",
                "Vorschau nach unten",
                "preview scroll blättern",
                Key::Char('J'),
            ),
            command(
                "K",
                "Vorschau nach oben",
                "preview scroll blättern",
                Key::Char('K'),
            ),
            command(
                "s",
                "Sortierung: Name, Größe, Änderung",
                "sort datum size",
                Key::Char('s'),
            ),
            command(
                ".",
                "Versteckte Dateien ein oder aus",
                "hidden",
                Key::Char('.'),
            ),
            command(
                "i",
                "Ordnergrößen ein oder aus",
                "size statistik anzahl",
                Key::Char('i'),
            ),
            command("R  F5", "Neu laden", "refresh aktualisieren", Key::F(5)),
        ],
    ),
    (
        "Archive",
        &[
            command(
                "Enter",
                "Archiv wie einen Ordner öffnen",
                "zip tar ansehen",
                Key::Enter,
            ),
            command(
                "e",
                "Archiv hierher entpacken",
                "zip tar extract",
                Key::Char('e'),
            ),
            command(
                "z",
                "Auswahl als Archiv packen",
                "zip tar compress komprimieren",
                Key::Char('z'),
            ),
            command(
                "A",
                "Markierte zum markierten Archiv hinzufügen",
                "zip tar add",
                Key::Char('A'),
            ),
        ],
    ),
    (
        "Lumen",
        &[
            command(
                "Ctrl-X",
                "Laufende Aufgabe abbrechen",
                "cancel stop strg",
                Key::Ctrl('x'),
            ),
            command(
                "!",
                "Admin-Sitzung starten (sudo)",
                "root rechte",
                Key::Char('!'),
            ),
            Command {
                keys: "",
                label: "Einführung ansehen",
                words: "tour hilfe help intro start",
                run: Run::Intro,
            },
            command("q", "Beenden", "quit exit", Key::Char('q')),
        ],
    ),
];

/// Zeile der Übersicht.
#[derive(Debug)]
pub enum Row {
    Section(&'static str),
    Command(&'static Command),
}

/// Kleinschreibung und Umlaute ausgeschrieben: „loeschen“ findet „Löschen“.
fn fold(text: &str) -> String {
    text.to_lowercase()
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue")
        .replace('ß', "ss")
}

/// Geöffnete Befehlsübersicht: Tippen sucht, Enter führt aus.
#[derive(Debug, Default)]
pub struct Menu {
    pub query: String,
    /// Index unter den gefundenen Befehlen.
    pub selected: usize,
}

impl Menu {
    fn matches(&self, section: &str, command: &Command) -> bool {
        let text = format!(
            "{section} {} {} {}",
            command.keys, command.label, command.words
        );
        let (text, query) = (fold(&text), fold(&self.query));
        query.split_whitespace().all(|word| text.contains(word))
    }

    pub fn commands(&self) -> Vec<&'static Command> {
        self.rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Command(command) => Some(command),
                Row::Section(_) => None,
            })
            .collect()
    }

    /// Überschriften und Treffer in Anzeigereihenfolge.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (section, commands) in SECTIONS {
            let mut hits = commands
                .iter()
                .filter(|command| self.matches(section, command))
                .peekable();
            if hits.peek().is_some() {
                rows.push(Row::Section(section));
                rows.extend(hits.map(Row::Command));
            }
        }
        rows
    }

    /// Verarbeitet Tasten zum Suchen und Auswählen; `page` ist eine Bildschirmseite.
    pub fn edit(&mut self, key: Key, page: usize) {
        let last = self.commands().len().saturating_sub(1);
        match key {
            Key::Down | Key::Tab => {
                self.selected = if self.selected >= last {
                    0
                } else {
                    self.selected + 1
                };
            }
            Key::Up => self.selected = self.selected.checked_sub(1).unwrap_or(last),
            Key::PageDown => self.selected = (self.selected + page).min(last),
            Key::PageUp => self.selected = self.selected.saturating_sub(page),
            Key::Home => self.selected = 0,
            Key::End => self.selected = last,
            Key::Char(c) => {
                self.query.push(c);
                self.selected = 0;
            }
            Key::Backspace => {
                self.query.pop();
                self.selected = 0;
            }
            Key::Ctrl('u') => {
                self.query.clear();
                self.selected = 0;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(query: &str) -> Vec<&'static str> {
        let menu = Menu {
            query: query.to_owned(),
            selected: 0,
        };
        menu.commands()
            .iter()
            .map(|command| command.label)
            .collect()
    }

    #[test]
    fn commands_are_found_by_words_keys_and_section() {
        assert!(labels("LÖSCHEN").contains(&"In den Papierkorb"));
        assert_eq!(labels("loesch"), labels("lösch"));
        assert!(labels("copy").contains(&"Kopieren (merken)"));
        assert_eq!(
            labels("ctrl-p"),
            ["Dateinamen in allen Unterordnern suchen"]
        );
        assert_eq!(labels("archiv entpacken"), ["Archiv hierher entpacken"]);
        assert!(labels("gibt es nicht").is_empty());
        let total: usize = SECTIONS.iter().map(|(_, commands)| commands.len()).sum();
        assert_eq!(labels("").len(), total);
    }

    #[test]
    fn selection_wraps_and_resets_while_typing() {
        let mut menu = Menu::default();
        let last = menu.commands().len() - 1;
        menu.edit(Key::Up, 10);
        assert_eq!(menu.selected, last);
        menu.edit(Key::Down, 10);
        assert_eq!(menu.selected, 0);
        menu.edit(Key::PageDown, 10);
        assert_eq!(menu.selected, 10);
        for c in "xyz".chars() {
            menu.edit(Key::Char(c), 10);
        }
        assert_eq!(menu.selected, 0);
        for key in [Key::Up, Key::Down, Key::PageDown, Key::End] {
            menu.edit(key, 10);
            assert_eq!(menu.selected, 0);
        }
        menu.edit(Key::Ctrl('u'), 10);
        assert!(menu.query.is_empty());
    }
}

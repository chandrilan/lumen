# lumen

Ein schlanker, moderner Terminal-Dateimanager für Linux – geschrieben in Rust mit sorgfältig ausgewählten, etablierten Crates. Lumen bietet eine dreispaltige Dateiansicht mit Vorschau, schnelle Navigation und grundlegende Dateioperationen direkt im Terminal.

> **Status:** frühe Entwicklung (Version 0.1.0). Verhalten und Tastenkürzel können sich noch ändern.

## Funktionen

- Drei Bereiche: übergeordneter Ordner, aktueller Ordner und Vorschau
- Text- und Ordnervorschau; Binärdateien werden erkannt
- Natürliche Sortierung (z. B. `file2` vor `file10`), Ordner zuerst
- Dateigröße, Änderungsalter, Rechte und Typkennzeichnung
- Mehrfachauswahl sowie Kopieren, Ausschneiden und Einfügen
- Papierkorb über `gio trash` und endgültiges Löschen mit Bestätigung
- Umbenennen sowie neue Dateien und Ordner anlegen
- Live-Filter und Anzeige versteckter Dateien
- Öffnen mit der Standardanwendung über `xdg-open`
- Anpassung an die Terminalgröße und flackerarmes Diff-Rendering

## Voraussetzungen

- Linux
- Rust **1.87 oder neuer** (Edition 2024)
- Ein ANSI-kompatibles Terminal; Truecolor wird empfohlen
- `xdg-open` zum Öffnen von Dateien mit der Standardanwendung
- `gio` für die Papierkorb-Funktion (unter Fedora Bestandteil des Pakets `glib2`)

Rust-Abhängigkeiten werden bewusst ausgewählt und auf Wartbarkeit, Sicherheit und Lizenzkompatibilität geprüft. Crossterm übernimmt Terminalsteuerung und Eingabeereignisse, rustix stellt atomare Linux-Dateisystemoperationen bereit, unicode-width und unicode-segmentation behandeln Unicode-Zellbreiten und Grapheme. tempfile isoliert Dateisystemtests. cargo-deny prüft Lizenzmetadaten und bekannte Sicherheitswarnungen. Die genannten Systemprogramme werden nur für die jeweiligen Integrationen benötigt.

## Bauen und starten

```sh
git clone https://github.com/f-logging2030/lumen.git
cd lumen

cargo build --release
./target/release/lumen
```

Optional kann ein Startverzeichnis übergeben werden:

```sh
./target/release/lumen ~/Downloads
```

Lokale Installation:

```sh
cargo install --path .
```

## Entwicklung

Vor einem Commit sollten Lizenz-/Advisory-Prüfung, Formatierung, Lints und Tests ausgeführt werden:

```sh
cargo deny check\ncargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

GitHub Actions führt diese Prüfungen bei Pushes auf `main` und bei Pull Requests automatisch aus.

## Tastenkürzel

| Taste | Aktion |
| --- | --- |
| `↑` `↓` / `j` `k` | Auswählen |
| `←` `h` `Backspace` | Zum übergeordneten Ordner |
| `→` `l` `Enter` | Ordner öffnen / Datei starten |
| `g` `G` / `Home` `End` | Anfang / Ende |
| `PgUp` `PgDn` / `Ctrl-U` `Ctrl-D` | Seitenweise / halbe Seite |
| `~` | Home-Verzeichnis |
| `.` | Versteckte Dateien ein-/ausblenden |
| `/` | Live-Filter |
| `R` `F5` | Neu laden |
| `Space` | Eintrag markieren |
| `a` | Alle markieren / Markierung aufheben |
| `y` `x` `p` | Kopieren / Ausschneiden / Einfügen |
| `d` `Delete` | In den Papierkorb |
| `D` | Endgültig löschen (mit Bestätigung) |
| `r` `F2` | Umbenennen |
| `n` `N` | Neue Datei / neuer Ordner |
| `Esc` | Filter, Markierung oder Zwischenablage aufheben |
| `?` `F1` | Hilfe |
| `q` `Ctrl-C` | Beenden |

## Projektstruktur

| Modul | Verantwortung |
| --- | --- |
| `term.rs` | Terminalsteuerung und Ereignisse über Crossterm |
| `input.rs` | Backend-unabhängiges Tastenmodell |
| `input.rs` | Tastatur- und Escape-Sequenz-Parser |
| `render.rs` | Zellpuffer und differenzielle Ausgabe |
| `width.rs` | Unicode-Zellbreiten über `unicode-width` |
| `fs_ops.rs` | Dateisystemoperationen |
| `preview.rs` | Datei- und Ordnervorschau |
| `app.rs` | Anwendungszustand und Eingabelogik |
| `ui.rs` | Darstellung der Oberfläche |
| `theme.rs` | Farbschema |

## Plattform- und Funktionsgrenzen

- Lumen unterstützt derzeit ausschließlich Linux.
- Nicht-UTF-8-Dateinamen bleiben in Dateisystemoperationen als native Linux-Pfade erhalten. Die Oberfläche zeigt für nicht darstellbare Bytes eine verlustbehaftete Ersatzdarstellung; beim unveränderten Bestätigen eines Umbenennens wird der Originalname geschützt.
- Dateien werden über `xdg-open` gestartet. Interaktive Terminalprogramme wie `vim` sind damit nicht als eingebettete Programme nutzbar.
- Das Beenden stellt nicht automatisch das Arbeitsverzeichnis der aufrufenden Shell um.

## Sicherheit und Datenschutz

Lumen arbeitet direkt mit dem Dateisystem des ausführenden Benutzers. Dateioperationen sollten daher mit Bedacht verwendet werden; endgültiges Löschen ist nicht rückgängig zu machen. Sicherheitslücken bitte verantwortungsvoll und nicht als öffentliches Issue mit ausnutzbaren Details melden – siehe [SECURITY.md](SECURITY.md).

Bitte keine Zugangsdaten, privaten Schlüssel, persönlichen Konfigurationen oder lokalen Build-Artefakte committen. Die Repository-Ignore-Regeln schließen übliche lokale Geheimnisdateien aus; sie ersetzen jedoch keine Prüfung vor dem Push.

## Lizenz

Lumen steht unter der **GNU General Public License v3.0 oder einer späteren Version (GPL-3.0-or-later)**. Der vollständige Lizenztext liegt in [`LICENSE`](LICENSE). Abgeleitete und weitergegebene Versionen müssen die Freiheit der Nutzer unter den Bedingungen der GPL erhalten. Die Lizenz erlaubt ausdrücklich auch kommerzielle Nutzung und den Verkauf von Kopien; sie verlangt bei Weitergabe eines abgeleiteten Gesamtwerks unter anderem die Bereitstellung des entsprechenden Quellcodes unter GPL.

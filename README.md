# lumen

Ein moderner Terminal-Dateimanager für Linux – geschrieben in Rust, **ohne eine einzige Dependency**.
Nur `std` plus die Funktionen, die jedes Linux ohnehin mitbringt (`termios`, `ioctl`, `poll`, `xdg-open`, `gio`).

Version 0.1 · Farbschema Catppuccin Mocha · Truecolor-Terminal empfohlen (z. B. COSMIC Terminal)

## Features

- Drei Spalten: übergeordneter Ordner · aktueller Ordner · Vorschau
- Vorschau für Textdateien (mit Zeilennummern) und Ordner; Binärdateien werden erkannt
- Natürliche Sortierung (`file2` vor `file10`), Ordner zuerst
- Größe, Alter und Rechte, farbige Kennzeichnung nach Dateityp (Ordner, Symlinks, ausführbar, Archive, Medien)
- Mehrfachauswahl, Kopieren, Ausschneiden, Einfügen (bei Namenskonflikt `name (copy)`)
- Papierkorb (`gio trash`) und endgültiges Löschen, jeweils mit Rückfrage
- Umbenennen, neue Datei, neuer Ordner
- Live-Filter, versteckte Dateien ein-/ausblenden
- Öffnen mit der Standardanwendung (`xdg-open`)
- Passt sich der Terminalgröße an (3, 2 oder 1 Spalte), reagiert auf Resize
- Flackerfreie Darstellung durch Diff-Rendering

## Bauen und installieren

```sh
cargo build --release
./target/release/lumen            # im aktuellen Ordner starten
./target/release/lumen ~/Downloads

cargo install --path .            # installiert nach ~/.cargo/bin
```

Benötigt Rust ≥ 1.87. Der Papierkorb braucht `gio` (Fedora: Paket `glib2`, normalerweise vorinstalliert).

## Tastenkürzel

| Taste | Aktion |
| --- | --- |
| `↑` `↓` / `j` `k` | Auswählen |
| `←` `h` `Backspace` | Ordner zurück |
| `→` `l` `Enter` | Hineingehen / Datei öffnen |
| `g` `G` / `Home` `End` | Anfang / Ende |
| `PgUp` `PgDn` / `Ctrl-U` `Ctrl-D` | Seitenweise / halbe Seite |
| `~` | Home-Ordner |
| `.` | Versteckte Dateien |
| `/` | Filtern (`Enter` übernehmen, `Esc` verwerfen) |
| `R` `F5` | Neu laden |
| `Space` | Markieren (und eine Zeile weiter) |
| `a` | Alle markieren / Markierung aufheben |
| `y` `x` `p` | Kopieren · Ausschneiden · Einfügen |
| `d` `Delete` | In den Papierkorb |
| `D` | Endgültig löschen |
| `r` `F2` | Umbenennen |
| `n` `N` | Neue Datei · Neuer Ordner |
| `Esc` | Filter, dann Markierung, dann Zwischenablage aufheben |
| `?` `F1` | Hilfe |
| `q` `Ctrl-C` | Beenden |

## Aufbau

| Modul | Aufgabe |
| --- | --- |
| `term.rs` | Raw-Mode, Fenstergröße, Eingabe-Polling – **einziges Modul mit `unsafe`** |
| `input.rs` | Parser für Tasten und Escape-Sequenzen |
| `render.rs` | Zellenpuffer mit Diff-Ausgabe |
| `width.rs` | Anzeigebreite von Zeichen (CJK, kombinierende Zeichen) |
| `fs_ops.rs` | Verzeichnisse lesen, kopieren, verschieben, löschen |
| `preview.rs` | Vorschau für Text und Ordner |
| `app.rs` | Zustand und Tastenlogik, ohne jede Terminal-Ausgabe |
| `ui.rs` | Zeichnet den Zustand in den Puffer |
| `theme.rs` | Farben |

Qualitätsziele: `cargo clippy --all-targets -- -D warnings` ohne Befund, kein `unwrap()`,
`unsafe` ist per Lint verboten und nur in `term.rs` ausdrücklich erlaubt, jeder `unsafe`-Aufruf ist begründet.
Die Tests (`cargo test`) decken Parser, Rendering, Dateioperationen und die App-Logik ab.

## Bekannte Grenzen von v0.1

- Nur Linux (Struct-Layout von `termios` für x86, ARM und RISC-V).
- Zeichenbreiten sind eine kleine eigene Näherung, keine vollständige Unicode-Tabelle.
- Dateien werden per `xdg-open` losgelöst gestartet; Terminal-Programme (z. B. `vim`) öffnen so nicht.
- Kein Wechsel des Shell-Verzeichnisses beim Beenden.

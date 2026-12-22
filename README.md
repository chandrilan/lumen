<div align="center">

# L U M E N

**Ein schneller, fokussierter Dateimanager für das Terminal.**

Linux · Rust · GPL-3.0-or-later

[Installation](#schnellstart) · [Bedienung](docs/BEDIENUNG.md) · [Tastenkürzel](#tastenkürzel) · [Sicherheit](#sicherheit) · [Entwicklung](CONTRIBUTING.md)

</div>

---

Lumen bringt die Klarheit eines modernen Zwei- bzw. Dreispalten-Dateimanagers ins Terminal: links der Kontext, in der Mitte die Dateiliste, rechts die Vorschau. Die Oberfläche bleibt auch bei schmalen Terminals sinnvoll nutzbar und zeichnet nur geänderte Zellen neu.

> **Release-Linie:** 1.3.0 · Linux-only · Rust 1.87+

## Auf einen Blick

- **Leichter Einstieg:** Beim ersten Start führt eine kurze Tour durch die wichtigsten Tasten. `?` öffnet alle Befehle: tippen sucht, `Enter` führt aus. Unten stehen immer die Tasten, die gerade weiterhelfen.
- **Direkte Navigation:** Pfeiltasten oder Vim-ähnliche Tasten, Home/Ende, Seitenwechsel, Pfadsprung und mehrere Tabs.
- **Textbearbeitung:** `Enter` öffnet erkannte Textdateien in `nano`; bei fehlenden Schreibrechten kann eine sitzungsweite Admin-Freigabe mit `!` aktiviert werden.
- **Schneller Überblick:** Ordner zuerst, Sortierung nach Name, optional rekursiver Ordner-/Dateigröße oder Änderungszeit, Dateityp-Farben, Größe, Änderungsalter, Rechte und Symlink-Status. Rekursive Ordnerstatistiken sind standardmäßig aus und werden mit `i` bei Bedarf aktiviert; sie werden im Hintergrund berechnet und zwischengespeichert, bis `R` sie aktualisiert.
- **Erweiterte Vorschau:** Ordner, Text und Hexdump; Syntaxfarben für Rust, Python, JavaScript/TypeScript, Shell, C/C++, HTML/CSS, JSON, TOML, YAML und Markdown; JSON wird eingerückt, CSV/TSV als Spaltentabelle und TOML/YAML zeilenweise dargestellt. PDF- sowie Audio-/Videometadaten erscheinen, wenn `pdfinfo` bzw. `ffprobe` installiert ist. Die Vorschau ist begrenzt und öffnet keine FIFOs oder Gerätedateien.
- **Bildvorschau:** PNG, JPEG, GIF (erstes Bild) und WebP direkt im Terminal, ohne externes Programm und in jedem Truecolor-Terminal.
- **Hintergrundoperationen:** Kopieren, Verschieben, Löschen, Archivoperationen und Suchen blockieren die Oberfläche nicht; Fortschritt wird angezeigt, `Ctrl-X` bricht ab.
- **Sammel-Umbenennen:** `r` öffnet die Namen mehrerer markierter Einträge als Liste in `nano`. Vor der Ausführung wird alles geprüft; auch Namenstausch und Ketten funktionieren.
- **Rückgängig:** `u` nimmt Umbenennen, Verschieben, Ersetzen und Papierkorb-Aktionen zurück.
- **Sichere Dateioperationen:** Mehrfachauswahl, Kopieren, Ausschneiden, Einfügen, Umbenennen, Erstellen, Papierkorb und bestätigtes endgültiges Löschen. Bei Namenskonflikten fragt Lumen nach; ersetzte Dateien landen im Papierkorb, still überschrieben wird nichts.
- **Schnelles Finden:** Live-Filter im aktuellen Verzeichnis und Anzeige versteckter Dateien. Mit `Ctrl-F` lässt sich zusätzlich rekursiv in Textdateien suchen (benötigt `ripgrep`/`rg`), mit `Ctrl-P` rekursiv nach Datei- und Ordnernamen (ohne externes Programm).
- **Archive:** TAR- und ZIP-Archive mit `Enter` als schreibgeschützte Verzeichnisstruktur öffnen, verschachtelt navigieren und Dateien daraus kopieren; außerdem Archive entpacken, erstellen und zu bestehenden ZIP- bzw. unkomprimierten TAR-Archiven hinzufügen.
- **Terminal-resilient:** Raw-Mode, Alternate Screen, Wiederherstellung beim normalen Beenden und bei Panics, Größenänderungen und Unicode-/Grapheme-Unterstützung.
- **Schlank:** Rust-Binary, keine Runtime, keine Netzwerkverbindung und kein Hintergrunddienst.

## Schnellstart

### Voraussetzungen

- Linux (glibc-basierte Distribution empfohlen)
- Ein interaktives ANSI-Terminal; Truecolor wird empfohlen
- Rust **1.87 oder neuer**, wenn aus dem Quellcode gebaut wird
- `nano` für die native Bearbeitung von Textdateien
- `ripgrep` (`rg`, optional) für die rekursive Inhaltssuche
- `xdg-open` für das Öffnen mit der Desktop-Standardanwendung
- `pdfinfo` (optional) für PDF-Metadaten und `ffprobe` (optional) für Audio-/Videometadaten
- `gio` (optional, GLib/GIO) für die Papierkörbe anderer Laufwerke
- `tar` sowie `unzip` und `zip` für Archivfunktionen (je nach Format)

### Aus dem Quellcode

```sh
git clone https://github.com/chandrilan/lumen.git
cd lumen
cargo build --release --locked
./target/release/lumen
```

Ein Startverzeichnis kann direkt übergeben werden:

```sh
lumen ~/Downloads
```

Lokale Installation mit Cargo:

```sh
cargo install --locked --path .
```

### Vorgefertigtes Release

Für veröffentlichte Linux-x86_64-Releases steht ein Installationsskript bereit:

```sh
curl -fsSL https://raw.githubusercontent.com/chandrilan/lumen/main/install.sh | sh
```

Das Skript lädt das Release-Archiv, prüft dessen SHA-256-Prüfsumme und installiert das Binary nach `~/.local/bin`. Stelle sicher, dass dieses Verzeichnis in `PATH` liegt. Alternativ kann das Skript mit `PREFIX=/usr/local` und entsprechenden Schreibrechten ausgeführt werden.

> Prüfe Skripte vor dem Ausführen, wenn du keine Remote-Skripte direkt an deine Shell übergeben möchtest. Die manuelle Installation ist in [INSTALLATION.md](docs/INSTALLATION.md) beschrieben.

## Tastenkürzel

| Taste | Aktion |
| --- | --- |
| `↑` `↓` / `j` `k` | Eintrag auswählen |
| `←` `h` / `Backspace` | Übergeordneten Ordner öffnen |
| `→` `l` | Ordner oder Archiv öffnen; sonst Datei mit Standardanwendung starten |
| `Enter` | Ordner/Archiv öffnen oder Textdatei in `nano` bearbeiten |
| `Ctrl-T` / `Tab` / `Ctrl-W` | Tab öffnen / wechseln / schließen |
| `Ctrl-F` | Rekursiv in Dateiinhalten suchen |
| `Ctrl-P` | Rekursiv nach Dateinamen suchen |
| `!` | Admin-Sitzung aktivieren; sudo-Ticket wird während der Sitzung erneuert |
| `g` `G` / `Home` `End` | Zum Anfang / Ende |
| `PgUp` `PgDn` | Seitenweise navigieren |
| `Ctrl-U` `Ctrl-D` | Halbe Seite hoch / runter |
| `~` | Home-Verzeichnis |
| `f` / `F` | Verzeichnis als Favorit speichern/entfernen; nächsten Favoriten öffnen |
| `s` | Sortierung nach Name / Größe / Änderungszeit wechseln (Größensortierung aktiviert Statistiken) |
| `i` | Rekursive Ordnergrößen und Dateianzahlen ein-/ausschalten |
| `e` | Ausgewähltes TAR-/ZIP-Archiv in den aktuellen Ordner entpacken (überschreibt nichts) |
| `z` | Ausgewählte Einträge als neues TAR-/ZIP-Archiv erstellen |
| `A` | Markierte Dateien zu genau einem markierten ZIP-/TAR-Archiv hinzufügen |
| `:` | Absoluten oder relativen Pfad direkt öffnen |
| `.` | Versteckte Dateien ein-/ausblenden |
| `/` | Live-Filter starten |
| `R` / `F5` | Verzeichnis neu laden und Ordnergrößen neu berechnen |
| `Space` | Eintrag markieren |
| `a` | Alle sichtbaren Einträge markieren / Markierung aufheben |
| `y` `x` `p` | Kopieren / Ausschneiden / Einfügen (bei gleichem Namen: überspringen, umbenennen oder ersetzen) |
| `d` / `Delete` | In den Papierkorb |
| `u` | Umbenennen, Verschieben, Ersetzen oder Papierkorb rückgängig machen |
| `D` | Endgültig löschen (Bestätigung erforderlich) |
| `r` / `F2` | Umbenennen; bei mehreren markierten Einträgen alle Namen als Liste in `nano` |
| `n` / `N` | Neue Datei / neuer Ordner |
| `m` | Unix-Berechtigungen bearbeiten (Oktalmodus) |
| `J` / `K` | Vorschau nach unten / oben verschieben |
| `Ctrl-X` | Laufende Hintergrundoperation abbrechen |
| `Esc` | Filter, Markierung oder Zwischenablage aufheben |
| `?` / `F1` | Alle Befehle anzeigen, durchsuchen und ausführen |
| `q` / `Ctrl-C` | Beenden |

Eine ausführliche Anleitung mit Arbeitsabläufen und Hinweisen steht in **[docs/BEDIENUNG.md](docs/BEDIENUNG.md)**.

## Sicherheit

Lumen arbeitet mit den Rechten des aufrufenden Benutzers direkt auf dem lokalen Dateisystem.

- Kopieren wird zunächst in temporären Dateien bzw. Verzeichnissen vorbereitet und erst danach ohne Überschreiben veröffentlicht.
- Umbenennen und Verschieben innerhalb eines Dateisystems verwenden eine atomare No-Replace-Operation.
- Symlinks werden als Links behandelt; rekursives Löschen folgt nicht ihren Zielen.
- Endgültiges Löschen ist nicht rückgängig zu machen. Nutze bevorzugt den Papierkorb (`d`).
- Dateivorschau liest nur begrenzte Datenmengen und öffnet keine Spezialdateien, die blockieren könnten.
- Lumen führt keine Shell-Kommandos aus Dateinamen zusammen und benötigt keine Netzwerkverbindung.

Weitere Informationen: [Sicherheitsmodell und Grenzen](docs/SICHERHEIT.md), [SECURITY.md](SECURITY.md).

## Release erstellen

Der offizielle Release wird über GitHub Actions veröffentlicht. Für jede neue Version zuerst die [Release-Anleitung](docs/RELEASING.md) beachten und anschließend den [Release-Workflow öffnen](https://github.com/chandrilan/lumen/actions/workflows/release.yml).

## Aktueller Funktionsumfang

Archive werden in ein temporäres, schreibgeschütztes Verzeichnis eingebunden. Pfad-Traversal sowie Symlink-, Hardlink- und Spezialdatei-Einträge werden vor dem Entpacken abgewiesen. Die Inhalte lassen sich wie Ordner durchsuchen; ausgewählte Dateien können mit `y` kopiert und außerhalb des Archivs eingefügt werden.

## Qualität und Plattform

Die CI prüft Lizenz-/Advisory-Metadaten, Formatierung, Clippy mit Warnungen als Fehler, Tests, Release-Build und die Mindest-Rust-Version 1.87. Die Test-Suite deckt unter anderem Dateisystemoperationen, Konfliktverhalten, Sortierung, Terminal-Key-Mapping, Unicode und Vorschau ab.

**Wichtig:** CI-Erfolg ist kein Ersatz für manuelle Tests in unterschiedlichen Terminal-Emulatoren und auf realen Dateisystemen. Vor einem produktiven Rollout sollten die Hinweise in [docs/RELEASE-CHECKLIST.md](docs/RELEASE-CHECKLIST.md) abgearbeitet werden.

## Projekt und Lizenz

- [Änderungsprotokoll](CHANGELOG.md)
- [Architektur](docs/ARCHITEKTUR.md)
- [Installation und Fehlerbehebung](docs/INSTALLATION.md)
- [Mitwirken](CONTRIBUTING.md)
- [Sicherheitsmeldungen](SECURITY.md)

Lumen ist freie Software unter **GNU GPL-3.0-or-later**. Du darfst es nutzen, untersuchen, verändern und weitergeben; bei Weitergabe abgeleiteter Versionen bleiben die durch die GPL garantierten Freiheiten erhalten. Details stehen in [LICENSE](LICENSE).

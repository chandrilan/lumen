# Änderungsprotokoll

## [Unreleased]

### Bedienung und Vorschau
- Änderungen im aktuellen Verzeichnis werden periodisch erkannt und automatisch neu geladen.
- Datei-Kopier-, Verschiebe- und Löschvorgänge laufen im Hintergrund; Fortschritt wird angezeigt und Ctrl-X fordert den Abbruch nach dem aktuellen Dateisystemschritt an.
- JSON-, CSV/TSV-, TOML- und YAML-Vorschauen sowie optionale PDF-/Audio-/Video-Metadaten über `pdfinfo` und `ffprobe`.
- Unix-Berechtigungseditor über `m` mit Oktalmodus; Symlinkziele werden nicht verändert.
- Periodischer Verzeichnis-Watcher erkennt externe Änderungen im aktuellen Ordner.

### Vorschau
- Binärdateien erhalten eine begrenzte Hexdump-Vorschau mit Offset-, Hex- und ASCII-Spalte.


Alle relevanten Änderungen an Lumen werden hier dokumentiert. Das Format orientiert sich an Keep a Changelog; Versionierung folgt Semantic Versioning.

## [1.2.0] – 2026-12-11

### Neu und verbessert
- Ordnerstatistiken sind standardmäßig deaktiviert und werden bei Bedarf pro sichtbarem Ordner berechnet sowie während der Sitzung zwischengespeichert.
- Navigation in geschützte Verzeichnisse mit einmaliger sudo-Authentifizierung für die laufende Sitzung.
- Zuverlässigere Rückkehr aus dem externen nano-Editor durch erzwungenes Neuzeichnen des Terminals.
- Regressionstests für Statistik-Cache und Terminal-Rendering.

## [1.1.0] – 2026-12-11

- Directory tabs: `Ctrl-T` creates, `Tab` switches, `Ctrl-W` closes.
- Recursive, fixed-string content search via ripgrep (`Ctrl-F`), with NUL-safe path handling.
- Text files open in nano on Enter; protected files trigger a one-shot sudo authentication flow.
- Persistent favorites and sorting by name, size or modification time.

### Neu
- Persistente Verzeichnis-Favoriten mit schnellem Weiterschalten.
- Umschaltbare Sortierung nach Name, Größe und Änderungszeit (Ordner bleiben zuerst).
- Mehrfachauswahl, Sammeloperationen, Dateigrößen, Vorschau und Papierkorb waren bereits Bestandteil von 1.0.0.

### Grenzen
- Die rekursive Dateiinhaltsuche und Archivnavigation/-verwaltung sind noch nicht Bestandteil dieses Releases.

## [1.0.0] – 2026-12-11

Erster stabiler Release-Kandidat der fokussierten Linux-Terminal-Dateiverwaltung.

### Funktionen
- Dreispaltige Dateiansicht mit adaptivem Layout für kleinere Terminals.
- Natürliche Sortierung, Ordnerpriorität, Live-Filter, Anzeige versteckter Dateien und direkter Pfadsprung (`:`).
- Text-, Binär-, Leerdatei- und Ordner-Vorschau mit begrenzter Lesegröße.
- Mehrfachauswahl, interne Zwischenablage, Kopieren, Ausschneiden, Einfügen und Verschieben.
- Papierkorb-Integration über GIO sowie bestätigtes endgültiges Löschen.
- Erstellen, Umbenennen und Öffnen über die Desktop-Standardanwendung.
- Dateimetadaten, Rechte, Symlink- und Ausführbarkeitskennzeichnung.
- Catppuccin-Mocha-Palette, Truecolor und differenzielles Terminal-Rendering.

### Zuverlässigkeit und Sicherheit
- Crossterm für Terminaleingabe und Terminalmodus; Wiederherstellung beim Beenden und bei Panics.
- Atomare No-Replace-Operationen zum Schutz vorhandener Zieldateien.
- Temporäre Staging-Dateien und -Verzeichnisse für Kopiervorgänge.
- Symlink-sicheres rekursives Entfernen; Spezialdateien werden nicht als Textvorschau geöffnet.
- Unicode-Graphem- und Zellbreitenbehandlung einschließlich Emoji und CJK.
- Lizenz- und Advisory-Prüfungen sowie CI für Formatierung, Clippy, Tests, Release-Build und MSRV.

### Dokumentation und Distribution
- Deutsche Bedienungs-, Installations-, Architektur- und Sicherheitsdokumentation.
- Release-Checkliste, Changelog, Manpage und Bash-Completion.
- Linux-x86_64-Release-Automatisierung mit SHA-256-Prüfsummen.

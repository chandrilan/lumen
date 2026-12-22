# Änderungsprotokoll

Alle relevanten Änderungen an Lumen werden hier dokumentiert. Das Format orientiert sich an Keep a Changelog; Versionierung folgt Semantic Versioning.

## [Unreleased]

## [1.4.0] – 2026-12-22

### Neu
- Einführung beim ersten Start: fünf kurze Seiten mit den wichtigsten Tasten, jederzeit überspringbar und später über `?` wieder aufrufbar.
- `?` zeigt alle Befehle nach Themen, durchsuchbar und mit `Enter` direkt ausführbar.
- Die unterste Zeile nennt die Tasten, die zur aktuellen Lage passen; unbelegte Tasten verweisen auf die Übersicht.
- `r` öffnet bei mehreren markierten Einträgen deren Namen als Liste in `nano`. Zeilenzahl, Namen, Duplikate und vorhandene Ziele werden vorab geprüft; bei einem Fehler ändert sich nichts. Tausch und Ketten sind möglich, `u` macht die ganze Aktion in einem Schritt rückgängig.
- `Ctrl-P` sucht rekursiv nach Datei- und Ordnernamen, ohne externes Programm. Die Suche läuft im Hintergrund, folgt keinen Symlinks, überspringt unlesbare Ordner und zeigt höchstens 5.000 Treffer.
- Beim Einfügen fragt ein Dialog bei gleichem Namen: überspringen, umbenennen oder ersetzen, jeweils auch für alle weiteren Konflikte. Ersetzte Einträge kommen zuerst in den Papierkorb und kehren zurück, wenn das Einfügen scheitert; `u` stellt den alten Zustand her.
- Syntaxfarben in der Textvorschau für Rust, Python, JavaScript/TypeScript, Shell, C/C++, HTML/CSS, JSON, TOML, YAML und Markdown.
- Bildvorschau für PNG, JPEG, GIF (erstes Bild) und WebP als farbige Halbblöcke, im Hintergrund geladen und mit begrenztem Speicher.

### Geändert
- Die Hilfe schließt mit `Esc`, `?` oder `F1` statt mit jeder beliebigen Taste, weil Tippen jetzt sucht.
- Einfügen in einen anderen Ordner legt bei gleichem Namen nicht mehr ungefragt eine „(copy)“ an. Im selben Ordner bleibt es dabei.

### Behoben
- Gleichzeitiges Verschieben gleichnamiger Dateien in den Papierkorb konnte fehlschlagen.
- Mit Admin-Sitzung schlugen Kopien im selben geschützten Ordner und Kopien aus Archiven dorthin fehl.

## [1.3.0] – 2026-12-22

### Neu
- `u` macht Umbenennen, Verschieben und Papierkorb-Aktionen nach Rückfrage rückgängig (bis zu 20 Schritte pro Sitzung). Vorhandene Dateien werden dabei nicht überschrieben.
- Kopieren, Verschieben, Löschen, Archivoperationen und Inhaltssuche laufen im Hintergrund. `Ctrl-X` bricht auch mitten in großen Dateien und Ordnern ab; kopierte Datenmenge und aktueller Eintrag werden angezeigt.
- Ordnergrößen sowie Archiv-, PDF- und Medienvorschauen werden im Hintergrund ermittelt. `R`/`F5` berechnet die Ordnergrößen neu.
- `J`/`K` verschieben die Vorschau; die Hilfe lässt sich auf kleinen Terminals blättern.
- Der Papierkorb funktioniert auch ohne `gio`.
- JSON-, CSV/TSV-, TOML- und YAML-Vorschauen, Hexdump für Binärdateien sowie optionale PDF-/Audio-/Video-Metadaten über `pdfinfo` und `ffprobe`.
- Unix-Berechtigungseditor über `m` mit Oktalmodus; Symlinkziele werden nicht verändert.
- Änderungen im aktuellen Ordner werden automatisch erkannt.
- Treffer der Inhaltssuche zeigen ihren relativen Pfad.

### Behoben
- `→`/`l` auf Textdateien tat nichts; jetzt öffnet sich wie dokumentiert die Standardanwendung.
- Eingefügter Text wurde außerhalb von Eingabefeldern als Folge von Tastenkürzeln ausgeführt und konnte so Dateien löschen.
- ZIP-Archive mit `[`, `*` oder `?` im Namen konnten ein anderes, ähnlich benanntes Archiv öffnen.
- Nach vier geöffneten Archiven ließ sich bis zum Neustart kein weiteres öffnen.
- Die Inhaltssuche schlug komplett fehl, sobald eine einzige Datei nicht lesbar war.
- Dateinamen mit Umlauten oder Backslashes in TAR-Archiven, Archive mit `./`-Eintrag.
- Kopien aus Archiven waren schreibgeschützt.
- Ein Ordner konnte über einen Symlink endlos in sich selbst kopiert werden.
- Kopien behalten ihre Änderungszeit.
- Beenden während einer Dateioperation hinterließ temporäre Dateien; jetzt wird nachgefragt und aufgeräumt.
- Eine während des Verschiebens neu gefüllte Zwischenablage ging verloren.
- Favoriten mit nicht als UTF-8 darstellbaren Namen konnten die gesamte Liste löschen.
- Tabs, deren Ordner nicht mehr existiert, öffnen den nächsten vorhandenen Ordner darüber.
- Fehlerhafte Anzeige in Kopf- und Statuszeile bei schmalen Terminals, Altersangabe „0y“ kurz vor einem Jahr.
- Die Bash-Completion lieferte nie Vorschläge.

### Sicherheit
- ZIP-Einträge ohne Unix-Typangabe wurden beim Limit von 2 GiB nicht mitgezählt.
- Archive mit Zeilenumbrüchen in Dateinamen werden abgewiesen, weil sie sich nicht zuverlässig prüfen lassen.
- Beim Entpacken wird vorab auf vorhandene Dateien geprüft, statt sie bei ZIP stillschweigend auszulassen.
- Neue ZIP-Archive speichern Symlinks als Links, statt deren Ziele aufzunehmen.
- Die CI läuft nur noch mit Leserechten und mit festgeschriebenem `Cargo.lock`.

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

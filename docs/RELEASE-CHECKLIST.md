# Release-Checkliste

Diese Liste trennt automatisierte Prüfungen von manueller Qualifikation. Ein grüner CI-Lauf allein beweist keine Fehlerfreiheit auf allen Dateisystemen und Terminalemulatoren.

## Automatisierte Gates

- [ ] \`cargo deny check\`
- [ ] \`cargo fmt --all -- --check\`
- [ ] \`cargo clippy --all-targets -- -D warnings\`
- [ ] \`cargo test --all-targets\`
- [ ] \`cargo build --release --locked\`
- [ ] \`cargo check --all-targets\` mit Rust 1.87
- [ ] \`lumen --help\` und \`lumen --version\`
- [ ] Release-Archiv und SHA-256-Prüfsumme erzeugt

## Manuelle Linux-Smoke-Tests

- [ ] Start in einem frischen Terminal; Beenden mit \`q\` und \`Ctrl-C\`.
- [ ] Start in Home, in einem leeren Verzeichnis und mit übergebenem Pfad.
- [ ] Navigation in/aus Unterordnern und an der Wurzel.
- [ ] Terminal während der Laufzeit verkleinern und vergrößern.
- [ ] Schmales Terminal unter 50 Spalten und sehr geringe Höhe testen.
- [ ] Live-Filter, versteckte Dateien und externe Änderungen mit Reload testen.
- [ ] Erstellen, Umbenennen, Mehrfachauswahl, Kopieren, Verschieben und Konfliktfälle testen.
- [ ] Papierkorb mit installiertem und fehlendem \`gio\` testen.
- [ ] Endgültiges Löschen nur mit Wegwerf-Testdaten testen.
- [ ] Symlinks, defekte Symlinks, nicht lesbare Ordner und nicht-UTF-8-Namen testen.
- [ ] Große Verzeichnisse, große Dateien, Binärdateien und Spezialdateien testen.
- [ ] Terminalwiederherstellung nach absichtlich ausgelöster Panic prüfen.
- [ ] Mindestens einen verbreiteten Terminalemulator mit Truecolor und einen ohne Truecolor prüfen.

## Release-Integrität

- [ ] Paketversion und Tag stimmen überein.
- [ ] Release-Notizen und Changelog sind vollständig.
- [ ] Archiv enthält Binary, Lizenz und Einstiegshinweise.
- [ ] Prüfsumme stimmt nach Download.
- [ ] Installationsskript funktioniert in einer sauberen Umgebung.
- [ ] GitHub-Release verweist auf den getesteten Commit.

## Abbruchkriterien

Kein Release veröffentlichen, wenn eine automatisierte Prüfung fehlschlägt, Dateioperationen vorhandene Ziele überschreiben, ein Terminalzustand dauerhaft beschädigt wird oder der Installationspfad nicht reproduzierbar funktioniert. Offene manuelle Prüfungen müssen als Einschränkung transparent dokumentiert werden.


## GitHub-Release auslösen

1. Sicherstellen, dass \`main\` den gewünschten Release-Stand enthält und CI grün ist.
2. Unter **Actions → Release → Run workflow** den Branch \`main\` wählen.
3. Die Paketversion ohne Präfix eintragen (für diesen Stand: \`1.0.0\`).
4. Der Workflow prüft Version, Lizenz, Formatierung, Clippy, Tests, Rust 1.87 und den Release-Build.
5. Erst nach allen Gates erzeugt er den annotierten Tag \`v1.0.0\`, baut das Archiv, prüft SHA-256 und veröffentlicht das GitHub-Release.

Workflow: https://github.com/f-logging2030/lumen/actions/workflows/release.yml

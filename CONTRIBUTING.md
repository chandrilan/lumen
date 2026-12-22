# Mitwirken

Danke für dein Interesse an Lumen.

## Voraussetzungen

- Linux
- Rust 1.87 oder neuer
- Cargo

Für die vollständige Test-Suite werden außerdem `tar`, `zip`, `unzip` und `ripgrep` benötigt; Tests ohne passendes Programm werden übersprungen.

## Änderungen vorbereiten

1. Halte Änderungen fokussiert und beschreibe den Zweck im Commit.
2. Ergänze oder aktualisiere Tests für geändertes Verhalten.
3. Vermeide unnötige Dependencies und halte plattformspezifischen Code klar abgegrenzt.
4. `unsafe` ist im gesamten Projekt per Lint verboten.

## Qualitätsprüfungen

Führe vor dem Einreichen diese Befehle aus:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

GitHub Actions führt dieselben Prüfungen für Pull Requests und Pushes auf `main` aus.

## Pull Requests

Beschreibe im Pull Request:

- welches Problem gelöst wird
- welche Verhaltensänderung Nutzer bemerken
- welche Tests ausgeführt wurden
- bekannte Einschränkungen oder offene Punkte

Bei Änderungen an der Oberfläche sind Terminalgröße und lange Dateinamen sinnvolle zusätzliche Prüffälle.

## Sicherheitsprobleme

Bitte melde Sicherheitslücken nicht mit ausnutzbaren Details in öffentlichen Issues. Beachte [SECURITY.md](SECURITY.md).

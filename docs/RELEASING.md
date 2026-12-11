# Release erstellen

Der offizielle Release wird ausschließlich über den GitHub-Actions-Workflow **Release** erstellt:

**Immer diesen Link verwenden:**  
https://github.com/chandrilan/lumen/actions/workflows/release.yml

## Ablauf für jede neue Version

1. Neue SemVer-Version ohne `v` festlegen, z. B. `1.2.0`.
2. Dieselbe Version in `Cargo.toml` und beim Paket-Eintrag in `Cargo.lock` setzen.
3. Den CLI-Versions-Smoke-Test in `.github/workflows/ci.yml` auf genau diese Version aktualisieren.
4. Den passenden Abschnitt für die Version in `CHANGELOG.md` ergänzen.
5. Alle Änderungen direkt nach `main` pushen.
6. CI für den neuesten `main`-Commit prüfen. Nicht releasen, solange ein erforderlicher Job fehlschlägt oder noch läuft.
7. Den obigen Release-Link öffnen, **Run workflow** wählen, als Branch `main` und als Version exakt die neue Versionsnummer ohne `v` eingeben.
8. Den Release-Workflow starten und bis zum Abschluss überwachen.
9. Nur bei erfolgreichem Lauf den GitHub-Release, den Tag `vVERSION`, das Linux-x86_64-Archiv und `checksums.txt` als veröffentlicht melden.

## Hinweise

- Der Workflow prüft, dass die Eingabe exakt mit `Cargo.toml` übereinstimmt und der Tag noch nicht existiert.
- Der Workflow führt Formatierung, Clippy, Tests, MSRV-Prüfung, Release-Build und CLI-Smoke-Test aus.
- Er erstellt und pusht anschließend den annotierten Tag und veröffentlicht GitHub Release samt Archiv und SHA-256-Prüfsummen.
- Bei einem Fehlschlag zuerst den konkreten fehlgeschlagenen Job und dessen Logs untersuchen. Nicht die Ursache raten und nicht einfach denselben Lauf blind wiederholen.
- Nach jedem Release dem Nutzer den direkten Workflow-Link oben bereitstellen und den tatsächlichen Release-Status samt Release-Link nennen.

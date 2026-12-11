# Installation und Fehlerbehebung

## Voraussetzungen

Lumen unterstützt Linux und benötigt ein interaktives Terminal mit ANSI-Steuersequenzen. Truecolor wird für die vorgesehene Farbpalette empfohlen.

| Komponente | Zweck | Erforderlich |
| --- | --- | --- |
| Linux | Unterstützte Plattform | Ja |
| Rust 1.87+ | Quellcode-Build | Nur beim Selbstbau |
| \`xdg-open\` | Dateien mit Standardanwendung öffnen | Für Öffnen |
| \`gio\` | Dateien in den Desktop-Papierkorb verschieben | Für Papierkorb |
| \`curl\`, \`tar\`, \`sha256sum\` | Release-Installationsskript | Nur für Skriptinstallation |

## Installation aus einem Release

Das Installationsskript lädt das aktuelle Linux-x86_64-Archiv von GitHub Releases und prüft die veröffentlichte SHA-256-Datei vor der Installation.

\`\`\`sh
curl -fsSL https://raw.githubusercontent.com/f-logging2030/lumen/main/install.sh -o install-lumen.sh
less install-lumen.sh
sh install-lumen.sh
\`\`\`

Standardziel ist \`~/.local/bin/lumen\`. Stelle sicher, dass \`~/.local/bin\` in deiner \`PATH\`-Umgebungsvariable enthalten ist. Ein alternatives Ziel kann mit \`PREFIX\` angegeben werden:

\`\`\`sh
PREFIX=/usr/local sudo -E sh install-lumen.sh
\`\`\`

Prüfe bei einer Installation mit \`sudo\`, dass \`PREFIX\` tatsächlich auf ein vertrauenswürdiges Ziel zeigt.

## Selbst kompilieren

\`\`\`sh
git clone https://github.com/f-logging2030/lumen.git
cd lumen
cargo build --release --locked
./target/release/lumen --version
cargo install --locked --path .
\`\`\`

Für reproduzierbare Builds den im Repository enthaltenen \`Cargo.lock\` verwenden. Rust-Abhängigkeiten werden über Cargo bezogen.

## Start

\`\`\`sh
lumen
lumen ~/Downloads
lumen --help
lumen --version
\`\`\`

Lumen benötigt ein echtes Terminal auf stdin und stdout. Pipe- oder Datei-Umleitungen sind für die interaktive Oberfläche nicht geeignet.

## Fehlerbehebung

### „lumen benötigt ein interaktives Terminal“

Starte Lumen direkt in einem Terminalemulator und nicht in einer Pipe oder einem nicht-interaktiven Task-Runner.

### Datei lässt sich nicht öffnen

Prüfe, ob \`xdg-open\` installiert ist und eine Standardanwendung für den Dateityp konfiguriert wurde. Lumen zeigt den Startfehler an, wenn das Programm nicht gestartet werden kann.

### Papierkorb funktioniert nicht

Installiere GIO (häufig Teil des Pakets \`glib2\` oder \`libglib2.0-bin\`, je nach Distribution). Alternativ kann eine Datei mit einer Bestätigungsabfrage endgültig gelöscht werden; diese Aktion ist nicht rückgängig zu machen.

### Farben sehen anders aus

Nutze einen Truecolor-fähigen Terminalemulator. Falls die Terminalpalette eingeschränkt ist, können Farben vom Terminal angenähert werden. Die Bedienung bleibt auch ohne Truecolor möglich.

### Darstellung nach einem Terminalabbruch

Lumen stellt den Terminalmodus beim regulären Beenden und beim Panic-Unwind wieder her. Bei einem harten Prozessabbruch oder einem Terminal-/SSH-Abbruch kann der Terminalzustand dennoch zurückbleiben. In diesem Fall hilft meist:

\`\`\`sh
stty sane
reset
\`\`\`

### Verzeichnisinhalt ist veraltet

Mit \`R\` oder \`F5\` neu einlesen. Lumen verwendet bewusst keinen permanenten Dateisystem-Watcher.

## Deinstallation

Bei Cargo-Installation:

\`\`\`sh
cargo uninstall lumen
\`\`\`

Bei manueller Installation die installierte Binärdatei entfernen, zum Beispiel:

\`\`\`sh
rm ~/.local/bin/lumen
\`\`\`

Lumen legt keine Hintergrunddienste an und speichert keine dauerhaften Einstellungen. Es gibt daher keine zusätzliche Konfiguration zu entfernen.


## Manpage und Bash-Completion

Nach einem Quellcode-Checkout können die Hilfen direkt verwendet werden:

\`\`\`sh
man -l docs/lumen.1
source completions/lumen.bash
\`\`\`

Für eine dauerhafte Bash-Completion kopiere \`completions/lumen.bash\` in ein von deiner Distribution geladenes Completion-Verzeichnis (beispielsweise \`~/.local/share/bash-completion/completions/lumen\`). Die Manpage kann systemweit nach \`/usr/local/share/man/man1/lumen.1\` installiert werden; danach gegebenenfalls \`mandb\` ausführen.

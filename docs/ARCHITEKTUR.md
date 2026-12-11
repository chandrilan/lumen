# Architektur

Lumen ist eine synchrone, ereignisgesteuerte Terminalanwendung. Die Architektur trennt Anwendungszustand, Dateisystemzugriffe, Vorschau, Terminalereignisse und Rendering, ohne eine asynchrone Runtime oder einen Hintergrunddienst einzuführen.

## Datenfluss

\`\`\`text
Crossterm events
      |
      v
  term.rs -----> input.rs (Key)
      |                |
      v                v
   main.rs --------> app.rs
                       |  \\
                       |   +----> preview.rs
                       |
                       +--------> fs_ops.rs
                       |
                       v
                    ui.rs
                       |
                       v
                   render.rs
                       |
                       v
                 Crossterm stdout
\`\`\`

## Module

| Modul | Verantwortung |
| --- | --- |
| \`main.rs\` | CLI, Event-Schleife, Größenänderungen und Programmlebenszyklus |
| \`term.rs\` | Raw-Mode, Alternate Screen, Crossterm-Ereignisse und Wiederherstellung |
| \`input.rs\` | Kleine terminalunabhängige Tastendarstellung |
| \`app.rs\` | Zustandsautomat, Navigation (einschließlich Pfadsprung), Auswahl und Aktionen |
| \`fs_ops.rs\` | Verzeichnisauflistung, Sortierung und Dateioperationen |
| \`preview.rs\` | Begrenzte Datei- und Ordnervorschau |
| \`ui.rs\` | Layout und Zeichnen der Oberflächenbereiche |
| \`render.rs\` | Zellpuffer, Grapheme und differenzielle ANSI-Ausgabe |
| \`width.rs\` | Unicode-Zellbreiten und graphem-sicheres Abschneiden |
| \`theme.rs\` | Catppuccin-Mocha-Farbpalette |
| \`testutil.rs\` | Temporäre Verzeichnisse für isolierte Tests |

## Rendering

Die UI zeichnet zunächst in einen speicherinternen Zellpuffer. Der Renderer vergleicht den neuen Frame mit dem vorherigen und sendet nur veränderte Zellen. Zusammenhängende Änderungen teilen Cursorbewegungen. Wenn verfügbar, wird synchronisiertes Update verwendet, um sichtbares Flackern zu reduzieren.

Graphemcluster werden als Einheiten verarbeitet. Breite Zeichen belegen zwei Terminalzellen; die zweite Zelle wird intern als Fortsetzung markiert. Überschreiben einer Hälfte bereinigt die andere Hälfte, um Artefakte zu vermeiden.

## Dateisystem-Sicherheitsinvarianten

- Ziele werden nicht still überschrieben.
- Rename innerhalb eines Dateisystems verwendet Linux \`renameat2\`-Semantik mit \`RENAME_NOREPLACE\` über rustix.
- Dateien werden in einer temporären Datei im Zielverzeichnis geschrieben und erst nach vollständigem Schreiben veröffentlicht.
- Verzeichnisbäume werden in einem temporären Geschwisterverzeichnis aufgebaut und anschließend umbenannt.
- Cross-device-Move fällt auf Copy-then-Remove zurück.
- Symlinks werden als Links kopiert bzw. gelöscht, nicht als ihre Ziele.
- Vorschau öffnet nur reguläre Dateien und liest begrenzte Datenmengen.
- Pfade bleiben als native \`PathBuf\`-Werte erhalten; die UI-Anzeige nicht-UTF-8-fähiger Namen ist notwendigerweise verlustbehaftet.

## Bewusste Grenzen

Lumen ist ein fokussierter Dateimanager, kein Desktop-Dateibrowser mit eingebettetem Editor. Es gibt derzeit keine rekursive Suchmaschine, keine Dateisystem-Watcher, keine persistente Bookmark-/Session-Datenbank, keinen Netzwerk-Dateisystem-Client und keine Vorschau für Medienformate. Externe Anwendungen werden über \`xdg-open\` gestartet.

Diese Grenzen halten den Kern klein und reduzieren zusätzliche Fehlerquellen. Neue Funktionen sollten einen klaren Bediennutzen haben, die Dateisystem-Sicherheitsinvarianten erhalten und ohne unnötige Hintergrundaktivität auskommen.

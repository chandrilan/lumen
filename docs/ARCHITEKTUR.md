# Architektur

Lumen ist eine ereignisgesteuerte Terminalanwendung. Die Architektur trennt Anwendungszustand, Dateisystemzugriffe, Vorschau, Terminalereignisse und Rendering, ohne eine asynchrone Runtime oder einen Hintergrunddienst einzuführen. Langsame Arbeiten laufen in einzelnen Threads.

## Datenfluss

```text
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
```

## Module

| Modul | Verantwortung |
| --- | --- |
| `main.rs` | CLI, Event-Schleife, Größenänderungen und Programmlebenszyklus |
| `term.rs` | Raw-Mode, Alternate Screen, Crossterm-Ereignisse und Wiederherstellung |
| `input.rs` | Kleine terminalunabhängige Tastendarstellung |
| `app.rs` | Zustandsautomat, Navigation (einschließlich Pfadsprung), Auswahl und Aktionen |
| `fs_ops.rs` | Verzeichnisauflistung, Sortierung und Dateioperationen |
| `preview.rs` | Begrenzte Datei- und Ordnervorschau |
| `syntax.rs` | Zeilenweiser Syntaxfärber für die Textvorschau |
| `ui.rs` | Layout und Zeichnen der Oberflächenbereiche |
| `render.rs` | Zellpuffer, Grapheme und differenzielle ANSI-Ausgabe |
| `width.rs` | Unicode-Zellbreiten und graphem-sicheres Abschneiden |
| `theme.rs` | Catppuccin-Mocha-Farbpalette |
| `testutil.rs` | Temporäre Verzeichnisse für isolierte Tests |

## Hintergrundaufgaben

Die Ereignisschleife ruft regelmäßig `App::poll_tasks` auf und übernimmt Ergebnisse über Kanäle. Threads verändern den Anwendungszustand nie direkt.

- **Dateioperation:** höchstens eine verändernde Operation gleichzeitig (`background`).
- **Lesende Aufgabe:** Inhaltssuche, Namenssuche oder Öffnen eines Archivs, auch neben einer Dateioperation (`lookup`).
- **Ordnerstatistik** und **externe Vorschauen** laufen getrennt und enden, sobald sie nicht mehr gebraucht werden.

`fs_ops::Progress` trägt Abbruchsignal und Bytezähler. Die Namenssuche (`search_names`) läuft im eigenen Prozess; muss der privilegierte Helfer einspringen, erkennt er einen Abbruch am Schließen seiner Standardeingabe, weil sich ein sudo-Prozess nicht direkt beenden lässt. Beim Beenden wartet Lumen auf die Dateioperation, damit sie ihre temporären Dateien entfernt.

## Rendering

Die UI zeichnet zunächst in einen speicherinternen Zellpuffer. Der Renderer vergleicht den neuen Frame mit dem vorherigen und sendet nur veränderte Zellen. Zusammenhängende Änderungen teilen Cursorbewegungen. Wenn verfügbar, wird synchronisiertes Update verwendet, um sichtbares Flackern zu reduzieren.

Graphemcluster werden als Einheiten verarbeitet. Breite Zeichen belegen zwei Terminalzellen; die zweite Zelle wird intern als Fortsetzung markiert. Überschreiben einer Hälfte bereinigt die andere Hälfte, um Artefakte zu vermeiden.

## Syntaxfarben

`syntax.rs` ist eine eigene, kleine Lösung ohne Abhängigkeit. Verglichen wurde sie mit `syntect` 5 (reine Rust-Variante, MIT):

| | eigene Lösung | `syntect` |
| --- | --- | --- |
| Binärgröße | + 0,08 MB | + 2,3 MB (Lumen 1.3.0 insgesamt: 1,07 MB) |
| Zusätzliche Crates | keine | über 40, lizenzrechtlich zulässig |
| Laden der Regeln beim Start | entfällt | rund 1 ms |
| Erste Datei mit 400 Zeilen | 0,17 ms | 68 ms, danach 19 ms |
| TypeScript, TOML | ja | nicht im Standardsatz |

Dafür ist die eigene Lösung ungenauer: Sie erkennt Wörter und Zeichenketten, keine Grammatik. Für eine Vorschau reicht das. Der Aufwand wächst linear mit dem Text, und pro Zeile werden höchstens 4 KiB untersucht; deshalb läuft das Färben direkt beim Laden der Vorschau.

## Dateisystem-Sicherheitsinvarianten

- Ziele werden nicht still überschrieben. Konflikte beim Einfügen klärt `ConflictDialog`, bevor die Operation startet. Beim Ersetzen legt `set_aside` den Vorgänger in einen Papierkorb desselben Laufwerks, `place` holt ihn bei Fehler oder Abbruch zurück. Alles Weitere veröffentlicht ohne Überschreiben, auch wenn ein Ziel erst später entsteht.
- Die exklusiv angelegte `.trashinfo`-Datei reserviert den Namen im Papierkorb, bevor etwas verschoben wird.
- Rename innerhalb eines Dateisystems verwendet Linux `renameat2`-Semantik mit `RENAME_NOREPLACE` über rustix.
- Eine Sammel-Umbenennung wird vollständig geprüft und geordnet (`plan_renames`), bevor sich etwas ändert. Kreise laufen über einen Zwischennamen; scheitert ein Schritt, werden die vorherigen zurückgenommen (`rename_all`).
- Dateien werden in einer temporären Datei im Zielverzeichnis geschrieben und erst nach vollständigem Schreiben veröffentlicht.
- Verzeichnisbäume werden in einem temporären Geschwisterverzeichnis aufgebaut und anschließend umbenannt.
- Cross-device-Move fällt auf Copy-then-Remove zurück.
- Symlinks werden als Links kopiert bzw. gelöscht, nicht als ihre Ziele.
- Vorschau öffnet nur reguläre Dateien und liest begrenzte Datenmengen.
- Pfade bleiben als native `PathBuf`-Werte erhalten; die UI-Anzeige nicht-UTF-8-fähiger Namen ist notwendigerweise verlustbehaftet.

## Bewusste Grenzen

Lumen ist ein fokussierter Dateimanager, kein Desktop-Dateibrowser mit eingebettetem Editor. Es gibt keine dauerhafte Sitzungsdatenbank, keinen Netzwerk-Dateisystem-Client und keine Bildvorschau. Inhaltssuche, Archive und Medien-Metadaten nutzen externe Programme; andere Dateien werden über `xdg-open` geöffnet.

Diese Grenzen halten den Kern klein und reduzieren zusätzliche Fehlerquellen. Neue Funktionen sollten einen klaren Bediennutzen haben, die Dateisystem-Sicherheitsinvarianten erhalten und ohne unnötige Hintergrundaktivität auskommen.

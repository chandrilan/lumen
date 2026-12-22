# Lumen bedienen

Lumen ist auf direkte Bedienung ausgelegt: Die Dateiliste ist der Mittelpunkt, die Vorschau liefert Kontext, und die wichtigsten Aktionen sind mit einer Taste erreichbar.

## Erste Schritte

Beim ersten Start zeigt Lumen eine Einführung mit fünf kurzen Seiten. `Enter` blättert weiter, `←` zurück, `Esc` überspringt sie. Danach erscheint sie nicht mehr von selbst; über `?` und „Einführung ansehen“ lässt sie sich wieder öffnen. Gemerkt wird das in `$XDG_CONFIG_HOME/lumen/intro` oder `~/.config/lumen/intro`.

Du musst dir nur `?` merken (oder `F1`): Es öffnet eine Übersicht aller Befehle, nach Themen sortiert. Tippe ein paar Buchstaben, etwa „kopieren“ oder „archiv“, wähle mit `↑` `↓` und führe den Befehl mit `Enter` direkt aus. Tippen löst dabei nie etwas aus. `Esc` schließt die Übersicht.

Die unterste Zeile nennt die Tasten, die zur aktuellen Lage passen, zum Beispiel nach dem Kopieren „p hier einfügen“. Drückst du eine Taste ohne Aufgabe, verweist Lumen auf die Übersicht.

## Oberfläche

- **Kopfzeile:** aktueller Pfad, aktiver Tab und Such-/Filterstatus.
- **Linker Bereich (breite Terminals):** Einordnung des aktuellen Ordners im übergeordneten Verzeichnis.
- **Mitte:** Einträge des aktuellen Ordners. Ordner stehen zuerst; danach folgt natürliche Sortierung. Rekursive Ordnergrößen und Dateianzahlen sind standardmäßig deaktiviert. Mit `i` werden sie bei Bedarf berechnet; die Berechnung läuft im Hintergrund, Ergebnisse bleiben im Sitzungscache, bis `R` sie aktualisiert. Versteckte Dateien werden in der Statistik mitgezählt; Symlink-Ziele werden nicht verfolgt.
- **Rechter Bereich:** Vorschau des markierten Eintrags.
- **Statuszeile:** Anzahl/Status und Meldungen zu Aktionen.
- **Unterste Zeile:** passende Tasten, Meldungen, Rückfragen und Eingaben wie Filter oder neuer Name.

Bei mittlerer Terminalbreite entfällt die linke Spalte. Auf schmalen Terminals bleibt die Dateiliste im Fokus und die Vorschau wird ausgeblendet. Für die vollständige Oberfläche sind mindestens 90 Spalten sinnvoll; Truecolor und eine gut lesbare Monospace-Schrift werden empfohlen.

## Navigation

| Taste | Ergebnis |
| --- | --- |
| `↑` / `k`, `↓` / `j` | Auswahl bewegen |
| `←` / `h` / `Backspace` | Eine Ebene nach oben |
| `→` / `l` | Ordner betreten oder Datei mit Standardanwendung öffnen |
| `Enter` | Ordner/Archiv öffnen oder Textdatei in `nano` bearbeiten |
| `Ctrl-T` | Neuen Tab mit aktuellem Ordner öffnen |
| `Tab` | Zum nächsten Tab wechseln |
| `Ctrl-W` | Aktuellen Tab schließen (mindestens ein Tab bleibt) |
| `Ctrl-F` | Rekursive Inhaltssuche mit `ripgrep` starten |
| `Ctrl-P` | Rekursive Suche nach Datei- und Ordnernamen starten |
| `f` / `F` | Aktuelles Verzeichnis als Favorit speichern/entfernen; nächsten Favoriten öffnen |
| `s` | Sortierung Name → Größe → Änderungszeit wechseln; Größe aktiviert die Ordnerstatistik |
| `i` | Rekursive Ordnergrößen und Dateianzahlen ein-/ausschalten |
| `g` / `Home`, `G` / `End` | Zum ersten / letzten Eintrag |
| `PgUp`, `PgDn` | Eine Seite bewegen |
| `Ctrl-U`, `Ctrl-D` | Eine halbe Seite bewegen |
| `~` | Zum Home-Verzeichnis |
| `R` / `F5` | Aktuellen Ordner neu einlesen, Ordnergrößen neu berechnen |
| `J` / `K` | Vorschau nach unten / oben verschieben |
| `u` | Letzte Aktion rückgängig machen |
| `Ctrl-X` | Laufende Hintergrundoperation abbrechen |
| `!` | Admin-Sitzung aktivieren (sudo-Ticket) |
| `e` | Ausgewähltes Archiv entpacken |
| `z` | Neues Archiv aus der Auswahl erstellen |
| `q` / `Ctrl-C` | Lumen beenden |

Beim Wechsel in einen Unterordner startet die Auswahl am Anfang. Beim Zurückgehen wird der zuvor verlassene Ordner wieder ausgewählt, soweit er noch vorhanden ist. Wenn ein Zielordner wegen fehlender Leserechte nicht geöffnet werden kann, fragt Lumen automatisch einmal nach dem sudo-Passwort. Nach erfolgreicher Authentifizierung bleibt der privilegierte Zugriff für die restliche Programmsitzung aktiv; das sudo-Ticket wird im Hintergrund erneuert.

## Finden und Anzeigen

- `/` öffnet den Live-Filter. Während der Eingabe wird die Liste sofort eingegrenzt.
- `Enter` übernimmt den Filter; `Esc` löscht einen aktiven Filter.
- `.` schaltet versteckte Einträge (Dateinamen mit führendem Punkt) um.
- `R` oder `F5` liest den Ordner neu ein, wenn andere Programme Dateien geändert haben.

Der Filter `/` sucht ohne Beachtung der Groß-/Kleinschreibung in Dateinamen des aktuellen Ordners. `Ctrl-F` startet zusätzlich eine rekursive Volltextsuche mit `ripgrep` (`rg`); Treffer werden als Dateiliste angezeigt. Die Suche ist case-insensitive, verwendet feste Zeichenfolgen und überspringt `.git` sowie per `.gitignore` ausgeschlossene Dateien. Nicht lesbare Dateien werden ausgelassen. Treffer erscheinen mit ihrem relativen Pfad. `Esc` beendet die Trefferansicht und stellt den Ordner wieder her. Gespeicherte Favoriten liegen unter `$XDG_CONFIG_HOME/lumen/favorites` oder andernfalls unter `~/.config/lumen/favorites`. Die Favoritenliste wird atomar aktualisiert; nicht mehr vorhandene Ordner werden beim Anspringen übersprungen. Die Sortierung gilt für die aktuelle Sitzung. Die rekursive Ordnerstatistik ist optional (`i`), wird erst beim Aktivieren im Hintergrund berechnet und für jeden Pfad zwischengespeichert, bis `R` oder `F5` sie neu berechnet. Beim erneuten Betreten oder Zurückkehren werden vorhandene Cache-Ergebnisse wiederverwendet; andere Unterordner werden erst ausgewertet, wenn sie in der aktuellen Ansicht benötigt werden.

`Ctrl-P` sucht ab dem aktuellen Ordner rekursiv nach Dateien und Ordnern, deren Name den Suchbegriff enthält; Groß-/Kleinschreibung spielt keine Rolle. Ein externes Programm ist nicht nötig. Die Treffer erscheinen wie bei `Ctrl-F` als Liste mit relativem Pfad, `Enter` öffnet sie, `Esc` führt zurück. Versteckte Einträge werden mitgesucht, der Inhalt von `.git` nicht. Symlinks erscheinen als Treffer, werden aber nicht verfolgt. Nicht lesbare Ordner überspringt die Suche und nennt ihre Anzahl; mit aktiver Admin-Sitzung werden sie mit durchsucht. Angezeigt werden höchstens 5.000 Treffer, die nächstgelegenen zuerst; ist die Liste begrenzt, steht das in der Meldung. Die Suche läuft im Hintergrund, `Ctrl-X` bricht sie ab.

Mit `:` kannst du einen absoluten oder relativen Pfad eingeben. `~/` wird zum Home-Verzeichnis expandiert. Bei Eingabe eines Dateipfads öffnet Lumen den Elternordner und wählt die Datei aus.

## Mehrfachauswahl und Dateioperationen

`m` öffnet den Berechtigungseditor für reguläre Einträge. Gib einen Oktalmodus wie `0644` oder `0755` ein. Symlinkziele werden nicht verändert. Kopier-, Verschiebe-, Lösch- und Archivvorgänge laufen im Hintergrund; `Ctrl-X` bricht sie ab. Unvollständige Kopien werden entfernt; beim Entpacken bleiben bereits geschriebene Dateien liegen. Das endgültige Löschen eines einzelnen Ordners und Schritte mit Admin-Rechten laufen zu Ende. Beenden während einer Operation verlangt eine Bestätigung. Änderungen im aktuellen Ordner werden periodisch erkannt.

1. Mit `Space` den aktuellen Eintrag markieren. Die Auswahl springt anschließend zum nächsten Eintrag.
2. Mit `a` alle aktuell sichtbaren Einträge markieren oder – wenn sie bereits alle markiert sind – die Markierung aufheben.
3. `y` kopiert die markierten Einträge (oder den aktuellen Eintrag, wenn nichts markiert ist) in die interne Zwischenablage.
4. `x` schneidet die Ziele aus.
5. In den Zielordner navigieren und `p` drücken.

### Gleicher Name im Zielordner

Gibt es einen Namen im Zielordner schon, fragt Lumen vor dem Einfügen für jeden Konflikt nach:

| Taste | Ergebnis |
| --- | --- |
| `s` | Überspringen; der Eintrag bleibt, wo er ist |
| `u` | Umbenennen; der neue Eintrag erhält einen eindeutigen Namen wie `report (copy).pdf` |
| `e` | Ersetzen; der bisherige Eintrag kommt zuerst in den Papierkorb |
| `S` `U` `E` | Dasselbe auch für alle weiteren Konflikte |
| `Esc` | Einfügen abbrechen; nichts ändert sich, die Zwischenablage bleibt |

Erst wenn alle Konflikte geklärt sind, beginnt das Einfügen. Ordner werden als Ganzes ersetzt, nicht vermischt. Scheitert das Einfügen oder wird es abgebrochen, holt Lumen den ersetzten Eintrag aus dem Papierkorb zurück. `u` stellt nach dem Ersetzen den alten Zustand für den ganzen Vorgang wieder her; die dabei entfernten Kopien liegen danach im Papierkorb. Liegt das Ziel auf einem anderen Laufwerk, dient dessen eigener Papierkorb (`.Trash-UID` im obersten Ordner); lässt er sich nicht anlegen, wird der ersetzte Eintrag in den persönlichen Papierkorb kopiert.

Entsteht ein gleichnamiges Ziel erst während des Einfügens, bleibt es unangetastet und Lumen meldet einen Fehler. Einfügen in denselben Ordner erzeugt ohne Rückfrage eine Kopie. Bei einem fehlgeschlagenen Ausschneide-/Einfügevorgang bleiben nicht verschobene Elemente in der Zwischenablage.

## Erstellen und Umbenennen

- `n`: neue leere Datei erstellen.
- `N`: neuen Ordner erstellen.
- `r` oder `F2`: aktuellen Eintrag umbenennen; bei mehreren Markierungen siehe unten.
- Mit `Enter` bestätigen. Mit `Esc` den Dialog verlassen.

Namen müssen einzelne Dateisystemkomponenten sein. Leere Namen, `/`, `.` und `..` sind nicht zulässig. Ein vorhandener Eintrag wird beim Umbenennen nicht überschrieben.

### Mehrere Einträge umbenennen

Sind mindestens zwei Einträge markiert, öffnet `r` ihre Namen als Liste in `nano`: ein Name pro Zeile, in der angezeigten Reihenfolge. Ändere die Zeilen, speichere und beende `nano`. Zeilen dürfen weder hinzukommen noch wegfallen; eine unveränderte Zeile lässt den Eintrag, wie er ist. Ohne Speichern ändert sich nichts.

Vor dem Umbenennen prüft Lumen die Zeilenzahl, die Gültigkeit aller Namen, Duplikate und bereits vorhandene Ziele. Beim ersten Fehler bleibt alles unverändert, und die Meldung nennt die betroffene Zeile. Namen lassen sich auch tauschen (`a`→`b`, `b`→`a`) oder verketten (`a`→`b`, `b`→`c`). Scheitert ein Schritt erst während der Ausführung, etwa weil ein anderes Programm ein Ziel angelegt hat, nimmt Lumen die bereits erledigten zurück. Einträge, deren Name einen Zeilenumbruch enthält oder kein gültiges UTF-8 ist, lassen sich nur einzeln umbenennen. `u` macht die ganze Aktion in einem Schritt rückgängig.

## Rückgängig machen

`u` nimmt nach einer Rückfrage die letzte Umbenennung, Verschiebung, Ersetzung oder Papierkorb-Aktion zurück, auch mehrfach (bis zu 20 Schritte, nur in der laufenden Sitzung). Vorhandene Dateien werden nicht überschrieben; was nicht zurückgeholt werden konnte, lässt sich erneut versuchen. Nicht rückgängig zu machen sind Kopien, die nichts ersetzt haben, neu angelegte Einträge, endgültiges Löschen, Rechteänderungen und Dateien, die `gio` in den Papierkorb eines anderen Laufwerks verschoben hat.

## Löschen

- `d` oder `Delete`: in den Papierkorb verschieben.
- `D`: endgültig löschen.

Beide Varianten verlangen eine Bestätigung mit `y` oder `j`. Eine andere Taste bricht die Aktion ab. Endgültiges Löschen ist nicht rückgängig zu machen. Der Papierkorb liegt unter `$XDG_DATA_HOME/Trash` oder `~/.local/share/Trash` und ist mit Desktop-Umgebungen kompatibel. Für Dateien auf anderen Laufwerken wird `gio` verwendet; fehlt es, werden sie in den persönlichen Papierkorb kopiert.

## Vorschau und Öffnen

Die Vorschau lädt maximal 64 KiB Text und zeigt maximal 400 Zeilen. Ordner-Vorschauen sind auf 300 Einträge begrenzt. Rust, Python, JavaScript/TypeScript, Shell, C/C++, HTML/XML, CSS, JSON, TOML, YAML und Markdown werden farbig dargestellt; erkannt werden sie an der Dateiendung, an bekannten Namen wie `.bashrc` oder an der `#!`-Zeile. Alles andere erscheint als normaler Text. Dateien mit Nullbytes erhalten einen Hexdump. JSON wird eingerückt, CSV/TSV als ausgerichtete Tabelle dargestellt; TOML und YAML werden zeilenweise angezeigt. PDF-Metadaten stammen optional von `pdfinfo`, Audio-/Videometadaten von `ffprobe`. Spezialdateien wie FIFOs und Geräte werden nicht als Text gelesen, damit die Oberfläche nicht blockiert.

Bilder in den Formaten PNG, JPEG, GIF (erstes Bild) und WebP erscheinen als farbige Halbblock-Zeichen; nötig ist nur ein Truecolor-Terminal. Das Seitenverhältnis bleibt erhalten, Fotos werden nach ihrer EXIF-Angabe gedreht, und kleine Bilder werden nicht vergrößert. Ändert sich die Fenstergröße, passt sich das Bild an. Geladen wird im Hintergrund. Dateien über 64 MiB, Bilder mit mehr als 64 Megapixeln oder einer Seite über 32.768 Bildpunkten sowie beschädigte Dateien zeigen stattdessen eine Meldung.

`Enter` auf einer erkannten Textdatei startet `nano` im normalen Terminalbildschirm. Nach dem Beenden kehrt Lumen zurück und aktualisiert die Dateiliste. Andere Dateien werden mit `xdg-open` geöffnet. Für Textdateien, die der aktuelle Benutzer nicht schreibend öffnen kann, startet Lumen `sudo -v` und danach `sudo nano`. Zusätzlich aktiviert `!` eine sitzungsweite Admin-Freigabe. Geschützte Verzeichnisse können dann aufgelistet und Dateioperationen wie Erstellen, Kopieren, Verschieben, Umbenennen, endgültiges Löschen sowie Archivoperationen über einen internen privilegierten Helfer ausgeführt werden. Der Helfer wird mit `sudo -n` gestartet; Pfade werden als Argumente ohne Shell übergeben. Das sudo-Ticket wird während der Sitzung erneuert und beim Programmende nicht weiter verwendet. Passwörter werden weder gespeichert noch an einen Hintergrunddienst übergeben. Geschützte Dateien können außerdem in der Vorschau gelesen werden. Bei aktivierter Admin-Sitzung wird auch das Verschieben in den benutzerspezifischen Papierkorb über den Helfer ausgeführt. Die Papierkorb-Metadaten liegen im XDG-Datenverzeichnis des aufrufenden Benutzers; `D` löscht endgültig.

## Archive

Mit `Enter` öffnest du ein unterstütztes Archiv als schreibgeschützte Verzeichnisstruktur. Lumen entpackt es dafür in ein privates temporäres Verzeichnis; du kannst wie in einem normalen Ordner in Unterverzeichnisse wechseln, filtern, sortieren, suchen und Dateien ansehen. Die Statuszeile zeigt den Archivpfad und den virtuellen Unterpfad. Die Inhalte bleiben schreibgeschützt: Erstellen, Umbenennen, Löschen, Ausschneiden und Einfügen in das Archiv sind deaktiviert. Mit `y` kannst du ausgewählte Dateien oder Ordner kopieren und außerhalb des Archivs mit `p` einfügen. Unterstützt werden TAR, TAR.GZ/TGZ, TAR.XZ/TXZ, TAR.BZ2/TBZ/TBZ2, TAR.ZST/TZST und ZIP. Dafür werden die Systemprogramme `tar`, `unzip` und zum Erstellen von ZIP-Dateien `zip` verwendet. Vor dem Entpacken werden absolute Pfade, Pfad-Traversal, doppelte Einträge, Links und Spezialdateien abgewiesen. Die extrahierte Gesamtgröße ist auf 2 GiB und die Eintragszahl auf 100.000 begrenzt; höchstens vier Archive bleiben gleichzeitig entpackt, nicht mehr benutzte werden automatisch geschlossen.

- `e` entpackt das ausgewählte Archiv in den aktuellen Ordner. Bereits vorhandene Dateien werden nicht überschrieben.
- `z` erstellt aus den markierten Einträgen (oder dem aktuellen Eintrag, wenn nichts markiert ist) ein neues Archiv. Der vorgeschlagene Name ist `archive.tar.gz`; die Endung bestimmt das Format. Unterstützt werden `.tar`, `.tar.gz`, `.tgz`, `.tar.xz`, `.txz`, `.tar.bz2`, `.tbz`, `.tbz2`, `.tar.zst`, `.tzst` und `.zip`.
- `A` fügt markierte Einträge zu genau einem ebenfalls markierten Archiv hinzu. Das Hinzufügen ist für `.zip` und unkomprimierte `.tar` möglich; doppelte Archivpfade werden abgelehnt. Komprimierte TAR-Archive müssen neu erstellt werden.

Die Taste `e` bleibt eine separate Aktion zum Entpacken des gesamten Archivs in den aktuellen echten Ordner. Bereits vorhandene Ziele werden nicht überschrieben.

## Zwischenablage und Abbruch

`Esc` im Normalmodus hebt nacheinander einen aktiven Filter, Markierungen und schließlich die Zwischenablage auf. In einem Eingabedialog beendet `Esc` die Eingabe; bei einer Bestätigungsabfrage bricht jede Taste außer `y`/`j` ab.

## Praktische Hinweise

- Mit `lumen /pfad/zum/ordner` direkt am gewünschten Ort starten.
- Für große Verzeichnisse ist der interne Filter schneller als manuelles Scrollen. `s` wechselt zwischen Name, Größe (absteigend; bei Ordnern rekursiv berechnet) und Änderungszeit (neueste zuerst).
- Neue, gelöschte und umbenannte Einträge erscheinen automatisch; `F5` lädt auch geänderte Dateigrößen nach.
- Für wichtige Daten den Papierkorb statt des endgültigen Löschens bevorzugen.
- Dateisystemoperationen laufen mit deinen normalen Benutzerrechten; `sudo` kommt nur nach ausdrücklicher Freigabe zum Einsatz.

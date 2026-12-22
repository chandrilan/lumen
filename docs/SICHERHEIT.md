# Sicherheitsmodell

## Berechtigungen und Vertrauensgrenze

Lumen läuft standardmäßig mit den Rechten des Benutzers, der es gestartet hat, und benötigt keine Netzwerkverbindung zur Laufzeit. Mit `!` kann der Benutzer ausdrücklich eine sitzungsweite sudo-Freigabe aktivieren. Geschützte Dateioperationen laufen dann über einen fest begrenzten Helfer im selben Programm. Die Authentifizierung erfolgt am wiederhergestellten Terminal; ein Keepalive erneuert das sudo-Ticket bis zum Programmende. Passwörter werden weder gespeichert noch an einen Hintergrunddienst übergeben. Pfade werden als native Argumente übergeben, ohne eine Shell zu starten. Neu erzeugte Dateien und Kopien werden dem aufrufenden Benutzer zugeordnet.

## Schutz vor unbeabsichtigtem Datenverlust

- Copy- und Rename-Ziele werden nicht überschrieben. „Ersetzen“ beim Einfügen verschiebt den Vorgänger zuerst in den Papierkorb und stellt ihn bei einem Fehler wieder her. Ein `.Trash-UID`-Ordner eines anderen Benutzers wird nicht verwendet.
- Kopien werden in temporären Objekten vorbereitet und erst nach erfolgreichem Schreiben veröffentlicht.
- Endgültiges Löschen verlangt eine Bestätigung.
- Die Standard-Löschaktion verschiebt in den benutzerspezifischen Papierkorb. Bei geschützten Pfaden nutzt die aktivierte Admin-Sitzung einen Helfer, der die XDG-Papierkorb-Metadaten im Datenverzeichnis des aufrufenden Benutzers anlegt.
- Bei teilweise fehlgeschlagenen Mehrfachaktionen bleiben nicht erfolgreich verschobene Clipboard-Einträge erhalten.

## Symlinks und Spezialdateien

Symlinks werden als Links erkannt. Rekursives Entfernen folgt nicht dem Symlink-Ziel. Die Vorschau liest nur reguläre Dateien; FIFOs, Sockets und Gerätedateien werden nicht zum Lesen geöffnet.

## Dateinamen und Terminalausgabe

Dateinamen sind nicht vertrauenswürdige Eingabedaten. Die UI rendert Steuerzeichen sichtbar als Ersatzzeichen und behandelt Unicode-Grapheme als Anzeigeeinheiten. Nicht-UTF-8-Dateinamen bleiben intern als native Pfade erhalten; die Darstellung ist verlustbehaftet. Deshalb darf ein angezeigter Ersatzname nicht als verlustfreie Kopie des ursprünglichen Namens verstanden werden.

## Bekannte Grenzen

- Ein harter Prozessabbruch (z. B. SIGKILL oder Stromausfall) kann nicht durch Drop-Handler abgefangen werden.
- Ein Copy-then-Remove über Dateisystemgrenzen ist keine einzelne atomare Transaktion.
- Rückgängig machen (`u`) gilt nur für Umbenennen, Verschieben, Ersetzen und Papierkorb-Aktionen der laufenden Sitzung.
- Abgebrochene Kopien werden entfernt. Das endgültige Löschen eines einzelnen Ordners und Schritte des privilegierten Helfers werden nicht unterbrochen; beim Entpacken bleiben bereits geschriebene Dateien erhalten.
- Bilder werden mit reinen Rust-Decodern gelesen; Dateigröße, Abmessungen und Speicher sind begrenzt.
- Die Vorschau ist bewusst klein und kein sicherer Parser für beliebige Dokumentformate.
- Archivdateien werden vor der Extraktion auf absolute Pfade, Traversal-Komponenten, doppelte normalisierte Pfade, Links und Spezialdateien geprüft. Auch Symlinks in allen Zielpfad-Komponenten werden abgewiesen. Extraktionen sind auf 100.000 Einträge und 2 GiB entpackte Daten begrenzt. Virtuelle Archivansichten liegen in privaten temporären Verzeichnissen, deren Dateien und Verzeichnisse schreibgeschützt sind; die Verzeichnisrechte werden beim Aufräumen wiederhergestellt.
- Der externe Desktop-Handler, GIO und das Terminal selbst liegen außerhalb der Vertrauens- und Kontrollgrenze von Lumen.

## Meldung von Sicherheitsproblemen

Bitte keine ausnutzbaren Details öffentlich als Issue veröffentlichen. Nutze den in [SECURITY.md](../SECURITY.md) beschriebenen vertraulichen Meldeweg.

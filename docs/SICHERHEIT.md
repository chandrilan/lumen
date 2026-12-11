# Sicherheitsmodell

## Berechtigungen und Vertrauensgrenze

Lumen läuft mit den Rechten des Benutzers, der es gestartet hat. Es fordert keine zusätzlichen Rechte an, verwendet kein \`sudo\` und benötigt keine Netzwerkverbindung zur Laufzeit. Alle Dateioperationen wirken unmittelbar auf die ausgewählten lokalen Pfade.

## Schutz vor unbeabsichtigtem Datenverlust

- Copy- und Rename-Ziele werden nicht überschrieben.
- Kopien werden in temporären Objekten vorbereitet und erst nach erfolgreichem Schreiben veröffentlicht.
- Endgültiges Löschen verlangt eine Bestätigung.
- Die Standard-Löschaktion verschiebt in den Papierkorb, sofern GIO verfügbar ist.
- Bei teilweise fehlgeschlagenen Mehrfachaktionen bleiben nicht erfolgreich verschobene Clipboard-Einträge erhalten.

## Symlinks und Spezialdateien

Symlinks werden als Links erkannt. Rekursives Entfernen folgt nicht dem Symlink-Ziel. Die Vorschau liest nur reguläre Dateien; FIFOs, Sockets und Gerätedateien werden nicht zum Lesen geöffnet.

## Dateinamen und Terminalausgabe

Dateinamen sind nicht vertrauenswürdige Eingabedaten. Die UI rendert Steuerzeichen sichtbar als Ersatzzeichen und behandelt Unicode-Grapheme als Anzeigeeinheiten. Nicht-UTF-8-Dateinamen bleiben intern als native Pfade erhalten; die Darstellung ist verlustbehaftet. Deshalb darf ein angezeigter Ersatzname nicht als verlustfreie Kopie des ursprünglichen Namens verstanden werden.

## Bekannte Grenzen

- Ein harter Prozessabbruch (z. B. SIGKILL oder Stromausfall) kann nicht durch Drop-Handler abgefangen werden.
- Ein Copy-then-Remove über Dateisystemgrenzen ist keine einzelne atomare Transaktion.
- Es gibt keine Undo-Historie für Dateioperationen.
- Die Vorschau ist bewusst klein und kein sicherer Parser für beliebige Dokumentformate.
- Archivdateien werden vor der Extraktion auf absolute Pfade, Traversal-Komponenten, doppelte Einträge, Links und Spezialdateien geprüft. Extraktionen sind auf 100.000 Einträge und 2 GiB entpackte Daten begrenzt. Virtuelle Archivansichten liegen in privaten temporären Verzeichnissen und sind schreibgeschützt.
- Der externe Desktop-Handler, GIO und das Terminal selbst liegen außerhalb der Vertrauens- und Kontrollgrenze von Lumen.

## Meldung von Sicherheitsproblemen

Bitte keine ausnutzbaren Details öffentlich als Issue veröffentlichen. Nutze den in [SECURITY.md](../SECURITY.md) beschriebenen vertraulichen Meldeweg.

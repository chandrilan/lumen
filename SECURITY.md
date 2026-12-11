# Sicherheitsrichtlinie

## Unterstützte Versionen

Lumen befindet sich in der frühen Entwicklung. Sicherheitskorrekturen werden grundsätzlich für den aktuellen Stand auf `main` vorgenommen. Es gibt derzeit keine zugesicherte Unterstützung älterer Releases.

## Sicherheitslücke melden

Bitte veröffentliche keine ausnutzbaren Sicherheitsdetails in einem öffentlichen Issue oder einer Diskussion.

Nutze stattdessen GitHubs private Vulnerability-Reporting-Funktion, sofern sie für dieses Repository aktiviert ist. Falls sie nicht verfügbar ist, kontaktiere den Repository-Eigentümer über einen privaten GitHub-Kanal und beschreibe:

- betroffene Version oder Commit-ID
- betroffene Komponente und Voraussetzungen
- reproduzierbare Schritte bzw. einen möglichst kleinen Proof of Concept
- mögliche Auswirkungen und gegebenenfalls einen vorgeschlagenen Fix

Bitte gib ausreichend Zeit zur Prüfung und Behebung, bevor Details öffentlich gemacht werden.

## Hinweise für Nutzer

Lumen führt Dateioperationen mit den Rechten des aufrufenden Benutzers aus. Prüfe insbesondere Pfade und Ziele vor Kopier-, Verschiebe- und Löschoperationen. Endgültiges Löschen kann nicht rückgängig gemacht werden.

Melde vermutete Schwachstellen einschließlich möglicher Pfad-Traversal-, Symlink-, Terminal-Escape- oder Speicherfehler.

//! Zustand und Logik des Dateimanagers (ohne jede Terminal-Ausgabe).

use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use crate::commands::{Menu, Run};
use crate::fs_ops::{self, ArchiveDir, Entry, NameHits, Progress, RenameStep, TrashedItem};
use crate::input::Key;
use crate::intro::Intro;
use crate::preview::Preview;
use crate::width::truncate;

/// Ergebnis einer Tastenverarbeitung.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Continue,
    Edit(PathBuf),
    View(PathBuf),
    EditAsRoot(PathBuf),
    /// Namensliste einer Sammel-Umbenennung bearbeiten.
    EditNames(PathBuf),
    Authenticate,
    Quit,
}

/// Wonach eine rekursive Suche sucht.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Content,
    Names,
}

/// Die Suche, deren Trefferliste gerade angezeigt wird.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub kind: SearchKind,
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputKind {
    Rename(PathBuf),
    NewFile,
    NewDir,
    Filter,
    GoTo,
    Search(SearchKind),
    /// Die zu archivierenden Einträge stehen beim Öffnen der Eingabe fest.
    ArchiveCreate(Vec<PathBuf>),
    Permissions(PathBuf),
}

/// Sortierreihenfolge der Dateiliste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    Name,
    Size,
    Modified,
}

/// Einzeiliges Eingabefeld in der unteren Zeile.
#[derive(Debug)]
pub struct Input {
    pub kind: InputKind,
    pub text: Vec<char>,
    /// Cursorposition als Zeichenindex, immer `<= text.len()`.
    pub cursor: usize,
}

impl Input {
    fn new(kind: InputKind, text: &str) -> Self {
        let text: Vec<char> = text.chars().collect();
        Self {
            kind,
            cursor: text.len(),
            text,
        }
    }

    fn edit(&mut self, key: Key) {
        match key {
            Key::Char(c) => {
                self.text.insert(self.cursor, c);
                self.cursor += 1;
            }
            Key::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.cursor);
            }
            Key::Delete if self.cursor < self.text.len() => {
                self.text.remove(self.cursor);
            }
            Key::Left => self.cursor = self.cursor.saturating_sub(1),
            Key::Right => self.cursor = (self.cursor + 1).min(self.text.len()),
            Key::Home | Key::Ctrl('a') => self.cursor = 0,
            Key::End | Key::Ctrl('e') => self.cursor = self.text.len(),
            Key::Ctrl('u') => {
                self.text.clear();
                self.cursor = 0;
            }
            _ => {}
        }
    }

    fn value(&self) -> String {
        self.text.iter().collect()
    }
}

/// Rückfrage, die mit `j`/`y` bestätigt wird.
#[derive(Debug)]
pub enum Confirm {
    Delete {
        permanent: bool,
        paths: Vec<PathBuf>,
        /// Darunter sind Markierungen aus anderen Ordnern.
        elsewhere: bool,
    },
    /// Rückgängig machen der beschriebenen Aktion.
    Undo(String),
    /// Beenden, obwohl noch eine Dateioperation läuft.
    Quit,
}

/// Umgang mit einem Namen, den es im Zielordner schon gibt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resolution {
    Skip,
    Rename,
    Replace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasteAction {
    /// Der Name war bei der Prüfung frei.
    New,
    /// Ausgeschnitten und wieder am selben Ort eingefügt: nichts zu tun.
    Stay,
    Resolved(Resolution),
}

#[derive(Debug, Clone)]
struct PasteItem {
    src: PathBuf,
    name: OsString,
    action: PasteAction,
}

/// Rückfrage zu Namenskonflikten. Bis alle geklärt sind, ändert sich nichts.
#[derive(Debug)]
pub struct ConflictDialog {
    destination: PathBuf,
    cut: bool,
    items: Vec<PasteItem>,
    /// Indizes der Einträge, deren Name bereits vergeben ist.
    conflicts: Vec<usize>,
    position: usize,
    pub name: String,
    pub existing: Option<Entry>,
    pub incoming: Option<Entry>,
}

impl ConflictDialog {
    /// Nummer des aktuellen Konflikts und Gesamtzahl.
    pub fn progress(&self) -> (usize, usize) {
        (self.position + 1, self.conflicts.len())
    }

    fn resolve(&mut self, resolution: Resolution, all: bool) {
        let count = if all { usize::MAX } else { 1 };
        for &index in self.conflicts.iter().skip(self.position).take(count) {
            self.items[index].action = PasteAction::Resolved(resolution);
        }
        self.position = self
            .position
            .saturating_add(count)
            .min(self.conflicts.len());
    }
}

#[derive(Debug)]
pub enum Mode {
    Normal,
    Input(Input),
    Confirm(Confirm),
    Conflict(Box<ConflictDialog>),
    /// Durchsuchbare Übersicht aller Befehle.
    Menu(Menu),
    /// Einführung beim ersten Start.
    Intro(Intro),
}

/// Kurzmeldung in der unteren Zeile.
#[derive(Debug)]
pub struct Message {
    pub text: String,
    pub is_error: bool,
}

#[derive(Debug)]
pub struct Clipboard {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

type Stamp = (SystemTime, u64);

/// Gleichzeitig entpackt gehaltene Archive.
const MAX_MOUNTS: usize = 4;
/// Umfang der Undo-Historie.
const MAX_UNDO: usize = 20;
/// Zeilen, um die `J`/`K` die Vorschau verschieben.
const PREVIEW_STEP: usize = 5;

#[derive(Debug)]
struct ArchiveMount {
    dir: ArchiveDir,
    archive: PathBuf,
    parent: PathBuf,
    /// Stand des Archivs beim Entpacken; danach geänderte werden neu entpackt.
    stamp: Option<Stamp>,
}

impl ArchiveMount {
    fn root(&self) -> &Path {
        self.dir.path()
    }
}

/// Ein einzelner Schritt, der sich zurücknehmen lässt.
#[derive(Debug, Clone)]
enum UndoItem {
    Moved {
        from: PathBuf,
        to: PathBuf,
    },
    Trashed(TrashedItem),
    /// Eine Kopie, die etwas ersetzt hat; sie wandert in den Papierkorb.
    Copied(PathBuf),
    /// Sammel-Umbenennung: ganz oder gar nicht.
    Renamed(Vec<RenameStep>),
}

impl UndoItem {
    fn original(&self) -> &Path {
        match self {
            Self::Moved { from, .. } => from,
            Self::Trashed(item) => &item.original,
            Self::Copied(path) => path,
            Self::Renamed(steps) => steps
                .first()
                .map_or_else(|| Path::new(""), |(from, _)| from.as_path()),
        }
    }

    fn revert(&self, progress: &Progress) -> io::Result<()> {
        match self {
            Self::Moved { from, to } => fs_ops::move_path(to, from, progress),
            Self::Trashed(item) => fs_ops::restore_trashed(item, progress),
            Self::Copied(path) => match fs_ops::set_aside(path, progress) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
            Self::Renamed(steps) => fs_ops::rename_all(&fs_ops::reversed_renames(steps), progress),
        }
    }
}

#[derive(Debug)]
struct UndoEntry {
    label: String,
    /// Anzahl der betroffenen Einträge für die Meldung.
    count: usize,
    items: Vec<UndoItem>,
}

impl UndoEntry {
    /// `count` nennt die betroffenen Einträge; ein Eintrag kann mehrere Schritte brauchen.
    fn new(action: &str, count: usize, items: Vec<UndoItem>) -> Option<Self> {
        let last = items.last()?;
        let label = if count > 1 {
            format!("{action}: {}", count_label(count))
        } else {
            format!("{action}: „{}“", file_label(last.original()))
        };
        Some(Self {
            label,
            count,
            items,
        })
    }
}

/// Sammel-Umbenennung, deren Namensliste gerade im Editor offen ist.
#[derive(Debug)]
struct BulkRename {
    paths: Vec<PathBuf>,
    /// Enthält nur die Liste; verschwindet samt Editor-Sicherungen beim Verwerfen.
    dir: tempfile::TempDir,
}

impl BulkRename {
    fn list(&self) -> PathBuf {
        self.dir.path().join("umbenennen.txt")
    }

    /// Eine Zeile je Eintrag. Namen, die sich so nicht verlustfrei darstellen
    /// lassen, werden abgelehnt.
    fn create(paths: Vec<PathBuf>) -> Result<Self, String> {
        let mut text = String::new();
        for path in &paths {
            let name = path
                .file_name()
                .ok_or_else(|| "Dieser Eintrag lässt sich nicht umbenennen".to_owned())?;
            let Some(name) = name.to_str() else {
                return Err(format!(
                    "„{}“ ist kein gültiges UTF-8 und nur einzeln umbenennbar",
                    file_label(path)
                ));
            };
            if name.contains(['\n', '\r']) {
                return Err(format!(
                    "„{}“ enthält einen Zeilenumbruch und ist nur einzeln umbenennbar",
                    file_label(path)
                ));
            }
            text.push_str(name);
            text.push('\n');
        }
        let create = || -> io::Result<Self> {
            let bulk = Self {
                paths,
                dir: tempfile::TempDir::new()?,
            };
            std::fs::write(bulk.list(), text)?;
            Ok(bulk)
        };
        create().map_err(|error| format!("Namensliste: {}", fs_ops::describe(&error)))
    }

    fn read_names(&self) -> Result<Vec<String>, String> {
        let bytes = std::fs::read(self.list())
            .map_err(|error| format!("Namensliste: {}", fs_ops::describe(&error)))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| "Die Namensliste ist kein gültiges UTF-8".to_owned())?;
        // Nur der Umbruch am Dateiende gehört nicht zu einem Namen.
        let text = text.strip_suffix('\n').unwrap_or(&text);
        Ok(text.split('\n').map(str::to_owned).collect())
    }
}

/// Ergebnis einer Sammeloperation auf Dateien.
#[derive(Debug, Default)]
struct FilesOutcome {
    done: usize,
    /// Wegen eines Namenskonflikts auf Wunsch ausgelassen.
    skipped: usize,
    cancelled: bool,
    error: Option<String>,
    verb: &'static str,
    /// Zielordner und Name des Eintrags, der danach ausgewählt wird.
    select: Option<(PathBuf, String)>,
    /// Ausgeschnittene Einträge, die nicht verschoben wurden.
    clipboard_rest: Vec<PathBuf>,
    /// Erledigte Einträge verlieren ihre Markierung.
    unmark: Vec<PathBuf>,
    undo: Option<UndoEntry>,
}

/// Ergebnis einer Hintergrundaufgabe.
#[derive(Debug)]
enum Outcome {
    Files(FilesOutcome),
    Archive {
        archive: PathBuf,
        select: Option<(PathBuf, String)>,
        verb: &'static str,
        clear_marks: bool,
        result: io::Result<()>,
    },
    Mount {
        archive: PathBuf,
        parent: PathBuf,
        stamp: Option<Stamp>,
        result: io::Result<ArchiveDir>,
    },
    Search {
        root: PathBuf,
        search: Search,
        keep: Option<String>,
        result: io::Result<NameHits>,
    },
    /// Der Hintergrund-Thread endete ohne Ergebnis.
    Crashed,
}

#[derive(Debug)]
enum TaskEvent {
    Step { done: usize, current: String },
    Finished(Box<Outcome>),
}

/// Verbindung eines Hintergrund-Threads zur Oberfläche.
struct Reporter {
    sender: Sender<TaskEvent>,
    progress: Arc<Progress>,
}

impl Reporter {
    /// Wendet `step` auf jeden Eintrag an, bis alles erledigt oder abgebrochen ist.
    /// `Ok(false)` bedeutet: übersprungen, nichts zu tun.
    fn process<T>(
        &self,
        items: &[T],
        path_of: impl Fn(&T) -> &Path,
        mut step: impl FnMut(&T, &Progress) -> io::Result<bool>,
    ) -> Batch {
        let mut batch = Batch::default();
        for (index, item) in items.iter().enumerate() {
            let current = file_label(path_of(item));
            let _ = self.sender.send(TaskEvent::Step {
                done: batch.done,
                current: current.clone(),
            });
            if self.progress.is_cancelled() {
                batch.cancelled = true;
                batch.rest.extend(index..items.len());
                break;
            }
            match step(item, &self.progress) {
                Ok(true) => batch.done += 1,
                Ok(false) => {}
                Err(error) => {
                    batch.rest.push(index);
                    if self.progress.is_cancelled() && error.kind() == io::ErrorKind::Interrupted {
                        batch.cancelled = true;
                    } else if batch.error.is_none() {
                        batch.error = Some(format!("{current}: {}", fs_ops::describe(&error)));
                    }
                }
            }
        }
        batch
    }
}

#[derive(Debug, Default)]
struct Batch {
    done: usize,
    /// Indizes der fehlgeschlagenen und nicht mehr bearbeiteten Einträge.
    rest: Vec<usize>,
    cancelled: bool,
    error: Option<String>,
}

#[derive(Debug)]
struct Task {
    receiver: Receiver<TaskEvent>,
    progress: Arc<Progress>,
    worker: Option<JoinHandle<()>>,
    label: &'static str,
    current: String,
    done: usize,
    total: usize,
    shown_bytes: u64,
    /// Pfade, aus denen die Aufgabe liest; ihre Archive bleiben so lange geöffnet.
    reads: Vec<PathBuf>,
}

impl Task {
    fn start(
        label: &'static str,
        total: usize,
        reads: Vec<PathBuf>,
        work: impl FnOnce(&Reporter) -> Outcome + Send + 'static,
    ) -> Self {
        let progress = Arc::new(Progress::default());
        let (sender, receiver) = mpsc::channel();
        let reporter = Reporter {
            sender,
            progress: Arc::clone(&progress),
        };
        let worker = thread::spawn(move || {
            let outcome = work(&reporter);
            let _ = reporter.sender.send(TaskEvent::Finished(Box::new(outcome)));
        });
        Self {
            receiver,
            progress,
            worker: Some(worker),
            label,
            current: String::new(),
            done: 0,
            total,
            shown_bytes: 0,
            reads,
        }
    }

    /// Holt neue Ereignisse ab: hat sich die Anzeige geändert, liegt ein Ergebnis vor?
    fn poll(&mut self) -> (bool, Option<Outcome>) {
        let bytes = self.progress.bytes();
        let mut changed = bytes != self.shown_bytes;
        self.shown_bytes = bytes;
        loop {
            match self.receiver.try_recv() {
                Ok(TaskEvent::Step { done, current }) => {
                    self.done = done;
                    self.current = current;
                    changed = true;
                }
                Ok(TaskEvent::Finished(outcome)) => return (true, Some(*outcome)),
                Err(TryRecvError::Empty) => return (changed, None),
                Err(TryRecvError::Disconnected) => return (true, Some(Outcome::Crashed)),
            }
        }
    }

    fn describe(&self) -> String {
        let mut text = self.label.to_owned();
        if self.total > 1 {
            text.push_str(&format!(" {}/{}", self.done, self.total));
        }
        if self.shown_bytes > 0 {
            text.push_str(&format!(" · {}", fs_ops::human_size(self.shown_bytes)));
        }
        if !self.current.is_empty() {
            text.push_str(&format!(" · {}", truncate(&self.current, 24)));
        }
        text.push_str(" · Ctrl-X Abbruch");
        text
    }
}

impl Drop for Task {
    /// Wartet auf den Thread, damit er seine temporären Dateien aufräumen kann.
    fn drop(&mut self) {
        self.progress.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

type DirectoryStats = Option<(u64, usize)>;

/// Berechnet rekursive Ordnergrößen nacheinander im Hintergrund.
#[derive(Debug)]
struct StatsWorker {
    receiver: Receiver<(PathBuf, DirectoryStats)>,
    progress: Arc<Progress>,
    pending: HashSet<PathBuf>,
}

impl StatsWorker {
    fn start(paths: Vec<PathBuf>) -> Self {
        let progress = Arc::new(Progress::default());
        let (sender, receiver) = mpsc::channel();
        let pending = paths.iter().cloned().collect();
        let worker_progress = Arc::clone(&progress);
        thread::spawn(move || {
            for path in paths {
                let stats = fs_ops::directory_stats(&path, &worker_progress).ok();
                if worker_progress.is_cancelled() || sender.send((path, stats)).is_err() {
                    break;
                }
            }
        });
        Self {
            receiver,
            progress,
            pending,
        }
    }
}

impl Drop for StatsWorker {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

/// Erzeugt eine Vorschau, die ein externes Programm benötigt oder ein Bild dekodiert.
#[derive(Debug)]
struct PreviewWorker {
    path: PathBuf,
    receiver: Receiver<Preview>,
    progress: Arc<Progress>,
}

impl PreviewWorker {
    fn start(entry: Entry, show_hidden: bool) -> Self {
        let progress = Arc::new(Progress::default());
        let (sender, receiver) = mpsc::channel();
        let path = entry.path.clone();
        let worker_progress = Arc::clone(&progress);
        thread::spawn(move || {
            let _ = sender.send(Preview::load_entry(&entry, show_hidden, &worker_progress));
        });
        Self {
            path,
            receiver,
            progress,
        }
    }
}

impl Drop for PreviewWorker {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

#[derive(Debug)]
pub struct App {
    pub cwd: PathBuf,
    /// Alle Einträge des Ordners; `visible` verweist auf die gefilterte Auswahl.
    all: Vec<Entry>,
    visible: Vec<usize>,
    /// Einträge des übergeordneten Ordners (für die linke Spalte).
    pub parent: Vec<Entry>,
    pub selected: usize,
    pub scroll: usize,
    /// Sichtbare Zeilen der Liste; wird vor jedem Frame gesetzt.
    pub rows: usize,
    pub show_hidden: bool,
    pub filter: String,
    pub marks: HashSet<PathBuf>,
    pub favorites: HashSet<PathBuf>,
    pub sort_mode: SortMode,
    pending_navigation: Option<PathBuf>,
    /// Rekursive Statistiken bleiben im Cache, bis der Ordner mit `R` neu geladen wird.
    pub stats_enabled: bool,
    stats_cache: HashMap<PathBuf, DirectoryStats>,
    stats_worker: Option<StatsWorker>,
    pub tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub search: Option<Search>,
    pub clipboard: Option<Clipboard>,
    pub mode: Mode,
    pub message: Option<Message>,
    pub preview: Preview,
    /// Erste sichtbare Zeile der Vorschau.
    pub preview_scroll: usize,
    preview_path: Option<PathBuf>,
    /// Stand der Datei, zu dem die Vorschau gehört.
    preview_stamp: Option<(Option<SystemTime>, u64)>,
    preview_worker: Option<PreviewWorker>,
    /// Laufende Operation, die Dateien verändert.
    background: Option<Task>,
    /// Laufende lesende Aufgabe: Suche oder Öffnen eines Archivs.
    lookup: Option<Task>,
    undo: Vec<UndoEntry>,
    bulk_rename: Option<BulkRename>,
    intro_marker: Option<PathBuf>,
    watch_stamp: Option<Stamp>,
    watch_check: Instant,
    pub home: Option<PathBuf>,
    /// Temporär entpackte, schreibgeschützte Archive für echte Verzeichnisnavigation.
    archive_mounts: Vec<ArchiveMount>,
}

/// Änderungszeit und Größe, um externe Änderungen zu erkennen.
fn stamp_of(path: &Path) -> Option<Stamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Der Pfad selbst oder der nächste noch vorhandene Ordner darüber.
fn nearest_directory(path: &Path) -> PathBuf {
    path.ancestors()
        .find(|ancestor| {
            !matches!(std::fs::metadata(ancestor), Err(error) if error.kind() == io::ErrorKind::NotFound)
        })
        .unwrap_or(Path::new("/"))
        .to_path_buf()
}

fn favorites_file() -> Option<PathBuf> {
    config_file("favorites")
}

/// Merkt sich, dass die Einführung schon zu sehen war.
pub fn intro_marker() -> Option<PathBuf> {
    config_file("intro")
}

fn config_file(name: &str) -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|config| config.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|config| config.join("lumen").join(name))
}

/// Ein Pfad je Zeile, als rohe Bytes: Linux-Dateinamen sind nicht immer UTF-8.
fn parse_favorites(bytes: &[u8]) -> HashSet<PathBuf> {
    bytes
        .split(|byte| *byte == b'\n')
        .map(|line| PathBuf::from(OsString::from_vec(line.to_vec())))
        .filter(|path| path.is_absolute())
        .collect()
}

fn load_favorites() -> HashSet<PathBuf> {
    favorites_file()
        .and_then(|file| std::fs::read(file).ok())
        .map(|bytes| parse_favorites(&bytes))
        .unwrap_or_default()
}

fn save_favorites(favorites: &HashSet<PathBuf>) -> io::Result<()> {
    let Some(file) = favorites_file() else {
        return Err(io::Error::other("weder XDG_CONFIG_HOME noch HOME gesetzt"));
    };
    write_favorites(&file, favorites)
}

fn write_favorites(file: &Path, favorites: &HashSet<PathBuf>) -> io::Result<()> {
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("Konfigurationspfad ohne Elternordner"))?;
    std::fs::create_dir_all(parent)?;
    let mut paths: Vec<&PathBuf> = favorites.iter().collect();
    paths.sort();
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    for path in paths {
        temp.write_all(path.as_os_str().as_bytes())?;
        temp.write_all(b"\n")?;
    }
    temp.persist(file).map(|_| ()).map_err(|error| error.error)
}

/// Fehlen nur die Schreibrechte? Andere Fehler, etwa ein schreibgeschützt
/// eingehängtes Dateisystem, lassen sich mit sudo nicht beheben.
fn needs_elevation(path: &Path) -> bool {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
}

fn is_text_file(path: &Path) -> bool {
    let Ok((_, sample)) = fs_ops::read_file_prefix(path, 8192) else {
        return false;
    };
    if sample.contains(&0) {
        return false;
    }
    match std::str::from_utf8(&sample) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none(),
    }
}

/// Kopiert oder verschiebt `src` nach `dest`, ohne je etwas zu überschreiben.
///
/// Mit `replace` wandert der Vorgänger zuerst in den Papierkorb und kehrt
/// zurück, wenn das Einfügen scheitert. `undo` erhält jeden vollzogenen Schritt.
fn place(
    src: &Path,
    dest: &Path,
    cut: bool,
    replace: bool,
    undo: &mut Vec<UndoItem>,
    progress: &Progress,
) -> io::Result<()> {
    let mut previous = None;
    if replace {
        // Fehlt die Quelle, soll der Vorgänger gar nicht erst bewegt werden.
        if let Err(error) = std::fs::symlink_metadata(src) {
            if error.kind() == io::ErrorKind::NotFound {
                return Err(error);
            }
        }
        // Verglichen wird der Ort der Quelle; ist sie ein Symlink, zählt nicht sein Ziel.
        let parent = src.parent().unwrap_or(src);
        let inside = match (parent.canonicalize(), dest.canonicalize()) {
            (Ok(parent), Ok(target)) => parent.starts_with(target),
            _ => parent.starts_with(dest),
        };
        if inside && std::fs::symlink_metadata(dest).is_ok_and(|meta| meta.is_dir()) {
            return Err(io::Error::other(
                "Die Quelle liegt in dem Ordner, der ersetzt würde",
            ));
        }
        previous = match fs_ops::set_aside(dest, progress) {
            Ok(item) => Some(item),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
    }
    let result = if cut {
        fs_ops::move_path(src, dest, progress)
    } else {
        fs_ops::copy_path(src, dest, progress)
    };
    match (result, previous) {
        (Ok(()), previous) => {
            undo.extend(previous.map(UndoItem::Trashed));
            undo.push(if cut {
                UndoItem::Moved {
                    from: src.to_path_buf(),
                    to: dest.to_path_buf(),
                }
            } else {
                UndoItem::Copied(dest.to_path_buf())
            });
            Ok(())
        }
        (Err(error), None) => Err(error),
        // Auch nach einem Abbruch muss der Vorgänger zurück, daher ein neues Signal.
        (Err(error), Some(item)) => match fs_ops::restore_trashed(&item, &Progress::default()) {
            Ok(()) => Err(error),
            Err(_) => {
                undo.push(UndoItem::Trashed(item));
                Err(io::Error::other(format!(
                    "{}; die bisherige Fassung liegt im Papierkorb",
                    fs_ops::describe(&error)
                )))
            }
        },
    }
}

/// „1 Eintrag“ / „n Einträge“.
pub fn count_label(count: usize) -> String {
    if count == 1 {
        "1 Eintrag".to_owned()
    } else {
        format!("{count} Einträge")
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // Laufende Kopien lesen womöglich noch aus einem geöffneten Archiv.
        self.background = None;
        self.lookup = None;
    }
}

impl App {
    pub fn new(start: &Path) -> io::Result<Self> {
        let cwd = start.canonicalize()?;
        let all = fs_ops::read_dir(&cwd, false)?;
        let mut app = Self {
            cwd: cwd.clone(),
            all,
            visible: Vec::new(),
            parent: Vec::new(),
            selected: 0,
            scroll: 0,
            rows: 10,
            show_hidden: false,
            filter: String::new(),
            marks: HashSet::new(),
            favorites: load_favorites(),
            sort_mode: SortMode::Name,
            pending_navigation: None,
            stats_enabled: false,
            stats_cache: HashMap::new(),
            stats_worker: None,
            tabs: vec![cwd.clone()],
            active_tab: 0,
            search: None,
            clipboard: None,
            mode: Mode::Normal,
            message: None,
            preview: Preview::None,
            preview_scroll: 0,
            preview_path: None,
            preview_stamp: None,
            preview_worker: None,
            background: None,
            lookup: None,
            undo: Vec::new(),
            bulk_rename: None,
            intro_marker: None,
            watch_stamp: stamp_of(&cwd),
            watch_check: Instant::now(),
            home: env::var_os("HOME").map(PathBuf::from),
            archive_mounts: Vec::new(),
        };
        app.parent = app.read_parent();
        app.rebuild_view(None);
        Ok(app)
    }

    // ---- Zugriff für die Darstellung -------------------------------------

    pub fn len(&self) -> usize {
        self.visible.len()
    }

    pub fn entry_at(&self, index: usize) -> Option<&Entry> {
        self.visible.get(index).and_then(|&i| self.all.get(i))
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entry_at(self.selected)
    }

    pub fn set_rows(&mut self, rows: usize) {
        self.rows = rows.max(1);
        self.clamp_scroll();
    }

    // ---- Ansicht ---------------------------------------------------------

    /// Das geöffnete Archiv, in dem `path` liegt.
    fn mount_of(&self, path: &Path) -> Option<&ArchiveMount> {
        self.archive_mounts
            .iter()
            .find(|mount| path.starts_with(mount.root()))
    }

    fn read_parent(&self) -> Vec<Entry> {
        let parent = match self.mount_of(&self.cwd) {
            Some(mount) if mount.root() == self.cwd => Some(mount.parent.as_path()),
            _ => self.cwd.parent(),
        };
        parent
            .and_then(|parent| fs_ops::read_dir(parent, self.show_hidden).ok())
            .unwrap_or_default()
    }

    /// Anzeige-Pfad: Archivname plus virtueller Unterpfad statt temporärem Mountpoint.
    pub fn display_cwd(&self) -> String {
        if let Some(mount) = self.mount_of(&self.cwd) {
            let relative = self.cwd.strip_prefix(mount.root()).unwrap_or(Path::new(""));
            return format!("{}::/{}", mount.archive.display(), relative.display());
        }
        self.cwd.display().to_string()
    }

    /// Der Pfad, der für `path` angezeigt wird: beim Archiv-Mount das Archiv selbst.
    pub fn shown_path<'a>(&'a self, path: &'a Path) -> &'a Path {
        self.mount_of(path)
            .filter(|mount| mount.root() == path)
            .map_or(path, |mount| &mount.archive)
    }

    fn in_archive_mount(&self, path: &Path) -> bool {
        self.mount_of(path).is_some()
    }

    /// Zeigt die Liste gerade ein schreibgeschütztes Archiv?
    pub fn is_read_only(&self) -> bool {
        self.in_archive_mount(&self.cwd)
    }

    fn mount_archive(&mut self, archive: PathBuf) {
        let stamp = stamp_of(&archive);
        if let Some(mount) = self
            .archive_mounts
            .iter_mut()
            .find(|mount| mount.archive == archive && mount.stamp == stamp)
        {
            mount.parent.clone_from(&self.cwd);
            let root = mount.root().to_path_buf();
            self.change_dir(root, None);
            return;
        }
        let parent = self.cwd.clone();
        self.start_lookup("Archiv öffnen", move |reporter| Outcome::Mount {
            result: ArchiveDir::extract(&archive, &reporter.progress),
            archive,
            parent,
            stamp,
        });
    }

    /// Schließt das älteste nicht mehr benutzte Archiv, falls zu viele offen sind.
    fn make_room_for_mount(&mut self) -> bool {
        if self.archive_mounts.len() < MAX_MOUNTS {
            return true;
        }
        let unused = self.archive_mounts.iter().position(|mount| {
            let root = mount.root();
            let task_paths = self.background.iter().flat_map(|task| &task.reads);
            let clipboard_paths = self.clipboard.iter().flat_map(|clip| &clip.paths);
            !std::iter::once(&self.cwd)
                .chain(&self.tabs)
                .chain(&self.marks)
                .chain(task_paths)
                .chain(clipboard_paths)
                .any(|path| path.starts_with(root))
        });
        if let Some(index) = unused {
            self.archive_mounts.remove(index);
        }
        unused.is_some()
    }

    fn finish_mount(
        &mut self,
        archive: PathBuf,
        parent: PathBuf,
        stamp: Option<Stamp>,
        dir: ArchiveDir,
    ) {
        if !self.make_room_for_mount() {
            return self.fail(format!(
                "Es sind bereits {MAX_MOUNTS} Archive in Benutzung; bitte zuerst einen Tab schließen"
            ));
        }
        let root = dir.path().to_path_buf();
        let name = file_label(&archive);
        let still_here = self.cwd == parent && matches!(self.mode, Mode::Normal);
        self.archive_mounts.push(ArchiveMount {
            dir,
            archive,
            parent,
            stamp,
        });
        if still_here {
            self.change_dir(root, None);
            self.info(format!("Archiv geöffnet: {name} (schreibgeschützt)"));
        } else {
            self.info(format!("Archiv bereit: {name} (Enter öffnet es)"));
        }
    }

    fn current_name(&self) -> Option<String> {
        self.current().map(|entry| entry.name.clone())
    }

    /// Berechnet Liste und Vorschau neu und hält `keep` ausgewählt, falls vorhanden.
    fn rebuild_view(&mut self, keep: Option<String>) {
        self.rebuild_list(keep);
        self.update_preview();
    }

    fn rebuild_list(&mut self, keep: Option<String>) {
        self.sort_entries();
        let needle = self.filter.to_lowercase();
        self.visible = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, entry)| needle.is_empty() || entry.name.to_lowercase().contains(&needle))
            .map(|(index, _)| index)
            .collect();
        let last = self.visible.len().saturating_sub(1);
        self.selected = keep
            .and_then(|name| {
                self.visible
                    .iter()
                    .position(|&i| self.all.get(i).is_some_and(|e| e.name == name))
            })
            .unwrap_or_else(|| self.selected.min(last));
        self.clamp_scroll();
    }

    /// Übernimmt bekannte Statistiken und lässt fehlende im Hintergrund berechnen.
    fn apply_directory_stats(&mut self) {
        let mut missing = Vec::new();
        for entry in self
            .all
            .iter_mut()
            .filter(|entry| entry.is_dir && !entry.is_symlink)
        {
            let known = if self.stats_enabled {
                self.stats_cache.get(&entry.path)
            } else {
                Some(&None)
            };
            let stats = known.copied().unwrap_or_else(|| {
                missing.push(entry.path.clone());
                None
            });
            entry.size = stats.map_or(0, |(bytes, _)| bytes);
            entry.directory_items = stats.map(|(_, count)| count);
        }
        if missing.is_empty() {
            self.stats_worker = None;
        } else if !missing.iter().all(|path| self.stats_pending(path)) {
            self.stats_worker = Some(StatsWorker::start(missing));
        }
    }

    /// Wird die Größe dieses Ordners gerade berechnet?
    pub fn stats_pending(&self, path: &Path) -> bool {
        self.stats_worker
            .as_ref()
            .is_some_and(|worker| worker.pending.contains(path))
    }

    fn poll_stats(&mut self) -> bool {
        let Some(worker) = self.stats_worker.as_mut() else {
            return false;
        };
        let mut changed = false;
        loop {
            match worker.receiver.try_recv() {
                Ok((path, stats)) => {
                    worker.pending.remove(&path);
                    self.stats_cache.insert(path, stats);
                    changed = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // Auch nach einem Abbruch darf nichts endlos „berechnet“ werden.
                    for path in worker.pending.drain() {
                        self.stats_cache.insert(path, None);
                        changed = true;
                    }
                    break;
                }
            }
        }
        if changed {
            let keep = self.current_name();
            self.apply_directory_stats();
            self.rebuild_list(keep);
        }
        changed
    }

    fn toggle_directory_stats(&mut self) {
        self.stats_enabled = !self.stats_enabled;
        if !self.stats_enabled && self.sort_mode == SortMode::Size {
            self.sort_mode = SortMode::Name;
        }
        let keep = self.current_name();
        self.apply_directory_stats();
        self.rebuild_list(keep);
        self.info(if self.stats_enabled {
            "Ordnergrößen und Dateianzahlen werden im Hintergrund berechnet (R aktualisiert)"
        } else {
            "Ordnergrößen und Dateianzahlen deaktiviert"
        });
    }

    fn sort_entries(&mut self) {
        let mode = self.sort_mode;
        self.all.sort_by(|a, b| {
            let dirs = b.is_dir.cmp(&a.is_dir);
            if dirs != std::cmp::Ordering::Equal {
                return dirs;
            }
            let order = match mode {
                SortMode::Name => fs_ops::natural_cmp(&a.name, &b.name),
                SortMode::Size => b
                    .size
                    .cmp(&a.size)
                    .then_with(|| fs_ops::natural_cmp(&a.name, &b.name)),
                SortMode::Modified => b
                    .modified
                    .cmp(&a.modified)
                    .then_with(|| fs_ops::natural_cmp(&a.name, &b.name)),
            };
            order.then_with(|| a.name.cmp(&b.name))
        });
    }

    fn cycle_sort(&mut self) {
        self.sort_mode = match self.sort_mode {
            SortMode::Name => SortMode::Size,
            SortMode::Size => SortMode::Modified,
            SortMode::Modified => SortMode::Name,
        };
        let keep = self.current_name();
        if self.sort_mode == SortMode::Size && !self.stats_enabled {
            self.stats_enabled = true;
            self.apply_directory_stats();
        }
        self.rebuild_view(keep);
        self.info(match self.sort_mode {
            SortMode::Name => "Sortierung: Name",
            SortMode::Size => "Sortierung: Größe (größte zuerst)",
            SortMode::Modified => "Sortierung: Änderung (neueste zuerst)",
        });
    }

    fn toggle_favorite(&mut self) {
        let target = self
            .current()
            .filter(|entry| entry.is_dir)
            .map(|entry| entry.path.clone())
            .unwrap_or_else(|| self.cwd.clone());
        if self.in_archive_mount(&target) {
            return self.fail("Ordner in Archiven können keine Favoriten sein");
        }
        if target.as_os_str().as_bytes().contains(&b'\n') {
            return self.fail("Ordnernamen mit Zeilenumbruch können keine Favoriten sein");
        }
        if !self.favorites.remove(&target) {
            self.favorites.insert(target.clone());
        }
        match save_favorites(&self.favorites) {
            Ok(()) => self.info(if self.favorites.contains(&target) {
                format!("Favorit hinzugefügt: {}", file_label(&target))
            } else {
                format!("Favorit entfernt: {}", file_label(&target))
            }),
            Err(error) => self.fail(format!(
                "Favoriten konnten nicht gespeichert werden: {}",
                fs_ops::describe(&error)
            )),
        }
    }

    fn next_favorite(&mut self) {
        let mut favorites: Vec<PathBuf> = self
            .favorites
            .iter()
            .filter(|path| path.is_dir())
            .cloned()
            .collect();
        favorites.sort();
        if favorites.is_empty() {
            return self.info("Keine Favoriten gespeichert (f zum Hinzufügen)");
        }
        let next = favorites
            .iter()
            .position(|path| path == &self.cwd)
            .map_or(0, |i| (i + 1) % favorites.len());
        self.change_dir(favorites[next].clone(), None);
    }

    fn clamp_scroll(&mut self) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + self.rows {
            self.scroll = self.selected + 1 - self.rows;
        }
        self.scroll = self
            .scroll
            .min(self.visible.len().saturating_sub(self.rows));
    }

    fn update_preview(&mut self) {
        let Some(entry) = self.current().cloned() else {
            self.preview = Preview::None;
            self.preview_path = None;
            self.preview_worker = None;
            return;
        };
        let same = self.preview_path.as_ref() == Some(&entry.path);
        if !same {
            self.preview_scroll = 0;
            self.preview_path = Some(entry.path.clone());
        }
        let stamp = Some((entry.modified, entry.size));
        let unchanged = same && self.preview_stamp == stamp;
        self.preview_stamp = stamp;
        // Ein unverändertes Bild muss nicht bei jedem Neuladen neu dekodiert werden.
        if unchanged && matches!(self.preview, Preview::Image(_)) {
            return;
        }
        if Preview::is_slow(&entry) {
            // Beim Neuladen bleibt die bisherige Vorschau bis zur neuen stehen.
            if !same {
                self.preview = Preview::Loading;
            }
            let running = self
                .preview_worker
                .as_ref()
                .is_some_and(|worker| worker.path == entry.path);
            if !running {
                self.preview_worker = Some(PreviewWorker::start(entry, self.show_hidden));
            }
        } else {
            self.preview_worker = None;
            self.preview = Preview::load_entry(&entry, self.show_hidden, &Progress::default());
        }
    }

    fn poll_preview(&mut self) -> bool {
        let Some(worker) = &self.preview_worker else {
            return false;
        };
        self.preview = match worker.receiver.try_recv() {
            Ok(preview) => preview,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Preview::Error("Vorschau fehlgeschlagen".to_owned()),
        };
        self.preview_worker = None;
        true
    }

    fn scroll_preview(&mut self, down: bool) {
        self.preview_scroll = if down {
            let last = self.preview.len().saturating_sub(self.rows);
            (self.preview_scroll + PREVIEW_STEP).min(last)
        } else {
            self.preview_scroll.saturating_sub(PREVIEW_STEP)
        };
    }

    fn select(&mut self, index: usize) {
        let index = index.min(self.visible.len().saturating_sub(1));
        if index != self.selected {
            self.selected = index;
            self.clamp_scroll();
            self.update_preview();
        }
    }

    fn move_selection(&mut self, delta: isize) {
        self.select(self.selected.saturating_add_signed(delta));
    }

    fn info(&mut self, text: impl Into<String>) {
        self.message = Some(Message {
            text: text.into(),
            is_error: false,
        });
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.message = Some(Message {
            text: text.into(),
            is_error: true,
        });
    }

    // ---- Ordner wechseln und laden ----------------------------------------

    pub fn take_pending_navigation(&mut self) -> Option<PathBuf> {
        self.pending_navigation.take()
    }

    pub fn retry_navigation(&mut self, path: PathBuf) {
        self.change_dir(path, None);
    }

    /// Wechselt den Ordner; bei einem Fehler bleibt alles, wie es ist.
    fn change_dir(&mut self, path: PathBuf, select: Option<String>) -> bool {
        match fs_ops::read_dir(&path, self.show_hidden) {
            Ok(entries) => {
                self.cwd = path;
                self.watch_stamp = stamp_of(&self.cwd);
                self.search = None;
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.clone_from(&self.cwd);
                }
                self.all = entries;
                self.apply_directory_stats();
                self.filter.clear();
                self.selected = 0;
                self.scroll = 0;
                self.parent = self.read_parent();
                self.rebuild_view(select);
                true
            }
            Err(error) => {
                if error.kind() == io::ErrorKind::PermissionDenied {
                    self.fail(format!(
                        "{}: Zugriff verweigert – sudo-Passwort erforderlich",
                        file_label(&path)
                    ));
                    self.pending_navigation = Some(path);
                } else {
                    self.fail(format!(
                        "{}: {}",
                        file_label(&path),
                        fs_ops::describe(&error)
                    ));
                }
                false
            }
        }
    }

    /// Liest den aktuellen Ordner neu ein; `select` oder sonst die bisherige Auswahl bleibt markiert.
    fn reload(&mut self, select: Option<String>) {
        let keep = select.or_else(|| self.current_name());
        if let Some(search) = self.search.clone() {
            if self.lookup.is_none() {
                self.start_search(search, keep);
            }
            return;
        }
        match fs_ops::read_dir(&self.cwd, self.show_hidden) {
            Ok(entries) => {
                self.watch_stamp = stamp_of(&self.cwd);
                self.all = entries;
                self.apply_directory_stats();
                self.parent = self.read_parent();
                let cwd = &self.cwd;
                self.marks.retain(|path| {
                    path.parent() != Some(cwd.as_path())
                        || !matches!(
                            std::fs::symlink_metadata(path),
                            Err(error) if error.kind() == io::ErrorKind::NotFound
                        )
                });
                self.rebuild_view(keep);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let gone = file_label(&self.cwd);
                if self.change_dir(nearest_directory(&self.cwd), None) {
                    self.fail(format!("„{gone}“ existiert nicht mehr"));
                }
            }
            Err(error) => self.fail(format!(
                "{}: {}",
                file_label(&self.cwd),
                fs_ops::describe(&error)
            )),
        }
    }

    /// Lädt neu und verwirft dabei die gespeicherten Ordnergrößen dieser Ansicht.
    fn refresh(&mut self) {
        for entry in &self.all {
            self.stats_cache.remove(&entry.path);
        }
        self.stats_worker = None;
        self.reload(None);
    }

    fn new_tab(&mut self) {
        self.tabs.push(self.cwd.clone());
        self.active_tab = self.tabs.len() - 1;
        self.info(format!("Tab {} geöffnet", self.active_tab + 1));
    }

    fn next_tab(&mut self) {
        if self.tabs.len() < 2 {
            return;
        }
        self.active_tab = (self.active_tab + 1) % self.tabs.len();
        self.show_active_tab();
    }

    fn close_tab(&mut self) {
        if self.tabs.len() == 1 {
            return self.info("Mindestens ein Tab bleibt geöffnet");
        }
        self.tabs.remove(self.active_tab);
        self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        self.show_active_tab();
    }

    fn show_active_tab(&mut self) {
        let path = nearest_directory(&self.tabs[self.active_tab]);
        if self.change_dir(path, None) {
            self.info(format!("Tab {}/{}", self.active_tab + 1, self.tabs.len()));
        } else {
            // Der Tab zeigt weiterhin den bisherigen Ordner, also gehört ihm dieser.
            self.tabs[self.active_tab].clone_from(&self.cwd);
        }
    }

    fn go_up(&mut self) {
        let shown = self.shown_path(&self.cwd);
        let name = file_label(shown);
        let parent = match self.mount_of(&self.cwd) {
            Some(mount) if mount.root() == self.cwd => Some(mount.parent.clone()),
            _ => self.cwd.parent().map(Path::to_path_buf),
        };
        if let Some(parent) = parent {
            self.change_dir(parent, Some(name));
        }
    }

    fn go_home(&mut self) {
        match self.home.clone() {
            Some(home) => {
                self.change_dir(home, None);
            }
            None => self.fail("HOME ist nicht gesetzt"),
        }
    }

    fn start_search(&mut self, search: Search, keep: Option<String>) {
        if search.query.trim().is_empty() {
            return self.fail("Bitte einen Suchbegriff eingeben");
        }
        let root = self.cwd.clone();
        let label = match search.kind {
            SearchKind::Content => "Inhaltssuche",
            SearchKind::Names => "Namenssuche",
        };
        self.start_lookup(label, move |reporter| Outcome::Search {
            result: match search.kind {
                SearchKind::Content => {
                    fs_ops::search_content(&root, &search.query, &reporter.progress).map(
                        |entries| NameHits {
                            entries,
                            ..NameHits::default()
                        },
                    )
                }
                SearchKind::Names => fs_ops::search_names(&root, &search.query, &reporter.progress),
            },
            root,
            search,
            keep,
        });
    }

    fn finish_search(&mut self, search: Search, keep: Option<String>, hits: NameHits) {
        let count = hits.entries.len();
        self.all = hits.entries;
        self.apply_directory_stats();
        if self.search.as_ref() != Some(&search) {
            self.filter.clear();
        }
        let query = &search.query;
        self.info(match search.kind {
            SearchKind::Content => format!(
                "{count} Treffer in Dateien für „{query}“ (Ctrl-F für neue Suche, Esc zurück)"
            ),
            // Das Wichtige zuerst: Auf 80 Spalten wird das Ende abgeschnitten.
            SearchKind::Names => {
                let mut text = if hits.limited {
                    format!("Nur die ersten {count} Treffer")
                } else {
                    format!("{count} Treffer")
                };
                match hits.skipped {
                    0 => {}
                    1 => text.push_str(" · 1 Ordner nicht lesbar"),
                    skipped => text.push_str(&format!(" · {skipped} Ordner nicht lesbar")),
                }
                format!("{text} · Name enthält „{query}“ (Esc zurück)")
            }
        });
        self.search = Some(search);
        self.rebuild_view(keep);
    }

    /// Springt zu einem absoluten oder relativ zum aktuellen Ordner angegebenen Pfad.
    /// Bei einer Datei wird ihr Elternordner geöffnet und die Datei ausgewählt.
    fn apply_goto(&mut self, value: &str) {
        let requested = if value == "~" {
            self.home.clone().unwrap_or_else(|| PathBuf::from(value))
        } else if let Some(rest) = value.strip_prefix("~/") {
            self.home
                .as_ref()
                .map_or_else(|| PathBuf::from(value), |home| home.join(rest))
        } else {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                self.cwd.join(path)
            }
        };
        let path = match requested.canonicalize() {
            Ok(path) => path,
            Err(error) => {
                return self.fail(format!(
                    "{}: {}",
                    requested.display(),
                    fs_ops::describe(&error)
                ));
            }
        };
        if path.is_dir() {
            self.change_dir(path, None);
        } else if path.is_file() {
            let Some(parent) = path.parent().map(Path::to_path_buf) else {
                return;
            };
            let name = file_label(&path);
            self.change_dir(parent, Some(name));
        } else {
            self.fail(format!(
                "Kein Ordner oder reguläre Datei: {}",
                path.display()
            ));
        }
    }

    /// Öffnet Ordner und Archive; liefert sonst den Pfad der ausgewählten Datei.
    fn enter_current(&mut self) -> Option<PathBuf> {
        let entry = self.current()?;
        let (path, is_dir) = (entry.path.clone(), entry.is_dir);
        if is_dir {
            self.change_dir(path, None);
            None
        } else if fs_ops::archive_kind(&path).is_some() {
            self.mount_archive(path);
            None
        } else {
            Some(path)
        }
    }

    fn open_current(&mut self) -> Action {
        let Some(path) = self.enter_current() else {
            return Action::Continue;
        };
        if !is_text_file(&path) {
            self.open_with_default(&path);
            Action::Continue
        } else if self.in_archive_mount(&path) {
            Action::View(path)
        } else if needs_elevation(&path) {
            Action::EditAsRoot(path)
        } else {
            Action::Edit(path)
        }
    }

    fn open_with_default(&mut self, path: &Path) {
        let name = file_label(path);
        match fs_ops::open_detached(path) {
            Ok(()) => self.info(format!("Geöffnet: {name}")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.fail("xdg-open ist nicht installiert");
            }
            Err(error) => self.fail(format!("{name}: {}", fs_ops::describe(&error))),
        }
    }

    pub fn privilege_result(&mut self, enabled: bool) {
        if enabled {
            self.info("Admin-Sitzung aktiv · sudo-Ticket wird im Hintergrund erneuert");
        }
    }

    pub fn privilege_error(&mut self, error: &io::Error) {
        self.fail(format!(
            "Admin-Sitzung nicht aktiviert: {}",
            fs_ops::describe(error)
        ));
    }

    pub fn external_error(&mut self, error: &io::Error) {
        self.fail(format!("Externe Anwendung: {}", fs_ops::describe(error)));
    }

    pub fn refresh_after_external(&mut self) {
        self.reload(None);
    }

    // ---- Tasten ------------------------------------------------------------

    pub fn handle_key(&mut self, key: Key) -> Action {
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => return self.handle_normal(key),
            Mode::Input(input) => self.handle_input(input, key),
            Mode::Confirm(confirm) => {
                let confirmed = matches!(key, Key::Char('j' | 'J' | 'y' | 'Y'));
                match confirm {
                    Confirm::Quit if confirmed || key == Key::Ctrl('c') => return Action::Quit,
                    Confirm::Delete {
                        permanent, paths, ..
                    } if confirmed => self.run_delete(paths, permanent),
                    Confirm::Undo(_) if confirmed => self.run_undo(),
                    _ => {}
                }
            }
            Mode::Conflict(dialog) => self.handle_conflict(dialog, key),
            Mode::Menu(menu) => return self.handle_menu(menu, key),
            Mode::Intro(mut intro) => {
                if intro.handle(key) {
                    self.mode = Mode::Intro(intro);
                } else {
                    self.finish_intro();
                }
            }
        }
        Action::Continue
    }

    /// Fügt aus dem Terminal eingefügten Text in ein offenes Eingabefeld ein. Außerhalb
    /// davon wird er verworfen, statt seine Zeichen als Tastenkürzel auszuführen.
    pub fn handle_paste(&mut self, text: &str) {
        let Mode::Input(input) = &mut self.mode else {
            return self.info("Text lässt sich nur in Eingabefelder einfügen");
        };
        for c in text.lines().next().unwrap_or_default().chars() {
            if !c.is_control() {
                input.edit(Key::Char(c));
            }
        }
        if input.kind == InputKind::Filter {
            let filter = input.value();
            self.set_filter(filter);
        }
    }

    fn handle_normal(&mut self, key: Key) -> Action {
        self.message = None;
        let page = self.rows.saturating_sub(1).max(1).cast_signed();
        let half = (self.rows / 2).max(1).cast_signed();
        match key {
            Key::Char('q') | Key::Ctrl('c') if self.background.is_some() => {
                self.mode = Mode::Confirm(Confirm::Quit);
            }
            Key::Char('q') | Key::Ctrl('c') => return Action::Quit,
            Key::Char('!') => return Action::Authenticate,
            Key::Up | Key::Char('k') => self.move_selection(-1),
            Key::Down | Key::Char('j') => self.move_selection(1),
            Key::PageUp => self.move_selection(-page),
            Key::PageDown => self.move_selection(page),
            Key::Ctrl('u') => self.move_selection(-half),
            Key::Ctrl('d') => self.move_selection(half),
            Key::Home | Key::Char('g') => self.select(0),
            Key::End | Key::Char('G') => self.select(usize::MAX),
            Key::Left | Key::Char('h') | Key::Backspace => self.go_up(),
            Key::Right | Key::Char('l') => {
                if let Some(path) = self.enter_current() {
                    self.open_with_default(&path);
                }
            }
            Key::Char('J') => self.scroll_preview(true),
            Key::Char('K') => self.scroll_preview(false),
            Key::Char('u') => self.ask_undo(),
            Key::Enter => return self.open_current(),
            Key::Char('e') => self.extract_current_archive(),
            Key::Char('z') => self.start_archive_create(),
            Key::Char('A') => self.add_selected_to_archive(),
            Key::Char('~') => self.go_home(),
            Key::Char('f') => self.toggle_favorite(),
            Key::Char('F') => self.next_favorite(),
            Key::Char('s') => self.cycle_sort(),
            Key::Char('i') => self.toggle_directory_stats(),
            Key::Ctrl('f') => {
                self.mode = Mode::Input(Input::new(InputKind::Search(SearchKind::Content), ""))
            }
            Key::Ctrl('p') => {
                self.mode = Mode::Input(Input::new(InputKind::Search(SearchKind::Names), ""));
            }
            Key::Ctrl('t') => self.new_tab(),
            Key::Ctrl('w') => self.close_tab(),
            Key::Tab => self.next_tab(),
            Key::Char(':') => {
                self.mode = Mode::Input(Input::new(InputKind::GoTo, &self.cwd.to_string_lossy()))
            }
            Key::Char('.') => {
                self.show_hidden = !self.show_hidden;
                self.reload(None);
                self.info(if self.show_hidden {
                    "Versteckte Dateien sichtbar"
                } else {
                    "Versteckte Dateien ausgeblendet"
                });
            }
            Key::F(5) | Key::Char('R') => self.refresh(),
            Key::Char(' ') => self.toggle_mark(),
            Key::Char('a') => self.toggle_mark_all(),
            Key::Char('y') => self.yank(false),
            Key::Char('x') => self.yank(true),
            Key::Char('p') => self.paste(),
            Key::Char('d') | Key::Delete => self.ask_delete(false),
            Key::Char('D') => self.ask_delete(true),
            Key::Char('r') | Key::F(2) if self.marks.len() > 1 => return self.start_bulk_rename(),
            Key::Char('r') | Key::F(2) => self.start_rename(),
            Key::Char('m') => self.start_permissions(),
            Key::Ctrl('x') => self.cancel_background(),
            Key::Char('n') => self.mode = Mode::Input(Input::new(InputKind::NewFile, "")),
            Key::Char('N') => self.mode = Mode::Input(Input::new(InputKind::NewDir, "")),
            Key::Char('/') => self.mode = Mode::Input(Input::new(InputKind::Filter, &self.filter)),
            Key::Char('?') | Key::F(1) => self.mode = Mode::Menu(Menu::default()),
            Key::Esc => self.cancel(),
            Key::Char(c) => self.info(format!(
                "Die Taste „{c}“ hat hier keine Aufgabe – ? zeigt alle Befehle"
            )),
            _ => {}
        }
        Action::Continue
    }

    fn handle_menu(&mut self, mut menu: Menu, key: Key) -> Action {
        match key {
            Key::Esc | Key::Ctrl('c') | Key::F(1) | Key::Char('?') => return Action::Continue,
            Key::Enter => {
                if let Some(command) = menu.commands().get(menu.selected) {
                    return match command.run {
                        Run::Press(key) => self.handle_normal(key),
                        Run::Intro => {
                            self.mode = Mode::Intro(Intro::new());
                            Action::Continue
                        }
                    };
                }
            }
            _ => menu.edit(key, self.rows.saturating_sub(4).max(1)),
        }
        self.mode = Mode::Menu(menu);
        Action::Continue
    }

    /// Zeigt die Einführung, solange `marker` noch nicht existiert.
    pub fn welcome(&mut self, marker: Option<PathBuf>) {
        // Ohne Ablageort käme sie bei jedem Start wieder.
        if marker.as_deref().is_some_and(|path| !fs_ops::exists(path)) {
            self.mode = Mode::Intro(Intro::new());
            self.intro_marker = marker;
        }
    }

    fn finish_intro(&mut self) {
        if let Some(marker) = self.intro_marker.take() {
            // Scheitert das Merken, erscheint die Einführung nur noch einmal.
            let _ = marker
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&marker, "gesehen\n"));
        }
        self.info("Viel Freude mit Lumen! ? zeigt jederzeit alle Befehle");
    }

    /// Esc im Normalmodus hebt der Reihe nach Filter, Markierung und Zwischenablage auf.
    fn cancel(&mut self) {
        if self.search.take().is_some() {
            self.reload(None);
        } else if !self.filter.is_empty() {
            self.set_filter(String::new());
        } else if !self.marks.is_empty() {
            self.marks.clear();
        } else {
            self.clipboard = None;
        }
    }

    fn set_filter(&mut self, filter: String) {
        let keep = self.current_name();
        self.filter = filter;
        self.rebuild_view(keep);
    }

    // ---- Eingabefeld ---------------------------------------------------------

    fn handle_input(&mut self, mut input: Input, key: Key) {
        match key {
            Key::Esc | Key::Ctrl('c') => {
                if input.kind == InputKind::Filter {
                    self.set_filter(String::new());
                }
            }
            Key::Enter => self.submit(&input),
            _ => {
                input.edit(key);
                if input.kind == InputKind::Filter {
                    self.set_filter(input.value());
                }
                self.mode = Mode::Input(input);
            }
        }
    }

    fn submit(&mut self, input: &Input) {
        let name = input.value();
        match &input.kind {
            InputKind::Filter => {}
            InputKind::GoTo => self.apply_goto(&name),
            InputKind::Search(kind) => {
                let kind = *kind;
                self.start_search(Search { kind, query: name }, None);
            }
            InputKind::ArchiveCreate(paths) => self.apply_create_archive(&name, paths.clone()),
            InputKind::Rename(old) => self.apply_rename(old, &name),
            InputKind::NewFile => self.apply_create(&name, false),
            InputKind::NewDir => self.apply_create(&name, true),
            InputKind::Permissions(path) => self.apply_permissions(path, &name),
        }
    }

    fn start_rename(&mut self) {
        let Some(entry) = self.current() else { return };
        let input = Input::new(
            InputKind::Rename(entry.path.clone()),
            &file_label(&entry.path),
        );
        self.mode = Mode::Input(input);
    }

    /// Legt die Namen aller markierten Einträge zum Bearbeiten in eine Liste.
    fn start_bulk_rename(&mut self) -> Action {
        if self.background.is_some() {
            self.fail("Es läuft bereits eine Dateioperation");
            return Action::Continue;
        }
        let mut paths = self.targets();
        if paths.iter().any(|path| self.in_archive_mount(path)) {
            self.fail("Archive sind schreibgeschützt");
            return Action::Continue;
        }
        // Reihenfolge wie angezeigt; Markierungen aus anderen Ordnern folgen danach.
        let shown: HashMap<&Path, usize> = (0..self.len())
            .filter_map(|index| Some((self.entry_at(index)?.path.as_path(), index)))
            .collect();
        paths.sort_by_key(|path| shown.get(path.as_path()).copied().unwrap_or(usize::MAX));
        match BulkRename::create(paths) {
            Ok(bulk) => {
                let list = bulk.list();
                self.bulk_rename = Some(bulk);
                Action::EditNames(list)
            }
            Err(reason) => {
                self.fail(reason);
                Action::Continue
            }
        }
    }

    /// Übernimmt die bearbeitete Namensliste, nachdem der Editor beendet wurde.
    pub fn finish_bulk_rename(&mut self, edited: io::Result<()>) {
        let Some(bulk) = self.bulk_rename.take() else {
            return;
        };
        if let Err(error) = edited {
            return self.external_error(&error);
        }
        let plan = bulk
            .read_names()
            .and_then(|names| Ok((fs_ops::plan_renames(&bulk.paths, &names)?, names)));
        let (steps, names) = match plan {
            Ok(plan) => plan,
            Err(reason) => return self.fail(format!("Nichts umbenannt – {reason}")),
        };
        if steps.is_empty() {
            return self.info("Keine Namen geändert");
        }
        let changed: Vec<(PathBuf, String)> = bulk
            .paths
            .into_iter()
            .zip(names)
            .filter(|(path, name)| path.file_name() != Some(name.as_ref()))
            .collect();
        let count = changed.len();
        self.start_background("Umbenennen", count, Vec::new(), move |reporter| {
            let mut outcome = FilesOutcome {
                verb: "umbenannt",
                ..FilesOutcome::default()
            };
            match fs_ops::rename_all(&steps, &reporter.progress) {
                Ok(()) => {
                    outcome.done = count;
                    outcome.select = changed.first().and_then(|(path, name)| {
                        Some((path.parent()?.to_path_buf(), name.clone()))
                    });
                    outcome.unmark = changed.into_iter().map(|(path, _)| path).collect();
                    outcome.undo = Some(UndoEntry {
                        label: format!("Umbenennen: {}", count_label(count)),
                        count,
                        items: vec![UndoItem::Renamed(steps)],
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    outcome.cancelled = true;
                }
                Err(error) => outcome.error = Some(fs_ops::describe(&error)),
            }
            Outcome::Files(outcome)
        });
    }

    fn start_permissions(&mut self) {
        let Some(entry) = self.current() else { return };
        if entry.is_symlink {
            return self.fail("Berechtigungen eines Symlinks werden nicht geändert");
        }
        self.mode = Mode::Input(Input::new(
            InputKind::Permissions(entry.path.clone()),
            &format!("{:04o}", entry.mode & 0o7777),
        ));
    }

    fn apply_permissions(&mut self, path: &Path, value: &str) {
        if self.in_archive_mount(path) {
            return self.fail("Archive sind schreibgeschützt");
        }
        let mode = match u32::from_str_radix(value.trim(), 8) {
            Ok(mode) if mode <= 0o7777 => mode,
            _ => {
                return self
                    .fail("Ungültiger Modus; erwartet wird eine Oktalzahl wie 0644 oder 0755");
            }
        };
        match fs_ops::set_mode(path, mode) {
            Ok(()) => {
                self.reload(None);
                self.info(format!("Berechtigungen auf {mode:04o} gesetzt"));
            }
            Err(error) => self.fail(format!("Berechtigungen: {}", fs_ops::describe(&error))),
        }
    }

    fn apply_rename(&mut self, old: &Path, name: &str) {
        if self.in_archive_mount(old) {
            return self.fail("Archive sind schreibgeschützt");
        }
        if let Err(reason) = fs_ops::validate_name(name) {
            return self.fail(reason);
        }
        if old
            .file_name()
            .is_some_and(|current| current.to_string_lossy() == name)
        {
            return;
        }
        let new = old.with_file_name(name);
        match fs_ops::rename(old, &new) {
            Ok(()) => {
                self.marks.remove(old);
                self.push_undo(UndoEntry {
                    label: format!("Umbenennen in „{name}“"),
                    count: 1,
                    items: vec![UndoItem::Moved {
                        from: old.to_path_buf(),
                        to: new,
                    }],
                });
                self.filter.clear();
                self.reload(Some(name.to_owned()));
                self.info(format!("Umbenannt in „{name}“"));
            }
            Err(error) => self.fail(format!("{}: {}", file_label(old), fs_ops::describe(&error))),
        }
    }

    fn apply_create(&mut self, name: &str, is_dir: bool) {
        if self.in_archive_mount(&self.cwd) {
            return self.fail("Archive sind schreibgeschützt");
        }
        if let Err(reason) = fs_ops::validate_name(name) {
            return self.fail(reason);
        }
        let path = self.cwd.join(name);
        let result = if is_dir {
            fs_ops::create_dir(&path)
        } else {
            fs_ops::create_file(&path)
        };
        match result {
            Ok(()) => {
                self.filter.clear();
                self.reload(Some(name.to_owned()));
                self.info(format!("„{name}“ angelegt"));
            }
            Err(error) => self.fail(format!("{name}: {}", fs_ops::describe(&error))),
        }
    }

    fn extract_current_archive(&mut self) {
        if self.in_archive_mount(&self.cwd) {
            return self.fail("Archive sind schreibgeschützt");
        }
        let Some(path) = self.current().map(|entry| entry.path.clone()) else {
            return;
        };
        if fs_ops::archive_kind(&path).is_none() {
            return self.info("Bitte zuerst ein TAR- oder ZIP-Archiv auswählen");
        }
        let destination = self.cwd.clone();
        self.start_background("Entpacken", 1, vec![path.clone()], move |reporter| {
            Outcome::Archive {
                result: fs_ops::extract_archive(&path, &destination, &reporter.progress),
                archive: path,
                select: None,
                verb: "Archiv entpackt",
                clear_marks: false,
            }
        });
    }

    fn add_selected_to_archive(&mut self) {
        if self.in_archive_mount(&self.cwd) {
            return self.fail("Archive sind schreibgeschützt");
        }
        let targets = self.targets();
        let archives: Vec<PathBuf> = targets
            .iter()
            .filter(|path| fs_ops::archive_kind(path).is_some())
            .cloned()
            .collect();
        if archives.len() != 1 {
            return self.fail("Markiere genau ein Archiv und die hinzuzufügenden Einträge");
        }
        let archive = archives[0].clone();
        if archive.parent() != Some(self.cwd.as_path()) {
            return self.fail("Das Archiv muss im aktuellen Ordner liegen");
        }
        let sources: Vec<PathBuf> = targets
            .into_iter()
            .filter(|path| path != &archive && path.parent() == Some(self.cwd.as_path()))
            .collect();
        if sources.is_empty() {
            return self.fail("Keine zusätzlichen Einträge markiert");
        }
        let directory = self.cwd.clone();
        self.start_background("Archivieren", 1, sources.clone(), move |reporter| {
            Outcome::Archive {
                result: fs_ops::add_to_archive(&archive, &directory, &sources, &reporter.progress),
                select: Some((directory, file_label(&archive))),
                archive,
                verb: "Einträge zum Archiv hinzugefügt",
                clear_marks: true,
            }
        });
    }

    fn start_archive_create(&mut self) {
        if self.in_archive_mount(&self.cwd) {
            return self.fail("Archive sind schreibgeschützt");
        }
        let paths: Vec<PathBuf> = self
            .targets()
            .into_iter()
            .filter(|path| path.parent() == Some(self.cwd.as_path()))
            .collect();
        if paths.is_empty() {
            return self.fail("Keine Einträge aus dem aktuellen Ordner ausgewählt");
        }
        self.mode = Mode::Input(Input::new(
            InputKind::ArchiveCreate(paths),
            "archive.tar.gz",
        ));
    }

    fn apply_create_archive(&mut self, name: &str, paths: Vec<PathBuf>) {
        if let Err(reason) = fs_ops::validate_name(name) {
            return self.fail(reason);
        }
        let Some(directory) = paths
            .first()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
        else {
            return;
        };
        let archive = directory.join(name);
        self.start_background("Archivieren", 1, paths.clone(), move |reporter| {
            Outcome::Archive {
                result: fs_ops::create_archive(&archive, &directory, &paths, &reporter.progress),
                select: Some((directory, file_label(&archive))),
                archive,
                verb: "Archiv erstellt",
                clear_marks: true,
            }
        });
    }

    // ---- Markieren, Kopieren, Löschen ---------------------------------------

    /// Markierte Einträge, sonst der aktuelle.
    fn targets(&self) -> Vec<PathBuf> {
        if self.marks.is_empty() {
            self.current()
                .map(|entry| vec![entry.path.clone()])
                .unwrap_or_default()
        } else {
            let mut paths: Vec<PathBuf> = self.marks.iter().cloned().collect();
            paths.sort();
            paths
        }
    }

    fn toggle_mark(&mut self) {
        let Some(path) = self.current().map(|entry| entry.path.clone()) else {
            return;
        };
        if !self.marks.remove(&path) {
            self.marks.insert(path);
        }
        self.move_selection(1);
    }

    fn toggle_mark_all(&mut self) {
        let paths: Vec<PathBuf> = (0..self.len())
            .filter_map(|i| self.entry_at(i))
            .map(|e| e.path.clone())
            .collect();
        if paths.iter().all(|path| self.marks.contains(path)) {
            for path in &paths {
                self.marks.remove(path);
            }
        } else {
            self.marks.extend(paths);
        }
    }

    fn yank(&mut self, cut: bool) {
        let paths = self.targets();
        if cut && paths.iter().any(|path| self.in_archive_mount(path)) {
            return self
                .fail("Einträge aus Archiven können nur kopiert, nicht ausgeschnitten werden");
        }
        if paths.is_empty() {
            return;
        }
        let count = count_label(paths.len());
        self.clipboard = Some(Clipboard { paths, cut });
        self.marks.clear();
        self.info(if cut {
            format!("{count} ausgeschnitten · p verschiebt in den geöffneten Ordner")
        } else {
            format!("{count} gemerkt · p fügt die Kopie im geöffneten Ordner ein")
        });
    }

    fn paste(&mut self) {
        if self.in_archive_mount(&self.cwd) {
            return self.fail("Einfügen in Archive ist nicht möglich (schreibgeschützt)");
        }
        if self.background.is_some() {
            return self.fail("Es läuft bereits eine Dateioperation");
        }
        let Some(clipboard) = self.clipboard.as_ref() else {
            return self.info("Zwischenablage ist leer");
        };
        let paths = clipboard.paths.clone();
        let cut = clipboard.cut;
        let destination = self.cwd.clone();
        let taken = fs_ops::names_in(&destination).unwrap_or_default();
        let mut same: HashMap<PathBuf, bool> = HashMap::new();
        let mut claimed = HashSet::new();
        let mut items = Vec::with_capacity(paths.len());
        let mut conflicts = Vec::new();
        for src in paths {
            let (Some(parent), Some(name)) = (src.parent(), src.file_name()) else {
                continue;
            };
            let name = name.to_os_string();
            let in_place = *same
                .entry(parent.to_path_buf())
                .or_insert_with(|| fs_ops::same_directory(parent, &destination));
            let action = if in_place && cut {
                PasteAction::Stay
            } else if in_place {
                PasteAction::Resolved(Resolution::Rename)
            } else {
                // Auch zwei Quellen aus verschiedenen Ordnern können gleich heißen.
                if taken.contains(&name)
                    || !claimed.insert(name.clone())
                    || fs_ops::exists(&destination.join(&name))
                {
                    conflicts.push(items.len());
                }
                PasteAction::New
            };
            items.push(PasteItem { src, name, action });
        }
        if conflicts.is_empty() {
            return self.start_paste(destination, cut, items);
        }
        self.ask_conflict(Box::new(ConflictDialog {
            destination,
            cut,
            items,
            conflicts,
            position: 0,
            name: String::new(),
            existing: None,
            incoming: None,
        }));
    }

    /// Zeigt den nächsten Konflikt an oder fügt ein, wenn alle geklärt sind.
    fn ask_conflict(&mut self, mut dialog: Box<ConflictDialog>) {
        let Some(item) = dialog
            .conflicts
            .get(dialog.position)
            .and_then(|&index| dialog.items.get(index))
        else {
            return self.start_paste(dialog.destination, dialog.cut, dialog.items);
        };
        let target = dialog.destination.join(&item.name);
        let name = item.name.to_string_lossy().into_owned();
        let incoming = Entry::at(&item.src);
        // In geschützten Ordnern kennt nur die Auflistung den Eintrag.
        let existing = Entry::at(&target)
            .or_else(|| self.all.iter().find(|entry| entry.path == target).cloned());
        dialog.name = name;
        dialog.incoming = incoming;
        dialog.existing = existing;
        self.mode = Mode::Conflict(dialog);
    }

    fn handle_conflict(&mut self, mut dialog: Box<ConflictDialog>, key: Key) {
        let resolution = match key {
            Key::Char('s' | 'S') => Resolution::Skip,
            Key::Char('u' | 'U') => Resolution::Rename,
            Key::Char('e' | 'E') => Resolution::Replace,
            Key::Esc | Key::Ctrl('c') => return self.info("Einfügen abgebrochen, nichts geändert"),
            _ => {
                self.mode = Mode::Conflict(dialog);
                return;
            }
        };
        let all = matches!(key, Key::Char(c) if c.is_uppercase());
        dialog.resolve(resolution, all);
        self.ask_conflict(dialog);
    }

    fn start_paste(&mut self, destination: PathBuf, cut: bool, items: Vec<PasteItem>) {
        if self.background.is_some() {
            return self.fail("Es läuft bereits eine Dateioperation");
        }
        if cut {
            // Nicht verschobene Einträge kommen am Ende zurück.
            self.clipboard = None;
        }
        let paths: Vec<PathBuf> = items.iter().map(|item| item.src.clone()).collect();
        let from_archive: HashSet<PathBuf> = paths
            .iter()
            .filter(|path| self.in_archive_mount(path))
            .cloned()
            .collect();
        let label = if cut { "Verschieben" } else { "Kopieren" };
        self.start_background(label, paths.len(), paths, move |reporter| {
            let mut select = None;
            let mut undo = Vec::new();
            let mut skipped = 0;
            let mut taken = fs_ops::names_in(&destination).unwrap_or_default();
            let reserved: HashSet<OsString> = items.iter().map(|item| item.name.clone()).collect();
            let batch = reporter.process(
                &items,
                |item| &item.src,
                |PasteItem { src, name, action }, progress| {
                    let plain = destination.join(name);
                    let dest = match action {
                        PasteAction::Stay => return Ok(false),
                        PasteAction::Resolved(Resolution::Skip) => {
                            skipped += 1;
                            return Ok(false);
                        }
                        PasteAction::Resolved(Resolution::Rename) => {
                            let is_dir =
                                std::fs::symlink_metadata(src).is_ok_and(|meta| meta.is_dir());
                            fs_ops::unique_path(&destination, name, is_dir, &taken, &reserved)
                        }
                        // Entstand das Ziel erst nach der Rückfrage, bleibt es unangetastet.
                        PasteAction::New if fs_ops::exists(&plain) => {
                            return Err(io::ErrorKind::AlreadyExists.into());
                        }
                        PasteAction::New | PasteAction::Resolved(Resolution::Replace) => plain,
                    };
                    let replace = *action == PasteAction::Resolved(Resolution::Replace);
                    place(src, &dest, cut, replace, &mut undo, progress)?;
                    taken.extend(dest.file_name().map(OsString::from));
                    select = Some((destination.clone(), file_label(&dest)));
                    if from_archive.contains(src) {
                        fs_ops::add_owner_write(&dest)?;
                    }
                    Ok(true)
                },
            );
            // Reine Kopien bleiben wie bisher außerhalb der Historie. Wurde etwas
            // ersetzt, gehört der ganze Vorgang zusammen.
            if !undo.iter().any(|item| matches!(item, UndoItem::Trashed(_))) {
                undo.retain(|item| !matches!(item, UndoItem::Copied(_)));
            }
            let pasted = undo
                .iter()
                .filter(|item| !matches!(item, UndoItem::Trashed(_)))
                .count();
            Outcome::Files(FilesOutcome {
                done: batch.done,
                skipped,
                cancelled: batch.cancelled,
                error: batch.error,
                verb: if cut { "verschoben" } else { "eingefügt" },
                select,
                clipboard_rest: if cut {
                    batch.rest.iter().map(|&i| items[i].src.clone()).collect()
                } else {
                    Vec::new()
                },
                unmark: Vec::new(),
                undo: UndoEntry::new(if cut { "Verschieben" } else { "Einfügen" }, pasted, undo),
            })
        });
    }

    // ---- Hintergrundaufgaben ---------------------------------------------------

    /// Startet eine verändernde Operation, sofern nicht schon eine läuft.
    fn start_background(
        &mut self,
        label: &'static str,
        total: usize,
        reads: Vec<PathBuf>,
        work: impl FnOnce(&Reporter) -> Outcome + Send + 'static,
    ) {
        if self.background.is_some() {
            return self.fail("Es läuft bereits eine Dateioperation");
        }
        self.background = Some(Task::start(label, total, reads, work));
    }

    /// Startet eine lesende Aufgabe; sie darf neben einer Dateioperation laufen.
    fn start_lookup(
        &mut self,
        label: &'static str,
        work: impl FnOnce(&Reporter) -> Outcome + Send + 'static,
    ) {
        if self.lookup.is_some() {
            return self.fail("Suche oder Archiv wird noch geladen (Ctrl-X bricht ab)");
        }
        self.lookup = Some(Task::start(label, 1, Vec::new(), work));
    }

    fn cancel_background(&mut self) {
        let mut any = false;
        for task in self.background.iter().chain(&self.lookup) {
            task.progress.cancel();
            any = true;
        }
        self.info(if any {
            "Abbruch angefordert …"
        } else {
            "Es läuft keine Operation"
        });
    }

    /// Läuft noch eine Operation, die Dateien verändert?
    pub fn has_running_operation(&self) -> bool {
        self.background.is_some()
    }

    pub fn background_progress(&self) -> Option<String> {
        let texts: Vec<String> = self
            .background
            .iter()
            .chain(&self.lookup)
            .map(Task::describe)
            .collect();
        (!texts.is_empty()).then(|| texts.join("  ·  "))
    }

    /// Prüft den aktuellen Ordner periodisch auf externe Änderungen.
    pub fn check_external_changes(&mut self) -> bool {
        if self.watch_check.elapsed() < Duration::from_millis(750) {
            return false;
        }
        self.watch_check = Instant::now();
        // Eine Trefferliste wird nicht bei jeder Änderung neu gesucht.
        if self.search.is_some() {
            return false;
        }
        let stamp = stamp_of(&self.cwd);
        if stamp == self.watch_stamp {
            return false;
        }
        self.watch_stamp = stamp;
        self.reload(None);
        true
    }

    /// Übernimmt Ergebnisse aller Hintergrundaufgaben; meldet, ob neu gezeichnet werden muss.
    pub fn poll_tasks(&mut self) -> bool {
        let mut changed = matches!(&self.mode, Mode::Intro(intro) if intro.is_animating());
        changed |= self.poll_stats();
        changed |= self.poll_preview();
        for lookup in [false, true] {
            let slot = if lookup {
                &mut self.lookup
            } else {
                &mut self.background
            };
            let Some(task) = slot else { continue };
            let (updated, outcome) = task.poll();
            changed |= updated;
            if let Some(outcome) = outcome {
                let cancelled = task.progress.is_cancelled();
                *slot = None;
                self.finish(outcome, cancelled);
            }
        }
        changed
    }

    fn finish(&mut self, outcome: Outcome, cancelled: bool) {
        match outcome {
            Outcome::Files(outcome) => self.finish_files(outcome),
            Outcome::Archive {
                archive,
                select,
                verb,
                clear_marks,
                result,
            } => {
                if result.is_ok() && clear_marks {
                    self.marks.clear();
                }
                self.reload_after(select.filter(|_| result.is_ok()));
                match result {
                    Ok(()) => self.info(format!("{verb}: {}", file_label(&archive))),
                    Err(error) => self.report_failure(&file_label(&archive), &error, cancelled),
                }
            }
            Outcome::Mount {
                archive,
                parent,
                stamp,
                result,
            } => match result {
                Ok(dir) => self.finish_mount(archive, parent, stamp, dir),
                Err(error) => self.report_failure(&file_label(&archive), &error, cancelled),
            },
            Outcome::Search {
                root,
                search,
                keep,
                result,
            } => match result {
                // Der Benutzer ist inzwischen woanders; die Treffer gehören nicht hierher.
                Ok(_) if root != self.cwd => self.info("Suche verworfen: Ordner gewechselt"),
                Ok(hits) => self.finish_search(search, keep, hits),
                Err(error) => self.report_failure("Suche", &error, cancelled),
            },
            Outcome::Crashed => {
                self.reload(None);
                self.fail("Hintergrundoperation ist unerwartet abgebrochen");
            }
        }
    }

    fn report_failure(&mut self, subject: &str, error: &io::Error, cancelled: bool) {
        if cancelled {
            self.info(format!("{subject}: abgebrochen"));
        } else {
            self.fail(format!("{subject}: {}", fs_ops::describe(error)));
        }
    }

    /// Lädt nach einer Operation neu und wählt ihr Ergebnis aus, sofern der
    /// Benutzer noch im Zielordner ist und nicht gerade etwas eingibt.
    fn reload_after(&mut self, select: Option<(PathBuf, String)>) {
        let select = select
            .filter(|(directory, _)| {
                *directory == self.cwd && self.search.is_none() && matches!(self.mode, Mode::Normal)
            })
            .map(|(_, name)| name);
        if select.is_some() {
            self.filter.clear();
        }
        self.reload(select);
    }

    fn finish_files(&mut self, outcome: FilesOutcome) {
        if !outcome.clipboard_rest.is_empty() && self.clipboard.is_none() {
            self.clipboard = Some(Clipboard {
                paths: outcome.clipboard_rest,
                cut: true,
            });
        }
        for path in &outcome.unmark {
            self.marks.remove(path);
        }
        let undoable = outcome.undo.is_some();
        if let Some(entry) = outcome.undo {
            self.push_undo(entry);
        }
        self.reload_after(outcome.select);
        let (done, mut verb) = (count_label(outcome.done), outcome.verb.to_owned());
        if outcome.skipped > 0 {
            verb.push_str(&format!(", {} übersprungen", outcome.skipped));
        }
        match outcome.error {
            Some(error) if outcome.done > 0 => self.fail(format!("{error} ({done} {verb})")),
            Some(error) => self.fail(error),
            None if outcome.cancelled => self.info(format!("Abgebrochen · {done} {verb}")),
            None if outcome.done == 0 && outcome.skipped > 0 => {
                self.info(format!("{} übersprungen", count_label(outcome.skipped)));
            }
            None if outcome.done == 0 => self.info("Nichts zu tun"),
            None if undoable => self.info(format!("{done} {verb} (u macht es rückgängig)")),
            None => self.info(format!("{done} {verb}")),
        }
    }

    // ---- Rückgängig --------------------------------------------------------------

    fn push_undo(&mut self, entry: UndoEntry) {
        if self.undo.len() >= MAX_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(entry);
    }

    fn ask_undo(&mut self) {
        match self.undo.last() {
            Some(entry) => {
                self.mode = Mode::Confirm(Confirm::Undo(entry.label.clone()));
            }
            None => self.info("Nichts rückgängig zu machen"),
        }
    }

    fn run_undo(&mut self) {
        if self.background.is_some() {
            return self.fail("Es läuft bereits eine Dateioperation");
        }
        let Some(UndoEntry {
            label,
            count,
            mut items,
        }) = self.undo.pop()
        else {
            return;
        };
        items.reverse();
        self.start_background("Rückgängig", items.len(), Vec::new(), move |reporter| {
            let mut select = None;
            let batch = reporter.process(&items, UndoItem::original, |item, progress| {
                item.revert(progress)?;
                let original = item.original();
                select = original
                    .parent()
                    .map(|parent| (parent.to_path_buf(), file_label(original)));
                Ok(true)
            });
            // Was nicht zurückgeholt werden konnte, bleibt für einen neuen Versuch.
            let rest: Vec<UndoItem> = batch.rest.iter().rev().map(|&i| items[i].clone()).collect();
            Outcome::Files(FilesOutcome {
                done: if rest.is_empty() { count } else { batch.done },
                cancelled: batch.cancelled,
                error: batch.error,
                verb: "zurückgeholt",
                select,
                undo: (!rest.is_empty()).then_some(UndoEntry {
                    label,
                    count,
                    items: rest,
                }),
                ..FilesOutcome::default()
            })
        });
    }

    // ---- Löschen -------------------------------------------------------------------

    fn ask_delete(&mut self, permanent: bool) {
        let paths = self.targets();
        if paths.iter().any(|path| self.in_archive_mount(path)) {
            return self.fail("Archive sind schreibgeschützt");
        }
        if !paths.is_empty() {
            let elsewhere = self.search.is_none()
                && paths
                    .iter()
                    .any(|path| path.parent() != Some(self.cwd.as_path()));
            self.mode = Mode::Confirm(Confirm::Delete {
                permanent,
                paths,
                elsewhere,
            });
        }
    }

    fn run_delete(&mut self, paths: Vec<PathBuf>, permanent: bool) {
        let label = if permanent {
            "Endgültig löschen"
        } else {
            "Papierkorb"
        };
        self.start_background(label, paths.len(), Vec::new(), move |reporter| {
            let mut trashed = Vec::new();
            let mut unmark = Vec::new();
            let batch = reporter.process(&paths, PathBuf::as_path, |path, progress| {
                if permanent {
                    fs_ops::remove_path(path)?;
                } else if let Some(item) = fs_ops::trash(path, progress)? {
                    trashed.push(UndoItem::Trashed(item));
                }
                unmark.push(path.clone());
                Ok(true)
            });
            Outcome::Files(FilesOutcome {
                done: batch.done,
                cancelled: batch.cancelled,
                error: batch.error,
                verb: if permanent {
                    "gelöscht"
                } else {
                    "in den Papierkorb verschoben"
                },
                unmark,
                undo: UndoEntry::new("Papierkorb", trashed.len(), trashed),
                ..FilesOutcome::default()
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::fs;

    /// Wartet, bis alle Hintergrundaufgaben erledigt sind.
    fn settle(app: &mut App) {
        while app.background.is_some()
            || app.lookup.is_some()
            || app.stats_worker.is_some()
            || app.preview_worker.is_some()
        {
            if !app.poll_tasks() {
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn press(app: &mut App, keys: &[Key]) {
        for &key in keys {
            app.handle_key(key);
            settle(app);
        }
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle_key(Key::Char(c));
        }
    }

    fn names(app: &App) -> Vec<String> {
        (0..app.len())
            .filter_map(|i| app.entry_at(i))
            .map(|e| e.name.clone())
            .collect()
    }

    fn setup() -> io::Result<(TempDir, App)> {
        let tmp = TempDir::new()?;
        fs::create_dir(tmp.path().join("dir"))?;
        fs::write(tmp.path().join("dir/inner.txt"), "x")?;
        fs::write(tmp.path().join("alpha.txt"), "a")?;
        fs::write(tmp.path().join("beta.txt"), "b")?;
        fs::write(tmp.path().join(".secret"), "s")?;
        let app = App::new(tmp.path())?;
        Ok((tmp, app))
    }

    #[test]
    fn archive_opens_as_virtual_directory_and_navigates_back() -> io::Result<()> {
        if std::process::Command::new("tar")
            .arg("--version")
            .output()
            .is_err()
        {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        fs::create_dir_all(tmp.path().join("bundle/nested"))?;
        fs::write(tmp.path().join("bundle/nested/file.txt"), "archive data")?;
        let archive = tmp.path().join("bundle.tar.gz");
        let output = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(tmp.path())
            .arg("bundle")
            .output()?;
        assert!(output.status.success());

        let mut app = App::new(tmp.path())?;
        let archive_index = (0..app.len())
            .find(|&index| {
                app.entry_at(index)
                    .is_some_and(|entry| entry.name == "bundle.tar.gz")
            })
            .ok_or_else(|| io::Error::other("Archiv fehlt in Dateiliste"))?;
        app.select(archive_index);
        press(&mut app, &[Key::Enter]);
        assert!(app.display_cwd().contains("bundle.tar.gz::/"));
        assert_eq!(names(&app), ["bundle"]);

        press(&mut app, &[Key::Enter]);
        assert_eq!(names(&app), ["nested"]);
        press(&mut app, &[Key::Left]);
        assert_eq!(names(&app), ["bundle"]);
        press(&mut app, &[Key::Left]);
        assert_eq!(app.cwd, tmp.path());
        assert_eq!(
            app.current().map(|entry| entry.name.as_str()),
            Some("bundle.tar.gz")
        );
        Ok(())
    }

    #[test]
    fn archive_member_can_be_copied_to_filesystem_without_mutating_archive() -> io::Result<()> {
        if std::process::Command::new("tar")
            .arg("--version")
            .output()
            .is_err()
        {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        fs::create_dir(tmp.path().join("bundle"))?;
        fs::write(tmp.path().join("bundle/from-archive.txt"), "copy me")?;
        let archive = tmp.path().join("bundle.tar");
        let output = std::process::Command::new("tar")
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(tmp.path())
            .arg("bundle")
            .output()?;
        assert!(output.status.success());

        let mut app = App::new(tmp.path())?;
        let index = (0..app.len())
            .find(|&index| {
                app.entry_at(index)
                    .is_some_and(|entry| entry.name == "bundle.tar")
            })
            .ok_or_else(|| io::Error::other("Archiv fehlt"))?;
        app.select(index);
        press(&mut app, &[Key::Enter, Key::Enter]);
        assert_eq!(names(&app), ["from-archive.txt"]);
        assert!(matches!(app.handle_key(Key::Enter), Action::View(_)));
        press(
            &mut app,
            &[Key::Char('y'), Key::Left, Key::Left, Key::Char('p')],
        );
        assert_eq!(
            fs::read_to_string(tmp.path().join("from-archive.txt"))?,
            "copy me"
        );
        assert!(archive.exists());
        Ok(())
    }

    #[test]
    fn archive_mount_rejects_mutating_operations() -> io::Result<()> {
        if std::process::Command::new("tar")
            .arg("--version")
            .output()
            .is_err()
        {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        fs::create_dir(tmp.path().join("bundle"))?;
        fs::write(tmp.path().join("bundle/file.txt"), "data")?;
        let archive = tmp.path().join("bundle.tar");
        let output = std::process::Command::new("tar")
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(tmp.path())
            .arg("bundle")
            .output()?;
        assert!(output.status.success());

        let mut app = App::new(tmp.path())?;
        let index = (0..app.len())
            .find(|&index| {
                app.entry_at(index)
                    .is_some_and(|entry| entry.name == "bundle.tar")
            })
            .ok_or_else(|| io::Error::other("Archiv fehlt"))?;
        app.select(index);
        press(&mut app, &[Key::Enter, Key::Enter]);
        app.mode = Mode::Input(Input::new(InputKind::NewFile, "blocked.txt"));
        press(&mut app, &[Key::Enter]);
        assert!(!app.cwd.join("blocked.txt").exists());
        assert!(app.message.as_ref().is_some_and(|message| message.is_error));
        Ok(())
    }

    #[test]
    fn goto_path_opens_parent_and_selects_file() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        let target = app.cwd.join("dir/inner.txt");
        app.handle_key(Key::Char(':'));
        app.handle_key(Key::Ctrl('u'));
        type_text(&mut app, &target.to_string_lossy());
        app.handle_key(Key::Enter);
        assert_eq!(
            app.cwd,
            target
                .parent()
                .ok_or_else(|| io::Error::other("parent fehlt"))?
        );
        assert_eq!(
            app.current().map(|entry| entry.name.as_str()),
            Some("inner.txt")
        );
        Ok(())
    }

    #[test]
    fn sort_modes_keep_directories_first() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        app.sort_mode = SortMode::Size;
        app.rebuild_view(None);
        assert_eq!(names(&app)[0], "dir");
        app.sort_mode = SortMode::Modified;
        app.rebuild_view(None);
        assert_eq!(app.len(), 3);
        Ok(())
    }

    #[test]
    fn size_sort_uses_recursive_directory_sizes() -> io::Result<()> {
        let tmp = TempDir::new()?;
        fs::create_dir(tmp.path().join("small"))?;
        fs::create_dir(tmp.path().join("large"))?;
        fs::write(tmp.path().join("small/tiny.txt"), "x")?;
        fs::write(tmp.path().join("large/big.txt"), "0123456789")?;
        let mut app = App::new(tmp.path())?;
        assert!(!app.stats_enabled);
        press(&mut app, &[Key::Char('s')]);
        assert!(app.stats_enabled);
        assert_eq!(names(&app), ["large", "small"]);
        assert_eq!(app.entry_at(0).map(|entry| entry.size), Some(10));
        fs::write(
            tmp.path().join("large/new.txt"),
            "changed after first calculation",
        )?;
        app.reload(None);
        assert_eq!(app.entry_at(0).map(|entry| entry.size), Some(10));
        Ok(())
    }

    #[test]
    fn lists_dirs_first_without_hidden() -> io::Result<()> {
        let (_tmp, app) = setup()?;
        assert_eq!(names(&app), ["dir", "alpha.txt", "beta.txt"]);
        Ok(())
    }

    #[test]
    fn navigation_clamps_and_previews() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('k')]);
        assert_eq!(app.selected, 0);
        press(
            &mut app,
            &[
                Key::Char('j'),
                Key::Char('j'),
                Key::Char('j'),
                Key::Char('j'),
            ],
        );
        assert_eq!(app.selected, 2);
        assert!(matches!(app.preview, Preview::Text { .. }));
        press(&mut app, &[Key::Home]);
        assert_eq!(app.selected, 0);
        assert!(matches!(app.preview, Preview::Dir { total: 1, .. }));
        press(&mut app, &[Key::End]);
        assert_eq!(app.selected, 2);
        Ok(())
    }

    #[test]
    fn enter_dir_and_go_back_reselects_it() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Enter]);
        assert_eq!(app.cwd, tmp.path().join("dir"));
        assert_eq!(names(&app), ["inner.txt"]);
        press(&mut app, &[Key::Left]);
        assert_eq!(app.cwd, tmp.path());
        assert_eq!(app.current().map(|e| e.name.as_str()), Some("dir"));
        Ok(())
    }

    #[test]
    fn scrolling_keeps_selection_visible() -> io::Result<()> {
        let tmp = TempDir::new()?;
        for i in 0..20 {
            fs::write(tmp.path().join(format!("f{i:02}")), "")?;
        }
        let mut app = App::new(tmp.path())?;
        app.set_rows(5);
        press(&mut app, &[Key::End]);
        assert_eq!(app.selected, 19);
        assert_eq!(app.scroll, 15);
        press(&mut app, &[Key::Home]);
        assert_eq!(app.scroll, 0);
        press(&mut app, &[Key::PageDown]);
        assert_eq!(app.selected, 4);
        press(&mut app, &[Key::PageDown]);
        assert_eq!(app.selected, 8);
        assert!(app.selected >= app.scroll && app.selected < app.scroll + 5);
        Ok(())
    }

    #[test]
    fn toggling_hidden_files() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('.')]);
        assert!(names(&app).contains(&".secret".to_owned()));
        press(&mut app, &[Key::Char('.')]);
        assert!(!names(&app).contains(&".secret".to_owned()));
        Ok(())
    }

    #[test]
    fn filter_narrows_live_and_esc_clears() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('/')]);
        type_text(&mut app, "BET");
        assert_eq!(names(&app), ["beta.txt"]);
        press(&mut app, &[Key::Enter]);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(names(&app), ["beta.txt"]);
        press(&mut app, &[Key::Esc]);
        assert_eq!(names(&app), ["dir", "alpha.txt", "beta.txt"]);
        assert_eq!(app.current().map(|e| e.name.as_str()), Some("beta.txt"));
        Ok(())
    }

    #[test]
    fn escape_in_filter_input_clears_filter() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('/')]);
        type_text(&mut app, "alp");
        press(&mut app, &[Key::Esc]);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(app.len(), 3);
        Ok(())
    }

    #[test]
    fn rename_via_prompt() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j'), Key::Char('r')]);
        press(&mut app, &[Key::Ctrl('u')]);
        type_text(&mut app, "omega.txt");
        press(&mut app, &[Key::Enter]);
        assert!(tmp.path().join("omega.txt").exists());
        assert!(!tmp.path().join("alpha.txt").exists());
        assert_eq!(app.current().map(|e| e.name.as_str()), Some("omega.txt"));
        Ok(())
    }

    #[test]
    fn rename_onto_existing_name_fails() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j'), Key::Char('r'), Key::Ctrl('u')]);
        type_text(&mut app, "beta.txt");
        press(&mut app, &[Key::Enter]);
        assert!(tmp.path().join("alpha.txt").exists());
        assert_eq!(fs::read_to_string(tmp.path().join("beta.txt"))?, "b");
        assert!(app.message.as_ref().is_some_and(|m| m.is_error));
        Ok(())
    }

    #[test]
    fn create_file_and_dir() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('n')]);
        type_text(&mut app, "neu.txt");
        press(&mut app, &[Key::Enter]);
        press(&mut app, &[Key::Char('N')]);
        type_text(&mut app, "ordner");
        press(&mut app, &[Key::Enter]);
        assert!(tmp.path().join("neu.txt").is_file());
        assert!(tmp.path().join("ordner").is_dir());
        assert_eq!(app.current().map(|e| e.name.as_str()), Some("ordner"));
        Ok(())
    }

    #[test]
    fn invalid_names_are_rejected() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('n')]);
        type_text(&mut app, "a/b");
        press(&mut app, &[Key::Enter]);
        assert!(app.message.as_ref().is_some_and(|m| m.is_error));
        assert!(!tmp.path().join("a").exists());
        Ok(())
    }

    #[test]
    fn input_editing_moves_the_cursor() {
        let mut input = Input::new(InputKind::NewFile, "abc");
        input.edit(Key::Left);
        input.edit(Key::Char('X'));
        assert_eq!(input.value(), "abXc");
        input.edit(Key::Home);
        input.edit(Key::Delete);
        assert_eq!(input.value(), "bXc");
        input.edit(Key::Backspace);
        assert_eq!(input.value(), "bXc");
        input.edit(Key::End);
        input.edit(Key::Backspace);
        assert_eq!(input.value(), "bX");
    }

    #[test]
    fn copy_paste_creates_unique_copy() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j'), Key::Char('y'), Key::Char('p')]);
        assert_eq!(
            fs::read_to_string(tmp.path().join("alpha (copy).txt"))?,
            "a"
        );
        assert!(tmp.path().join("alpha.txt").exists());
        assert_eq!(
            app.current().map(|e| e.name.as_str()),
            Some("alpha (copy).txt")
        );
        Ok(())
    }

    #[test]
    fn cut_paste_moves_into_other_dir() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(
            &mut app,
            &[
                Key::Char('j'),
                Key::Char('x'),
                Key::Home,
                Key::Enter,
                Key::Char('p'),
            ],
        );
        assert!(tmp.path().join("dir/alpha.txt").exists());
        assert!(!tmp.path().join("alpha.txt").exists());
        assert!(app.clipboard.is_none());
        Ok(())
    }

    #[test]
    fn cut_paste_in_same_dir_is_a_no_op() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j'), Key::Char('x'), Key::Char('p')]);
        assert!(tmp.path().join("alpha.txt").exists());
        assert!(!tmp.path().join("alpha (copy).txt").exists());
        Ok(())
    }

    #[test]
    fn marks_select_multiple_targets() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j'), Key::Char(' '), Key::Char(' ')]);
        assert_eq!(app.marks.len(), 2);
        press(&mut app, &[Key::Char('D'), Key::Char('j')]);
        assert!(!tmp.path().join("alpha.txt").exists());
        assert!(!tmp.path().join("beta.txt").exists());
        assert!(tmp.path().join("dir").exists());
        assert!(app.marks.is_empty());
        Ok(())
    }

    #[test]
    fn mark_all_toggles() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('a')]);
        assert_eq!(app.marks.len(), 3);
        press(&mut app, &[Key::Char('a')]);
        assert!(app.marks.is_empty());
        Ok(())
    }

    #[test]
    fn permanent_delete_needs_confirmation() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j'), Key::Char('D')]);
        assert!(matches!(app.mode, Mode::Confirm(_)));
        press(&mut app, &[Key::Char('n')]);
        assert!(matches!(app.mode, Mode::Normal));
        assert!(tmp.path().join("alpha.txt").exists());

        press(&mut app, &[Key::Char('D'), Key::Char('j')]);
        assert!(!tmp.path().join("alpha.txt").exists());
        assert_eq!(names(&app), ["dir", "beta.txt"]);
        Ok(())
    }

    #[test]
    fn undo_reverts_rename_and_move() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j'), Key::Char('r'), Key::Ctrl('u')]);
        type_text(&mut app, "omega.txt");
        press(&mut app, &[Key::Enter]);
        press(
            &mut app,
            &[Key::Char('x'), Key::Home, Key::Enter, Key::Char('p')],
        );
        assert!(tmp.path().join("dir/omega.txt").exists());

        press(&mut app, &[Key::Char('u'), Key::Char('n')]);
        assert!(tmp.path().join("dir/omega.txt").exists());
        press(&mut app, &[Key::Char('u'), Key::Char('j')]);
        assert!(tmp.path().join("omega.txt").exists());
        press(&mut app, &[Key::Char('u'), Key::Char('j')]);
        assert_eq!(fs::read_to_string(tmp.path().join("alpha.txt"))?, "a");
        press(&mut app, &[Key::Char('u')]);
        assert!(matches!(app.mode, Mode::Normal));
        Ok(())
    }

    #[test]
    fn failed_undo_can_be_retried() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j'), Key::Char('r'), Key::Ctrl('u')]);
        type_text(&mut app, "omega.txt");
        press(&mut app, &[Key::Enter]);
        fs::write(tmp.path().join("alpha.txt"), "im Weg")?;
        press(&mut app, &[Key::Char('u'), Key::Char('j')]);
        assert!(app.message.as_ref().is_some_and(|m| m.is_error));
        assert_eq!(fs::read_to_string(tmp.path().join("alpha.txt"))?, "im Weg");
        fs::remove_file(tmp.path().join("alpha.txt"))?;
        press(&mut app, &[Key::Char('u'), Key::Char('j')]);
        assert_eq!(fs::read_to_string(tmp.path().join("alpha.txt"))?, "a");
        Ok(())
    }

    /// `quelle/x.txt`, `quelle/y.txt` … und `ziel/` mit gleichnamigen, älteren Dateien.
    fn conflict_setup(cut: bool) -> io::Result<(TempDir, App)> {
        let tmp = TempDir::new()?;
        for (dir, content) in [("quelle", "neu"), ("ziel", "alt")] {
            fs::create_dir(tmp.path().join(dir))?;
            for name in ["x.txt", "y.txt", "z.txt"] {
                fs::write(tmp.path().join(dir).join(name), format!("{content} {name}"))?;
            }
        }
        fs::remove_file(tmp.path().join("ziel/z.txt"))?;
        let mut app = App::new(&tmp.path().join("quelle"))?;
        let yank = if cut { 'x' } else { 'y' };
        press(&mut app, &[Key::Char('a'), Key::Char(yank)]);
        app.change_dir(tmp.path().join("ziel"), None);
        Ok((tmp, app))
    }

    fn content(tmp: &TempDir, path: &str) -> String {
        fs::read_to_string(tmp.path().join(path)).unwrap_or_else(|_| "–".to_owned())
    }

    #[test]
    fn conflicts_are_asked_one_by_one_before_anything_changes() -> io::Result<()> {
        let (tmp, mut app) = conflict_setup(false)?;
        press(&mut app, &[Key::Char('p')]);
        let Mode::Conflict(dialog) = &app.mode else {
            return Err(io::Error::other("Rückfrage fehlt"));
        };
        assert_eq!(dialog.progress(), (1, 2));
        assert_eq!(dialog.name, "x.txt");
        assert!(dialog.existing.is_some() && dialog.incoming.is_some());
        press(&mut app, &[Key::Char('s'), Key::Char('?')]);
        assert!(matches!(&app.mode, Mode::Conflict(dialog) if dialog.progress() == (2, 2)));
        assert_eq!(content(&tmp, "ziel/z.txt"), "–");
        press(&mut app, &[Key::Char('u')]);
        assert_eq!(content(&tmp, "ziel/x.txt"), "alt x.txt");
        assert_eq!(content(&tmp, "ziel/y.txt"), "alt y.txt");
        assert_eq!(content(&tmp, "ziel/y (copy).txt"), "neu y.txt");
        assert_eq!(content(&tmp, "ziel/z.txt"), "neu z.txt");
        assert_eq!(message(&app), "2 Einträge eingefügt, 1 übersprungen");
        // Ohne Ersetzen sind Kopien wie bisher kein Undo-Schritt.
        assert!(app.undo.is_empty());

        // Esc bricht alles ab, die Zwischenablage bleibt.
        press(&mut app, &[Key::Char('p'), Key::Char('e'), Key::Esc]);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(content(&tmp, "ziel/x.txt"), "alt x.txt");
        assert!(app.clipboard.is_some());
        press(&mut app, &[Key::Char('p'), Key::Char('S')]);
        assert_eq!(message(&app), "3 Einträge übersprungen");
        Ok(())
    }

    #[test]
    fn replacing_can_be_undone_for_copies_and_moves() -> io::Result<()> {
        for cut in [false, true] {
            let (tmp, mut app) = conflict_setup(cut)?;
            press(&mut app, &[Key::Char('p'), Key::Char('E')]);
            for name in ["x.txt", "y.txt", "z.txt"] {
                assert_eq!(
                    content(&tmp, &format!("ziel/{name}")),
                    format!("neu {name}")
                );
                assert_eq!(tmp.path().join("quelle").join(name).exists(), !cut);
            }
            assert!(message(&app).starts_with("3 Einträge"));
            press(&mut app, &[Key::Char('u'), Key::Char('j')]);
            assert_eq!(message(&app), "3 Einträge zurückgeholt");
            assert_eq!(content(&tmp, "ziel/x.txt"), "alt x.txt");
            assert_eq!(content(&tmp, "ziel/y.txt"), "alt y.txt");
            assert!(!tmp.path().join("ziel/z.txt").exists());
            assert_eq!(content(&tmp, "quelle/z.txt"), "neu z.txt");
            assert!(app.undo.is_empty());
        }
        Ok(())
    }

    #[test]
    fn target_created_after_the_question_is_never_overwritten() -> io::Result<()> {
        let (tmp, mut app) = conflict_setup(true)?;
        press(&mut app, &[Key::Char('p'), Key::Char('e')]);
        fs::write(tmp.path().join("ziel/z.txt"), "fremd")?;
        press(&mut app, &[Key::Char('e')]);
        assert_eq!(content(&tmp, "ziel/z.txt"), "fremd");
        assert_eq!(content(&tmp, "quelle/z.txt"), "neu z.txt");
        assert_eq!(content(&tmp, "ziel/x.txt"), "neu x.txt");
        assert!(
            message(&app).contains("z.txt: Existiert bereits"),
            "{}",
            message(&app)
        );
        let rest = app.clipboard.as_ref().map(|clip| clip.paths.clone());
        assert_eq!(rest, Some(vec![tmp.path().join("quelle/z.txt")]));
        Ok(())
    }

    #[test]
    fn failed_or_cancelled_replacing_restores_the_old_entry() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let root = tmp.path();
        fs::write(root.join("alt"), "alt")?;
        let mut undo = Vec::new();
        let progress = Progress::default();

        // Fehlende Quelle: Der Vorgänger wird gar nicht erst bewegt.
        let gone = root.join("weg");
        assert!(place(&gone, &root.join("alt"), false, true, &mut undo, &progress).is_err());

        // Ein Socket lässt sich nicht kopieren; das zeigt sich erst nach dem Beiseitelegen.
        let socket = root.join("socket");
        let _listener = std::os::unix::net::UnixListener::bind(&socket)?;
        assert!(
            place(
                &socket,
                &root.join("alt"),
                false,
                true,
                &mut undo,
                &progress
            )
            .is_err()
        );
        assert_eq!(content(&tmp, "alt"), "alt");

        // Abbruch: Auch die Rückkehr des Vorgängers darf daran nicht scheitern.
        fs::write(root.join("neu"), "neu")?;
        progress.cancel();
        let error = place(
            &root.join("neu"),
            &root.join("alt"),
            false,
            true,
            &mut undo,
            &progress,
        )
        .expect_err("abgebrochen");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(content(&tmp, "alt"), "alt");
        assert!(undo.is_empty());

        // Die Quelle liegt im Ordner, den sie ersetzen soll.
        fs::create_dir_all(root.join("o/o"))?;
        fs::write(root.join("o/o/datei"), "x")?;
        let progress = Progress::default();
        assert!(
            place(
                &root.join("o/o"),
                &root.join("o"),
                true,
                true,
                &mut undo,
                &progress
            )
            .is_err()
        );
        assert_eq!(content(&tmp, "o/o/datei"), "x");
        Ok(())
    }

    #[test]
    fn directories_and_equal_names_from_two_folders_can_be_replaced() -> io::Result<()> {
        let tmp = TempDir::new()?;
        for dir in ["a", "b", "ziel"] {
            fs::create_dir_all(tmp.path().join(dir).join("ordner"))?;
            fs::write(tmp.path().join(dir).join("ordner").join(dir), dir)?;
        }
        let mut app = App::new(&tmp.path().join("ziel"))?;
        app.clipboard = Some(Clipboard {
            paths: ["a/ordner", "b/ordner"]
                .map(|p| tmp.path().join(p))
                .to_vec(),
            cut: false,
        });
        press(&mut app, &[Key::Char('p'), Key::Char('E')]);
        // Ordner werden als Ganzes ersetzt, nicht vermischt.
        assert_eq!(fs_ops::names_in(&tmp.path().join("ziel/ordner"))?.len(), 1);
        assert_eq!(content(&tmp, "ziel/ordner/b"), "b");
        press(&mut app, &[Key::Char('u'), Key::Char('j')]);
        assert_eq!(content(&tmp, "ziel/ordner/ziel"), "ziel");
        assert_eq!(fs_ops::names_in(&tmp.path().join("ziel/ordner"))?.len(), 1);
        Ok(())
    }

    #[test]
    fn pasting_into_the_same_folder_through_a_symlink_never_asks() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        std::os::unix::fs::symlink(tmp.path(), tmp.path().join("dir/link"))?;
        press(&mut app, &[Key::Char('j'), Key::Char('y')]);
        app.change_dir(tmp.path().join("dir/link"), None);
        press(&mut app, &[Key::Char('p')]);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(content(&tmp, "alpha (copy).txt"), "a");
        assert_eq!(content(&tmp, "alpha.txt"), "a");
        Ok(())
    }

    fn name_search(app: &mut App, query: &str) {
        press(app, &[Key::Ctrl('p')]);
        type_text(app, query);
        press(app, &[Key::Enter]);
    }

    #[test]
    fn name_search_lists_relative_paths_and_esc_returns() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        name_search(&mut app, "INNER");
        assert_eq!(names(&app), ["dir/inner.txt"]);
        assert!(message(&app).starts_with("1 Treffer"));
        assert!(matches!(app.preview, Preview::Text { .. }));

        // Umbenennen aus der Trefferliste heraus aktualisiert die Treffer.
        press(&mut app, &[Key::Char('r'), Key::Ctrl('u')]);
        type_text(&mut app, "inner2.txt");
        press(&mut app, &[Key::Enter]);
        assert_eq!(names(&app), ["dir/inner2.txt"]);

        press(&mut app, &[Key::Esc]);
        assert!(app.search.is_none());
        assert_eq!(names(&app), ["dir", "alpha.txt", "beta.txt"]);

        name_search(&mut app, "dir");
        press(&mut app, &[Key::Enter]);
        assert_eq!(app.cwd, tmp.path().join("dir"));
        assert!(app.search.is_none());

        name_search(&mut app, "gibt es nicht");
        assert_eq!(app.len(), 0);
        name_search(&mut app, " ");
        assert!(app.message.as_ref().is_some_and(|m| m.is_error));
        Ok(())
    }

    #[test]
    fn cancelled_or_outdated_searches_leave_the_view_alone() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        app.handle_key(Key::Ctrl('p'));
        type_text(&mut app, "a");
        app.handle_key(Key::Enter);
        app.handle_key(Key::Ctrl('x'));
        // Der Abbruch kann erst nach dem Ende der kurzen Suche eintreffen.
        settle(&mut app);
        assert!(message(&app).contains("abgebrochen") || app.search.is_some());

        press(&mut app, &[Key::Esc, Key::Home]);
        app.handle_key(Key::Ctrl('p'));
        type_text(&mut app, "a");
        app.handle_key(Key::Enter);
        app.handle_key(Key::Enter);
        settle(&mut app);
        assert!(app.search.is_none());
        assert_eq!(names(&app), ["inner.txt"]);
        Ok(())
    }

    /// Markiert alles und bearbeitet die Namensliste wie im Editor.
    fn bulk_rename(app: &mut App, edit: impl Fn(&str) -> Vec<u8>) -> io::Result<()> {
        app.marks.clear();
        press(app, &[Key::Char('a')]);
        let Action::EditNames(list) = app.handle_key(Key::Char('r')) else {
            return Err(io::Error::other("keine Namensliste"));
        };
        fs::write(&list, edit(&fs::read_to_string(&list)?))?;
        app.finish_bulk_rename(Ok(()));
        settle(app);
        assert!(!list.exists());
        Ok(())
    }

    fn message(app: &App) -> &str {
        app.message.as_ref().map_or("", |m| m.text.as_str())
    }

    #[test]
    fn bulk_rename_swaps_and_undoes_in_one_step() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        bulk_rename(&mut app, |list| {
            assert_eq!(list, "dir\nalpha.txt\nbeta.txt\n");
            // Ohne Umbruch am Ende, wie es andere Editoren speichern.
            b"neu\nbeta.txt\nalpha.txt".to_vec()
        })?;
        assert_eq!(fs::read_to_string(tmp.path().join("alpha.txt"))?, "b");
        assert_eq!(fs::read_to_string(tmp.path().join("beta.txt"))?, "a");
        assert!(tmp.path().join("neu/inner.txt").exists());
        assert!(app.marks.is_empty());
        assert_eq!(
            message(&app),
            "3 Einträge umbenannt (u macht es rückgängig)"
        );
        assert_eq!(names(&app), ["neu", "alpha.txt", "beta.txt"]);

        press(&mut app, &[Key::Char('u'), Key::Char('j')]);
        assert_eq!(fs::read_to_string(tmp.path().join("alpha.txt"))?, "a");
        assert_eq!(fs::read_to_string(tmp.path().join("beta.txt"))?, "b");
        assert!(tmp.path().join("dir/inner.txt").exists());
        assert_eq!(message(&app), "3 Einträge zurückgeholt");
        assert!(app.undo.is_empty());
        Ok(())
    }

    #[test]
    fn invalid_name_lists_change_nothing() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        let long = format!("dir\n{}\nbeta.txt\n", "ä".repeat(128));
        for list in [
            "dir\nalpha.txt\n",
            "dir\nalpha.txt\nbeta.txt\n\n",
            "neu\n\nbeta.txt\n",
            "neu\na/b\nbeta.txt\n",
            "neu\n..\nbeta.txt\n",
            "neu\ngleich\ngleich\n",
            "neu\nbeta.txt\nbeta.txt\n",
            "neu\n.secret\nbeta.txt\n",
            "neu\r\nx\r\ny\r\n",
            long.as_str(),
            "",
        ] {
            bulk_rename(&mut app, |_| list.as_bytes().to_vec())?;
            assert!(message(&app).starts_with("Nichts umbenannt"), "{list:?}");
            assert_eq!(names(&app), ["dir", "alpha.txt", "beta.txt"], "{list:?}");
            assert_eq!(app.marks.len(), 3);
        }
        bulk_rename(&mut app, |_| b"neu\nx\xff\ny\n".to_vec())?;
        assert!(message(&app).contains("UTF-8"));
        assert_eq!(fs::read_to_string(tmp.path().join(".secret"))?, "s");

        bulk_rename(&mut app, |list| list.as_bytes().to_vec())?;
        assert_eq!(message(&app), "Keine Namen geändert");
        assert!(app.undo.is_empty());
        Ok(())
    }

    #[test]
    fn unrepresentable_names_are_refused_before_editing() -> io::Result<()> {
        let odd: [&[u8]; 3] = [b"a\nb", b"a\rb", b"a\xffb"];
        for name in odd {
            let tmp = TempDir::new()?;
            fs::write(tmp.path().join(OsString::from_vec(name.to_vec())), "x")?;
            fs::write(tmp.path().join("ok"), "y")?;
            let mut app = App::new(tmp.path())?;
            press(&mut app, &[Key::Char('a')]);
            assert_eq!(app.handle_key(Key::Char('r')), Action::Continue);
            assert!(app.message.as_ref().is_some_and(|m| m.is_error));
            assert!(app.bulk_rename.is_none());
        }
        Ok(())
    }

    #[test]
    fn failing_editor_and_single_mark_keep_the_old_behaviour() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j'), Key::Char(' ')]);
        assert_eq!(app.handle_key(Key::Char('r')), Action::Continue);
        assert!(matches!(app.mode, Mode::Input(_)));
        press(&mut app, &[Key::Esc, Key::Char('a')]);
        assert!(matches!(app.handle_key(Key::F(2)), Action::EditNames(_)));
        app.finish_bulk_rename(Err(io::Error::from(io::ErrorKind::NotFound)));
        assert!(app.message.as_ref().is_some_and(|m| m.is_error));
        assert!(tmp.path().join("alpha.txt").exists());
        assert!(app.bulk_rename.is_none());
        Ok(())
    }

    #[test]
    fn pasted_text_is_only_accepted_by_input_fields() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('j')]);
        app.handle_paste("Dj");
        assert!(matches!(app.mode, Mode::Normal));
        assert!(tmp.path().join("alpha.txt").exists());

        press(&mut app, &[Key::Char('n')]);
        app.handle_paste("neu.txt\nD");
        press(&mut app, &[Key::Enter]);
        assert!(tmp.path().join("neu.txt").is_file());
        Ok(())
    }

    #[test]
    fn quitting_during_an_operation_asks_first() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        app.start_background("Test", 1, Vec::new(), |reporter| {
            while !reporter.progress.is_cancelled() {
                thread::sleep(Duration::from_millis(1));
            }
            Outcome::Files(FilesOutcome::default())
        });
        assert_eq!(app.handle_key(Key::Char('q')), Action::Continue);
        assert!(matches!(app.mode, Mode::Confirm(Confirm::Quit)));
        assert_eq!(app.handle_key(Key::Char('n')), Action::Continue);
        app.handle_key(Key::Char('q'));
        assert_eq!(app.handle_key(Key::Char('j')), Action::Quit);
        Ok(())
    }

    #[test]
    fn crashed_task_does_not_block_further_operations() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        app.start_background("Test", 1, Vec::new(), |_| panic!("Testabsturz"));
        settle(&mut app);
        assert!(app.background.is_none());
        assert!(app.message.as_ref().is_some_and(|m| m.is_error));
        Ok(())
    }

    #[test]
    fn many_archives_can_be_opened_one_after_another() -> io::Result<()> {
        let tmp = TempDir::new()?;
        fs::write(tmp.path().join("payload.txt"), "x")?;
        for i in 0..MAX_MOUNTS + 2 {
            fs_ops::create_archive(
                &tmp.path().join(format!("a{i}.tar")),
                tmp.path(),
                &[tmp.path().join("payload.txt")],
                &Progress::default(),
            )?;
        }
        let mut app = App::new(tmp.path())?;
        for i in 0..MAX_MOUNTS + 2 {
            app.select(i);
            press(&mut app, &[Key::Enter]);
            assert!(app.display_cwd().contains(&format!("a{i}.tar::/")));
            press(&mut app, &[Key::Left]);
            // Erneutes Öffnen verwendet das bereits entpackte Archiv.
            let open = app.archive_mounts.len();
            press(&mut app, &[Key::Enter, Key::Left]);
            assert_eq!(app.archive_mounts.len(), open);
        }
        assert_eq!(app.archive_mounts.len(), MAX_MOUNTS);
        Ok(())
    }

    #[test]
    fn copies_from_archives_are_writable() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new()?;
        fs::create_dir(tmp.path().join("bundle"))?;
        fs::write(tmp.path().join("bundle/file.txt"), "x")?;
        fs_ops::create_archive(
            &tmp.path().join("bundle.tar"),
            tmp.path(),
            &[tmp.path().join("bundle")],
            &Progress::default(),
        )?;
        let mut app = App::new(tmp.path())?;
        press(
            &mut app,
            &[
                Key::End,
                Key::Enter,
                Key::Char('y'),
                Key::Left,
                Key::Char('p'),
                Key::Char('u'),
            ],
        );
        for path in ["bundle (copy)", "bundle (copy)/file.txt"] {
            let mode = fs::metadata(tmp.path().join(path))?.permissions().mode();
            assert_eq!(mode & 0o200, 0o200, "{path}");
        }
        Ok(())
    }

    #[test]
    fn tab_of_a_removed_directory_falls_back_to_its_parent() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Ctrl('t'), Key::Enter]);
        assert_eq!(app.cwd, tmp.path().join("dir"));
        press(&mut app, &[Key::Tab]);
        fs::remove_dir_all(tmp.path().join("dir"))?;
        press(&mut app, &[Key::Tab]);
        assert_eq!(app.cwd, tmp.path());
        assert_eq!(app.active_tab, 1);
        Ok(())
    }

    #[test]
    fn preview_scrolls_within_its_content() -> io::Result<()> {
        let tmp = TempDir::new()?;
        fs::write(tmp.path().join("a.txt"), "zeile\n".repeat(20))?;
        let mut app = App::new(tmp.path())?;
        app.set_rows(12);
        press(&mut app, &[Key::Char('J'), Key::Char('J'), Key::Char('J')]);
        assert_eq!(app.preview_scroll, 8);
        press(&mut app, &[Key::Char('K'), Key::Char('K')]);
        assert_eq!(app.preview_scroll, 0);
        Ok(())
    }

    #[test]
    fn favorites_survive_unusual_names() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let file = tmp.path().join("config/favorites");
        let favorites = HashSet::from([
            PathBuf::from("/tmp/grün"),
            PathBuf::from(OsString::from_vec(b"/tmp/\xff".to_vec())),
        ]);
        write_favorites(&file, &favorites)?;
        assert_eq!(parse_favorites(&fs::read(&file)?), favorites);
        Ok(())
    }

    #[test]
    fn refresh_recalculates_directory_sizes() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('i')]);
        assert_eq!(app.current().map(|entry| entry.size), Some(1));
        fs::write(tmp.path().join("dir/more"), "1234")?;
        press(&mut app, &[Key::Char('R')]);
        assert_eq!(app.current().map(|entry| entry.size), Some(5));
        Ok(())
    }

    #[test]
    fn quit_keys() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        assert_eq!(app.handle_key(Key::Char('q')), Action::Quit);
        assert_eq!(app.handle_key(Key::Ctrl('c')), Action::Quit);
        assert_eq!(app.handle_key(Key::Char('j')), Action::Continue);
        Ok(())
    }

    #[test]
    fn q_is_text_inside_a_prompt() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('n')]);
        assert_eq!(app.handle_key(Key::Char('q')), Action::Continue);
        assert!(matches!(app.mode, Mode::Input(_)));
        Ok(())
    }

    #[test]
    fn menu_finds_and_runs_commands() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('?')]);
        type_text(&mut app, "versteckte");
        press(&mut app, &[Key::Enter]);
        assert!(app.show_hidden && matches!(app.mode, Mode::Normal));

        // Tippen führt nie einen Befehl aus, auch wenn der Buchstabe einer ist.
        press(&mut app, &[Key::Char('?'), Key::Char('x'), Key::Char('q')]);
        assert!(matches!(&app.mode, Mode::Menu(menu) if menu.query == "xq"));
        press(&mut app, &[Key::Enter]);
        assert!(
            matches!(app.mode, Mode::Menu(_)),
            "ohne Treffer passiert nichts"
        );
        press(&mut app, &[Key::Esc]);
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.clipboard.is_none());

        press(&mut app, &[Key::F(1)]);
        type_text(&mut app, "beenden");
        assert_eq!(app.handle_key(Key::Enter), Action::Quit);
        press(&mut app, &[Key::Char('?')]);
        type_text(&mut app, "einführung");
        press(&mut app, &[Key::Enter]);
        assert!(matches!(app.mode, Mode::Intro(_)));
        Ok(())
    }

    /// Jede Taste der Übersicht muss im Normalmodus wirklich belegt sein.
    #[test]
    fn every_listed_command_exists() -> io::Result<()> {
        for command in Menu::default().commands() {
            let (_tmp, mut app) = setup()?;
            if let Run::Press(key) = command.run {
                app.handle_key(key);
                assert!(
                    !message(&app).contains("keine Aufgabe"),
                    "{}",
                    command.label
                );
            }
        }
        Ok(())
    }

    #[test]
    fn intro_is_shown_once() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        let marker = tmp.path().join("config/lumen/intro");
        app.welcome(Some(marker.clone()));
        assert!(matches!(app.mode, Mode::Intro(_)));
        assert!(app.poll_tasks(), "der Schriftzug bewegt sich");
        // Die Einführung nimmt Tasten entgegen, ohne Dateien anzufassen.
        press(&mut app, &[Key::Enter, Key::Char('D'), Key::Down, Key::Esc]);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(app.selected, 0);
        assert!(marker.exists());
        app.welcome(Some(marker));
        assert!(matches!(app.mode, Mode::Normal));
        app.welcome(None);
        assert!(matches!(app.mode, Mode::Normal));
        Ok(())
    }

    #[test]
    fn unknown_keys_point_to_the_command_list() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('ö')]);
        assert!(message(&app).contains("? zeigt alle Befehle"));
        Ok(())
    }

    #[test]
    fn failed_cut_paste_keeps_unmoved_items_in_clipboard() -> io::Result<()> {
        let (tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('l'), Key::Char('x'), Key::Char('h')]);
        fs::remove_file(tmp.path().join("dir/inner.txt"))?;
        press(&mut app, &[Key::Char('p')]);

        let clipboard = app.clipboard.as_ref().ok_or_else(|| {
            io::Error::other("Fehlgeschlagener Verschiebevorgang verlor die Zwischenablage")
        })?;
        assert_eq!(clipboard.paths, [tmp.path().join("dir/inner.txt")]);
        assert!(clipboard.cut);
        Ok(())
    }
}

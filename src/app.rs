//! Zustand und Logik des Dateimanagers (ohne jede Terminal-Ausgabe).

use std::collections::{HashMap, HashSet};
use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::fs_ops::{self, Entry};
use crate::input::Key;
use crate::preview::Preview;

/// Ergebnis einer Tastenverarbeitung.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Continue,
    Edit(PathBuf),
    View(PathBuf),
    EditAsRoot(PathBuf),
    Authenticate,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputKind {
    Rename(PathBuf),
    NewFile,
    NewDir,
    Filter,
    GoTo,
    ContentSearch,
    ArchiveCreate,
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

/// Rückfrage vor dem Löschen.
#[derive(Debug)]
pub struct Confirm {
    pub permanent: bool,
    pub paths: Vec<PathBuf>,
}

#[derive(Debug)]
pub enum Mode {
    Normal,
    Input(Input),
    Confirm(Confirm),
    Help,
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

#[derive(Debug)]
struct ArchiveMount {
    root: PathBuf,
    archive: PathBuf,
    parent: PathBuf,
}

#[derive(Debug)]
enum BackgroundEvent {
    Progress {
        done: usize,
        current: String,
    },
    Finished {
        done: usize,
        failed: Vec<(PathBuf, String)>,
        cut: bool,
        select: Option<String>,
        verb: &'static str,
        clear_marks: bool,
    },
}

#[derive(Debug)]
struct BackgroundTask {
    receiver: Receiver<BackgroundEvent>,
    cancel: Arc<AtomicBool>,
    done: usize,
    total: usize,
    label: String,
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
    /// Rekursive Statistiken bleiben bis zum Prozessende unverändert im Cache.
    pub stats_enabled: bool,
    stats_cache: HashMap<PathBuf, (u64, usize)>,
    pub tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub content_search: Option<String>,
    pub clipboard: Option<Clipboard>,
    pub mode: Mode,
    pub message: Option<Message>,
    pub preview: Preview,
    background: Option<BackgroundTask>,
    watch_stamp: Option<(SystemTime, u64)>,
    watch_check: Instant,
    pub home: Option<PathBuf>,
    /// Temporär entpackte, schreibgeschützte Archive für echte Verzeichnisnavigation.
    archive_mounts: Vec<(ArchiveMount, tempfile::TempDir)>,
}

fn directory_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn favorites_file() -> Option<PathBuf> {
    if let Some(config) = env::var_os("XDG_CONFIG_HOME") {
        Some(PathBuf::from(config).join("lumen/favorites"))
    } else {
        env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".config/lumen/favorites"))
    }
}

fn load_favorites() -> HashSet<PathBuf> {
    let Some(file) = favorites_file() else {
        return HashSet::new();
    };
    std::fs::read_to_string(file)
        .map(|text| {
            text.lines()
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .collect()
        })
        .unwrap_or_default()
}

fn save_favorites(favorites: &HashSet<PathBuf>) -> io::Result<()> {
    let Some(file) = favorites_file() else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "weder XDG_CONFIG_HOME noch HOME gesetzt",
        ));
    };
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::other("Konfigurationspfad ohne Elternordner"))?;
    std::fs::create_dir_all(parent)?;
    let mut paths: Vec<String> = favorites
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    paths.sort();
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    for path in paths {
        writeln!(temp, "{path}")?;
    }
    temp.persist(&file).map(|_| ()).map_err(|error| error.error)
}

fn needs_elevation(path: &Path) -> bool {
    std::fs::OpenOptions::new().write(true).open(path).is_err()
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
        if let Some(task) = &self.background {
            task.cancel.store(true, Ordering::Release);
        }
        for (mount, _) in &self.archive_mounts {
            let _ = fs_ops::make_archive_mount_writable(&mount.root);
        }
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
            tabs: vec![cwd.clone()],
            active_tab: 0,
            content_search: None,
            clipboard: None,
            mode: Mode::Normal,
            message: None,
            preview: Preview::None,
            background: None,
            watch_stamp: directory_stamp(&cwd),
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

    fn read_parent(&self) -> Vec<Entry> {
        if let Some((mount, _)) = self
            .archive_mounts
            .iter()
            .find(|(mount, _)| mount.root == self.cwd)
        {
            return fs_ops::read_dir(&mount.parent, self.show_hidden).unwrap_or_default();
        }
        self.cwd
            .parent()
            .and_then(|parent| fs_ops::read_dir(parent, self.show_hidden).ok())
            .unwrap_or_default()
    }

    /// Anzeige-Pfad: Archivname plus virtueller Unterpfad statt temporärem Mountpoint.
    pub fn display_cwd(&self) -> String {
        if let Some((mount, _)) = self
            .archive_mounts
            .iter()
            .find(|(mount, _)| self.cwd.starts_with(&mount.root))
        {
            let relative = self.cwd.strip_prefix(&mount.root).unwrap_or(Path::new(""));
            return format!("{}::/{}", mount.archive.display(), relative.display());
        }
        self.cwd.display().to_string()
    }

    fn in_archive_mount(&self, path: &Path) -> bool {
        self.archive_mounts
            .iter()
            .any(|(mount, _)| path.starts_with(&mount.root))
    }

    fn mount_archive(&mut self, archive: PathBuf) {
        if self.archive_mounts.len() >= 4 {
            return self.fail("Maximal vier Archive können gleichzeitig geöffnet bleiben");
        }
        let parent = self.cwd.clone();
        if archive.file_name().is_none() {
            return;
        }
        let temp = match tempfile::TempDir::new() {
            Ok(temp) => temp,
            Err(error) => return self.fail(format!("Archiv-Mount: {}", fs_ops::describe(&error))),
        };
        if let Err(error) = fs_ops::extract_archive(&archive, temp.path()) {
            return self.fail(format!(
                "{}: {}",
                file_label(&archive),
                fs_ops::describe(&error)
            ));
        }
        if let Err(error) = fs_ops::make_archive_files_read_only(temp.path()) {
            let _ = fs_ops::make_archive_mount_writable(temp.path());
            return self.fail(format!(
                "Archiv konnte nicht schreibgeschützt werden: {}",
                fs_ops::describe(&error)
            ));
        }
        let root = temp.path().to_path_buf();
        self.archive_mounts.push((
            ArchiveMount {
                root: root.clone(),
                archive: archive.clone(),
                parent,
            },
            temp,
        ));
        self.change_dir(root, None);
        self.info(format!(
            "Archiv geöffnet: {} (schreibgeschützt)",
            file_label(&archive)
        ));
    }

    fn current_name(&self) -> Option<String> {
        self.current().map(|entry| entry.name.clone())
    }

    /// Berechnet die gefilterte Liste neu und hält `keep` ausgewählt, falls vorhanden.
    fn rebuild_view(&mut self, keep: Option<String>) {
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
        self.update_preview();
    }

    fn apply_directory_stats(&mut self, entries: &mut [Entry]) {
        if !self.stats_enabled {
            return;
        }
        for entry in entries
            .iter_mut()
            .filter(|entry| entry.is_dir && !entry.is_symlink)
        {
            let stats = self.stats_cache.get(&entry.path).copied().or_else(|| {
                let result = fs_ops::directory_stats(&entry.path).ok();
                if let Some(value) = result {
                    self.stats_cache.insert(entry.path.clone(), value);
                }
                result
            });
            if let Some((bytes, count)) = stats {
                entry.size = bytes;
                entry.directory_items = Some(count);
            } else {
                entry.size = 0;
                entry.directory_items = None;
            }
        }
    }

    fn toggle_directory_stats(&mut self) {
        self.stats_enabled = !self.stats_enabled;
        if self.stats_enabled {
            let keep = self.current_name();
            let mut entries = std::mem::take(&mut self.all);
            self.apply_directory_stats(&mut entries);
            self.all = entries;
            self.rebuild_view(keep);
            self.info("Ordnergrößen und Dateianzahlen aktiviert (Lazy-Cache für diese Sitzung)");
        } else {
            if self.sort_mode == SortMode::Size {
                self.sort_mode = SortMode::Name;
            }
            for entry in &mut self.all {
                if entry.is_dir && !entry.is_symlink {
                    entry.size = 0;
                    entry.directory_items = None;
                }
            }
            self.rebuild_view(self.current_name());
            self.info("Ordnergrößen und Dateianzahlen deaktiviert");
        }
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
            let mut entries = std::mem::take(&mut self.all);
            self.apply_directory_stats(&mut entries);
            self.all = entries;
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
        self.preview = match self.current() {
            Some(entry) => Preview::load_entry(entry, self.show_hidden),
            None => Preview::None,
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

    fn change_dir(&mut self, path: PathBuf, select: Option<String>) {
        match fs_ops::read_dir(&path, self.show_hidden) {
            Ok(mut entries) => {
                self.apply_directory_stats(&mut entries);
                self.cwd = path;
                self.content_search = None;
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    *tab = self.cwd.clone();
                }
                self.all = entries;
                self.filter.clear();
                self.selected = 0;
                self.scroll = 0;
                self.parent = self.read_parent();
                self.rebuild_view(select);
            }
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                self.pending_navigation = Some(path.clone());
                self.fail(format!(
                    "{}: Zugriff verweigert – sudo-Passwort erforderlich",
                    file_label(&path)
                ));
            }
            Err(error) => self.fail(format!(
                "{}: {}",
                file_label(&path),
                fs_ops::describe(&error)
            )),
        }
    }

    /// Liest den aktuellen Ordner neu ein; `select` oder sonst die bisherige Auswahl bleibt markiert.
    fn reload(&mut self, select: Option<String>) {
        if let Some(query) = self.content_search.clone() {
            self.apply_content_search(&query);
            return;
        }
        let keep = select.or_else(|| self.current_name());
        match fs_ops::read_dir(&self.cwd, self.show_hidden) {
            Ok(mut entries) => {
                self.watch_stamp = directory_stamp(&self.cwd);
                self.apply_directory_stats(&mut entries);
                self.all = entries;
                self.parent = self.read_parent();
                self.rebuild_view(keep);
            }
            Err(error) => self.fail(format!(
                "{}: {}",
                file_label(&self.cwd),
                fs_ops::describe(&error)
            )),
        }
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
        let path = self.tabs[self.active_tab].clone();
        self.change_dir(path, None);
        self.info(format!("Tab {}/{}", self.active_tab + 1, self.tabs.len()));
    }

    fn close_tab(&mut self) {
        if self.tabs.len() == 1 {
            return self.info("Mindestens ein Tab bleibt geöffnet");
        }
        self.tabs.remove(self.active_tab);
        self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        let path = self.tabs[self.active_tab].clone();
        self.change_dir(path, None);
        self.info(format!("Tab {}/{}", self.active_tab + 1, self.tabs.len()));
    }

    fn go_up(&mut self) {
        if let Some((mount, _)) = self
            .archive_mounts
            .iter()
            .find(|(mount, _)| mount.root == self.cwd)
        {
            let parent = mount.parent.clone();
            let name = file_label(&mount.archive);
            self.change_dir(parent, Some(name));
            return;
        }
        let Some(parent) = self.cwd.parent().map(Path::to_path_buf) else {
            return;
        };
        let name = file_label(&self.cwd);
        self.change_dir(parent, Some(name));
    }

    fn go_home(&mut self) {
        match self.home.clone() {
            Some(home) => self.change_dir(home, None),
            None => self.fail("HOME ist nicht gesetzt"),
        }
    }

    /// Springt zu einem absoluten oder relativ zum aktuellen Ordner angegebenen Pfad.
    /// Bei einer Datei wird ihr Elternordner geöffnet und die Datei ausgewählt.
    fn apply_content_search(&mut self, query: &str) {
        if query.trim().is_empty() {
            return self.fail("Bitte einen Suchbegriff eingeben");
        }
        match fs_ops::search_content(&self.cwd, query) {
            Ok(entries) => {
                let count = entries.len();
                self.all = entries;
                self.filter.clear();
                self.content_search = Some(query.to_owned());
                self.rebuild_view(None);
                self.info(format!(
                    "{count} Treffer in Dateien für „{query}“ (Ctrl-F für neue Suche, Esc zurück)"
                ));
            }
            Err(error) => self.fail(format!("Inhaltssuche: {}", fs_ops::describe(&error))),
        }
    }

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

    fn open_current(&mut self) -> Action {
        let Some(entry) = self.current() else {
            return Action::Continue;
        };
        let (path, is_dir, name) = (entry.path.clone(), entry.is_dir, entry.name.clone());
        if is_dir {
            self.change_dir(path, None);
            Action::Continue
        } else if fs_ops::archive_kind(&path).is_some() {
            self.mount_archive(path);
            Action::Continue
        } else if is_text_file(&path) {
            if self.in_archive_mount(&path) {
                Action::View(path)
            } else if needs_elevation(&path) {
                Action::EditAsRoot(path)
            } else {
                Action::Edit(path)
            }
        } else {
            match fs_ops::open_detached(&path) {
                Ok(()) => self.info(format!("Geöffnet: {name}")),
                Err(error) => self.fail(format!("{name}: {}", fs_ops::describe(&error))),
            }
            Action::Continue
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
                if matches!(key, Key::Char('j' | 'J' | 'y' | 'Y')) {
                    self.run_delete(&confirm);
                }
            }
            // Jede Taste schließt die Hilfe.
            Mode::Help => {}
        }
        Action::Continue
    }

    fn handle_normal(&mut self, key: Key) -> Action {
        self.message = None;
        let page = self.rows.saturating_sub(1).max(1).cast_signed();
        let half = (self.rows / 2).max(1).cast_signed();
        match key {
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
                self.open_current();
            }
            Key::Enter => return self.open_current(),
            Key::Char('e') => self.extract_current_archive(),
            Key::Char('z') => self.start_archive_create(),
            Key::Char('A') => self.add_selected_to_archive(),
            Key::Char('~') => self.go_home(),
            Key::Char('f') => self.toggle_favorite(),
            Key::Char('F') => self.next_favorite(),
            Key::Char('s') => self.cycle_sort(),
            Key::Char('i') => self.toggle_directory_stats(),
            Key::Ctrl('f') => self.mode = Mode::Input(Input::new(InputKind::ContentSearch, "")),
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
            Key::F(5) | Key::Char('R') => self.reload(None),
            Key::Char(' ') => self.toggle_mark(),
            Key::Char('a') => self.toggle_mark_all(),
            Key::Char('y') => self.yank(false),
            Key::Char('x') => self.yank(true),
            Key::Char('p') => self.paste(),
            Key::Char('d') | Key::Delete => self.ask_delete(false),
            Key::Char('D') => self.ask_delete(true),
            Key::Char('r') | Key::F(2) => self.start_rename(),
            Key::Char('m') => self.start_permissions(),
            Key::Ctrl('x') => self.cancel_background(),
            Key::Char('n') => self.mode = Mode::Input(Input::new(InputKind::NewFile, "")),
            Key::Char('N') => self.mode = Mode::Input(Input::new(InputKind::NewDir, "")),
            Key::Char('/') => self.mode = Mode::Input(Input::new(InputKind::Filter, &self.filter)),
            Key::Char('?') | Key::F(1) => self.mode = Mode::Help,
            Key::Esc => self.cancel(),
            _ => {}
        }
        Action::Continue
    }

    /// Esc im Normalmodus hebt der Reihe nach Filter, Markierung und Zwischenablage auf.
    fn cancel(&mut self) {
        if self.content_search.take().is_some() {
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
            Key::Esc => {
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
            InputKind::ContentSearch => self.apply_content_search(&name),
            InputKind::ArchiveCreate => self.apply_create_archive(&name),
            InputKind::Rename(old) => self.apply_rename(old, &name),
            InputKind::NewFile => self.apply_create(&name, false),
            InputKind::NewDir => self.apply_create(&name, true),
            InputKind::Permissions(path) => self.apply_permissions(path, &name),
        }
    }

    fn start_rename(&mut self) {
        let Some(entry) = self.current() else { return };
        let input = Input::new(InputKind::Rename(entry.path.clone()), &entry.name);
        self.mode = Mode::Input(input);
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
        match fs_ops::rename(old, &old.with_file_name(name)) {
            Ok(()) => {
                self.marks.remove(old);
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
        match fs_ops::extract_archive(&path, &self.cwd) {
            Ok(()) => {
                self.reload(None);
                self.info(format!("Archiv entpackt: {}", file_label(&path)));
            }
            Err(error) => self.fail(format!(
                "{}: {}",
                file_label(&path),
                fs_ops::describe(&error)
            )),
        }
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
        match fs_ops::add_to_archive(&archive, &self.cwd, &sources) {
            Ok(()) => {
                self.marks.clear();
                self.reload(Some(file_label(&archive)));
                self.info(format!(
                    "Einträge zum Archiv hinzugefügt: {}",
                    file_label(&archive)
                ));
            }
            Err(error) => self.fail(format!(
                "{}: {}",
                file_label(&archive),
                fs_ops::describe(&error)
            )),
        }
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
        self.mode = Mode::Input(Input::new(InputKind::ArchiveCreate, "archive.tar.gz"));
    }

    fn apply_create_archive(&mut self, name: &str) {
        if let Err(reason) = fs_ops::validate_name(name) {
            return self.fail(reason);
        }
        let paths: Vec<PathBuf> = self
            .targets()
            .into_iter()
            .filter(|path| path.parent() == Some(self.cwd.as_path()))
            .collect();
        if paths.is_empty() {
            return self.fail("Keine Einträge aus dem aktuellen Ordner ausgewählt");
        }
        let destination = self.cwd.join(name);
        match fs_ops::create_archive(&destination, &self.cwd, &paths) {
            Ok(()) => {
                self.marks.clear();
                self.filter.clear();
                self.reload(Some(name.to_owned()));
                self.info(format!("Archiv erstellt: {name}"));
            }
            Err(error) => self.fail(format!("{name}: {}", fs_ops::describe(&error))),
        }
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
        self.info(format!(
            "{count} {}",
            if cut { "ausgeschnitten" } else { "kopiert" }
        ));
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
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (sender, receiver) = mpsc::channel();
        let total = paths.len();
        let _worker = thread::spawn(move || {
            let mut done = 0usize;
            let mut failed = Vec::new();
            let mut select = None;
            for (index, src) in paths.iter().enumerate() {
                if worker_cancel.load(Ordering::Acquire) {
                    failed.extend(
                        paths[index..]
                            .iter()
                            .cloned()
                            .map(|path| (path, "Abgebrochen".to_owned())),
                    );
                    break;
                }
                let Some(name) = src.file_name() else {
                    continue;
                };
                if cut && src.parent() == Some(destination.as_path()) {
                    continue;
                }
                let is_dir = std::fs::symlink_metadata(src).is_ok_and(|meta| meta.is_dir());
                let dest = fs_ops::unique_path(&destination, name, is_dir);
                let result = if cut {
                    fs_ops::move_path(src, &dest)
                } else {
                    fs_ops::copy_path(src, &dest)
                };
                match result {
                    Ok(()) => {
                        done += 1;
                        select = dest
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned());
                    }
                    Err(error) => failed.push((src.clone(), fs_ops::describe(&error))),
                }
                let current = file_label(src);
                let _ = sender.send(BackgroundEvent::Progress { done, current });
            }
            let _ = sender.send(BackgroundEvent::Finished {
                done,
                failed,
                cut,
                select,
                verb: if cut { "verschoben" } else { "eingefügt" },
                clear_marks: false,
            });
        });
        self.background = Some(BackgroundTask {
            receiver,
            cancel,
            done: 0,
            total,
            label: if cut { "Verschieben" } else { "Kopieren" }.to_owned(),
        });
        self.info(
            "Dateioperation im Hintergrund gestartet · Ctrl-X bricht nach aktuellem Schritt ab",
        );
    }

    fn cancel_background(&mut self) {
        if let Some(task) = &self.background {
            task.cancel.store(true, Ordering::Release);
            self.info("Abbruch angefordert …");
        }
    }

    pub fn background_progress(&self) -> Option<String> {
        self.background.as_ref().map(|task| {
            format!(
                "{} {}/{} · Ctrl-X Abbruch",
                task.label, task.done, task.total
            )
        })
    }

    /// Holt Worker-Ereignisse ab; wird regelmäßig von der Terminal-Event-Schleife aufgerufen.
    /// Prüft den aktuellen Ordner periodisch auf externe Änderungen.
    pub fn check_external_changes(&mut self) -> bool {
        if self.watch_check.elapsed() < Duration::from_millis(750) {
            return false;
        }
        self.watch_check = Instant::now();
        let stamp = directory_stamp(&self.cwd);
        if stamp != self.watch_stamp {
            self.watch_stamp = stamp;
            self.reload(None);
            return true;
        }
        false
    }

    pub fn poll_background(&mut self) -> bool {
        let Some(task) = self.background.as_mut() else {
            return false;
        };
        let mut finished = None;
        loop {
            match task.receiver.try_recv() {
                Ok(BackgroundEvent::Progress { done, current }) => {
                    task.done = done;
                    task.label = format!(
                        "{} · {}",
                        task.label.split(" · ").next().unwrap_or("Operation"),
                        current
                    );
                }
                Ok(event @ BackgroundEvent::Finished { .. }) => {
                    finished = Some(event);
                    break;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        let Some(BackgroundEvent::Finished {
            done,
            failed,
            cut,
            select,
            verb,
            clear_marks,
        }) = finished
        else {
            return false;
        };
        self.background = None;
        if cut {
            let remaining: Vec<PathBuf> = failed.iter().map(|(path, _)| path.clone()).collect();
            if remaining.is_empty() {
                self.clipboard = None;
            } else if let Some(clipboard) = self.clipboard.as_mut() {
                clipboard.paths = remaining;
            }
        }
        if clear_marks && !failed.iter().any(|(_, reason)| reason == "Abgebrochen") {
            self.marks.clear();
        }
        self.filter.clear();
        self.reload(select);
        let first_error = failed
            .into_iter()
            .find(|(_, reason)| reason != "Abgebrochen")
            .map(|(path, reason)| format!("{}: {reason}", file_label(&path)));
        self.report(done, verb, first_error);
        true
    }

    fn ask_delete(&mut self, permanent: bool) {
        let paths = self.targets();
        if paths.iter().any(|path| self.in_archive_mount(path)) {
            return self.fail("Archive sind schreibgeschützt");
        }
        if !paths.is_empty() {
            self.mode = Mode::Confirm(Confirm { permanent, paths });
        }
    }

    fn run_delete(&mut self, confirm: &Confirm) {
        if confirm.paths.iter().any(|path| self.in_archive_mount(path)) {
            return self.fail("Archive sind schreibgeschützt");
        }
        if self.background.is_some() {
            return self.fail("Es läuft bereits eine Dateioperation");
        }
        let paths = confirm.paths.clone();
        let permanent = confirm.permanent;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (sender, receiver) = mpsc::channel();
        let total = paths.len();
        let _worker = thread::spawn(move || {
            let mut done = 0usize;
            let mut failed = Vec::new();
            for (index, path) in paths.iter().enumerate() {
                if worker_cancel.load(Ordering::Acquire) {
                    failed.extend(
                        paths[index..]
                            .iter()
                            .cloned()
                            .map(|path| (path, "Abgebrochen".to_owned())),
                    );
                    break;
                }
                let result = if permanent {
                    fs_ops::remove_path(path)
                } else {
                    fs_ops::trash(path)
                };
                match result {
                    Ok(()) => done += 1,
                    Err(error) => failed.push((path.clone(), fs_ops::describe(&error))),
                }
                let _ = sender.send(BackgroundEvent::Progress {
                    done,
                    current: file_label(path),
                });
            }
            let _ = sender.send(BackgroundEvent::Finished {
                done,
                failed,
                cut: false,
                select: None,
                verb: if permanent {
                    "gelöscht"
                } else {
                    "in den Papierkorb verschoben"
                },
                clear_marks: true,
            });
        });
        self.background = Some(BackgroundTask {
            receiver,
            cancel,
            done: 0,
            total,
            label: if permanent {
                "Endgültig löschen"
            } else {
                "Papierkorb"
            }
            .to_owned(),
        });
        self.info(
            "Löschvorgang im Hintergrund gestartet · Ctrl-X bricht nach aktuellem Schritt ab",
        );
    }

    /// Meldet das Ergebnis einer Sammeloperation.
    fn report(&mut self, done: usize, verb: &str, first_error: Option<String>) {
        match first_error {
            Some(error) if done > 0 => self.fail(format!("{error} ({done} erledigt)")),
            Some(error) => self.fail(error),
            None if done > 0 => self.info(format!("{} {verb}", count_label(done))),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::fs;

    fn press(app: &mut App, keys: &[Key]) {
        for &key in keys {
            app.handle_key(key);
            while app.background.is_some() {
                app.poll_background();
                if app.background.is_some() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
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
    fn help_closes_on_any_key() -> io::Result<()> {
        let (_tmp, mut app) = setup()?;
        press(&mut app, &[Key::Char('?')]);
        assert!(matches!(app.mode, Mode::Help));
        press(&mut app, &[Key::Char('x')]);
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.clipboard.is_none());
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

//! Dateisystem: Verzeichnisse lesen, sortieren, kopieren, verschieben, löschen.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::iter::Peekable;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::str::Chars;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static ADMIN_SESSION: AtomicBool = AtomicBool::new(false);

/// Kopierblock zwischen zwei Abbruchprüfungen.
const COPY_CHUNK: u64 = 16 * 1024 * 1024;

/// Höchstzahl der angezeigten Treffer bei der Suche nach Dateinamen.
pub const MAX_NAME_HITS: usize = 5_000;

/// Längster Dateiname unter Linux.
const MAX_NAME_BYTES: usize = 255;

/// Abbruchsignal und Bytezähler einer laufenden Operation.
#[derive(Debug, Default)]
pub struct Progress {
    cancelled: AtomicBool,
    bytes: AtomicU64,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancelled.store(true, AtomicOrdering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(AtomicOrdering::Acquire)
    }

    /// Bisher kopierte Bytes.
    pub fn bytes(&self) -> u64 {
        self.bytes.load(AtomicOrdering::Relaxed)
    }

    fn add_bytes(&self, count: u64) {
        self.bytes.fetch_add(count, AtomicOrdering::Relaxed);
    }

    fn check(&self) -> io::Result<()> {
        if self.is_cancelled() {
            Err(io::Error::new(ErrorKind::Interrupted, "Abgebrochen"))
        } else {
            Ok(())
        }
    }
}

/// Startet ein Systemwerkzeug mit englischen Meldungen, damit Fehlertexte
/// unabhängig von der Sprache des Benutzers ausgewertet werden können.
fn tool(program: &str) -> Command {
    let mut command = Command::new(program);
    command.env("LC_ALL", "C.UTF-8").env_remove("LANGUAGE");
    command
}

/// Führt ein Werkzeug aus und beendet es, sobald `progress` abgebrochen wird.
pub fn run_tool(command: Command, progress: &Progress) -> io::Result<Output> {
    run_with_stdin(command, Stdio::null(), progress)
}

fn run_with_stdin(mut command: Command, stdin: Stdio, progress: &Progress) -> io::Result<Output> {
    progress.check()?;
    let mut child = command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let reader = |stream: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut stream) = stream {
                let _ = stream.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = reader(child.stdout.take().map(|s| Box::new(s) as _));
    let stderr = reader(child.stderr.take().map(|s| Box::new(s) as _));
    let mut pause = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if progress.is_cancelled() {
            // Ein Kind mit fremden Rechten lässt sich nicht beenden. `wait` schließt
            // aber dessen Standardeingabe, woran der Helfer den Abbruch erkennt.
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(ErrorKind::Interrupted, "Abgebrochen"));
        }
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(40));
    };
    Ok(Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

/// Übersetzt die Fehlerausgabe eines Werkzeugs; fehlende Rechte bleiben als
/// solche erkennbar, damit der privilegierte Helfer einspringen kann.
fn tool_error(output: &Output, fallback: &str) -> io::Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = stderr.lines().find(|line| !line.trim().is_empty());
    let kind = if stderr.to_ascii_lowercase().contains("permission denied") {
        ErrorKind::PermissionDenied
    } else {
        ErrorKind::Other
    };
    io::Error::new(kind, message.unwrap_or(fallback).trim().to_owned())
}

/// Wird nach erfolgreicher sudo-Authentifizierung für diese Prozesssitzung aktiviert.
pub fn set_admin_session(enabled: bool) {
    ADMIN_SESSION.store(enabled, AtomicOrdering::Release);
}

fn admin_session_active() -> bool {
    ADMIN_SESSION.load(AtomicOrdering::Acquire)
}

fn helper_command(operation: &str, args: &[&OsStr]) -> io::Result<Command> {
    if !admin_session_active() {
        return Err(io::Error::other("Admin-Sitzung nicht aktiviert (Taste !)"));
    }
    let executable = std::env::current_exe()?;
    let mut command = Command::new("sudo");
    command
        .arg("-n")
        .arg("--")
        .arg(executable)
        .arg("--privileged-helper")
        .arg(operation)
        .args(args);
    Ok(command)
}

fn helper_output(operation: &str, args: &[&OsStr]) -> io::Result<Output> {
    let output = helper_command(operation, args)?
        .stdin(Stdio::null())
        .output()?;
    helper_result(output)
}

/// Wie `helper_output`, aber abbrechbar. Der Helfer muss dafür
/// `cancel_when_stdin_closes` verwenden.
fn helper_output_cancellable(
    operation: &str,
    args: &[&OsStr],
    progress: &Progress,
) -> io::Result<Output> {
    let command = helper_command(operation, args)?;
    helper_result(run_with_stdin(command, Stdio::piped(), progress)?)
}

fn helper_result(output: Output) -> io::Result<Output> {
    if output.status.success() {
        Ok(output)
    } else {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        // Diese Fehlerarten wertet der Aufrufer aus; der Rest ist nur Text.
        let kind = if message.contains("(os error 17)") {
            ErrorKind::AlreadyExists
        } else if message.contains("(os error 2)") {
            ErrorKind::NotFound
        } else {
            ErrorKind::Other
        };
        Err(io::Error::new(
            kind,
            if message.is_empty() {
                "privilegierte Operation fehlgeschlagen".to_owned()
            } else {
                message
            },
        ))
    }
}

fn helper_unit(operation: &str, args: &[&OsStr]) -> io::Result<()> {
    helper_output(operation, args).map(|_| ())
}

fn encode_entries(entries: &[Entry]) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    for entry in entries {
        let path = entry.path.as_os_str().as_bytes();
        let fields = [
            path.to_vec(),
            vec![if entry.is_dir { b'1' } else { b'0' }],
            vec![if entry.is_symlink { b'1' } else { b'0' }],
            vec![if entry.is_broken { b'1' } else { b'0' }],
            vec![if entry.is_executable { b'1' } else { b'0' }],
            entry.size.to_string().into_bytes(),
            entry
                .directory_items
                .map_or_else(Vec::new, |value| value.to_string().into_bytes()),
            entry
                .modified
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or_else(Vec::new, |duration| {
                    duration.as_secs().to_string().into_bytes()
                }),
            entry.mode.to_string().into_bytes(),
        ];
        for field in fields {
            output.write_all(&field)?;
            output.write_all(&[0])?;
        }
    }
    output.flush()
}

fn decode_entries(output: &[u8]) -> Vec<Entry> {
    let fields: Vec<&[u8]> = output.split(|byte| *byte == 0).collect();
    let mut entries = Vec::new();
    for record in fields.chunks_exact(9) {
        if record[0].is_empty() {
            continue;
        }
        let path = PathBuf::from(OsString::from_vec(record[0].to_vec()));
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let number = |field: &[u8]| {
            std::str::from_utf8(field)
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let flag = |field: &[u8]| field == b"1";
        entries.push(Entry {
            name,
            path,
            is_dir: flag(record[1]),
            is_symlink: flag(record[2]),
            is_broken: flag(record[3]),
            is_executable: flag(record[4]),
            size: number(record[5]),
            directory_items: if record[6].is_empty() {
                None
            } else {
                Some(number(record[6]) as usize)
            },
            modified: if record[7].is_empty() {
                None
            } else {
                Some(UNIX_EPOCH + Duration::from_secs(number(record[7])))
            },
            mode: number(record[8]) as u32,
        });
    }
    entries
}

/// Überträgt neu erzeugte Objekte vom sudo-Prozess zurück an den aufrufenden Benutzer.
fn chown_to_invoker(path: &Path, recursive: bool) -> io::Result<()> {
    let (Some(uid), Some(gid)) = (std::env::var_os("SUDO_UID"), std::env::var_os("SUDO_GID"))
    else {
        return Ok(());
    };
    let owner = format!("{}:{}", uid.to_string_lossy(), gid.to_string_lossy());
    let mut command = Command::new("chown");
    if recursive {
        command.arg("-R");
    }
    let status = command.arg("-h").arg(owner).arg("--").arg(path).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            "Eigentümer der neuen Datei konnte nicht gesetzt werden",
        ))
    }
}

/// Entpackt und überträgt ausschließlich neu angelegte Einträge an den Benutzer.
fn extract_archive_as_invoker(archive: &Path, destination: &Path) -> io::Result<()> {
    let entries = list_archive_local(archive, &Progress::default())?;
    let mut new_paths = HashSet::new();
    for entry in entries {
        let mut relative = PathBuf::new();
        for component in Path::new(&entry).components() {
            if let Component::Normal(part) = component {
                relative.push(part);
                let target = destination.join(&relative);
                match fs::symlink_metadata(&target) {
                    Ok(_) => {}
                    Err(error) if error.kind() == ErrorKind::NotFound => {
                        new_paths.insert(target);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    extract_archive(archive, destination, &Progress::default())?;
    for path in new_paths {
        chown_to_invoker(&path, false)?;
    }
    Ok(())
}

/// Bricht im Helfer ab, sobald der aufrufende Prozess seine Seite schließt.
fn cancel_when_stdin_closes() -> Arc<Progress> {
    let progress = Arc::new(Progress::default());
    let watched = Arc::clone(&progress);
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        watched.cancel();
    });
    progress
}

/// Privilegierter Einstiegspunkt. Argumente bleiben OsString, damit
/// Nicht-UTF-8-Pfade verlustfrei übertragen werden.
pub fn privileged_helper(args: &[OsString]) -> io::Result<()> {
    let operation = args
        .first()
        .and_then(|arg| arg.to_str())
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "privilegierte Operation fehlt"))?;
    let path = |index: usize| -> io::Result<&Path> {
        args.get(index + 1)
            .map(Path::new)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "Pfadargument fehlt"))
    };
    match operation {
        "list" => {
            let directory = path(0)?;
            let show_hidden = args.get(2).is_some_and(|value| value == "1");
            let with_stats = args.get(3).is_some_and(|value| value == "1");
            encode_entries(&read_dir_impl(directory, show_hidden, with_stats)?)
        }
        "search" => {
            let query = args
                .get(2)
                .and_then(|value| value.to_str())
                .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "Suchbegriff fehlt"))?;
            encode_entries(&search_content_local(
                path(0)?,
                query,
                &Progress::default(),
            )?)
        }
        "search-names" => {
            let query = args
                .get(2)
                .and_then(|value| value.to_str())
                .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "Suchbegriff fehlt"))?;
            let progress = cancel_when_stdin_closes();
            encode_entries(&search_names_local(path(0)?, query, MAX_NAME_HITS, &progress)?.0)
        }
        "list-archive" => {
            let entries = list_archive_local(path(0)?, &Progress::default())?;
            let stdout = io::stdout();
            let mut output = stdout.lock();
            for entry in entries {
                output.write_all(entry.as_bytes())?;
                output.write_all(&[0])?;
            }
            output.flush()
        }
        "read-file" => {
            let file_path = path(0)?;
            let limit = args
                .get(2)
                .and_then(|value| value.to_str())
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(65_536);
            let metadata = fs::metadata(file_path)?;
            if !metadata.is_file() {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "keine reguläre Datei",
                ));
            }
            let file = File::open(file_path)?;
            let mut bytes = Vec::new();
            file.take(limit).read_to_end(&mut bytes)?;
            let stdout = io::stdout();
            let mut output = stdout.lock();
            output.write_all(&metadata.len().to_le_bytes())?;
            output.write_all(&bytes)?;
            output.flush()
        }
        "create-file" => {
            let target = path(0)?;
            create_file(target)?;
            chown_to_invoker(target, false)
        }
        "create-dir" => {
            let target = path(0)?;
            create_dir(target)?;
            chown_to_invoker(target, false)
        }
        "rename" => rename(path(0)?, path(1)?),
        "chmod" => {
            let mode = args
                .get(2)
                .and_then(|value| value.to_str())
                .and_then(|value| u32::from_str_radix(value, 8).ok())
                .ok_or_else(|| {
                    io::Error::new(ErrorKind::InvalidInput, "ungültiger Berechtigungsmodus")
                })?;
            set_mode(path(0)?, mode)
        }
        "copy" => {
            let source = path(0)?;
            let target = path(1)?;
            copy_path(source, target, &Progress::default())?;
            chown_to_invoker(target, true)
        }
        "move" => move_path(path(0)?, path(1)?, &Progress::default()),
        "remove" => remove_path(path(0)?),
        "trash" => encode_trashed(&trash_native(
            path(0)?,
            path(1)?,
            true,
            &Progress::default(),
        )?),
        "set-aside" => {
            let uid = std::env::var("SUDO_UID")
                .ok()
                .and_then(|uid| uid.parse().ok())
                .unwrap_or_else(|| rustix::process::getuid().as_raw());
            encode_trashed(&set_aside_in(
                path(0)?,
                path(1)?,
                uid,
                true,
                &Progress::default(),
            )?)
        }
        "owner-write" => add_owner_write(path(0)?),
        "extract" => extract_archive_as_invoker(path(0)?, path(1)?),
        "archive-create" => {
            let destination = path(0)?;
            let source_dir = path(1)?;
            let sources = args.iter().skip(3).map(PathBuf::from).collect::<Vec<_>>();
            create_archive(destination, source_dir, &sources, &Progress::default())?;
            chown_to_invoker(destination, false)
        }
        "archive-add" => {
            let archive = path(0)?;
            let source_dir = path(1)?;
            let sources = args.iter().skip(3).map(PathBuf::from).collect::<Vec<_>>();
            add_to_archive(archive, source_dir, &sources, &Progress::default())?;
            chown_to_invoker(archive, false)
        }
        _ => Err(io::Error::new(
            ErrorKind::InvalidInput,
            "unbekannte privilegierte Operation",
        )),
    }
}

/// Ein Eintrag in einem Verzeichnis.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// Ordner (Symlinks auf Ordner zählen mit).
    pub is_dir: bool,
    pub is_symlink: bool,
    /// Symlink, dessen Ziel nicht existiert.
    pub is_broken: bool,
    pub is_executable: bool,
    pub size: u64,
    /// Rekursive Anzahl der enthaltenen Einträge bei echten Verzeichnissen.
    pub directory_items: Option<usize>,
    pub modified: Option<SystemTime>,
    pub mode: u32,
}

impl Entry {
    fn from_path(path: PathBuf, name: String) -> Option<Self> {
        let link_meta = fs::symlink_metadata(&path).ok()?;
        let is_symlink = link_meta.file_type().is_symlink();
        let (meta, is_broken) = if is_symlink {
            match fs::metadata(&path) {
                Ok(target) => (target, false),
                Err(_) => (link_meta, true),
            }
        } else {
            (link_meta, false)
        };
        let mode = meta.permissions().mode();
        Some(Self {
            name,
            is_dir: meta.is_dir(),
            is_symlink,
            is_broken,
            is_executable: meta.is_file() && mode & 0o111 != 0,
            size: meta.len(),
            directory_items: None,
            modified: meta.modified().ok(),
            mode,
            path,
        })
    }

    /// Eintrag zu einem einzelnen Pfad, etwa für eine Rückfrage.
    pub fn at(path: &Path) -> Option<Self> {
        Self::from_path(path.to_path_buf(), path_name(path))
    }

    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }

    /// Rechte im `ls -l`-Stil, z. B. `drwxr-xr-x`.
    pub fn mode_string(&self) -> String {
        const BITS: [(u32, char); 9] = [
            (0o400, 'r'),
            (0o200, 'w'),
            (0o100, 'x'),
            (0o040, 'r'),
            (0o020, 'w'),
            (0o010, 'x'),
            (0o004, 'r'),
            (0o002, 'w'),
            (0o001, 'x'),
        ];
        let kind = if self.is_symlink {
            'l'
        } else if self.is_dir {
            'd'
        } else {
            '-'
        };
        let mut out = String::with_capacity(10);
        out.push(kind);
        for (bit, symbol) in BITS {
            out.push(if self.mode & bit != 0 { symbol } else { '-' });
        }
        out
    }
}

/// Sucht mit ripgrep rekursiv in Textdateien. Dateinamen werden NUL-getrennt
/// übertragen, damit auch Zeilenumbrüche und Nicht-UTF-8-Pfade erhalten bleiben.
/// Der Anzeigename der Treffer ist ihr Pfad relativ zu `root`.
pub fn search_content(root: &Path, query: &str, progress: &Progress) -> io::Result<Vec<Entry>> {
    let mut entries = match search_content_local(root, query, progress) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied && admin_session_active() => {
            let output = helper_output("search", &[root.as_os_str(), OsStr::new(query)])?;
            decode_entries(&output.stdout)
        }
        result => result?,
    };
    for entry in &mut entries {
        if let Ok(relative) = entry.path.strip_prefix(root) {
            entry.name = relative.to_string_lossy().into_owned();
        }
    }
    entries.sort_by(compare_entries);
    Ok(entries)
}

fn search_content_local(root: &Path, query: &str, progress: &Progress) -> io::Result<Vec<Entry>> {
    let mut command = tool("rg");
    command
        .args([
            "--files-with-matches",
            "--null",
            "--hidden",
            "--fixed-strings",
            "--ignore-case",
            "--glob",
            "!.git/**",
            "--",
        ])
        .arg(query)
        .arg(root);
    let output = run_tool(command, progress).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            io::Error::other("ripgrep (rg) ist nicht installiert")
        } else {
            error
        }
    })?;
    // Code 1 heißt „keine Treffer“. Code 2 meldet rg auch dann, wenn nur
    // einzelne Dateien unlesbar waren; die übrigen Treffer bleiben gültig.
    if !output.status.success() && output.status.code() != Some(1) {
        let error = tool_error(&output, "Suche fehlgeschlagen");
        let only_unreadable = error.kind() == ErrorKind::PermissionDenied;
        if !only_unreadable || admin_session_active() {
            return Err(error);
        }
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .filter_map(|bytes| {
            let path = root.join(OsString::from_vec(bytes.to_vec()));
            let name = path_name(&path);
            Entry::from_path(path, name)
        })
        .filter(|entry| !entry.is_dir)
        .collect())
}

/// Treffer der Suche nach Dateinamen.
#[derive(Debug, Default)]
pub struct NameHits {
    pub entries: Vec<Entry>,
    /// Es gibt mehr Treffer, als angezeigt werden.
    pub limited: bool,
    /// Anzahl der übersprungenen, nicht lesbaren Ordner.
    pub skipped: usize,
}

/// Sucht rekursiv nach Einträgen, deren Name `query` enthält (ohne Beachtung
/// der Groß-/Kleinschreibung). Symlinks werden gefunden, aber nicht verfolgt;
/// der Inhalt von `.git` bleibt wie bei der Inhaltssuche außen vor.
pub fn search_names(root: &Path, query: &str, progress: &Progress) -> io::Result<NameHits> {
    let (mut entries, skipped) = match search_names_local(root, query, MAX_NAME_HITS, progress) {
        Ok((_, skipped)) if skipped > 0 && admin_session_active() => {
            (search_names_as_admin(root, query, progress)?, 0)
        }
        Err(error) if error.kind() == ErrorKind::PermissionDenied && admin_session_active() => {
            (search_names_as_admin(root, query, progress)?, 0)
        }
        result => result?,
    };
    let limited = entries.len() > MAX_NAME_HITS;
    entries.truncate(MAX_NAME_HITS);
    for entry in &mut entries {
        if let Ok(relative) = entry.path.strip_prefix(root) {
            entry.name = relative.to_string_lossy().into_owned();
        }
    }
    entries.sort_by(compare_entries);
    Ok(NameHits {
        entries,
        limited,
        skipped,
    })
}

fn search_names_as_admin(root: &Path, query: &str, progress: &Progress) -> io::Result<Vec<Entry>> {
    let args = [root.as_os_str(), OsStr::new(query)];
    let output = helper_output_cancellable("search-names", &args, progress)?;
    Ok(decode_entries(&output.stdout))
}

/// Liefert die Treffer und die Zahl der unlesbaren Ordner. Endet mit einem
/// Treffer über `limit`, damit der Aufrufer die Begrenzung erkennt.
fn search_names_local(
    root: &Path,
    query: &str,
    limit: usize,
    progress: &Progress,
) -> io::Result<(Vec<Entry>, usize)> {
    let needle = query.to_lowercase();
    let mut hits = Vec::new();
    let mut skipped = 0;
    // Breitensuche: Bei begrenzter Trefferzahl erscheinen die nächstgelegenen.
    let mut pending = VecDeque::from([root.to_path_buf()]);
    while let Some(directory) = pending.pop_front() {
        progress.check()?;
        let items = match fs::read_dir(&directory) {
            Ok(items) => items,
            Err(error) if directory == root => return Err(error),
            Err(error) => {
                // Inzwischen gelöschte Ordner sind nicht „unlesbar“.
                skipped += usize::from(error.kind() != ErrorKind::NotFound);
                continue;
            }
        };
        for item in items.flatten() {
            progress.check()?;
            let file_name = item.file_name();
            let name = file_name.to_string_lossy();
            if name.to_lowercase().contains(&needle) {
                hits.extend(Entry::from_path(item.path(), name.clone().into_owned()));
                if hits.len() > limit {
                    return Ok((hits, skipped));
                }
            }
            // `file_type` folgt Symlinks nicht.
            if item.file_type().is_ok_and(|kind| kind.is_dir()) && name != ".git" {
                pending.push_back(item.path());
            }
        }
    }
    Ok((hits, skipped))
}

fn path_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Liest ein Verzeichnis: Ordner zuerst, dann natürlich sortiert (`a2` vor `a10`).
pub fn read_dir(path: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    match read_dir_impl(path, show_hidden, false) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied && admin_session_active() => {
            let hidden = OsStr::new(if show_hidden { "1" } else { "0" });
            let stats = OsStr::new("0");
            let output = helper_output("list", &[path.as_os_str(), hidden, stats])?;
            Ok(decode_entries(&output.stdout))
        }
        result => result,
    }
}

/// Unterstützte Archivfamilien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Tar,
    Zip,
}

/// Erkennt unterstützte TAR- und ZIP-Endungen.
pub fn archive_kind(path: &Path) -> Option<ArchiveKind> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name.ends_with(".zip") {
        Some(ArchiveKind::Zip)
    } else if [
        ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tbz", ".tbz2", ".tar.zst",
        ".tzst",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
    {
        Some(ArchiveKind::Tar)
    } else {
        None
    }
}

/// Listet Archivpfade auf, ohne das Archiv zu entpacken.
pub fn list_archive(path: &Path, progress: &Progress) -> io::Result<Vec<String>> {
    if admin_session_active()
        && File::open(path).is_err_and(|error| error.kind() == ErrorKind::PermissionDenied)
    {
        let output = helper_output("list-archive", &[path.as_os_str()])?;
        return output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                String::from_utf8(entry.to_vec()).map_err(|_| {
                    io::Error::new(ErrorKind::InvalidData, "ungültiger Archivdateiname")
                })
            })
            .collect();
    }
    list_archive_local(path, progress)
}

/// Ruft `unzip`/`zipinfo` für genau dieses Archiv auf. Beide Programme deuten
/// `[`, `*` und `?` im Archivnamen als Platzhalter und könnten sonst ein anderes
/// Archiv öffnen; solche Namen werden über einen neutralen Symlink angesprochen.
fn with_zip_path<T>(path: &Path, run: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    let has_wildcard = path
        .as_os_str()
        .as_bytes()
        .iter()
        .any(|byte| b"[]*?\\".contains(byte));
    if !has_wildcard {
        return run(path);
    }
    let alias_dir = tempfile::tempdir()?;
    let alias = alias_dir.path().join("archive.zip");
    symlink(std::path::absolute(path)?, &alias)?;
    run(&alias)
}

fn list_archive_local(path: &Path, progress: &Progress) -> io::Result<Vec<String>> {
    let kind = archive_kind(path)
        .ok_or_else(|| io::Error::new(ErrorKind::Unsupported, "Archivformat nicht unterstützt"))?;
    let output = match kind {
        ArchiveKind::Tar => {
            let mut command = tool("tar");
            command.args(["--quoting-style=literal", "-tf"]).arg(path);
            run_tool(command, progress)
        }
        ArchiveKind::Zip => with_zip_path(path, |path| {
            let mut command = tool("unzip");
            command.arg("-Z1").arg(path);
            run_tool(command, progress)
        }),
    }
    .map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            io::Error::other(match kind {
                ArchiveKind::Tar => "tar ist nicht installiert",
                ArchiveKind::Zip => "unzip ist nicht installiert",
            })
        } else {
            error
        }
    })?;
    if !output.status.success() {
        return Err(tool_error(&output, "Archiv konnte nicht gelesen werden"));
    }
    let listing = std::str::from_utf8(&output.stdout).map_err(|_| {
        io::Error::new(
            ErrorKind::InvalidData,
            "Archiv enthält Dateinamen, die nicht als UTF-8 darstellbar sind",
        )
    })?;
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for line in listing.lines() {
        if line.chars().any(char::is_control) {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Archiv enthält einen Dateinamen mit Steuerzeichen",
            ));
        }
        validate_archive_member(Path::new(line))?;
        if entries.len() >= 100_000 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Archiv enthält mehr als 100.000 Einträge",
            ));
        }
        let mut normalized = PathBuf::new();
        for component in Path::new(line).components() {
            if let Component::Normal(part) = component {
                normalized.push(part);
            }
        }
        // `tar -C ordner .` legt als ersten Eintrag „./“ an: harmlos, aber ohne Namen.
        if normalized.as_os_str().is_empty() && line.starts_with('.') {
            entries.push(line.to_owned());
            continue;
        }
        if normalized.as_os_str().is_empty() || !seen.insert(normalized) {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("doppelter oder leerer Archivpfad: {line}"),
            ));
        }
        entries.push(line.to_owned());
    }
    Ok(entries)
}

/// Verhindert absolute Archivpfade und Pfadkomponenten, die aus dem Zielordner führen.
fn validate_archive_member(member: &Path) -> io::Result<()> {
    if member.as_os_str().is_empty()
        || member.is_absolute()
        || member.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("unsicherer Archivpfad: {}", member.display()),
        ));
    }
    Ok(())
}

/// Weist Symlinks, Hardlinks und Spezialdateien zurück. Sie könnten beim
/// Entpacken nachfolgende Einträge aus dem Zielverzeichnis heraus umleiten.
/// `expected` ist die Eintragszahl der Namensliste; weicht sie ab, enthält das
/// Archiv Namen mit Zeilenumbrüchen, die sich nicht zuverlässig prüfen lassen.
fn validate_archive_types(
    path: &Path,
    kind: ArchiveKind,
    expected: usize,
    progress: &Progress,
) -> io::Result<()> {
    let output = match kind {
        ArchiveKind::Tar => {
            let mut command = tool("tar");
            command
                .args(["--numeric-owner", "--quoting-style=escape", "-tvf"])
                .arg(path);
            run_tool(command, progress)
        }
        ArchiveKind::Zip => with_zip_path(path, |path| {
            let mut command = tool("zipinfo");
            command.arg("-l-h-t").arg(path);
            run_tool(command, progress)
        }),
    }?;
    if !output.status.success() {
        return Err(tool_error(
            &output,
            "Archivtypen konnten nicht geprüft werden",
        ));
    }
    let listing = String::from_utf8_lossy(&output.stdout);
    let (mut entries, mut expanded_bytes) = (0usize, 0u64);
    for line in listing.lines().filter(|line| !line.is_empty()) {
        // Jede Zeile beginnt mit dem Dateityp: '-' reguläre Datei, 'd' Ordner.
        // zipinfo meldet '?', wenn das Archiv keine Unix-Typbits enthält;
        // solche Einträge werden als reguläre Dateien entpackt.
        let entry_type = line.as_bytes()[0];
        let regular =
            matches!(entry_type, b'-' | b'd') || (kind == ArchiveKind::Zip && entry_type == b'?');
        if !regular {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Archiv enthält Symlinks, Hardlinks oder Spezialdateien",
            ));
        }
        let size_field = match kind {
            ArchiveKind::Tar => line.split_whitespace().nth(2),
            ArchiveKind::Zip => line.split_whitespace().nth(3),
        };
        let size = size_field
            .and_then(|field| field.parse::<u64>().ok())
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "ungültige Archivgröße"))?;
        entries += 1;
        expanded_bytes = expanded_bytes.saturating_add(size);
        if entries > 100_000 || expanded_bytes > 2 * 1024 * 1024 * 1024 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Archiv überschreitet das Sicherheitslimit (100.000 Einträge oder 2 GiB entpackte Daten)",
            ));
        }
    }
    if entries != expected {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "Archiv enthält nicht eindeutig prüfbare Dateinamen",
        ));
    }
    Ok(())
}

/// Verhindert, dass vorhandene Symlinks im Zielverzeichnis Archivpfade
/// beim Entpacken aus dem Ziel heraus umleiten.
fn validate_extraction_destination(destination: &Path, entries: &[String]) -> io::Result<()> {
    let components: Vec<_> = destination.components().collect();
    let mut current = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        match component {
            Component::RootDir => current.push("/"),
            Component::Prefix(prefix) => current.push(prefix.as_os_str()),
            Component::Normal(part) => current.push(part),
            Component::CurDir => continue,
            Component::ParentDir => {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "Archivziel enthält eine Parent-Pfadkomponente",
                ));
            }
        }
        let metadata = fs::symlink_metadata(&current)?;
        if metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("Archivziel enthält einen Symlink: {}", current.display()),
            ));
        }
        if index + 1 < components.len() && !metadata.is_dir() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Archivziel enthält eine nicht-Verzeichnis-Komponente",
            ));
        }
    }
    if !fs::symlink_metadata(destination)?.is_dir() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Archivziel ist kein Verzeichnis",
        ));
    }
    for entry in entries {
        let components: Vec<_> = Path::new(entry)
            .components()
            .filter_map(|component| match component {
                Component::Normal(part) => Some(part),
                _ => None,
            })
            .collect();
        let mut current = destination.to_path_buf();
        for (index, component) in components.iter().enumerate() {
            current.push(component);
            match fs::symlink_metadata(&current) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        format!("Archivziel enthält einen Symlink: {}", current.display()),
                    ));
                }
                Ok(metadata) if index + 1 < components.len() && !metadata.is_dir() => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidInput,
                        "Archivziel enthält eine nicht-Verzeichnis-Komponente",
                    ));
                }
                Ok(metadata)
                    if index + 1 == components.len()
                        && !(metadata.is_dir() && entry.ends_with('/')) =>
                {
                    return Err(io::Error::other(format!(
                        "„{entry}“ existiert bereits; nichts entpackt"
                    )));
                }
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => break,
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

/// Entpackt ein Archiv in das Ziel, ohne vorhandene Dateien zu überschreiben.
pub fn extract_archive(path: &Path, destination: &Path, progress: &Progress) -> io::Result<()> {
    let kind = archive_kind(path)
        .ok_or_else(|| io::Error::new(ErrorKind::Unsupported, "Archivformat nicht unterstützt"))?;
    if let Err(error) = File::open(path) {
        if error.kind() == ErrorKind::PermissionDenied && admin_session_active() {
            return helper_unit("extract", &[path.as_os_str(), destination.as_os_str()]);
        }
        return Err(error);
    }

    // Vor dem Aufruf externer Entpacker alle sichtbaren Archivpfade und
    // bereits vorhandenen Zielkomponenten prüfen. Sicherheitsfehler werden
    // niemals durch einen Root-Retry übergangen.
    let entries = list_archive(path, progress)?;
    validate_archive_types(path, kind, entries.len(), progress)?;
    validate_extraction_destination(destination, &entries)?;
    match extract_archive_contents(path, destination, kind, progress) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("extract", &[path.as_os_str(), destination.as_os_str()])
        }
        result => result,
    }
}

fn extract_archive_contents(
    path: &Path,
    destination: &Path,
    kind: ArchiveKind,
    progress: &Progress,
) -> io::Result<()> {
    let output = match kind {
        ArchiveKind::Tar => {
            let mut command = tool("tar");
            command
                .arg("--extract")
                .arg("--file")
                .arg(path)
                .arg("--directory")
                .arg(destination)
                .arg("--no-same-owner")
                .arg("--keep-old-files");
            run_tool(command, progress)
        }
        ArchiveKind::Zip => with_zip_path(path, |path| {
            let mut command = tool("unzip");
            command.arg("-n").arg(path).arg("-d").arg(destination);
            run_tool(command, progress)
        }),
    }?;
    if output.status.success() {
        Ok(())
    } else {
        Err(tool_error(&output, "Archiv konnte nicht entpackt werden"))
    }
}

/// Erstellt ein neues Archiv aus direkten Einträgen des Quellordners.
///
/// Das Archiv wird zunächst in einem temporären Verzeichnis auf demselben
/// Dateisystem erstellt und anschließend ohne Überschreiben veröffentlicht.
pub fn create_archive(
    destination: &Path,
    source_dir: &Path,
    sources: &[PathBuf],
    progress: &Progress,
) -> io::Result<()> {
    match create_archive_local(destination, source_dir, sources, progress) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            let mut args = vec![destination.as_os_str(), source_dir.as_os_str()];
            args.extend(sources.iter().map(|source| source.as_os_str()));
            helper_unit("archive-create", &args)
        }
        result => result,
    }
}

fn create_archive_local(
    destination: &Path,
    source_dir: &Path,
    sources: &[PathBuf],
    progress: &Progress,
) -> io::Result<()> {
    if sources.is_empty() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "keine Dateien ausgewählt",
        ));
    }
    let kind = archive_kind(destination).ok_or_else(|| {
        io::Error::new(
            ErrorKind::Unsupported,
            "Endung .tar, .tar.gz, .tar.xz, .tar.bz2, .tar.zst oder .zip verwenden",
        )
    })?;
    let names: Vec<&OsStr> = sources
        .iter()
        .map(|source| {
            if source.parent() != Some(source_dir) {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "Archivquellen müssen im aktuellen Ordner liegen",
                ));
            }
            source
                .file_name()
                .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "ungültiger Archiv-Eintrag"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stage = tempfile::Builder::new()
        .prefix(".lumen-archive-")
        .tempdir_in(parent)?;
    let staged_archive = stage.path().join(
        destination
            .file_name()
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "ungültiger Archivname"))?,
    );
    let mut command = match kind {
        ArchiveKind::Zip => {
            // -y speichert Symlinks als Links, statt ihren Zielen zu folgen.
            let mut command = tool("zip");
            command.arg("-ryq").arg(&staged_archive).arg("--");
            command
        }
        ArchiveKind::Tar => {
            let filename = destination
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            let mut command = tool("tar");
            command.arg("--no-unquote");
            if filename.ends_with(".tar.xz") || filename.ends_with(".txz") {
                command.arg("-cJf");
            } else if filename.ends_with(".tar.bz2")
                || filename.ends_with(".tbz")
                || filename.ends_with(".tbz2")
            {
                command.arg("-cjf");
            } else if filename.ends_with(".tar.zst") || filename.ends_with(".tzst") {
                command.arg("--zstd").arg("-cf");
            } else if filename.ends_with(".tar.gz") || filename.ends_with(".tgz") {
                command.arg("-czf");
            } else {
                command.arg("-cf");
            }
            command
                .arg(&staged_archive)
                .arg("-C")
                .arg(source_dir)
                .arg("--");
            command
        }
    };
    if kind == ArchiveKind::Zip {
        command.current_dir(source_dir);
    }
    command.args(names);
    let output = run_tool(command, progress)?;
    if !output.status.success() {
        return Err(tool_error(&output, "Archiv konnte nicht erstellt werden"));
    }
    rename(&staged_archive, destination)
}

/// Fügt Einträge zu einem bestehenden ZIP- oder unkomprimierten TAR-Archiv hinzu.
///
/// Vorhandene Archivpfade werden nicht überschrieben. Änderungen werden in einer
/// temporären Kopie vorbereitet und erst nach erfolgreichem Abschluss atomar ersetzt.
pub fn add_to_archive(
    archive: &Path,
    source_dir: &Path,
    sources: &[PathBuf],
    progress: &Progress,
) -> io::Result<()> {
    match add_to_archive_local(archive, source_dir, sources, progress) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            let mut args = vec![archive.as_os_str(), source_dir.as_os_str()];
            args.extend(sources.iter().map(|source| source.as_os_str()));
            helper_unit("archive-add", &args)
        }
        result => result,
    }
}

fn add_to_archive_local(
    archive: &Path,
    source_dir: &Path,
    sources: &[PathBuf],
    progress: &Progress,
) -> io::Result<()> {
    if sources.is_empty() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "keine Dateien zum Hinzufügen ausgewählt",
        ));
    }
    let kind = archive_kind(archive)
        .ok_or_else(|| io::Error::new(ErrorKind::Unsupported, "Archivformat nicht unterstützt"))?;
    if kind == ArchiveKind::Tar
        && !archive
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".tar")
    {
        return Err(io::Error::new(
            ErrorKind::Unsupported,
            "Hinzufügen ist bei TAR nur für unkomprimierte .tar-Archive möglich",
        ));
    }
    let metadata = fs::symlink_metadata(archive)?;
    if !metadata.file_type().is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Archiv muss eine reguläre Datei sein",
        ));
    }
    let names: Vec<&OsStr> = sources
        .iter()
        .map(|source| {
            if source.parent() != Some(source_dir) {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "Archivquellen müssen im aktuellen Ordner liegen",
                ));
            }
            source
                .file_name()
                .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "ungültiger Archiv-Eintrag"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let existing = list_archive(archive, progress)?;
    for name in &names {
        let name = name.to_string_lossy();
        if existing.iter().any(|entry| {
            let entry = entry.trim_start_matches("./").trim_end_matches('/');
            entry == name || entry.starts_with(&format!("{name}/"))
        }) {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                format!("Archiv enthält bereits „{name}“"),
            ));
        }
    }
    let parent = archive
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stage = tempfile::Builder::new()
        .suffix(if kind == ArchiveKind::Zip {
            ".zip"
        } else {
            ".tar"
        })
        .tempfile_in(parent)?;
    fs::copy(archive, stage.path())?;
    let mut command = match kind {
        ArchiveKind::Zip => {
            let mut command = tool("zip");
            command.arg("-ryq").arg(stage.path()).arg("--");
            command.current_dir(source_dir);
            command
        }
        ArchiveKind::Tar => {
            let mut command = tool("tar");
            command
                .args(["--no-unquote", "-rf"])
                .arg(stage.path())
                .arg("-C")
                .arg(source_dir)
                .arg("--");
            command
        }
    };
    command.args(names);
    let output = run_tool(command, progress)?;
    if !output.status.success() {
        return Err(tool_error(
            &output,
            "Einträge konnten nicht zum Archiv hinzugefügt werden",
        ));
    }
    fs::rename(stage.path(), archive)
}

/// Liest ein Verzeichnis und berechnet zusätzlich rekursive Statistiken echter Ordner.
#[cfg(test)]
pub fn read_dir_with_stats(path: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    match read_dir_impl(path, show_hidden, true) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied && admin_session_active() => {
            let hidden = OsStr::new(if show_hidden { "1" } else { "0" });
            let stats = OsStr::new("1");
            let output = helper_output("list", &[path.as_os_str(), hidden, stats])?;
            Ok(decode_entries(&output.stdout))
        }
        result => result,
    }
}

fn read_dir_impl(
    path: &Path,
    show_hidden: bool,
    include_directory_stats: bool,
) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut inaccessible_subdirectory = false;
    for item in fs::read_dir(path)? {
        // Einzelne unlesbare Einträge werden übersprungen, nicht das ganze Verzeichnis.
        let Ok(item) = item else {
            if admin_session_active() {
                inaccessible_subdirectory = true;
            }
            continue;
        };
        let name = item.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if let Some(mut entry) = Entry::from_path(item.path(), name) {
            if include_directory_stats && entry.is_dir && !entry.is_symlink {
                match directory_stats(&entry.path, &Progress::default()) {
                    Ok((bytes, count)) => {
                        entry.size = bytes;
                        entry.directory_items = Some(count);
                    }
                    Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                        inaccessible_subdirectory = true;
                        entry.size = 0;
                    }
                    Err(_) => entry.size = 0,
                }
            }
            entries.push(entry);
        } else if admin_session_active() {
            inaccessible_subdirectory = true;
        }
    }
    if inaccessible_subdirectory && admin_session_active() {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "Unterverzeichnis benötigt erhöhte Leserechte",
        ));
    }
    entries.sort_by(compare_entries);
    Ok(entries)
}

/// Ermittelt die rekursive Nutzdatenmenge und Elementanzahl eines Verzeichnisses.
///
/// Es werden alle Einträge einschließlich versteckter Dateien gezählt. Symlinks
/// zählen als ein Eintrag, ihre Ziele werden jedoch niemals verfolgt. Ist ein
/// Unterverzeichnis nicht lesbar, wird die Statistik als nicht verfügbar markiert.
pub fn directory_stats(root: &Path, progress: &Progress) -> io::Result<(u64, usize)> {
    let mut pending = vec![root.to_path_buf()];
    let (mut bytes, mut count) = (0u64, 0usize);
    while let Some(directory) = pending.pop() {
        progress.check()?;
        for item in fs::read_dir(&directory)? {
            let item = item?;
            let path = item.path();
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            count = count.saturating_add(1);
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    Ok((bytes, count))
}

fn compare_entries(a: &Entry, b: &Entry) -> Ordering {
    b.is_dir
        .cmp(&a.is_dir)
        .then_with(|| natural_cmp(&a.name, &b.name))
        .then_with(|| a.name.cmp(&b.name))
}

fn take_digits(chars: &mut Peekable<Chars<'_>>) -> String {
    let mut digits = String::new();
    while let Some(&c) = chars.peek() {
        if !c.is_ascii_digit() {
            break;
        }
        digits.push(c);
        chars.next();
    }
    digits.trim_start_matches('0').to_owned()
}

/// Natürlicher Vergleich ohne Beachtung der Groß-/Kleinschreibung.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (da, db) = (take_digits(&mut a), take_digits(&mut b));
                let order = da.len().cmp(&db.len()).then_with(|| da.cmp(&db));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Größe kompakt, z. B. `512B`, `1.5K`, `42M`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["K", "M", "G", "T", "P"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let suffix = UNITS.get(unit).copied().unwrap_or("?");
    if value < 10.0 {
        format!("{value:.1}{suffix}")
    } else {
        format!("{value:.0}{suffix}")
    }
}

/// Alter relativ zu `now`, z. B. `now`, `5m`, `3h`, `12d`, `4mo`, `2y`.
pub fn relative_age(modified: Option<SystemTime>, now: SystemTime) -> String {
    let Some(modified) = modified else {
        return "–".to_owned();
    };
    let secs = now.duration_since(modified).map_or(0, |age| age.as_secs());
    match secs {
        0..=59 => "now".to_owned(),
        60..=3_599 => format!("{}m", secs / 60),
        3_600..=86_399 => format!("{}h", secs / 3_600),
        86_400..=2_591_999 => format!("{}d", secs / 86_400),
        2_592_000..=31_535_999 => format!("{}mo", secs / 2_592_000),
        _ => format!("{}y", secs / 31_536_000),
    }
}

/// Fehlertext für die Anzeige.
pub fn describe(error: &io::Error) -> String {
    match error.kind() {
        ErrorKind::PermissionDenied => "Zugriff verweigert".to_owned(),
        ErrorKind::NotFound => "Nicht gefunden".to_owned(),
        ErrorKind::AlreadyExists => "Existiert bereits".to_owned(),
        _ => error.to_string(),
    }
}

/// Prüft einen Namen für Umbenennen und Neuanlage.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        Err("Name darf nicht leer sein".to_owned())
    } else if name.contains('/') || name.contains('\0') {
        Err("Name darf kein „/“ enthalten".to_owned())
    } else if name == "." || name == ".." {
        Err("Ungültiger Name".to_owned())
    } else if name.len() > MAX_NAME_BYTES {
        Err(format!(
            "Name ist zu lang (höchstens {MAX_NAME_BYTES} Byte)"
        ))
    } else {
        Ok(())
    }
}

/// Liest einen begrenzten Dateianfang. Bei fehlenden Leserechten wird
/// nach expliziter Sitzungsfreigabe der privilegierte Helfer verwendet.
pub fn read_file_prefix(path: &Path, max_bytes: u64) -> io::Result<(u64, Vec<u8>)> {
    let read_local = || -> io::Result<(u64, Vec<u8>)> {
        let metadata = fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "keine reguläre Datei",
            ));
        }
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(max_bytes).read_to_end(&mut bytes)?;
        Ok((metadata.len(), bytes))
    };
    match read_local() {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            let limit = max_bytes.to_string();
            let output = helper_output("read-file", &[path.as_os_str(), OsStr::new(&limit)])?;
            if output.stdout.len() < 8 {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "ungültige Helfer-Antwort",
                ));
            }
            let mut length = [0u8; 8];
            length.copy_from_slice(&output.stdout[..8]);
            Ok((u64::from_le_bytes(length), output.stdout[8..].to_vec()))
        }
        result => result,
    }
}

/// Entfernt Schreibrechte aus einem temporären Archiv-Mount.
pub fn make_archive_files_read_only(root: &Path) -> io::Result<()> {
    for item in fs::read_dir(root)? {
        let path = item?.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "Symlink im temporären Archiv-Mount",
            ));
        }
        if metadata.is_dir() {
            let mut permissions = metadata.permissions();
            permissions.set_mode(permissions.mode() | 0o700);
            fs::set_permissions(&path, permissions)?;
            make_archive_files_read_only(&path)?;
            let metadata = fs::metadata(&path)?;
            let mut permissions = metadata.permissions();
            permissions.set_mode((permissions.mode() | 0o500) & !0o7222);
            fs::set_permissions(&path, permissions)?;
        } else if metadata.is_file() {
            let mut permissions = metadata.permissions();
            permissions.set_mode((permissions.mode() | 0o400) & !0o7222);
            fs::set_permissions(path, permissions)?;
        }
    }
    let metadata = fs::metadata(root)?;
    let mut permissions = metadata.permissions();
    permissions.set_mode((permissions.mode() | 0o500) & !0o222);
    fs::set_permissions(root, permissions)
}

/// Stellt vor dem Drop des TempDir die Schreibrechte der Verzeichnisse wieder her.
pub fn make_archive_mount_writable(root: &Path) -> io::Result<()> {
    let metadata = fs::metadata(root)?;
    let mut permissions = metadata.permissions();
    permissions.set_mode(permissions.mode() | 0o700);
    fs::set_permissions(root, permissions)?;
    for item in fs::read_dir(root)? {
        let path = item?.path();
        if fs::symlink_metadata(&path)?.is_dir() {
            make_archive_mount_writable(&path)?;
        }
    }
    Ok(())
}

/// Temporäres Verzeichnis eines schreibgeschützt entpackten Archivs. Beim
/// Verwerfen werden die Schreibrechte wiederhergestellt und alles entfernt.
#[derive(Debug)]
pub struct ArchiveDir(tempfile::TempDir);

impl ArchiveDir {
    /// Entpackt `archive` in ein privates, schreibgeschütztes Verzeichnis.
    pub fn extract(archive: &Path, progress: &Progress) -> io::Result<Self> {
        let dir = Self(tempfile::TempDir::new()?);
        extract_archive(archive, dir.path(), progress)?;
        make_archive_files_read_only(dir.path())?;
        Ok(dir)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for ArchiveDir {
    fn drop(&mut self) {
        let _ = make_archive_mount_writable(self.0.path());
    }
}

/// Gibt dem Eigentümer Schreibrechte auf eine Kopie aus einem Archiv zurück.
pub fn add_owner_write(path: &Path) -> io::Result<()> {
    match add_owner_write_local(path) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied && admin_session_active() => {
            helper_unit("owner-write", &[path.as_os_str()])
        }
        result => result,
    }
}

fn add_owner_write_local(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    let mut permissions = metadata.permissions();
    permissions.set_mode(permissions.mode() | 0o200);
    fs::set_permissions(path, permissions)?;
    if metadata.is_dir() {
        for item in fs::read_dir(path)? {
            add_owner_write_local(&item?.path())?;
        }
    }
    Ok(())
}

/// Existiert etwas an diesem Pfad? Symlinks werden nicht verfolgt.
pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub fn create_file(path: &Path) -> io::Result<()> {
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(drop)
    {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("create-file", &[path.as_os_str()])
        }
        result => result,
    }
}

pub fn create_dir(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("create-dir", &[path.as_os_str()])
        }
        result => result,
    }
}

/// Setzt Unix-Modusbits ohne Symlinkziele zu verfolgen.
pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    if mode > 0o7777 {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "ungültiger Berechtigungsmodus",
        ));
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Symlink-Berechtigungen können nicht geändert werden",
        ));
    }
    if admin_session_active() {
        return helper_unit(
            "chmod",
            &[path.as_os_str(), OsStr::new(&format!("{mode:o}"))],
        );
    }
    let mut permissions = metadata.permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions)
}

/// Benennt atomar um, ohne ein bestehendes Ziel zu überschreiben.
///
/// Linux' RENAME_NOREPLACE schließt das klassische TOCTOU-Fenster zwischen
/// Existenzprüfung und Rename. Auch ein konkurrierender Prozess kann das Ziel
/// dadurch nicht unbemerkt ersetzen.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    match rustix::fs::renameat_with(
        rustix::fs::CWD,
        from,
        rustix::fs::CWD,
        to,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(io::Error::from)
    {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("rename", &[from.as_os_str(), to.as_os_str()])
        }
        result => result,
    }
}

/// Namen aller Einträge eines Ordners einschließlich der versteckten.
pub fn names_in(dir: &Path) -> io::Result<HashSet<OsString>> {
    match fs::read_dir(dir) {
        Ok(items) => Ok(items.flatten().map(|item| item.file_name()).collect()),
        Err(error) if error.kind() == ErrorKind::PermissionDenied && admin_session_active() => {
            Ok(read_dir(dir, true)?
                .iter()
                .filter_map(|entry| entry.path.file_name().map(OsStr::to_os_string))
                .collect())
        }
        Err(error) => Err(error),
    }
}

/// Eine einzelne Umbenennung: bisheriger und neuer Pfad.
pub type RenameStep = (PathBuf, PathBuf);

/// Belegte Namen je Ordner, damit jeder Ordner nur einmal gelesen wird.
#[derive(Debug, Default)]
struct Occupied(HashMap<PathBuf, HashSet<OsString>>);

impl Occupied {
    /// `exists` allein reicht nicht: In geschützten Ordnern sieht nur die
    /// Auflistung über die Admin-Sitzung alle Einträge.
    fn contains(&mut self, path: &Path) -> bool {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return true;
        };
        let names = self
            .0
            .entry(dir.to_path_buf())
            .or_insert_with(|| names_in(dir).unwrap_or_default());
        names.contains(name) || exists(path)
    }
}

/// Prüft eine Sammel-Umbenennung vollständig und ordnet sie so, dass die
/// Schritte nacheinander ausführbar sind. Dabei wird nichts verändert.
///
/// Ketten (a→b, b→c) laufen von hinten nach vorn, Kreise (a→b, b→a) über einen
/// Zwischennamen. Inhalte eines Ordners kommen vor dem Ordner selbst an die Reihe.
pub fn plan_renames(sources: &[PathBuf], names: &[String]) -> Result<Vec<RenameStep>, String> {
    if sources.len() != names.len() {
        return Err(format!(
            "{} Namen erwartet, {} gefunden",
            sources.len(),
            names.len()
        ));
    }
    let mut occupied = Occupied::default();
    let mut targets = HashSet::new();
    // Nach Pfadtiefe gruppiert: Die tiefsten Einträge werden zuerst umbenannt.
    let mut levels: BTreeMap<usize, Vec<RenameStep>> = BTreeMap::new();
    for (index, (source, name)) in sources.iter().zip(names).enumerate() {
        validate_name(name).map_err(|reason| format!("Zeile {}: {reason}", index + 1))?;
        if name.contains(['\n', '\r']) {
            return Err(format!(
                "Zeile {}: Name darf keinen Zeilenumbruch enthalten",
                index + 1
            ));
        }
        if !occupied.contains(source) {
            return Err(format!("„{}“ existiert nicht mehr", path_name(source)));
        }
        let target = source.with_file_name(name);
        if !targets.insert(target.clone()) {
            return Err(format!("Zeile {}: „{name}“ kommt doppelt vor", index + 1));
        }
        if *source != target {
            levels
                .entry(source.components().count())
                .or_default()
                .push((source.clone(), target));
        }
    }
    let moving: HashSet<&Path> = levels
        .values()
        .flatten()
        .map(|(from, _)| from.as_path())
        .collect();
    for (_, to) in levels.values().flatten() {
        if !moving.contains(to.as_path()) && occupied.contains(to) {
            return Err(format!("„{}“ existiert bereits", path_name(to)));
        }
    }
    let mut steps = Vec::new();
    for level in levels.values().rev() {
        order_renames(level, &mut occupied, &mut steps);
    }
    Ok(steps)
}

/// Ordnet Umbenennungen mit eindeutigen Quellen und Zielen.
fn order_renames(level: &[RenameStep], occupied: &mut Occupied, steps: &mut Vec<RenameStep>) {
    let by_source: HashMap<&Path, &RenameStep> =
        level.iter().map(|step| (step.0.as_path(), step)).collect();
    let mut done: HashSet<&Path> = HashSet::new();
    for first in level {
        // Der Kette folgen, bis ein Ziel frei ist oder sich der Kreis schließt.
        let mut chain: Vec<&RenameStep> = Vec::new();
        let mut next = Some(first);
        while let Some(step) = next.filter(|step| done.insert(step.0.as_path())) {
            chain.push(step);
            next = by_source.get(step.1.as_path()).copied();
        }
        let is_cycle = chain.last().is_some_and(|last| last.1 == first.0);
        if is_cycle {
            let parked = (0u32..)
                .map(|n| {
                    let name = format!(".lumen-rename-{}-{n}", std::process::id());
                    first.0.with_file_name(name)
                })
                .find(|path| !occupied.contains(path))
                .unwrap_or_else(|| first.0.with_file_name(".lumen-rename"));
            steps.push((first.0.clone(), parked.clone()));
            steps.extend(chain.iter().skip(1).rev().map(|step| (*step).clone()));
            steps.push((parked, first.1.clone()));
        } else {
            steps.extend(chain.iter().rev().map(|step| (*step).clone()));
        }
    }
}

/// Führt alle Umbenennungen aus oder keine: Bei einem Fehler oder Abbruch
/// werden die bereits erledigten zurückgenommen.
pub fn rename_all(steps: &[RenameStep], progress: &Progress) -> io::Result<()> {
    for (index, (from, to)) in steps.iter().enumerate() {
        let Err(error) = progress.check().and_then(|()| rename(from, to)) else {
            continue;
        };
        let stuck: Vec<String> = steps
            .iter()
            .take(index)
            .rev()
            .filter(|(from, to)| rename(to, from).is_err())
            .map(|(_, to)| format!("„{}“", path_name(to)))
            .collect();
        if stuck.is_empty() && error.kind() == ErrorKind::Interrupted {
            return Err(error);
        }
        let mut text = format!("„{}“: {}", path_name(from), describe(&error));
        if stuck.is_empty() {
            text.push_str(" – nichts umbenannt");
        } else {
            text.push_str(&format!(
                " – nicht zurückgenommen werden konnte: {}",
                stuck.join(", ")
            ));
        }
        return Err(io::Error::other(text));
    }
    Ok(())
}

/// Dieselben Schritte rückwärts.
pub fn reversed_renames(steps: &[RenameStep]) -> Vec<RenameStep> {
    steps
        .iter()
        .rev()
        .map(|(from, to)| (to.clone(), from.clone()))
        .collect()
}

/// Bezeichnen beide Pfade denselben Ordner, etwa einmal über einen Symlink?
pub fn same_directory(a: &Path, b: &Path) -> bool {
    a == b
        || match (fs::metadata(a), fs::metadata(b)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
}

/// Freier Zielpfad in `dir`: bei Namenskonflikt `name (copy)`, `name (copy 2)` …
///
/// `taken` nennt belegte Namen, die in einem geschützten Ordner nicht direkt
/// sichtbar sind; `reserved` solche, die gleich noch gebraucht werden.
pub fn unique_path(
    dir: &Path,
    name: &OsStr,
    is_dir: bool,
    taken: &HashSet<OsString>,
    reserved: &HashSet<OsString>,
) -> PathBuf {
    let first = dir.join(name);
    if !taken.contains(name) && !exists(&first) {
        return first;
    }
    let path = Path::new(name);
    let (stem, ext) = if is_dir {
        (name, None)
    } else {
        (path.file_stem().unwrap_or(name), path.extension())
    };
    (1u32..)
        .map(|n| {
            let mut candidate = OsString::from(stem);
            candidate.push(if n == 1 {
                " (copy)".to_owned()
            } else {
                format!(" (copy {n})")
            });
            if let Some(ext) = ext {
                candidate.push(".");
                candidate.push(ext);
            }
            candidate
        })
        .find(|name| !taken.contains(name) && !reserved.contains(name) && !exists(&dir.join(name)))
        .map_or(first, |name| dir.join(name))
}

/// Kopiert Datei, Ordner (rekursiv) oder Symlink (als Symlink).
///
/// Daten werden zunächst in einer zufällig benannten temporären Datei bzw.
/// einem temporären Verzeichnis neben dem Ziel aufgebaut und erst nach
/// erfolgreichem Abschluss atomar und ohne Überschreiben veröffentlicht.
pub fn copy_path(src: &Path, dest: &Path, progress: &Progress) -> io::Result<()> {
    match copy_path_local(src, dest, progress) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("copy", &[src.as_os_str(), dest.as_os_str()])
        }
        result => result,
    }
}

fn copy_path_local(src: &Path, dest: &Path, progress: &Progress) -> io::Result<()> {
    progress.check()?;
    let meta = fs::symlink_metadata(src)?;
    let kind = meta.file_type();
    let parent = dest
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    if kind.is_symlink() {
        let stage = tempfile::Builder::new()
            .prefix(".lumen-copy-")
            .tempdir_in(parent)?;
        let staged_link = stage.path().join("entry");
        symlink(fs::read_link(src)?, &staged_link)?;
        return rename(&staged_link, dest);
    }

    if kind.is_dir() {
        // Über Symlinks kann das Ziel auch dann im Quellordner liegen, wenn die
        // Pfade es nicht zeigen; die Kopie würde sich sonst endlos selbst enthalten.
        let inside_itself = match (parent.canonicalize(), src.canonicalize()) {
            (Ok(parent), Ok(src)) => parent.starts_with(src),
            _ => false,
        };
        if inside_itself || dest.starts_with(src) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Ordner kann nicht in sich selbst kopiert werden",
            ));
        }
        let stage = tempfile::Builder::new()
            .prefix(".lumen-copy-")
            .tempdir_in(parent)?;
        if let Err(error) = copy_dir_contents(src, stage.path(), progress) {
            cleanup_partial(stage.path());
            return Err(error);
        }
        if let Err(error) = rename(stage.path(), dest) {
            cleanup_partial(stage.path());
            return Err(error);
        }
        return Ok(());
    }

    if kind.is_file() {
        let input = File::open(src)?;
        let mut staged = tempfile::Builder::new()
            .prefix(".lumen-copy-")
            .tempfile_in(parent)?;
        loop {
            progress.check()?;
            let copied = io::copy(&mut (&input).take(COPY_CHUNK), staged.as_file_mut())?;
            if copied == 0 {
                break;
            }
            progress.add_bytes(copied);
        }
        staged.as_file().set_permissions(meta.permissions())?;
        keep_modified(staged.as_file(), &meta);
        staged
            .persist_noclobber(dest)
            .map(|_| ())
            .map_err(|error| error.error)?;
        return Ok(());
    }

    Err(io::Error::new(
        ErrorKind::Unsupported,
        "Spezialdatei kann nicht kopiert werden",
    ))
}

/// Überträgt die Änderungszeit; manche Dateisysteme unterstützen das nicht.
fn keep_modified(file: &File, meta: &fs::Metadata) {
    if let Ok(modified) = meta.modified() {
        let _ = file.set_modified(modified);
    }
}

/// Befüllt ein bereits exklusiv angelegtes temporäres Verzeichnis.
fn copy_dir_contents(src: &Path, dest: &Path, progress: &Progress) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    for item in fs::read_dir(src)? {
        let item = item?;
        copy_path(&item.path(), &dest.join(item.file_name()), progress)?;
    }
    if let Ok(directory) = File::open(dest) {
        keep_modified(&directory, &meta);
    }
    fs::set_permissions(dest, meta.permissions())
}

/// Entfernt eine unvollständige Kopie. Schreibrechte werden nur für den
/// Aufräumvorgang ergänzt; Symlink-Ziele werden niemals verfolgt.
fn cleanup_partial(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        let _ = fs::remove_file(path);
        return;
    }
    let mut permissions = meta.permissions();
    permissions.set_mode(permissions.mode() | 0o700);
    let _ = fs::set_permissions(path, permissions);
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            cleanup_partial(&entry.path());
        }
    }
    let _ = fs::remove_dir(path);
}

/// Verschiebt; über Dateisystemgrenzen hinweg durch sicheres Kopieren und Löschen.
pub fn move_path(src: &Path, dest: &Path, progress: &Progress) -> io::Result<()> {
    match move_path_local(src, dest, progress) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("move", &[src.as_os_str(), dest.as_os_str()])
        }
        result => result,
    }
}

fn move_path_local(src: &Path, dest: &Path, progress: &Progress) -> io::Result<()> {
    match rename(src, dest) {
        Err(error) if error.kind() == ErrorKind::CrossesDevices => {
            let is_dir = fs::symlink_metadata(src).is_ok_and(|meta| meta.is_dir());
            copy_path(src, dest, progress)?;
            remove_path(src).inspect_err(|_| {
                // Die Quelle ist noch da, die Kopie also überflüssig. Bei Ordnern
                // könnte die Quelle schon teilweise fehlen; dann bleibt die Kopie.
                if !is_dir {
                    let _ = remove_path(dest);
                }
            })
        }
        other => other,
    }
}

/// Löscht endgültig (Ordner rekursiv, Symlinks ohne ihr Ziel).
pub fn remove_path(path: &Path) -> io::Result<()> {
    match remove_path_local(path) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("remove", &[path.as_os_str()])
        }
        result => result,
    }
}

fn remove_path_local(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Tests dürfen den Papierkorb des Entwicklers nicht füllen.
#[cfg(test)]
fn user_data_home() -> io::Result<PathBuf> {
    let uid = rustix::process::getuid().as_raw();
    Ok(std::env::temp_dir().join(format!("lumen-test-data-{uid}")))
}

/// Datenverzeichnis des Benutzers nach XDG; darin liegt der Papierkorb.
#[cfg(not(test))]
fn user_data_home() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            return Ok(path);
        }
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "HOME ist nicht gesetzt"))?;
    Ok(PathBuf::from(home).join(".local/share"))
}

fn ensure_real_directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(io::Error::new(
            ErrorKind::PermissionDenied,
            format!(
                "Papierkorb-Pfad ist kein echtes Verzeichnis: {}",
                path.display()
            ),
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            match fs::DirBuilder::new().mode(0o700).create(path) {
                // Gleichzeitig von jemand anderem angelegt: noch einmal prüfen.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    ensure_real_directory(path)
                }
                result => result,
            }
        }
        Err(error) => Err(error),
    }
}

/// Ein Papierkorb nach freedesktop.org.
#[derive(Debug)]
struct TrashDir {
    root: PathBuf,
    files: PathBuf,
    info: PathBuf,
    /// Oberster Ordner des Laufwerks, falls der Papierkorb dort liegt. Seine
    /// Metadaten nennen den Ursprungsort relativ dazu.
    volume: Option<PathBuf>,
}

impl TrashDir {
    fn ensure(root: PathBuf, volume: Option<PathBuf>) -> io::Result<Self> {
        let files = root.join("files");
        let info = root.join("info");
        ensure_real_directory(&root)?;
        ensure_real_directory(&files)?;
        ensure_real_directory(&info)?;
        Ok(Self {
            root,
            files,
            info,
            volume,
        })
    }

    /// Persönlicher Papierkorb im Datenverzeichnis des Benutzers.
    fn home(data_home: &Path) -> io::Result<Self> {
        fs::create_dir_all(data_home)?;
        Self::ensure(fs::canonicalize(data_home)?.join("Trash"), None)
    }

    /// Papierkorb `.Trash-UID` auf dem Laufwerk von `path`.
    fn on_volume_of(path: &Path, uid: u32, as_invoker: bool) -> io::Result<Self> {
        let parent = path.parent().unwrap_or(Path::new("/")).canonicalize()?;
        let device = fs::metadata(&parent)?.dev();
        let volume = parent
            .ancestors()
            .take_while(|dir| fs::metadata(dir).is_ok_and(|meta| meta.dev() == device))
            .last()
            .unwrap_or(&parent)
            .to_path_buf();
        let root = volume.join(format!(".Trash-{uid}"));
        let is_new = !exists(&root);
        ensure_real_directory(&root)?;
        if is_new && as_invoker {
            chown_to_invoker(&root, false)?;
        }
        // Auf einem für alle beschreibbaren Laufwerk könnte ein anderer
        // Benutzer den Ordner angelegt haben, um an die Dateien zu kommen.
        if fs::symlink_metadata(&root)?.uid() != uid {
            return Err(io::Error::other(format!(
                "Papierkorb gehört einem anderen Benutzer: {}",
                root.display()
            )));
        }
        Self::ensure(root, Some(volume))
    }
}

fn encoded_trash_path(path: &Path) -> String {
    let mut encoded = String::new();
    for byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(byte) {
            encoded.push(*byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// Ein Eintrag im Papierkorb, der sich wiederherstellen lässt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashedItem {
    pub original: PathBuf,
    target: PathBuf,
    info: PathBuf,
}

/// Holt einen Eintrag an seinen ursprünglichen Ort zurück, ohne etwas zu überschreiben.
pub fn restore_trashed(item: &TrashedItem, progress: &Progress) -> io::Result<()> {
    move_path(&item.target, &item.original, progress)?;
    // Ohne die Datei wäre der Rest-Eintrag nur eine verwaiste Notiz.
    let _ = remove_path(&item.info);
    Ok(())
}

/// Verschiebt in den persönlichen Papierkorb unter `data_home`.
fn trash_native(
    path: &Path,
    data_home: &Path,
    as_invoker: bool,
    progress: &Progress,
) -> io::Result<TrashedItem> {
    trash_into(path, &TrashDir::home(data_home)?, as_invoker, progress)
}

/// Verschiebt nach der freedesktop.org-Spezifikation in einen Papierkorb. Im
/// sudo-Helfer (`as_invoker`) gehen neue Objekte an den Aufrufer.
fn trash_into(
    path: &Path,
    trash: &TrashDir,
    as_invoker: bool,
    progress: &Progress,
) -> io::Result<TrashedItem> {
    let give_to_invoker = |path: &Path, recursive: bool| {
        if as_invoker {
            chown_to_invoker(path, recursive)
        } else {
            Ok(())
        }
    };
    let TrashDir {
        root,
        files,
        info,
        volume,
    } = trash;
    give_to_invoker(root, false)?;
    give_to_invoker(files, false)?;
    give_to_invoker(info, false)?;

    let original = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let metadata = fs::symlink_metadata(&original)?;
    let resolved = match (original.parent(), original.file_name()) {
        (Some(parent), Some(name)) => parent.canonicalize()?.join(name),
        _ => original.clone(),
    };
    if files.starts_with(&resolved) {
        return Err(io::Error::other("Eintrag enthält den Papierkorb selbst"));
    }
    if resolved.starts_with(root) {
        return Err(io::Error::other(
            "Eintrag liegt bereits im Papierkorb (D löscht endgültig)",
        ));
    }
    let source_device = metadata.dev();
    let trash_device = fs::metadata(files)?.dev();
    let base_name = original.file_name().unwrap_or_else(|| OsStr::new("item"));

    let date = Command::new("date").arg("+%Y-%m-%dT%H:%M:%S").output()?;
    if !date.status.success() {
        return Err(io::Error::other(
            "Datum für Papierkorb-Metadaten konnte nicht ermittelt werden",
        ));
    }
    let date = String::from_utf8_lossy(&date.stdout).trim().to_owned();
    let contents = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encoded_trash_path(
            volume
                .as_ref()
                .and_then(|volume| resolved.strip_prefix(volume).ok())
                .unwrap_or(&original)
        ),
        date
    );

    for suffix in 0u32..100_000 {
        let mut name = base_name.to_os_string();
        if suffix > 0 {
            name.push(format!(".{suffix}"));
        }
        let target = files.join(&name);
        name.push(".trashinfo");
        let info_path = info.join(name);
        if exists(&target) {
            continue;
        }
        // Die exklusiv angelegte Notiz reserviert den Namen, auch gegenüber
        // anderen Programmen, die gleichzeitig in den Papierkorb verschieben.
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let moved = file
            .write_all(contents.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| give_to_invoker(&info_path, false))
            .and_then(|()| move_path(&original, &target, progress));
        if let Err(error) = moved {
            let _ = fs::remove_file(&info_path);
            if error.kind() == ErrorKind::AlreadyExists {
                continue;
            }
            return Err(error);
        }
        if source_device != trash_device {
            if let Err(error) = give_to_invoker(&target, true) {
                let _ = move_path(&target, &original, &Progress::default());
                let _ = fs::remove_file(&info_path);
                return Err(error);
            }
        }
        return Ok(TrashedItem {
            original,
            target,
            info: info_path,
        });
    }
    Err(io::Error::other("Kein freier Name im Papierkorb verfügbar"))
}

/// Legt den Vorgänger einer zu ersetzenden Datei so in einen Papierkorb, dass er
/// sich sicher wiederherstellen lässt. `gio` scheidet dafür aus, weil es den
/// Ablageort nicht nennt. Andere Laufwerke erhalten ihren eigenen Papierkorb:
/// Umbenennen ist schnell und bewahrt Eigentümer und Rechte.
pub fn set_aside(path: &Path, progress: &Progress) -> io::Result<TrashedItem> {
    let data_home = user_data_home()?;
    let uid = rustix::process::getuid().as_raw();
    match set_aside_in(path, &data_home, uid, false, progress) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied && admin_session_active() => {
            let output = helper_output("set-aside", &[path.as_os_str(), data_home.as_os_str()])?;
            decode_trashed(path, &output.stdout)
                .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "ungültige Helfer-Antwort"))
        }
        result => result,
    }
}

fn set_aside_in(
    path: &Path,
    data_home: &Path,
    uid: u32,
    as_invoker: bool,
    progress: &Progress,
) -> io::Result<TrashedItem> {
    let device = fs::symlink_metadata(path)?.dev();
    let home = TrashDir::home(data_home)?;
    if device == fs::metadata(&home.files)?.dev() {
        return trash_into(path, &home, as_invoker, progress);
    }
    match TrashDir::on_volume_of(path, uid, as_invoker) {
        Ok(volume) => trash_into(path, &volume, as_invoker, progress),
        // Mit Admin-Rechten ginge beim Kopieren der Eigentümer verloren.
        Err(error) if as_invoker || admin_session_active() => Err(error),
        Err(_) => trash_into(path, &home, as_invoker, progress),
    }
}

fn encode_trashed(item: &TrashedItem) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    output.write_all(item.target.as_os_str().as_bytes())?;
    output.write_all(&[0])?;
    output.write_all(item.info.as_os_str().as_bytes())?;
    output.flush()
}

fn decode_trashed(original: &Path, output: &[u8]) -> Option<TrashedItem> {
    let mut fields = output
        .split(|byte| *byte == 0)
        .map(|field| PathBuf::from(OsString::from_vec(field.to_vec())));
    Some(TrashedItem {
        original: original.to_path_buf(),
        target: fields.next()?,
        info: fields.next()?,
    })
}

fn trash_with_gio(path: &Path) -> io::Result<()> {
    let output = tool("gio")
        .arg("trash")
        .arg("--")
        .arg(path)
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(tool_error(&output, "Papierkorb nicht verfügbar"))
    }
}

/// Verschiebt in den Papierkorb und liefert, was zum Wiederherstellen nötig ist.
pub fn trash(path: &Path, progress: &Progress) -> io::Result<Option<TrashedItem>> {
    trash_to(path, &user_data_home()?, progress)
}

/// Auf dem Dateisystem des Papierkorbs genügt ein Umbenennen. Andere Laufwerke
/// haben eigene Papierkörbe, um die sich `gio` kümmert; ohne `gio` wird in den
/// persönlichen Papierkorb kopiert.
fn trash_to(path: &Path, data_home: &Path, progress: &Progress) -> io::Result<Option<TrashedItem>> {
    let files = TrashDir::home(data_home)?.files;
    if fs::symlink_metadata(path)?.dev() == fs::metadata(&files)?.dev() {
        return trash_native(path, data_home, false, progress).map(Some);
    }
    match trash_with_gio(path) {
        Ok(()) => Ok(None),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            trash_native(path, data_home, false, progress).map(Some)
        }
        Err(error) if error.kind() == ErrorKind::PermissionDenied && admin_session_active() => {
            let output = helper_output("trash", &[path.as_os_str(), data_home.as_os_str()])?;
            Ok(decode_trashed(path, &output.stdout))
        }
        Err(error) => Err(error),
    }
}

/// Öffnet mit der Standardanwendung (`xdg-open`), losgelöst vom Terminal.
pub fn open_detached(path: &Path) -> io::Result<()> {
    let mut child = Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    // Der Thread räumt den Prozess ab, damit kein Zombie zurückbleibt.
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn set_mode_changes_regular_file_permissions_without_following_symlinks() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let file = tmp.path().join("mode.txt");
        fs::write(&file, "mode")?;
        set_mode(&file, 0o640)?;
        assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o7777, 0o640);
        let link = tmp.path().join("link");
        symlink(&file, &link)?;
        assert!(set_mode(&link, 0o600).is_err());
        assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o7777, 0o640);
        Ok(())
    }

    #[test]
    fn privileged_helper_dispatches_filesystem_operations() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let path = tmp.path().join("helper-created.txt");
        super::privileged_helper(&[OsString::from("create-file"), path.clone().into_os_string()])?;
        assert!(path.is_file());
        let renamed = tmp.path().join("helper-renamed.txt");
        super::privileged_helper(&[
            OsString::from("rename"),
            path.into_os_string(),
            renamed.clone().into_os_string(),
        ])?;
        assert!(renamed.is_file());
        super::privileged_helper(&[OsString::from("remove"), renamed.clone().into_os_string()])?;
        assert!(!renamed.exists());
        Ok(())
    }

    #[test]
    fn archive_mount_files_are_read_only_but_removable() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let root = tmp.path().join("mount");
        fs::create_dir(&root)?;
        let file = root.join("payload.txt");
        fs::write(&file, "payload")?;
        let mut original_permissions = fs::metadata(&file)?.permissions();
        original_permissions.set_mode(0o4755);
        fs::set_permissions(&file, original_permissions)?;
        make_archive_files_read_only(&root)?;
        let mode = fs::metadata(&file)?.permissions().mode();
        let directory_mode = fs::metadata(&root)?.permissions().mode();
        assert_eq!(mode & 0o222, 0);
        assert_eq!(mode & 0o7000, 0);
        assert_eq!(directory_mode & 0o222, 0);
        make_archive_mount_writable(&root)?;
        fs::remove_dir_all(&root)?;
        Ok(())
    }

    #[test]
    fn privileged_helper_trashes_into_the_callers_data_home() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let data_home = tmp.path().join("data");
        fs::create_dir(&data_home)?;
        let source = tmp.path().join("secret file.txt");
        fs::write(&source, "trash payload")?;

        super::privileged_helper(&[
            OsString::from("trash"),
            source.clone().into_os_string(),
            data_home.clone().into_os_string(),
        ])?;

        assert!(!source.exists());
        let files = data_home.join("Trash/files");
        let info = data_home.join("Trash/info");
        let trashed = fs::read_dir(&files)?
            .next()
            .ok_or_else(|| io::Error::other("Papierkorb-Datei fehlt"))??;
        assert_eq!(fs::read_to_string(trashed.path())?, "trash payload");
        let info_file = info.join(format!(
            "{}.trashinfo",
            trashed.file_name().to_string_lossy()
        ));
        let contents = fs::read_to_string(info_file)?;
        assert!(contents.contains("[Trash Info]"));
        assert!(contents.contains("Path="));
        assert!(contents.contains("secret%20file.txt"));
        assert!(contents.contains("DeletionDate="));
        Ok(())
    }

    #[test]
    fn privileged_listing_protocol_preserves_non_utf8_paths() {
        let path = b"/tmp/lumen-invalid-\xff";
        let fields: [&[u8]; 9] = [path, b"0", b"0", b"0", b"0", b"42", b"", b"", b"33188"];
        let mut payload = Vec::new();
        for field in fields {
            payload.extend_from_slice(field);
            payload.push(0);
        }
        let entries = super::decode_entries(&payload);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path.as_os_str().as_bytes(), path,);
        assert_eq!(entries[0].size, 42);
    }

    #[test]
    fn archive_member_rejects_traversal_and_absolute_paths() {
        for unsafe_path in ["../outside", "nested/../../outside", "/etc/passwd"] {
            let error = super::validate_archive_member(std::path::Path::new(unsafe_path))
                .expect_err("unsicherer Archivpfad muss abgewiesen werden");
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn archive_member_accepts_normal_relative_paths() {
        for safe_path in ["file.txt", "nested/file.txt", "./nested/file.txt"] {
            super::validate_archive_member(std::path::Path::new(safe_path))
                .expect("normaler relativer Pfad muss erlaubt sein");
        }
    }

    use super::*;
    use crate::testutil::TempDir;
    use std::time::Duration;

    #[test]
    fn directory_stats_count_nested_hidden_entries_without_following_symlinks() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let root = tmp.path().join("root");
        let nested = root.join("nested");
        fs::create_dir_all(&nested)?;
        fs::write(nested.join("visible.txt"), "12345")?;
        fs::write(root.join(".hidden"), "xx")?;
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("not-counted"), "a much larger file")?;
        symlink(&outside, root.join("linked"))?;

        assert_eq!(directory_stats(&root, &Progress::default())?, (7, 4));
        let entries = read_dir_with_stats(tmp.path(), false)?;
        let folder = entries
            .iter()
            .find(|entry| entry.name == "root")
            .ok_or_else(|| io::Error::other("root fehlt"))?;
        assert_eq!(folder.size, 7);
        assert_eq!(folder.directory_items, Some(4));
        Ok(())
    }

    #[test]
    fn tar_archive_can_be_created_listed_and_extracted_without_overwriting() -> io::Result<()> {
        if Command::new("tar").arg("--version").output().is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let source = tmp.path().join("source");
        fs::create_dir(&source)?;
        fs::write(source.join("file.txt"), "archive data")?;
        let archive = tmp.path().join("bundle.tar.gz");
        create_archive(
            &archive,
            tmp.path(),
            std::slice::from_ref(&source),
            &Progress::default(),
        )?;
        let entries = list_archive(&archive, &Progress::default())?;
        assert!(entries.iter().any(|entry| entry == "source/file.txt"));

        let destination = tmp.path().join("extracted");
        fs::create_dir(&destination)?;
        extract_archive(&archive, &destination, &Progress::default())?;
        let extracted = destination.join("source/file.txt");
        assert_eq!(fs::read_to_string(&extracted)?, "archive data");

        fs::write(&extracted, "keep existing data")?;
        assert!(extract_archive(&archive, &destination, &Progress::default()).is_err());
        assert_eq!(fs::read_to_string(extracted)?, "keep existing data");
        Ok(())
    }

    #[test]
    fn extraction_rejects_tar_path_traversal_before_writing() -> io::Result<()> {
        if Command::new("tar").arg("--version").output().is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let source = tmp.path().join("source");
        let destination = tmp.path().join("destination");
        fs::create_dir(&source)?;
        fs::create_dir(&destination)?;
        fs::write(source.join("safe.txt"), "must not escape")?;
        let archive = tmp.path().join("malicious.tar");
        let output = Command::new("tar")
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg("--transform=s|safe.txt|../escape.txt|")
            .arg("--")
            .arg("safe.txt")
            .output()?;
        if !output.status.success() {
            return Ok(());
        }

        let error = extract_archive(&archive, &destination, &Progress::default())
            .expect_err("Traversal-Eintrag muss vor dem Entpacken abgewiesen werden");
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(!tmp.path().join("escape.txt").exists());
        assert!(!destination.join("escape.txt").exists());
        Ok(())
    }

    #[test]
    fn extraction_rejects_existing_symlink_components_in_destination() -> io::Result<()> {
        if Command::new("tar").arg("--version").output().is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let source = tmp.path().join("source");
        let destination = tmp.path().join("destination");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(source.join("nested"))?;
        fs::create_dir(&destination)?;
        fs::create_dir(&outside)?;
        fs::write(source.join("nested/escape.txt"), "must stay out")?;
        symlink(&outside, destination.join("nested"))?;
        let archive = tmp.path().join("nested.tar");
        let output = Command::new("tar")
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg("--")
            .arg("nested")
            .output()?;
        assert!(output.status.success());

        let error = extract_archive(&archive, &destination, &Progress::default())
            .expect_err("Symlink im Zielpfad muss abgewiesen werden");
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(!outside.join("escape.txt").exists());
        Ok(())
    }

    #[test]
    fn extraction_rejects_tar_symlinks_before_writing() -> io::Result<()> {
        if Command::new("tar").arg("--version").output().is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let source = tmp.path().join("source");
        let destination = tmp.path().join("destination");
        fs::create_dir(&source)?;
        fs::create_dir(&destination)?;
        symlink("../../outside", source.join("link"))?;
        let archive = tmp.path().join("symlink.tar");
        let output = Command::new("tar")
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg("--")
            .arg("link")
            .output()?;
        assert!(output.status.success());

        let error = extract_archive(&archive, &destination, &Progress::default())
            .expect_err("Symlink-Eintrag muss abgewiesen werden");
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(!destination.join("link").exists());
        Ok(())
    }

    #[test]
    fn uncompressed_tar_archive_accepts_new_entries_without_duplicates() -> io::Result<()> {
        if Command::new("tar").arg("--version").output().is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let first = tmp.path().join("first.txt");
        let second = tmp.path().join("second.txt");
        fs::write(&first, "one")?;
        fs::write(&second, "two")?;
        let archive = tmp.path().join("bundle.tar");
        create_archive(
            &archive,
            tmp.path(),
            std::slice::from_ref(&first),
            &Progress::default(),
        )?;
        add_to_archive(
            &archive,
            tmp.path(),
            std::slice::from_ref(&second),
            &Progress::default(),
        )?;
        let entries = list_archive(&archive, &Progress::default())?;
        assert!(entries.iter().any(|entry| entry == "first.txt"));
        assert!(entries.iter().any(|entry| entry == "second.txt"));
        assert!(
            add_to_archive(
                &archive,
                tmp.path(),
                std::slice::from_ref(&first),
                &Progress::default()
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn zip_archive_accepts_new_entries() -> io::Result<()> {
        if Command::new("zip").arg("-v").output().is_err()
            || Command::new("unzip").arg("-v").output().is_err()
        {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let first = tmp.path().join("first.txt");
        let second = tmp.path().join("second.txt");
        fs::write(&first, "one")?;
        fs::write(&second, "two")?;
        let archive = tmp.path().join("bundle.zip");
        create_archive(
            &archive,
            tmp.path(),
            std::slice::from_ref(&first),
            &Progress::default(),
        )?;
        add_to_archive(
            &archive,
            tmp.path(),
            std::slice::from_ref(&second),
            &Progress::default(),
        )?;
        let entries = list_archive(&archive, &Progress::default())?;
        assert!(entries.iter().any(|entry| entry == "first.txt"));
        assert!(entries.iter().any(|entry| entry == "second.txt"));
        Ok(())
    }

    #[test]
    fn archive_listing_rejects_duplicate_member_paths() -> io::Result<()> {
        if Command::new("tar").arg("--version").output().is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let source = tmp.path().join("source");
        fs::create_dir(&source)?;
        fs::write(source.join("duplicate.txt"), "same")?;
        let archive = tmp.path().join("duplicate.tar");
        let create = Command::new("tar")
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg("--")
            .arg("duplicate.txt")
            .output()?;
        assert!(create.status.success());
        let append = Command::new("tar")
            .arg("-rf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg("--")
            .arg("duplicate.txt")
            .output()?;
        assert!(append.status.success());

        let error = list_archive(&archive, &Progress::default())
            .expect_err("doppelte Archivpfade müssen abgewiesen werden");
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        Ok(())
    }

    #[test]
    fn zip_archive_extracts_after_type_and_size_validation() -> io::Result<()> {
        if Command::new("zip").arg("-v").output().is_err()
            || Command::new("unzip").arg("-v").output().is_err()
        {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let source = tmp.path().join("source");
        fs::create_dir(&source)?;
        fs::write(source.join("inside.txt"), "zip payload")?;
        let archive = tmp.path().join("sample.zip");
        create_archive(
            &archive,
            &source,
            &[source.join("inside.txt")],
            &Progress::default(),
        )?;
        let destination = tmp.path().join("destination");
        fs::create_dir(&destination)?;
        extract_archive(&archive, &destination, &Progress::default())?;
        assert_eq!(
            fs::read_to_string(destination.join("inside.txt"))?,
            "zip payload"
        );
        Ok(())
    }

    /// Baut ein ZIP-Verzeichnis mit einem Eintrag ohne Unix-Typbits.
    fn zip_without_type_bits(name: &str, claimed_size: u32) -> Vec<u8> {
        let name_len = u16::try_from(name.len()).unwrap_or(0).to_le_bytes();
        let mut common = Vec::new();
        common.extend([0u8; 12]); // Flags, Methode, Zeit, Datum, CRC
        common.extend(1u32.to_le_bytes());
        common.extend(claimed_size.to_le_bytes());
        common.extend(name_len);
        common.extend([0u8; 2]);

        let mut zip = b"PK\x03\x04\x14\x00".to_vec();
        zip.extend(&common);
        zip.extend(name.as_bytes());
        zip.push(b'x');
        let directory = u32::try_from(zip.len()).unwrap_or(0);
        zip.extend(b"PK\x01\x02\x14\x03\x14\x00");
        zip.extend(&common);
        zip.extend([0u8; 6]); // Kommentar, Datenträger, interne Attribute
        zip.extend((0o600u32 << 16).to_le_bytes());
        zip.extend(0u32.to_le_bytes());
        zip.extend(name.as_bytes());
        let directory_len = u32::try_from(zip.len()).unwrap_or(0) - directory;
        zip.extend(b"PK\x05\x06\x00\x00\x00\x00\x01\x00\x01\x00");
        zip.extend(directory_len.to_le_bytes());
        zip.extend(directory.to_le_bytes());
        zip.extend([0u8; 2]);
        zip
    }

    #[test]
    fn zip_entries_without_type_bits_count_towards_the_size_limit() -> io::Result<()> {
        if Command::new("zipinfo").output().is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let check = |size| {
            let archive = tmp.path().join("plain.zip");
            fs::write(&archive, zip_without_type_bits("a.txt", size))?;
            validate_archive_types(&archive, ArchiveKind::Zip, 1, &Progress::default())
        };
        check(1)?;
        let error = check(3_000_000_000).expect_err("Größenlimit muss greifen");
        assert!(error.to_string().contains("Sicherheitslimit"), "{error}");
        Ok(())
    }

    #[test]
    fn zip_names_with_wildcards_open_exactly_that_archive() -> io::Result<()> {
        if Command::new("zip").arg("-v").output().is_err()
            || Command::new("unzip").arg("-v").output().is_err()
        {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let progress = Progress::default();
        for (archive, member) in [("a1.zip", "wrong.txt"), ("a[1].zip", "right.txt")] {
            let source = tmp.path().join(member);
            fs::write(&source, member)?;
            create_archive(&tmp.path().join(archive), tmp.path(), &[source], &progress)?;
        }
        let archive = tmp.path().join("a[1].zip");
        assert_eq!(list_archive(&archive, &progress)?, ["right.txt"]);
        let destination = tmp.path().join("out");
        fs::create_dir(&destination)?;
        extract_archive(&archive, &destination, &progress)?;
        assert!(destination.join("right.txt").exists());
        assert!(!destination.join("wrong.txt").exists());
        Ok(())
    }

    #[test]
    fn tar_listing_keeps_umlauts_and_backslashes() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let names = ["grün.txt", "a\\b"];
        let sources: Vec<PathBuf> = names.iter().map(|name| tmp.path().join(name)).collect();
        for source in &sources {
            fs::write(source, "x")?;
        }
        let archive = tmp.path().join("names.tar");
        create_archive(&archive, tmp.path(), &sources, &Progress::default())?;
        assert_eq!(list_archive(&archive, &Progress::default())?, names);
        Ok(())
    }

    #[test]
    fn tar_of_current_directory_can_be_extracted() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let source = tmp.path().join("source");
        let destination = tmp.path().join("out");
        fs::create_dir(&source)?;
        fs::create_dir(&destination)?;
        fs::write(source.join("a.txt"), "a")?;
        let archive = tmp.path().join("dot.tar");
        let status = Command::new("tar")
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg(".")
            .status()?;
        assert!(status.success());
        extract_archive(&archive, &destination, &Progress::default())?;
        assert_eq!(fs::read_to_string(destination.join("a.txt"))?, "a");
        Ok(())
    }

    #[test]
    fn trashed_entries_can_be_restored_without_overwriting() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let data_home = tmp.path().join("data");
        let progress = Progress::default();
        let file = tmp.path().join("notiz.txt");
        fs::write(&file, "alt")?;
        let item = trash_to(&file, &data_home, &progress)?
            .ok_or_else(|| io::Error::other("Papierkorb-Eintrag fehlt"))?;
        assert!(!exists(&file) && exists(&item.info));

        fs::write(&file, "neu")?;
        assert!(restore_trashed(&item, &progress).is_err());
        assert_eq!(fs::read_to_string(&file)?, "neu");

        fs::remove_file(&file)?;
        restore_trashed(&item, &progress)?;
        assert_eq!(fs::read_to_string(&file)?, "alt");
        assert!(!exists(&item.info) && !exists(&item.target));

        // Der Papierkorb selbst und sein Inhalt sind keine gültigen Ziele.
        assert!(trash_to(&data_home, &data_home, &progress).is_err());
        assert!(trash_to(&data_home.join("Trash/files"), &data_home, &progress).is_err());
        assert!(data_home.join("Trash/files").is_dir());
        Ok(())
    }

    #[test]
    fn replaced_files_use_the_trash_of_their_own_volume() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
            return Ok(());
        };
        let volume = PathBuf::from("/dev/shm");
        let device = fs::metadata(&volume)?.dev();
        if device == fs::metadata(tmp.path())?.dev() || fs::metadata("/dev")?.dev() == device {
            return Ok(());
        }
        let uid = rustix::process::getuid().as_raw();
        let trash = volume.join(format!(".Trash-{uid}"));
        let existed = exists(&trash);
        let file = other.path().join("wichtig ü.txt");
        fs::write(&file, "alt")?;
        let inode = fs::metadata(&file)?.ino();

        let progress = Progress::default();
        let item = set_aside_in(&file, tmp.path(), uid, false, &progress)?;
        assert!(item.target.starts_with(&trash));
        assert!(!file.exists());
        let info = fs::read_to_string(&item.info)?;
        assert!(
            info.contains("Path=lumen") || info.contains("Path=.tmp"),
            "{info}"
        );
        restore_trashed(&item, &progress)?;
        // Umbenannt statt kopiert: Eigentümer und Rechte bleiben zwangsläufig gleich.
        assert_eq!(fs::metadata(&file)?.ino(), inode);

        // Ein Papierkorb, der jemand anderem gehört, wird nicht benutzt.
        let foreign = TrashDir::on_volume_of(&file, uid, false).map(|_| ());
        assert!(foreign.is_ok());
        if !existed {
            fs::remove_dir_all(&trash)?;
        }
        if uid == 0 {
            let strange = volume.join(".Trash-4242");
            let refused = TrashDir::on_volume_of(&file, 4242, false).is_err();
            let _ = fs::remove_dir(strange);
            assert!(refused);
        }
        Ok(())
    }

    #[test]
    fn simultaneous_trashing_never_picks_the_same_name() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let data_home = tmp.path().join("data");
        fs::create_dir(&data_home)?;
        let results: Vec<io::Result<TrashedItem>> = thread::scope(|scope| {
            let workers: Vec<_> = (0..12)
                .map(|index| {
                    let dir = tmp.path().join(index.to_string());
                    let data_home = &data_home;
                    scope.spawn(move || {
                        fs::create_dir(&dir)?;
                        fs::write(dir.join("gleich"), index.to_string())?;
                        trash_native(&dir.join("gleich"), data_home, false, &Progress::default())
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|_| Err(io::Error::other("Panik")))
                })
                .collect()
        });
        for (index, item) in results.into_iter().enumerate() {
            let item = item?;
            assert_eq!(fs::read_to_string(&item.target)?, index.to_string());
            restore_trashed(&item, &Progress::default())?;
        }
        assert!(names_in(&data_home.join("Trash/info"))?.is_empty());
        Ok(())
    }

    #[test]
    fn same_directory_sees_through_symlinks() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let real = tmp.path().join("real");
        fs::create_dir(&real)?;
        let link = tmp.path().join("link");
        symlink(&real, &link)?;
        assert!(same_directory(&real, &link));
        assert!(!same_directory(&real, tmp.path()));
        assert!(!same_directory(&real, &tmp.path().join("fehlt")));
        Ok(())
    }

    #[test]
    fn copy_into_itself_through_a_symlink_is_rejected() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("inner"))?;
        let link = tmp.path().join("link");
        symlink(src.join("inner"), &link)?;
        let error = copy_path(&src, &link.join("copy"), &Progress::default()).err();
        assert_eq!(error.map(|e| e.kind()), Some(ErrorKind::InvalidInput));
        assert_eq!(fs::read_dir(src.join("inner"))?.count(), 0);
        Ok(())
    }

    #[test]
    fn cancelled_copy_leaves_nothing_behind() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let src = tmp.path().join("src");
        fs::create_dir(&src)?;
        fs::write(src.join("file"), "data")?;
        let progress = Progress::default();
        progress.cancel();
        let error = copy_path(&src, &tmp.path().join("dest"), &progress).err();
        assert_eq!(error.map(|e| e.kind()), Some(ErrorKind::Interrupted));
        assert_eq!(fs::read_dir(tmp.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn cancelled_tools_are_stopped() {
        let progress = std::sync::Arc::new(Progress::default());
        let canceller = std::sync::Arc::clone(&progress);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            canceller.cancel();
        });
        let mut command = Command::new("sleep");
        command.arg("30");
        let started = std::time::Instant::now();
        let error = run_tool(command, &progress).err();
        assert_eq!(error.map(|e| e.kind()), Some(ErrorKind::Interrupted));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn copies_keep_the_modification_time() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let src = tmp.path().join("src");
        fs::create_dir(&src)?;
        fs::write(src.join("file"), "data")?;
        let old = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        File::open(src.join("file"))?.set_modified(old)?;
        File::open(&src)?.set_modified(old)?;
        let dest = tmp.path().join("dest");
        copy_path(&src, &dest, &Progress::default())?;
        assert_eq!(fs::metadata(dest.join("file"))?.modified()?, old);
        assert_eq!(fs::metadata(&dest)?.modified()?, old);
        Ok(())
    }

    #[test]
    fn content_search_reports_paths_relative_to_the_root() -> io::Result<()> {
        if Command::new("rg").arg("--version").output().is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        for dir in ["a", "b"] {
            fs::create_dir(tmp.path().join(dir))?;
            fs::write(tmp.path().join(dir).join("mod.rs"), "Suchwort")?;
        }
        let hits = search_content(tmp.path(), "suchwort", &Progress::default())?;
        let names: Vec<&str> = hits.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["a/mod.rs", "b/mod.rs"]);
        Ok(())
    }

    #[test]
    fn name_search_finds_nested_entries_without_following_symlinks() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let root = tmp.path();
        fs::create_dir_all(root.join("a/Bericht-Ordner"))?;
        fs::create_dir(root.join(".git"))?;
        fs::write(root.join("a/Bericht-Ordner/BERICHT 1.txt"), "x")?;
        fs::write(root.join("a/.bericht"), "x")?;
        fs::write(root.join(".git/bericht"), "x")?;
        fs::write(root.join("a/anderes.txt"), "bericht")?;
        // Eine Schleife und ein Link ins Leere: gefunden, aber nicht verfolgt.
        symlink(root, root.join("a/bericht-schleife"))?;
        symlink("nirgendwo", root.join("bericht-leer"))?;
        let odd = OsString::from_vec(b"bericht-\xff".to_vec());
        fs::write(root.join(&odd), "x")?;

        let hits = search_names(root, "bericht", &Progress::default())?;
        let found: Vec<&str> = hits.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            found,
            [
                "a/Bericht-Ordner",
                "a/bericht-schleife",
                "a/.bericht",
                "a/Bericht-Ordner/BERICHT 1.txt",
                "bericht-leer",
                "bericht-\u{fffd}",
            ]
        );
        assert!(!hits.limited);
        assert_eq!(hits.skipped, 0);
        assert!(hits.entries.iter().any(|e| e.path == root.join(&odd)));
        Ok(())
    }

    #[test]
    fn name_search_is_limited_cancellable_and_survives_unreadable_folders() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let root = tmp.path();
        fs::create_dir_all(root.join("tief/tiefer"))?;
        fs::write(root.join("tief/tiefer/x-fern"), "")?;
        fs::write(root.join("x-nah"), "")?;
        let progress = Progress::default();
        // Ein Treffer mehr als erlaubt zeigt die Begrenzung an; Nahes kommt zuerst.
        let (hits, _) = search_names_local(root, "x-", 0, &progress)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "x-nah");

        let locked = root.join("gesperrt");
        fs::create_dir(&locked)?;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
        // root darf trotzdem lesen.
        let expected = usize::from(fs::read_dir(&locked).is_err());
        let hits = search_names(root, "x-", &progress)?;
        assert_eq!((hits.entries.len(), hits.skipped), (2, expected));
        if expected == 1 {
            assert!(search_names(&locked, "x", &progress).is_err());
        }

        progress.cancel();
        let error = search_names(root, "x-", &progress).expect_err("abgebrochen");
        assert_eq!(error.kind(), ErrorKind::Interrupted);
        Ok(())
    }

    #[test]
    fn name_search_reports_the_limit() -> io::Result<()> {
        let tmp = TempDir::new()?;
        for index in 0..=MAX_NAME_HITS {
            File::create(tmp.path().join(format!("t{index}")))?;
        }
        let hits = search_names(tmp.path(), "T", &Progress::default())?;
        assert!(hits.limited);
        assert_eq!(hits.entries.len(), MAX_NAME_HITS);
        Ok(())
    }

    #[test]
    fn natural_order_compares_numbers_by_value() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("file10", "file2"), Ordering::Greater);
        assert_eq!(natural_cmp("a007", "a7"), Ordering::Equal);
    }

    #[test]
    fn natural_order_ignores_case() {
        assert_eq!(natural_cmp("Beta", "alpha"), Ordering::Greater);
        assert_eq!(natural_cmp("ALPHA", "alpha"), Ordering::Equal);
    }

    #[test]
    fn natural_order_handles_huge_numbers() {
        let big = "9".repeat(60);
        let bigger = format!("1{}", "0".repeat(60));
        assert_eq!(natural_cmp(&big, &bigger), Ordering::Less);
    }

    #[test]
    fn human_size_formats() {
        assert_eq!(human_size(0), "0B");
        assert_eq!(human_size(1023), "1023B");
        assert_eq!(human_size(1024), "1.0K");
        assert_eq!(human_size(1536), "1.5K");
        assert_eq!(human_size(10 * 1024), "10K");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0M");
        assert_eq!(human_size(u64::MAX), "16384P");
    }

    #[test]
    fn relative_age_buckets() {
        let now = SystemTime::now();
        let ago = |secs: u64| Some(now - Duration::from_secs(secs));
        assert_eq!(relative_age(ago(5), now), "now");
        assert_eq!(relative_age(ago(300), now), "5m");
        assert_eq!(relative_age(ago(7_200), now), "2h");
        assert_eq!(relative_age(ago(3 * 86_400), now), "3d");
        assert_eq!(relative_age(ago(362 * 86_400), now), "12mo");
        assert_eq!(relative_age(ago(90 * 86_400), now), "3mo");
        assert_eq!(relative_age(ago(800 * 86_400), now), "2y");
        assert_eq!(relative_age(None, now), "–");
        assert_eq!(
            relative_age(Some(now + Duration::from_secs(60)), now),
            "now"
        );
    }

    #[test]
    fn validate_name_rules() {
        assert!(validate_name("notes.txt").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name(".").is_err());
    }

    #[test]
    fn read_dir_sorts_dirs_first_and_hides_dotfiles() -> io::Result<()> {
        let tmp = TempDir::new()?;
        fs::write(tmp.path().join("b10.txt"), "")?;
        fs::write(tmp.path().join("b2.txt"), "")?;
        fs::write(tmp.path().join(".hidden"), "")?;
        fs::create_dir(tmp.path().join("zdir"))?;

        let names = |show_hidden| -> io::Result<Vec<String>> {
            Ok(read_dir(tmp.path(), show_hidden)?
                .into_iter()
                .map(|e| e.name)
                .collect())
        };
        assert_eq!(names(false)?, ["zdir", "b2.txt", "b10.txt"]);
        assert_eq!(names(true)?, ["zdir", ".hidden", "b2.txt", "b10.txt"]);
        Ok(())
    }

    #[test]
    fn entry_reports_kind_and_mode() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let file = tmp.path().join("run.sh");
        fs::write(&file, "#!/bin/sh")?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755))?;
        symlink(&file, tmp.path().join("link"))?;
        symlink(tmp.path().join("missing"), tmp.path().join("dead"))?;

        let entries = read_dir(tmp.path(), false)?;
        let find = |name: &str| entries.iter().find(|e| e.name == name);
        let script = find("run.sh").ok_or_else(|| io::Error::other("run.sh fehlt"))?;
        assert!(script.is_executable);
        assert_eq!(script.mode_string(), "-rwxr-xr-x");
        let link = find("link").ok_or_else(|| io::Error::other("link fehlt"))?;
        assert!(link.is_symlink && !link.is_broken);
        let dead = find("dead").ok_or_else(|| io::Error::other("dead fehlt"))?;
        assert!(dead.is_symlink && dead.is_broken);
        Ok(())
    }

    #[test]
    fn unique_path_numbers_conflicts() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let dir = tmp.path();
        let none = HashSet::new();
        assert_eq!(
            unique_path(dir, OsStr::new("a.txt"), false, &none, &none),
            dir.join("a.txt")
        );

        fs::write(dir.join("a.txt"), "")?;
        assert_eq!(
            unique_path(dir, OsStr::new("a.txt"), false, &none, &none),
            dir.join("a (copy).txt")
        );

        fs::write(dir.join("a (copy).txt"), "")?;
        assert_eq!(
            unique_path(dir, OsStr::new("a.txt"), false, &none, &none),
            dir.join("a (copy 2).txt")
        );

        fs::create_dir(dir.join("pics.d"))?;
        assert_eq!(
            unique_path(dir, OsStr::new("pics.d"), true, &none, &none),
            dir.join("pics.d (copy)")
        );

        fs::write(dir.join(".rc"), "")?;
        assert_eq!(
            unique_path(dir, OsStr::new(".rc"), false, &none, &none),
            dir.join(".rc (copy)")
        );

        // Belegte Namen aus geschützten Ordnern und noch benötigte Namen.
        let taken = HashSet::from([OsString::from("neu")]);
        let reserved = HashSet::from([OsString::from("neu"), OsString::from("neu (copy)")]);
        assert_eq!(
            unique_path(dir, OsStr::new("neu"), false, &taken, &reserved),
            dir.join("neu (copy 2)")
        );
        Ok(())
    }

    #[test]
    fn copy_path_copies_trees_and_symlinks() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("sub"))?;
        fs::write(src.join("sub/file.txt"), "inhalt")?;
        symlink("sub/file.txt", src.join("link"))?;

        let dest = tmp.path().join("dest");
        copy_path(&src, &dest, &Progress::default())?;
        assert_eq!(fs::read_to_string(dest.join("sub/file.txt"))?, "inhalt");
        assert_eq!(fs::read_link(dest.join("link"))?, Path::new("sub/file.txt"));
        Ok(())
    }

    #[test]
    fn copy_path_rejects_copy_into_itself() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let src = tmp.path().join("src");
        fs::create_dir(&src)?;
        let error = copy_path(&src, &src.join("inner"), &Progress::default()).err();
        assert_eq!(error.map(|e| e.kind()), Some(ErrorKind::InvalidInput));
        Ok(())
    }

    #[test]
    fn rename_refuses_to_overwrite() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&a, "a")?;
        fs::write(&b, "b")?;
        let error = rename(&a, &b).err();
        assert_eq!(error.map(|e| e.kind()), Some(ErrorKind::AlreadyExists));
        assert_eq!(fs::read_to_string(&b)?, "b");

        let c = tmp.path().join("c");
        rename(&a, &c)?;
        assert!(!exists(&a) && exists(&c));
        Ok(())
    }

    /// Legt Dateien an, deren Inhalt ihr Name ist, und plant deren Umbenennung.
    fn rename_plan(
        dir: &Path,
        pairs: &[(&str, &str)],
    ) -> io::Result<Result<Vec<RenameStep>, String>> {
        let sources: Vec<PathBuf> = pairs.iter().map(|(from, _)| dir.join(from)).collect();
        for (path, (name, _)) in sources.iter().zip(pairs) {
            if !exists(path) {
                fs::write(path, name)?;
            }
        }
        let names: Vec<String> = pairs.iter().map(|(_, to)| (*to).to_owned()).collect();
        Ok(plan_renames(&sources, &names))
    }

    #[test]
    fn bulk_rename_handles_chains_cycles_and_nested_entries() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let dir = tmp.path();
        fs::create_dir(dir.join("d"))?;
        let pairs = [
            ("a", "b"),
            ("b", "c"),
            ("c", "a"),
            ("k1", "k2"),
            ("k2", "k3"),
            ("bleibt", "bleibt"),
            ("d", "e"),
            ("d/x", "y"),
            ("d/y", "x"),
        ];
        let steps = rename_plan(dir, &pairs)?.map_err(io::Error::other)?;
        rename_all(&steps, &Progress::default())?;
        for (name, content) in [
            ("b", "a"),
            ("c", "b"),
            ("a", "c"),
            ("k2", "k1"),
            ("k3", "k2"),
            ("bleibt", "bleibt"),
            ("e/y", "d/x"),
            ("e/x", "d/y"),
        ] {
            assert_eq!(fs::read_to_string(dir.join(name))?, content, "{name}");
        }
        assert_eq!(names_in(dir)?.len(), 7);
        rename_all(&reversed_renames(&steps), &Progress::default())?;
        for (name, _) in pairs.iter().filter(|(name, _)| *name != "d") {
            assert_eq!(fs::read_to_string(dir.join(name))?, *name);
        }
        Ok(())
    }

    #[test]
    fn bulk_rename_rolls_back_when_a_target_appears_or_it_is_cancelled() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let dir = tmp.path();
        let steps =
            rename_plan(dir, &[("a", "b"), ("b", "a"), ("c", "neu")])?.map_err(io::Error::other)?;
        // Nach der Prüfung belegt ein anderes Programm das letzte Ziel.
        fs::write(dir.join("neu"), "fremd")?;
        let error = rename_all(&steps, &Progress::default()).expect_err("Ziel ist belegt");
        assert!(error.to_string().contains("nichts umbenannt"), "{error}");
        let cancelled = Progress::default();
        cancelled.cancel();
        assert!(rename_all(&steps, &cancelled).is_err());
        for (name, content) in [("a", "a"), ("b", "b"), ("c", "c"), ("neu", "fremd")] {
            assert_eq!(fs::read_to_string(dir.join(name))?, content);
        }
        assert_eq!(names_in(dir)?.len(), 4);
        Ok(())
    }

    #[test]
    fn bulk_rename_checks_missing_sources_and_broken_links() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let dir = tmp.path();
        assert!(plan_renames(&[dir.join("weg")], &["neu".to_owned()]).is_err());
        // Auch ein Symlink ins Leere belegt seinen Namen.
        symlink("nirgendwo", dir.join("link"))?;
        assert!(rename_plan(dir, &[("a", "link")])?.is_err());
        Ok(())
    }

    #[test]
    fn move_path_moves_within_filesystem() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let (src, dest) = (tmp.path().join("x"), tmp.path().join("y"));
        fs::write(&src, "x")?;
        move_path(&src, &dest, &Progress::default())?;
        assert!(!exists(&src));
        assert_eq!(fs::read_to_string(&dest)?, "x");
        Ok(())
    }

    #[test]
    fn remove_path_deletes_trees_and_keeps_symlink_targets() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let keep = tmp.path().join("keep");
        fs::write(&keep, "bleibt")?;
        let dir = tmp.path().join("dir");
        fs::create_dir_all(dir.join("nested"))?;
        fs::write(dir.join("nested/f"), "")?;
        symlink(&keep, dir.join("link"))?;

        remove_path(&dir)?;
        assert!(!exists(&dir));
        assert_eq!(fs::read_to_string(&keep)?, "bleibt");
        Ok(())
    }

    #[test]
    fn create_file_refuses_existing() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let path = tmp.path().join("new");
        create_file(&path)?;
        assert_eq!(
            create_file(&path).err().map(|e| e.kind()),
            Some(ErrorKind::AlreadyExists)
        );
        Ok(())
    }

    #[test]
    fn copy_refuses_existing_destination_without_modifying_it() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let src = tmp.path().join("source");
        let dest = tmp.path().join("destination");
        fs::write(&src, "new contents")?;
        fs::write(&dest, "keep me")?;

        let error = copy_path(&src, &dest, &Progress::default()).err();
        assert_eq!(error.map(|e| e.kind()), Some(ErrorKind::AlreadyExists));
        assert_eq!(fs::read_to_string(&dest)?, "keep me");
        Ok(())
    }

    #[test]
    fn copy_refuses_existing_directory_without_touching_it() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let src = tmp.path().join("source");
        let dest = tmp.path().join("destination");
        fs::create_dir(&src)?;
        fs::write(src.join("new"), "new")?;
        fs::create_dir(&dest)?;
        fs::write(dest.join("keep"), "keep")?;

        let error = copy_path(&src, &dest, &Progress::default()).err();
        assert_eq!(error.map(|e| e.kind()), Some(ErrorKind::AlreadyExists));
        assert_eq!(fs::read_to_string(dest.join("keep"))?, "keep");
        assert!(!dest.join("new").exists());
        Ok(())
    }

    #[test]
    fn read_dir_keeps_original_non_utf8_path() -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;

        let tmp = TempDir::new()?;
        let raw_name = OsStr::from_bytes(b"invalid-\xff-name");
        let raw_path = tmp.path().join(raw_name);
        fs::write(&raw_path, "content")?;

        let entries = read_dir(tmp.path(), false)?;
        let entry = entries
            .iter()
            .find(|entry| entry.path.file_name() == Some(raw_name))
            .ok_or_else(|| io::Error::other("Nicht-UTF-8-Dateiname fehlt"))?;
        assert!(entry.name.contains('\u{FFFD}'));
        assert_eq!(fs::read_to_string(&entry.path)?, "content");
        Ok(())
    }
}

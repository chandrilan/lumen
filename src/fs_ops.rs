//! Dateisystem: Verzeichnisse lesen, sortieren, kopieren, verschieben, löschen.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::iter::Peekable;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::str::Chars;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static ADMIN_SESSION: AtomicBool = AtomicBool::new(false);

/// Wird nach erfolgreicher sudo-Authentifizierung für diese Prozesssitzung aktiviert.
pub fn set_admin_session(enabled: bool) {
    ADMIN_SESSION.store(enabled, AtomicOrdering::Release);
}

fn admin_session_active() -> bool {
    ADMIN_SESSION.load(AtomicOrdering::Acquire)
}

fn helper_output(operation: &str, args: &[&OsStr]) -> io::Result<Output> {
    if !admin_session_active() {
        return Err(io::Error::other("Admin-Sitzung nicht aktiviert (Taste !)"));
    }
    let executable = std::env::current_exe()?;
    let output = Command::new("sudo")
        .arg("-n")
        .arg("--")
        .arg(executable)
        .arg("--privileged-helper")
        .arg(operation)
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        Ok(output)
    } else {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(io::Error::other(if message.is_empty() {
            "privilegierte Operation fehlgeschlagen".to_owned()
        } else {
            message
        }))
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
    let entries = list_archive_local(archive)?;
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
    extract_archive(archive, destination)?;
    for path in new_paths {
        chown_to_invoker(&path, false)?;
    }
    Ok(())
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
            encode_entries(&search_content_local(path(0)?, query)?)
        }
        "list-archive" => {
            let entries = list_archive_local(path(0)?)?;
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
            copy_path(source, target)?;
            chown_to_invoker(target, true)
        }
        "move" => move_path(path(0)?, path(1)?),
        "remove" => remove_path(path(0)?),
        "trash" => trash_as_invoker(path(0)?, path(1)?),
        "extract" => extract_archive_as_invoker(path(0)?, path(1)?),
        "archive-create" => {
            let destination = path(0)?;
            let source_dir = path(1)?;
            let sources = args.iter().skip(3).map(PathBuf::from).collect::<Vec<_>>();
            create_archive(destination, source_dir, &sources)?;
            chown_to_invoker(destination, false)
        }
        "archive-add" => {
            let archive = path(0)?;
            let source_dir = path(1)?;
            let sources = args.iter().skip(3).map(PathBuf::from).collect::<Vec<_>>();
            add_to_archive(archive, source_dir, &sources)?;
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
pub fn search_content(root: &Path, query: &str) -> io::Result<Vec<Entry>> {
    match search_content_local(root, query) {
        Err(error)
            if admin_session_active()
                && error
                    .to_string()
                    .to_ascii_lowercase()
                    .contains("permission denied") =>
        {
            let query = OsStr::new(query);
            let output = helper_output("search", &[root.as_os_str(), query])?;
            Ok(decode_entries(&output.stdout))
        }
        result => result,
    }
}

fn search_content_local(root: &Path, query: &str) -> io::Result<Vec<Entry>> {
    use std::os::unix::ffi::OsStringExt;

    let output = Command::new("rg")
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
        .arg(root)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                io::Error::new(ErrorKind::NotFound, "ripgrep (rg) ist nicht installiert")
            } else {
                error
            }
        })?;
    if !output.status.success() && output.status.code() != Some(1) {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    let mut entries = Vec::new();
    for bytes in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
    {
        let path = PathBuf::from(OsString::from_vec(bytes.to_vec()));
        let path = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        let name = path_name(&path);
        if let Some(entry) = Entry::from_path(path, name) {
            if !entry.is_dir {
                entries.push(entry);
            }
        }
    }
    entries.sort_by(compare_entries);
    Ok(entries)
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
pub fn list_archive(path: &Path) -> io::Result<Vec<String>> {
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
    list_archive_local(path)
}

fn list_archive_local(path: &Path) -> io::Result<Vec<String>> {
    let kind = archive_kind(path)
        .ok_or_else(|| io::Error::new(ErrorKind::Unsupported, "Archivformat nicht unterstützt"))?;
    let output = match kind {
        ArchiveKind::Tar => Command::new("tar").arg("-tf").arg(path).output(),
        ArchiveKind::Zip => Command::new("unzip").arg("-Z1").arg(path).output(),
    }
    .map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            io::Error::new(
                ErrorKind::NotFound,
                match kind {
                    ArchiveKind::Tar => "tar ist nicht installiert",
                    ArchiveKind::Zip => "unzip ist nicht installiert",
                },
            )
        } else {
            error
        }
    })?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or("Archiv konnte nicht gelesen werden"),
        ));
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
            ErrorKind::PermissionDenied,
            format!("unsicherer Archivpfad: {}", member.display()),
        ));
    }
    Ok(())
}

/// Weist Symlinks, Hardlinks und Spezialdateien zurück. Sie könnten beim
/// Entpacken nachfolgende Einträge aus dem Zielverzeichnis heraus umleiten.
fn validate_archive_types(path: &Path, kind: ArchiveKind) -> io::Result<()> {
    let output = match kind {
        ArchiveKind::Tar => Command::new("tar")
            .arg("--numeric-owner")
            .arg("-tvf")
            .arg(path)
            .output(),
        ArchiveKind::Zip => Command::new("zipinfo").arg("-l").arg(path).output(),
    }?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or("Archivtypen konnten nicht geprüft werden"),
        ));
    }
    let listing = std::str::from_utf8(&output.stdout)
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "ungültige Archiv-Metadaten"))?;
    let (mut entries, mut expanded_bytes) = (0usize, 0u64);
    for line in listing.lines() {
        let Some(entry_type) = line.as_bytes().first().copied() else {
            continue;
        };
        // TAR und zipinfo beginnen Eintragszeilen mit dem Dateityp bzw.
        // den Unix-Rechten. Reguläre Dateien beginnen mit '-' und Ordner
        // mit 'd'. Andere Typen werden bewusst nicht extrahiert.
        if line.len() < 10 {
            continue;
        }
        if matches!(entry_type, b'l' | b'h' | b'b' | b'c' | b'p' | b's') {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "Archiv enthält Symlinks, Hardlinks oder Spezialdateien",
            ));
        }
        if matches!(entry_type, b'-' | b'd') {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let size_field = match kind {
                ArchiveKind::Tar => fields.get(2),
                ArchiveKind::Zip => fields.get(3),
            };
            let size = size_field
                .and_then(|field| field.parse::<u64>().ok())
                .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "ungültige Archivgröße"))?;
            entries = entries.saturating_add(1);
            expanded_bytes = expanded_bytes.saturating_add(size);
            if entries > 100_000 || expanded_bytes > 2 * 1024 * 1024 * 1024 {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "Archiv überschreitet das Sicherheitslimit (100.000 Einträge oder 2 GiB entpackte Daten)",
                ));
            }
        }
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
                    ErrorKind::PermissionDenied,
                    "Archivziel enthält eine Parent-Pfadkomponente",
                ));
            }
        }
        let metadata = fs::symlink_metadata(&current)?;
        if metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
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
                        ErrorKind::PermissionDenied,
                        format!("Archivziel enthält einen Symlink: {}", current.display()),
                    ));
                }
                Ok(metadata) if index + 1 < components.len() && !metadata.is_dir() => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidInput,
                        "Archivziel enthält eine nicht-Verzeichnis-Komponente",
                    ));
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
pub fn extract_archive(path: &Path, destination: &Path) -> io::Result<()> {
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
    let entries = list_archive(path)?;
    validate_archive_types(path, kind)?;
    validate_extraction_destination(destination, &entries)?;
    match extract_archive_contents(path, destination, kind) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("extract", &[path.as_os_str(), destination.as_os_str()])
        }
        result => result,
    }
}

fn extract_archive_contents(path: &Path, destination: &Path, kind: ArchiveKind) -> io::Result<()> {
    let output = match kind {
        ArchiveKind::Tar => Command::new("tar")
            .arg("--extract")
            .arg("--file")
            .arg(path)
            .arg("--directory")
            .arg(destination)
            .arg("--no-same-owner")
            .arg("--keep-old-files")
            .output(),
        ArchiveKind::Zip => Command::new("unzip")
            .arg("-n")
            .arg(path)
            .arg("-d")
            .arg(destination)
            .output(),
    }?;
    if output.status.success() {
        Ok(())
    } else {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if message.to_ascii_lowercase().contains("permission denied") {
            Err(io::Error::new(ErrorKind::PermissionDenied, message))
        } else {
            Err(io::Error::other(if message.is_empty() {
                "Archiv konnte nicht entpackt werden".to_owned()
            } else {
                message
            }))
        }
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
) -> io::Result<()> {
    match create_archive_local(destination, source_dir, sources) {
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
            let mut command = Command::new("zip");
            command.arg("-r").arg("-q").arg(&staged_archive).arg("--");
            command
        }
        ArchiveKind::Tar => {
            let filename = destination
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            let mut command = Command::new("tar");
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
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or("Archiv konnte nicht erstellt werden"),
        ));
    }
    rename(&staged_archive, destination)
}

/// Fügt Einträge zu einem bestehenden ZIP- oder unkomprimierten TAR-Archiv hinzu.
///
/// Vorhandene Archivpfade werden nicht überschrieben. Änderungen werden in einer
/// temporären Kopie vorbereitet und erst nach erfolgreichem Abschluss atomar ersetzt.
pub fn add_to_archive(archive: &Path, source_dir: &Path, sources: &[PathBuf]) -> io::Result<()> {
    match add_to_archive_local(archive, source_dir, sources) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            let mut args = vec![archive.as_os_str(), source_dir.as_os_str()];
            args.extend(sources.iter().map(|source| source.as_os_str()));
            helper_unit("archive-add", &args)
        }
        result => result,
    }
}

fn add_to_archive_local(archive: &Path, source_dir: &Path, sources: &[PathBuf]) -> io::Result<()> {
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
    let existing = list_archive(archive)?;
    for name in &names {
        let name = name.to_string_lossy();
        if existing.iter().any(|entry| {
            let entry = entry.trim_end_matches('/');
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
            let mut command = Command::new("zip");
            command.arg("-r").arg("-q").arg(stage.path()).arg("--");
            command.current_dir(source_dir);
            command
        }
        ArchiveKind::Tar => {
            let mut command = Command::new("tar");
            command
                .arg("-rf")
                .arg(stage.path())
                .arg("-C")
                .arg(source_dir)
                .arg("--");
            command
        }
    };
    command.args(names);
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or("Einträge konnten nicht zum Archiv hinzugefügt werden"),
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
                match directory_stats(&entry.path) {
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
pub fn directory_stats(root: &Path) -> io::Result<(u64, usize)> {
    let mut pending = vec![root.to_path_buf()];
    let (mut bytes, mut count) = (0u64, 0usize);
    while let Some(directory) = pending.pop() {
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
        2_592_000..=31_103_999 => format!("{}mo", secs / 2_592_000),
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

/// Benennt atomar um, ohne ein bestehendes Ziel zu überschreiben.
///
/// Linux' RENAME_NOREPLACE schließt das klassische TOCTOU-Fenster zwischen
/// Existenzprüfung und Rename. Auch ein konkurrierender Prozess kann das Ziel
/// dadurch nicht unbemerkt ersetzen.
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

/// Freier Zielpfad in `dir`: bei Namenskonflikt `name (copy)`, `name (copy 2)` …
pub fn unique_path(dir: &Path, name: &OsStr, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if !exists(&first) {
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
            dir.join(candidate)
        })
        .find(|candidate| !exists(candidate))
        .unwrap_or(first)
}

/// Kopiert Datei, Ordner (rekursiv) oder Symlink (als Symlink).
///
/// Daten werden zunächst in einer zufällig benannten temporären Datei bzw.
/// einem temporären Verzeichnis neben dem Ziel aufgebaut und erst nach
/// erfolgreichem Abschluss atomar und ohne Überschreiben veröffentlicht.
pub fn copy_path(src: &Path, dest: &Path) -> io::Result<()> {
    match copy_path_local(src, dest) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("copy", &[src.as_os_str(), dest.as_os_str()])
        }
        result => result,
    }
}

fn copy_path_local(src: &Path, dest: &Path) -> io::Result<()> {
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
        if dest.starts_with(src) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Ordner kann nicht in sich selbst kopiert werden",
            ));
        }
        let stage = tempfile::Builder::new()
            .prefix(".lumen-copy-")
            .tempdir_in(parent)?;
        if let Err(error) = copy_dir_contents(src, stage.path()) {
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
        let mut input = File::open(src)?;
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        io::copy(&mut input, staged.as_file_mut())?;
        staged.as_file_mut().flush()?;
        staged.as_file().set_permissions(meta.permissions())?;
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

/// Befüllt ein bereits exklusiv angelegtes temporäres Verzeichnis.
fn copy_dir_contents(src: &Path, dest: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    for item in fs::read_dir(src)? {
        let item = item?;
        copy_path(&item.path(), &dest.join(item.file_name()))?;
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
pub fn move_path(src: &Path, dest: &Path) -> io::Result<()> {
    match move_path_local(src, dest) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            helper_unit("move", &[src.as_os_str(), dest.as_os_str()])
        }
        result => result,
    }
}

fn move_path_local(src: &Path, dest: &Path) -> io::Result<()> {
    match rename(src, dest) {
        Err(error) if error.kind() == ErrorKind::CrossesDevices => {
            copy_path(src, dest)?;
            remove_path(src)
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

/// Verschiebt in den Papierkorb (über `gio trash`, auf Fedora in `glib2` enthalten).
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
        Err(error) if error.kind() == ErrorKind::NotFound => fs::create_dir(path),
        Err(error) => Err(error),
    }
}

fn ensure_trash_directories(data_home: &Path) -> io::Result<(PathBuf, PathBuf)> {
    fs::create_dir_all(data_home)?;
    let data_home = fs::canonicalize(data_home)?;
    let trash_root = data_home.join("Trash");
    let files = trash_root.join("files");
    let info = trash_root.join("info");
    ensure_real_directory(&trash_root)?;
    ensure_real_directory(&files)?;
    ensure_real_directory(&info)?;
    Ok((files, info))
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

fn trash_as_invoker(path: &Path, data_home: &Path) -> io::Result<()> {
    let (files, info) = ensure_trash_directories(data_home)?;
    chown_to_invoker(files.parent().unwrap_or(&files), false)?;
    chown_to_invoker(&files, false)?;
    chown_to_invoker(&info, false)?;

    let original = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let metadata = fs::symlink_metadata(&original)?;
    let source_device = metadata.dev();
    let trash_device = fs::metadata(&files)?.dev();
    let base_name = original.file_name().unwrap_or_else(|| OsStr::new("item"));

    let (target, info_path) = (0u32..100_000)
        .find_map(|suffix| {
            let mut name = base_name.to_os_string();
            if suffix > 0 {
                name.push(format!(".{suffix}"));
            }
            let mut info_name = name.clone();
            info_name.push(".trashinfo");
            let target = files.join(name);
            let info_path = info.join(info_name);
            let target_free = fs::symlink_metadata(&target)
                .is_err_and(|error| error.kind() == ErrorKind::NotFound);
            let info_free = fs::symlink_metadata(&info_path)
                .is_err_and(|error| error.kind() == ErrorKind::NotFound);
            (target_free && info_free).then_some((target, info_path))
        })
        .ok_or_else(|| io::Error::other("Kein freier Name im Papierkorb verfügbar"))?;

    let date = Command::new("date").arg("+%Y-%m-%dT%H:%M:%S").output()?;
    if !date.status.success() {
        return Err(io::Error::other(
            "Datum für Papierkorb-Metadaten konnte nicht ermittelt werden",
        ));
    }
    let date = String::from_utf8_lossy(&date.stdout).trim().to_owned();
    let contents = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encoded_trash_path(&original),
        date
    );

    let mut temp_info = None;
    for attempt in 0..1000 {
        let mut name = OsString::from(".lumen-trash-");
        name.push(std::process::id().to_string());
        name.push("-");
        name.push(attempt.to_string());
        name.push(".tmp");
        let temp_path = info.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(mut file) => {
                if let Err(error) = file
                    .write_all(contents.as_bytes())
                    .and_then(|()| file.sync_all())
                {
                    let _ = fs::remove_file(&temp_path);
                    return Err(error);
                }
                temp_info = Some(temp_path);
                break;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let temp_info = temp_info.ok_or_else(|| {
        io::Error::other("Temporäre Papierkorb-Metadaten konnten nicht angelegt werden")
    })?;

    if let Err(error) = move_path(&original, &target) {
        let _ = fs::remove_file(&temp_info);
        return Err(error);
    }
    if source_device != trash_device {
        if let Err(error) = chown_to_invoker(&target, true) {
            let _ = move_path(&target, &original);
            let _ = fs::remove_file(&temp_info);
            return Err(error);
        }
    }
    if let Err(error) = rename(&temp_info, &info_path) {
        let _ = move_path(&target, &original);
        let _ = fs::remove_file(&temp_info);
        return Err(error);
    }
    if let Err(error) = chown_to_invoker(&info_path, false) {
        let _ = move_path(&target, &original);
        let _ = fs::remove_file(&info_path);
        return Err(error);
    }
    Ok(())
}

fn trash_local(path: &Path) -> io::Result<()> {
    let output = Command::new("gio")
        .arg("trash")
        .arg("--")
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                io::Error::new(ErrorKind::NotFound, "„gio“ nicht gefunden (Paket glib2)")
            } else {
                error
            }
        })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr
        .lines()
        .next()
        .unwrap_or("Papierkorb nicht verfügbar");
    Err(io::Error::other(reason.to_owned()))
}

fn is_permission_failure(error: &io::Error) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("permission denied") || message.contains("operation not permitted")
}

pub fn trash(path: &Path) -> io::Result<()> {
    match trash_local(path) {
        Err(error)
            if admin_session_active()
                && (error.kind() == ErrorKind::NotFound || is_permission_failure(&error)) =>
        {
            let data_home = user_data_home()?;
            ensure_trash_directories(&data_home)?;
            helper_unit("trash", &[path.as_os_str(), data_home.as_os_str()])
        }
        result => result,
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
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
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

        assert_eq!(directory_stats(&root)?, (7, 4));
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
        create_archive(&archive, tmp.path(), std::slice::from_ref(&source))?;
        let entries = list_archive(&archive)?;
        assert!(entries.iter().any(|entry| entry == "source/file.txt"));

        let destination = tmp.path().join("extracted");
        fs::create_dir(&destination)?;
        extract_archive(&archive, &destination)?;
        let extracted = destination.join("source/file.txt");
        assert_eq!(fs::read_to_string(&extracted)?, "archive data");

        fs::write(&extracted, "keep existing data")?;
        assert!(extract_archive(&archive, &destination).is_err());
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

        let error = extract_archive(&archive, &destination)
            .expect_err("Traversal-Eintrag muss vor dem Entpacken abgewiesen werden");
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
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

        let error = extract_archive(&archive, &destination)
            .expect_err("Symlink im Zielpfad muss abgewiesen werden");
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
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

        let error = extract_archive(&archive, &destination)
            .expect_err("Symlink-Eintrag muss abgewiesen werden");
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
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
        create_archive(&archive, tmp.path(), std::slice::from_ref(&first))?;
        add_to_archive(&archive, tmp.path(), std::slice::from_ref(&second))?;
        let entries = list_archive(&archive)?;
        assert!(entries.iter().any(|entry| entry == "first.txt"));
        assert!(entries.iter().any(|entry| entry == "second.txt"));
        assert!(add_to_archive(&archive, tmp.path(), std::slice::from_ref(&first)).is_err());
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
        create_archive(&archive, tmp.path(), std::slice::from_ref(&first))?;
        add_to_archive(&archive, tmp.path(), std::slice::from_ref(&second))?;
        let entries = list_archive(&archive)?;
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

        let error =
            list_archive(&archive).expect_err("doppelte Archivpfade müssen abgewiesen werden");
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
        create_archive(&archive, &source, &[source.join("inside.txt")])?;
        let destination = tmp.path().join("destination");
        fs::create_dir(&destination)?;
        extract_archive(&archive, &destination)?;
        assert_eq!(
            fs::read_to_string(destination.join("inside.txt"))?,
            "zip payload"
        );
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
        assert_eq!(
            unique_path(dir, OsStr::new("a.txt"), false),
            dir.join("a.txt")
        );

        fs::write(dir.join("a.txt"), "")?;
        assert_eq!(
            unique_path(dir, OsStr::new("a.txt"), false),
            dir.join("a (copy).txt")
        );

        fs::write(dir.join("a (copy).txt"), "")?;
        assert_eq!(
            unique_path(dir, OsStr::new("a.txt"), false),
            dir.join("a (copy 2).txt")
        );

        fs::create_dir(dir.join("pics.d"))?;
        assert_eq!(
            unique_path(dir, OsStr::new("pics.d"), true),
            dir.join("pics.d (copy)")
        );

        fs::write(dir.join(".rc"), "")?;
        assert_eq!(
            unique_path(dir, OsStr::new(".rc"), false),
            dir.join(".rc (copy)")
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
        copy_path(&src, &dest)?;
        assert_eq!(fs::read_to_string(dest.join("sub/file.txt"))?, "inhalt");
        assert_eq!(fs::read_link(dest.join("link"))?, Path::new("sub/file.txt"));
        Ok(())
    }

    #[test]
    fn copy_path_rejects_copy_into_itself() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let src = tmp.path().join("src");
        fs::create_dir(&src)?;
        let error = copy_path(&src, &src.join("inner")).err();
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

    #[test]
    fn move_path_moves_within_filesystem() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let (src, dest) = (tmp.path().join("x"), tmp.path().join("y"));
        fs::write(&src, "x")?;
        move_path(&src, &dest)?;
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

        let error = copy_path(&src, &dest).err();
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

        let error = copy_path(&src, &dest).err();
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

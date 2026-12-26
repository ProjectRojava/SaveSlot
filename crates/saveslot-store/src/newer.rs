//! Files a newer SaveSlot saved (ADR-096). This version can neither read nor write them safely, so
//! it looks at their format number alone, says so, and leaves them as they are.

use std::fmt;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension as _};

use crate::{
    Store, connections, db, diagrams, keymap, run_configs, settings, virtual_keys, workspace,
};

/// The format of a versioned file in the configuration folder.
pub(crate) struct Format {
    pub file: &'static str,
    pub version: u32,
    /// The first release that reads `version`. It changes only when `version` does, and is written
    /// beside it, so that an older SaveSlot can name the release its user needs.
    pub needs: &'static str,
}

/// A local file saved by a newer SaveSlot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewerFile {
    pub name: &'static str,
    pub path: PathBuf,
    /// The first release that reads it, when the file says so.
    pub needs: Option<String>,
}

impl fmt::Display for NewerFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} was saved by a newer SaveSlot and was not changed.",
            self.name
        )?;
        match &self.needs {
            Some(v) => write!(f, " It needs SaveSlot {v} or newer."),
            None => write!(f, " It needs a newer SaveSlot."),
        }
    }
}

impl Store {
    /// The files a newer SaveSlot saved. Reads only, and creates nothing: `main` asks before it
    /// touches any of them.
    pub fn newer_files(&self) -> Vec<NewerFile> {
        [
            &settings::FORMAT,
            &keymap::FORMAT,
            &connections::FORMAT,
            &virtual_keys::FORMAT,
            &diagrams::FORMAT,
            &workspace::USER_FORMAT,
            &run_configs::FORMAT,
        ]
        .into_iter()
        .filter_map(|format| self.newer_config_file(format))
        .chain(newer_database(&self.database_path()))
        .collect()
    }

    pub(crate) fn newer_config_file(&self, format: &Format) -> Option<NewerFile> {
        let path = self.config_dir.join(format.file);
        // Only the two keys: the other values of a newer file may be ones this version cannot
        // parse, which must not make it look damaged.
        let doc: toml::Table = toml::from_str(&fs::read_to_string(&path).ok()?).ok()?;
        let version = doc.get("version")?.as_integer()?;
        (version > i64::from(format.version)).then(|| NewerFile {
            name: format.file,
            path,
            needs: doc
                .get("needs")
                .and_then(|v| v.as_str())
                .and_then(release_name),
        })
    }
}

/// `text` if it looks like a release (`0.11.0`, `0.11.0-beta.1`). It is shown to the user, so
/// anything else in its place is ignored.
fn release_name(text: &str) -> Option<String> {
    let release = text.len() <= 20
        && text.starts_with(|c: char| c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
    release.then(|| text.to_owned())
}

/// The local database at `path`, if its format is newer. One that cannot be read is damaged, not
/// newer.
pub(crate) fn newer_database(path: &Path) -> Option<NewerFile> {
    let logged = has_log(path);
    // Asked before SQLite, because the usual answer needs no more than this.
    if !logged && header_version(path)? <= db::format_version() {
        return None;
    }
    match open_to_read(path) {
        Some(conn) => newer_connection(&conn, path),
        None if logged => None,
        None => Some(database(path, None)),
    }
}

/// Whether the database at `path` has pages in a write-ahead log.
fn has_log(path: &Path) -> bool {
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    fs::metadata(log).is_ok_and(|m| m.len() > 0)
}

/// Opens the database at `path` without changing it or the files of a program that has it open.
/// SQLite creates side files next to a database in WAL mode even to read it. Without a log the
/// file is complete by itself, and can be read without them.
pub(crate) fn open_to_read(path: &Path) -> Option<Connection> {
    if has_log(path) {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
    } else {
        open_immutable(path)
    }
}

/// `conn`, open on the database at `path`, if its format is newer.
pub(crate) fn newer_connection(conn: &Connection, path: &Path) -> Option<NewerFile> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .ok()?;
    if version <= db::format_version() {
        return None;
    }
    let needs: Option<String> = conn
        .query_row("SELECT value FROM kv WHERE key = 'needs'", [], |r| r.get(0))
        .optional()
        .ok()
        .flatten();
    Some(database(path, needs.as_deref().and_then(release_name)))
}

fn database(path: &Path, needs: Option<String>) -> NewerFile {
    NewerFile {
        name: db::FILE,
        path: path.to_owned(),
        needs,
    }
}

/// `PRAGMA user_version` from the file's header, where SQLite keeps it as a big-endian integer.
fn header_version(path: &Path) -> Option<i64> {
    let mut header = [0u8; 100];
    File::open(path).ok()?.read_exact(&mut header).ok()?;
    if !header.starts_with(b"SQLite format 3\0") {
        return None;
    }
    let bytes = header.get(60..64)?.try_into().ok()?;
    Some(i64::from(i32::from_be_bytes(bytes)))
}

/// Open a database that has no log, without creating any file beside it.
fn open_immutable(path: &Path) -> Option<Connection> {
    // As https://www.sqlite.org/uri.html asks: forward slashes, one in front, and these escaped.
    let mut name = path.to_str()?.to_owned();
    if cfg!(windows) {
        name = name.replace('\\', "/");
    }
    let name = name
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    let slash = if name.starts_with('/') { "" } else { "/" };
    Connection::open_with_flags(
        format!("file://{slash}{name}?immutable=1"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .ok()
}

#[cfg(test)]
#[path = "newer_tests.rs"]
mod tests;

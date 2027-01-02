//! One open database per file in the process (ADR-109 §3).
//!
//! Opening a file a second time and closing it drops DuckDB's lock, and another program could then
//! write to a file SaveSlot has open. So every session is a connection cloned from one database,
//! and the last session closes it. For the same reason the file is never opened or read here: only
//! its path and metadata are asked for.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use duckdb::Connection;
use saveslot_core::{
    ConnectErrorKind, ConnectionProfile, CoreError, DuckDbOpenMode, EngineKind,
    duckdb::lock_refusal,
};
use uuid::Uuid;

use crate::config::{config, lock_down};

/// Held while a database is opened or closed, so that no session can open a second one in between.
static OPEN: Mutex<Option<HashMap<Key, Database>>> = Mutex::new(None);

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    /// The canonical path.
    File(PathBuf),
    /// Each profile's in-memory database is its own.
    Memory(Uuid),
}

/// Which file it is, however it was reached.
type FileId = (u64, u64);

struct Database {
    /// Only ever cloned.
    root: Connection,
    sessions: usize,
    read_only: bool,
    file: Option<FileId>,
}

/// One session's connection. The database stays open for as long as any lease of it lives.
pub struct Lease {
    // Declared first, so that it is closed before the database is given up.
    conn: Connection,
    share: Share,
}

impl Lease {
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Whether the database was opened read-only. A read-only profile that joins a database open
    /// for writing gets `false`, and has to keep to reading by itself.
    pub fn is_read_only(&self) -> bool {
        self.share.read_only
    }
}

/// A place among the sessions of a database.
struct Share {
    key: Key,
    read_only: bool,
}

impl Drop for Share {
    fn drop(&mut self) {
        let mut guard = open_databases();
        let open = guard.get_or_insert_default();
        if let Some(database) = open.get_mut(&self.key) {
            database.sessions -= 1;
            if database.sessions == 0 {
                // Closed here, with the lock still held.
                open.remove(&self.key);
            }
        }
    }
}

fn open_databases() -> MutexGuard<'static, Option<HashMap<Key, Database>>> {
    // A panic elsewhere leaves the map as it was: it is only changed by whole insertions, removals
    // and counts.
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every database file DuckDB holds open in this process: each database, and whatever is attached
/// to it. `session` also knows of an attachment that its transaction has not committed. An error
/// means the list could not be read, which is not the same as there being none.
pub(crate) fn open_files(session: &Connection) -> duckdb::Result<Vec<PathBuf>> {
    let attached = |conn: &Connection| -> duckdb::Result<Vec<String>> {
        conn.prepare("SELECT path FROM duckdb_databases() WHERE path IS NOT NULL")?
            .query_map([], |row| row.get(0))?
            .collect()
    };
    let mut paths = attached(session)?;
    let guard = open_databases();
    for database in guard.iter().flat_map(HashMap::values) {
        paths.extend(attached(&database.root)?);
    }
    drop(guard);
    let mut files: Vec<PathBuf> = paths
        .iter()
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// A session on the profile's database, which is opened unless another session has it open.
pub fn open(profile: &ConnectionProfile) -> Result<Lease, CoreError> {
    let Some(settings) = profile
        .duckdb
        .as_ref()
        .filter(|_| profile.engine == EngineKind::DuckDb)
    else {
        return Err(CoreError::Invalid(
            "the profile has no DuckDB settings".into(),
        ));
    };
    let in_memory = settings.open_mode == DuckDbOpenMode::Memory;
    // In memory there is nothing to protect by opening the database itself read-only.
    let read_only =
        !in_memory && (profile.read_only || settings.open_mode == DuckDbOpenMode::ReadOnly);
    let shown = settings.path.as_path();

    let mut guard = open_databases();
    let open = guard.get_or_insert_default();
    let (mut key, path) = if in_memory {
        (Key::Memory(profile.id), None)
    } else {
        let creates = settings.open_mode == DuckDbOpenMode::Create && !read_only;
        let (canonical, path) = locate(shown, creates)?;
        (Key::File(canonical), Some(path))
    };
    if let Key::File(canonical) = &key {
        let id = file_id(canonical);
        match open.get(&key) {
            Some(database) if database.file != id => {
                return Err(refused(format!(
                    "{} was replaced or removed on disk while SaveSlot had it open. Disconnect \
                     every tab that uses it, then connect again.",
                    shown.display()
                )));
            }
            Some(_) => {}
            // Another name of a file that is open: a hard link, or the other case on a disk that
            // does not tell the two apart.
            None => {
                let same = open
                    .iter()
                    .find(|(_, database)| id.is_some() && database.file == id);
                if let Some((other, _)) = same {
                    key = other.clone();
                }
            }
        }
    }

    let database = match open.entry(key.clone()) {
        Entry::Occupied(found) => {
            let database = found.into_mut();
            if database.read_only && !read_only {
                return Err(refused(format!(
                    "{} is open read-only in SaveSlot. Disconnect it first, then connect for \
                     writing.",
                    shown.display()
                )));
            }
            database
        }
        Entry::Vacant(free) => {
            let root = create(shown, path.as_deref(), read_only)?;
            free.insert(Database {
                root,
                sessions: 0,
                read_only,
                // Asked for now: a new file did not exist before.
                file: path.as_deref().and_then(file_id),
            })
        }
    };
    let read_only = database.read_only;
    match database.root.try_clone() {
        Ok(conn) => {
            database.sessions += 1;
            Ok(Lease {
                conn,
                share: Share { key, read_only },
            })
        }
        Err(e) => {
            if database.sessions == 0 {
                open.remove(&key);
            }
            Err(refused(format!("could not open a session: {e}")))
        }
    }
}

/// The canonical path of the file, which names the database here, and the path to give DuckDB.
fn locate(path: &Path, creates: bool) -> Result<(PathBuf, PathBuf), CoreError> {
    let failed = |e: io::Error| refused(format!("could not open {}: {e}", path.display()));
    let canonical = match std::fs::canonicalize(path) {
        Ok(found) => found,
        Err(e) if e.kind() == io::ErrorKind::NotFound && creates => {
            let name = path
                .file_name()
                .ok_or_else(|| refused(format!("{} is not a file name", path.display())))?;
            let folder = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            std::fs::canonicalize(folder)
                .map_err(|_| refused(format!("the folder of {} does not exist", path.display())))?
                .join(name)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(CoreError::Connect {
                kind: ConnectErrorKind::DatabaseNotFound,
                details: format!("database file not found: {}", path.display()),
            });
        }
        Err(e) => return Err(failed(e)),
    };
    // DuckDB keeps its log beside the path it is given, so it gets the file's own. Windows writes
    // canonical paths in a form of its own, which DuckDB was not tried with.
    #[cfg(windows)]
    let given = std::path::absolute(path).map_err(failed)?;
    #[cfg(not(windows))]
    let given = canonical.clone();
    Ok((canonical, given))
}

/// Opens the database itself; `None` is in memory.
fn create(shown: &Path, path: Option<&Path>, read_only: bool) -> Result<Connection, CoreError> {
    config(read_only)
        .and_then(|config| match path {
            Some(path) => Connection::open_with_flags(path, config),
            None => Connection::open_in_memory_with_flags(config),
        })
        // No session gets a database that could still load code.
        .and_then(|conn| lock_down(&conn).map(|()| conn))
        .map_err(|e| {
            let said = e.to_string();
            refused(lock_refusal(shown, &said).unwrap_or_else(|| {
                let what = match path {
                    Some(_) => shown.display().to_string(),
                    None => "a database in memory".into(),
                };
                format!("could not open {what}: {said}")
            }))
        })
}

fn refused(details: String) -> CoreError {
    CoreError::Connect {
        kind: ConnectErrorKind::Other,
        details,
    }
}

#[cfg(unix)]
fn file_id(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn file_id(_: &Path) -> Option<FileId> {
    None
}

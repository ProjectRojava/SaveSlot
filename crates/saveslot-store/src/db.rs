//! `saveslot.db`: the local SQLite store (ADR-012). One file holds query history (with an FTS5
//! index), console drafts and small UI state, behind versioned migrations.
//!
//! The database is a convenience, never a reason not to start: if the file is damaged it is moved
//! aside (`saveslot.db.corrupt-<ts>`) and a fresh one is created; if even that fails an in-memory
//! database is used and the caller is told.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension as _, params};

use crate::StoreError;
use crate::newer::{newer_connection, newer_database};

/// Schema migrations, applied in order; `PRAGMA user_version` is the number applied. Append only:
/// never edit a migration that has shipped.
const MIGRATIONS: &[&str] = &[
    // 1: history with a trigram FTS index (substring search, case-insensitive), console drafts, kv.
    "
    CREATE TABLE history (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        ts INTEGER NOT NULL,
        profile_id TEXT NOT NULL,
        database TEXT NOT NULL,
        sql TEXT NOT NULL,
        duration_ms INTEGER NOT NULL,
        outcome TEXT NOT NULL,
        rows INTEGER,
        truncated INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX history_profile ON history(profile_id, id);
    CREATE INDEX history_ts ON history(ts);
    CREATE VIRTUAL TABLE history_fts USING fts5(sql, content='history', content_rowid='id', tokenize='trigram');
    CREATE TRIGGER history_ai AFTER INSERT ON history BEGIN
        INSERT INTO history_fts(rowid, sql) VALUES (new.id, new.sql);
    END;
    CREATE TRIGGER history_ad AFTER DELETE ON history BEGIN
        INSERT INTO history_fts(history_fts, rowid, sql) VALUES ('delete', old.id, old.sql);
    END;
    CREATE TABLE console_drafts (
        profile_id TEXT NOT NULL,
        slot INTEGER NOT NULL,
        database TEXT NOT NULL,
        title TEXT NOT NULL,
        text TEXT NOT NULL,
        caret INTEGER NOT NULL DEFAULT 0,
        updated INTEGER NOT NULL,
        PRIMARY KEY (profile_id, slot)
    );
    CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    ",
    // 2: the cached object model (ADR-019): one postcard blob per schema, plus one per database
    // for its database-level objects. `model_version` is also inside the blob; the column lets the
    // cache be cleared by version without decoding.
    "
    CREATE TABLE model_schema (
        profile_id TEXT NOT NULL,
        database TEXT NOT NULL,
        schema TEXT NOT NULL,
        model_version INTEGER NOT NULL,
        level INTEGER NOT NULL,
        fingerprint TEXT,
        introspected_at INTEGER NOT NULL,
        blob BLOB NOT NULL,
        PRIMARY KEY (profile_id, database, schema)
    ) WITHOUT ROWID;
    CREATE TABLE model_shared (
        profile_id TEXT NOT NULL,
        database TEXT NOT NULL,
        introspected_at INTEGER NOT NULL,
        blob BLOB NOT NULL,
        PRIMARY KEY (profile_id, database)
    ) WITHOUT ROWID;
    ",
    // 3: values entered for query parameters (ADR-029), newest last per console and name.
    "
    CREATE TABLE param_values (
        profile_id TEXT NOT NULL,
        slot INTEGER NOT NULL,
        name TEXT NOT NULL,
        value TEXT,
        used INTEGER NOT NULL,
        PRIMARY KEY (profile_id, slot, name, value)
    );
    ",
    // 4: filters applied per table (Phase 12d), newest has the largest `used`.
    "
    CREATE TABLE filter_history (
        table_key TEXT NOT NULL,
        filter TEXT NOT NULL,
        used INTEGER NOT NULL,
        PRIMARY KEY (table_key, filter)
    );
    ",
    // 5: column layouts per table (Phase 12i): order, hidden, frozen, formats as JSON.
    "
    CREATE TABLE column_layouts (
        table_key TEXT PRIMARY KEY,
        layout TEXT NOT NULL
    );
    ",
    // 6: compiled versions of routines and triggers (Phase 14j), newest kept per object.
    "
    CREATE TABLE routine_versions (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        object_key TEXT NOT NULL,
        source TEXT NOT NULL,
        compiled INTEGER NOT NULL
    );
    CREATE INDEX routine_versions_object ON routine_versions (object_key, id);
    ",
    // 7: saved model snapshots (Phase 14o).
    "
    CREATE TABLE model_snapshots (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        profile TEXT NOT NULL,
        database TEXT NOT NULL,
        schema TEXT NOT NULL,
        engine TEXT NOT NULL,
        taken INTEGER NOT NULL,
        model_version INTEGER NOT NULL,
        model BLOB NOT NULL
    );
    ",
    // 8: unsaved changes of open files (ADR-085), kept until the file is saved.
    "
    CREATE TABLE file_recovery (
        path TEXT PRIMARY KEY,
        text TEXT NOT NULL,
        base BLOB NOT NULL,
        saved INTEGER NOT NULL
    );
    ",
    // 9: local history of files and consoles (ADR-085): texts once by hash, snapshots naming them.
    "
    CREATE TABLE history_blob (
        hash BLOB PRIMARY KEY,
        content BLOB NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE file_history (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        key TEXT NOT NULL,
        hash BLOB NOT NULL,
        reason TEXT NOT NULL,
        label TEXT,
        created INTEGER NOT NULL
    );
    CREATE INDEX file_history_key ON file_history (key, id);
    CREATE INDEX file_history_hash ON file_history (hash);
    ",
];

/// Its name in the data folder.
pub(crate) const FILE: &str = "saveslot.db";

/// The first release that reads the format the last migration gives. A new migration changes it to
/// the release it ships in (see [`crate::newer::Format`]).
const NEEDS: &str = "0.9.0";

/// The format this version reads and writes.
pub(crate) fn format_version() -> i64 {
    MIGRATIONS.len() as i64
}

pub struct LocalDb {
    conn: Mutex<Connection>,
    /// In the place of a file that could not be used: what that holds is not known.
    stands_in: bool,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let have = conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? as usize;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(have) {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(sql)?;
        tx.execute_batch(&format!("PRAGMA user_version = {}", i + 1))?;
        if i + 1 == MIGRATIONS.len() {
            tx.execute(
                "INSERT OR REPLACE INTO kv(key, value) VALUES ('needs', ?1)",
                [NEEDS],
            )?;
        }
        tx.commit()?;
    }
    // 0.9 has this format too, and does not write the row. A file that cannot take it is still
    // good, and the next start tries again.
    if have == MIGRATIONS.len()
        && !conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM kv WHERE key = 'needs')",
            [],
            |r| r.get::<_, bool>(0),
        )?
        && let Err(e) = conn.execute(
            "INSERT OR IGNORE INTO kv(key, value) VALUES ('needs', ?1)",
            [NEEDS],
        )
    {
        tracing::warn!(error = %e, "could not note the release the local database needs");
    }
    Ok(())
}

fn open_file(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    // A damaged file often opens fine and fails on first use: check before trusting it.
    let ok: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if ok != "ok" {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
            Some(format!("integrity check: {ok}")),
        ));
    }
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    migrate(&conn)?;
    Ok(conn)
}

impl LocalDb {
    /// Open (creating and migrating) the database at `path`. Never fails: the second value is a
    /// message for the user when the file had to be replaced or could not be used at all.
    /// A newer file is left as it is, and a database in memory takes its place.
    pub fn open(path: &Path) -> (Self, Option<String>) {
        if let Some(newer) = newer_database(path) {
            return (
                Self::stand_in(),
                Some(format!(
                    "{newer} History and drafts are kept in memory only for this session."
                )),
            );
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match open_file(path) {
            Ok(conn) => (Self::wrap(conn), None),
            Err(first) => {
                let moved = Self::move_aside(path);
                match open_file(path) {
                    Ok(conn) => {
                        let note = match &moved {
                            Some(m) => format!(
                                "The local database could not be used ({first}). It was kept as {} and a new one was created; query history starts empty.",
                                m.file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("a .corrupt file")
                            ),
                            None => format!(
                                "The local database reported a problem ({first}) but opened on a second try."
                            ),
                        };
                        (Self::wrap(conn), Some(note))
                    }
                    Err(second) => (
                        Self::stand_in(),
                        Some(format!(
                            "The local database could not be opened ({first}; {second}). History and drafts are kept in memory only for this session."
                        )),
                    ),
                }
            }
        }
    }

    fn wrap(conn: Connection) -> Self {
        Self {
            conn: Mutex::new(conn),
            stands_in: false,
        }
    }

    fn stand_in() -> Self {
        Self {
            stands_in: true,
            ..Self::open_in_memory()
        }
    }

    /// Move the write-ahead log into the database file, so that the file alone holds everything.
    /// Called when the app quits, which closes no connection. A failure only leaves the log, which
    /// the next start reads.
    pub fn checkpoint(&self) {
        let done = self.with(|c| c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())));
        if let Err(e) = done {
            tracing::warn!(error = %e, "could not checkpoint the local database");
        }
    }

    /// Whether this is an empty one in memory, because the file could not be used.
    pub fn stands_in(&self) -> bool {
        self.stands_in
    }

    fn move_aside(path: &Path) -> Option<PathBuf> {
        let mut moved = path.as_os_str().to_owned();
        moved.push(format!(".corrupt-{}", now()));
        let moved = PathBuf::from(moved);
        std::fs::rename(path, &moved).ok()?;
        // The write-ahead log and shared-memory files belong to the damaged database.
        for ext in ["-wal", "-shm"] {
            let mut side = path.as_os_str().to_owned();
            side.push(ext);
            let _ = std::fs::remove_file(side);
        }
        Some(moved)
    }

    /// A throw-away database (tests, and the fallback when the file cannot be used).
    pub fn open_in_memory() -> Self {
        // An in-memory database with migrations always succeeds; if SQLite itself is broken
        // there is nothing sensible left to do.
        let conn = Connection::open_in_memory().expect("SQLite can open an in-memory database");
        migrate(&conn).expect("the built-in migrations apply to an empty database");
        Self::wrap(conn)
    }

    pub fn with<R>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<R>,
    ) -> Result<R, StoreError> {
        let c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        // A newer SaveSlot may have migrated the file while this one has it open.
        if let Some(newer) = newer_connection(&c, c.path().map_or(Path::new(""), Path::new)) {
            return Err(StoreError::Newer(newer));
        }
        Ok(f(&c)?)
    }

    pub fn schema_version(&self) -> usize {
        self.with(|c| c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)))
            .map_or(0, |v| v as usize)
    }

    pub fn kv_get(&self, key: &str) -> Option<String> {
        self.with(|c| {
            c.query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0))
                .optional()
        })
        .ok()
        .flatten()
    }

    pub fn kv_set(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.with(|c| {
            c.execute(
                "INSERT INTO kv(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_new_database_is_migrated_and_remembers_values() {
        let d = dir();
        let p = d.path().join("data/saveslot.db");
        let (db, note) = LocalDb::open(&p);
        assert!(note.is_none());
        assert_eq!(db.schema_version(), MIGRATIONS.len());
        db.kv_set("layout", "a").unwrap();
        db.kv_set("layout", "b").unwrap();
        drop(db);
        let (db, note) = LocalDb::open(&p);
        assert!(note.is_none());
        assert_eq!(db.kv_get("layout").as_deref(), Some("b"));
        assert_eq!(db.kv_get("missing"), None);
    }

    #[test]
    fn after_a_checkpoint_the_database_file_alone_holds_everything() {
        let d = dir();
        let p = d.path().join("saveslot.db");
        let (db, _) = LocalDb::open(&p);
        db.kv_set("layout", "a").unwrap();
        db.checkpoint();
        // Copy the main file only, with the database still open, as a backup would.
        let copy = d.path().join("copy.db");
        std::fs::copy(&p, &copy).unwrap();
        let (copied, note) = LocalDb::open(&copy);
        assert_eq!(note, None);
        assert_eq!(copied.kv_get("layout").as_deref(), Some("a"));
    }

    #[test]
    fn migrations_run_from_every_earlier_version() {
        for have in 0..=MIGRATIONS.len() {
            let d = dir();
            let p = d.path().join("saveslot.db");
            {
                let c = Connection::open(&p).unwrap();
                for sql in &MIGRATIONS[..have] {
                    c.execute_batch(sql).unwrap();
                }
                c.execute_batch(&format!("PRAGMA user_version = {have}"))
                    .unwrap();
                // `kv` is part of migration 1.
                if have > 0 {
                    c.execute("INSERT INTO kv(key, value) VALUES ('layout', 'a')", [])
                        .unwrap();
                }
            }
            let (db, note) = LocalDb::open(&p);
            assert_eq!(note, None, "from version {have}");
            assert_eq!(db.schema_version(), MIGRATIONS.len(), "from version {have}");
            assert_eq!(
                db.kv_get("layout").as_deref(),
                (have > 0).then_some("a"),
                "from version {have}"
            );
        }
    }

    /// The release a file needs is only a label: a full disk or a file that cannot be written must
    /// not cost the user their history.
    #[test]
    fn a_healthy_file_that_refuses_the_release_it_needs_is_not_set_aside() {
        let d = dir();
        let p = d.path().join("saveslot.db");
        {
            let (db, _) = LocalDb::open(&p);
            db.kv_set("layout", "a").unwrap();
            // As 0.9 leaves it, with every attempt to add the row failing.
            db.with(|c| {
                c.execute_batch(
                    "DELETE FROM kv WHERE key = 'needs';
                     CREATE TRIGGER full BEFORE INSERT ON kv WHEN NEW.key = 'needs'
                     BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
                )
            })
            .unwrap();
        }
        let (db, note) = LocalDb::open(&p);
        assert_eq!(note, None);
        assert_eq!(db.kv_get("layout").as_deref(), Some("a"));
        assert_eq!(db.kv_get("needs"), None);
    }

    #[test]
    fn a_truncated_file_is_moved_aside_and_replaced() {
        let d = dir();
        let p = d.path().join("saveslot.db");
        {
            let (db, _) = LocalDb::open(&p);
            db.kv_set("k", "v").unwrap();
        }
        let bytes = std::fs::read(&p).unwrap();
        assert!(bytes.len() > 4096);
        std::fs::write(&p, &bytes[..bytes.len() / 3]).unwrap();
        // WAL leftovers from the old file must not be applied to the new one.
        let (db, note) = LocalDb::open(&p);
        let note = note.expect("the user is told");
        assert!(note.contains("kept as saveslot.db.corrupt-"), "{note}");
        assert_eq!(db.kv_get("k"), None, "fresh database");
        assert_eq!(db.schema_version(), MIGRATIONS.len());
        let kept = std::fs::read_dir(d.path()).unwrap().flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("saveslot.db.corrupt-")
        });
        assert!(kept, "the damaged file is kept for inspection");
    }

    #[test]
    fn garbage_in_the_file_is_handled_too() {
        let d = dir();
        let p = d.path().join("saveslot.db");
        std::fs::write(&p, vec![0xAB; 20_000]).unwrap();
        let (db, note) = LocalDb::open(&p);
        assert!(note.is_some());
        assert_eq!(db.schema_version(), MIGRATIONS.len());
    }

    #[test]
    fn an_unusable_location_falls_back_to_memory() {
        let d = dir();
        // The parent "directory" is a file, so the database can be neither created nor moved.
        let blocker = d.path().join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        let (db, note) = LocalDb::open(&blocker.join("saveslot.db"));
        assert!(note.unwrap().contains("in memory"));
        db.kv_set("a", "b").unwrap();
        assert_eq!(db.kv_get("a").as_deref(), Some("b"));
    }
}

//! Local history of files and consoles (ADR-085): each snapshot names a text by its hash, so the
//! same text is stored once. Scripts only, never row data.

use std::collections::HashMap;
use std::sync::Arc;

use rusqlite::{OptionalExtension as _, params};
use sha2::{Digest as _, Sha256};

use crate::{LocalDb, StoreError};

#[cfg(test)]
#[path = "file_history_tests.rs"]
mod tests;

/// The largest text kept: the largest file the editor opens.
const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;
/// The most entries one listing returns.
const MAX_LISTED: i64 = 2_000;

/// What made a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotReason {
    Save,
    Run,
    External,
    Interval,
    Refactor,
    Migration,
    Restore,
    Manual,
}

impl SnapshotReason {
    const ALL: [(SnapshotReason, &'static str); 8] = [
        (Self::Save, "save"),
        (Self::Run, "run"),
        (Self::External, "external"),
        (Self::Interval, "interval"),
        (Self::Refactor, "refactor"),
        (Self::Migration, "migration"),
        (Self::Restore, "restore"),
        (Self::Manual, "manual"),
    ];

    pub fn key(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(r, _)| *r == self)
            .map_or("manual", |(_, k)| k)
    }

    fn from_key(key: &str) -> Self {
        Self::ALL
            .iter()
            .find(|(_, k)| *k == key)
            .map_or(Self::Manual, |(r, _)| *r)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorySnapshot {
    pub id: i64,
    /// `file:<absolute path>` or `console:<profile id>/<slot>`.
    pub key: String,
    pub reason: SnapshotReason,
    pub label: Option<String>,
    pub created: i64,
}

#[derive(Clone)]
pub struct FileHistory {
    db: Arc<LocalDb>,
}

impl FileHistory {
    pub fn new(db: Arc<LocalDb>) -> Self {
        Self { db }
    }

    /// Keep `text` under `key`. `None` when it is what was kept last and there is no label to add.
    pub fn add(
        &self,
        key: &str,
        text: &str,
        reason: SnapshotReason,
        label: Option<&str>,
    ) -> Result<Option<i64>, StoreError> {
        if text.len() > MAX_SNAPSHOT_BYTES {
            return Ok(None);
        }
        let hash = Sha256::digest(text.as_bytes()).to_vec();
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let last: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT hash FROM file_history WHERE key = ?1 ORDER BY id DESC LIMIT 1",
                    [key],
                    |r| r.get(0),
                )
                .optional()?;
            if label.is_none() && last.as_deref() == Some(hash.as_slice()) {
                return Ok(None);
            }
            tx.execute(
                "INSERT OR IGNORE INTO history_blob(hash, content) VALUES (?1, ?2)",
                params![hash, text.as_bytes()],
            )?;
            tx.execute(
                "INSERT INTO file_history(key, hash, reason, label, created)
                 VALUES (?1, ?2, ?3, ?4, CAST(strftime('%s','now') AS INTEGER))",
                params![key, hash, reason.key(), label],
            )?;
            let id = tx.last_insert_rowid();
            tx.commit()?;
            Ok(Some(id))
        })
    }

    /// The snapshots of `key`, or of everything under it when it is a folder (files that are gone
    /// included), newest first.
    pub fn list(&self, key_or_folder: &str) -> Vec<HistorySnapshot> {
        let folder = key_or_folder.trim_end_matches(['/', '\\']);
        let separator = if folder.contains('\\') { '\\' } else { '/' };
        let below = format!("{folder}{separator}");
        self.db
            .with(|c| {
                let mut st = c.prepare(
                    "SELECT id, key, reason, label, created FROM file_history
                     WHERE key = ?1 OR substr(key, 1, length(?2)) = ?2
                     ORDER BY id DESC LIMIT ?3",
                )?;
                st.query_map(params![key_or_folder, below, MAX_LISTED], |r| {
                    Ok(HistorySnapshot {
                        id: r.get(0)?,
                        key: r.get(1)?,
                        reason: SnapshotReason::from_key(&r.get::<_, String>(2)?),
                        label: r.get(3)?,
                        created: r.get(4)?,
                    })
                })?
                .collect()
            })
            .unwrap_or_default()
    }

    pub fn text(&self, id: i64) -> Option<String> {
        let content: Vec<u8> = self
            .db
            .with(|c| {
                c.query_row(
                    "SELECT b.content FROM file_history h JOIN history_blob b ON b.hash = h.hash
                     WHERE h.id = ?1",
                    [id],
                    |r| r.get(0),
                )
            })
            .ok()?;
        String::from_utf8(content).ok()
    }

    /// Name a snapshot, or (with `None` or nothing but spaces) take its name away.
    pub fn set_label(&self, id: i64, label: Option<&str>) -> Result<(), StoreError> {
        let label = label.map(str::trim).filter(|l| !l.is_empty());
        self.db.with(|c| {
            c.execute(
                "UPDATE file_history SET label = ?2 WHERE id = ?1",
                params![id, label],
            )
            .map(|_| ())
        })
    }

    pub fn delete(&self, id: i64) -> Result<(), StoreError> {
        self.db.with(|c| {
            c.execute("DELETE FROM file_history WHERE id = ?1", [id])?;
            drop_unused(c)
        })
    }

    /// Drop unlabelled snapshots older than `days` (0: no age limit), then the oldest unlabelled
    /// ones until the texts take no more than `max_bytes`. Returns how many went.
    pub fn prune(&self, days: u32, max_bytes: u64, now: i64) -> Result<usize, StoreError> {
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let mut removed = 0;
            if days > 0 {
                removed += tx.execute(
                    "DELETE FROM file_history WHERE label IS NULL AND created < ?1",
                    [now - i64::from(days) * 86_400],
                )?;
                drop_unused(&tx)?;
            }
            let rows: Vec<(i64, Vec<u8>, i64, bool)> = tx
                .prepare(
                    "SELECT h.id, h.hash, length(b.content), h.label IS NOT NULL
                     FROM file_history h JOIN history_blob b ON b.hash = h.hash ORDER BY h.id",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut uses: HashMap<&[u8], usize> = HashMap::new();
            let mut total: u64 = 0;
            for (_, hash, len, _) in &rows {
                let n = uses.entry(hash).or_default();
                if *n == 0 {
                    total += u64::try_from(*len).unwrap_or(0);
                }
                *n += 1;
            }
            for (id, hash, len, labelled) in &rows {
                if total <= max_bytes {
                    break;
                }
                if *labelled {
                    continue;
                }
                removed += tx.execute("DELETE FROM file_history WHERE id = ?1", [id])?;
                if let Some(n) = uses.get_mut(hash.as_slice()) {
                    *n -= 1;
                    if *n == 0 {
                        total = total.saturating_sub(u64::try_from(*len).unwrap_or(0));
                    }
                }
            }
            drop_unused(&tx)?;
            tx.commit()?;
            Ok(removed)
        })
    }
}

fn drop_unused(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute(
        "DELETE FROM history_blob WHERE hash NOT IN (SELECT hash FROM file_history)",
        [],
    )
    .map(|_| ())
}

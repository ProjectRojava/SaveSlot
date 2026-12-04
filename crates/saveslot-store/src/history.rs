//! Query history: append-only JSONL (`history.jsonl` in the data directory), rotated at a maximum
//! number of entries. Only the SQL text and run metadata are stored, never result data.

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, atomic_write};

pub const DEFAULT_MAX_ENTRIES: usize = 10_000;
/// Statements longer than this are cut when recorded (pasted data dumps would bloat the file).
pub const MAX_SQL_CHARS: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Unix seconds.
    pub ts: u64,
    pub profile_id: String,
    pub database: String,
    pub sql: String,
    pub duration_ms: u64,
    /// `ok`, `error` or `cancelled`.
    pub outcome: String,
    #[serde(default)]
    pub rows: Option<u64>,
    #[serde(default)]
    pub truncated: bool,
}

impl HistoryEntry {
    /// First non-empty line, for list display.
    pub fn first_line(&self) -> &str {
        self.sql
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
    }
}

pub struct HistoryStore {
    path: PathBuf,
    max_entries: usize,
    /// Entries in the file (kept in step on append; recounted on open).
    count: Mutex<usize>,
}

impl Store {
    pub fn history(&self, max_entries: usize) -> HistoryStore {
        HistoryStore::open(self.data_dir.join("history.jsonl"), max_entries)
    }
}

impl HistoryStore {
    pub fn open(path: PathBuf, max_entries: usize) -> Self {
        let this = Self {
            path,
            max_entries: max_entries.max(1),
            count: Mutex::new(0),
        };
        let n = this.read_all().len();
        *this.count.lock().unwrap_or_else(|e| e.into_inner()) = n;
        this
    }

    fn read_all(&self) -> Vec<HistoryEntry> {
        let Ok(f) = fs::File::open(&self.path) else {
            return Vec::new();
        };
        BufReader::new(f)
            .lines()
            .map_while(Result::ok)
            // A torn last line (crash mid-write) or a hand-edited file must not lose the rest.
            .filter_map(|l| serde_json::from_str(&l).ok())
            .collect()
    }

    pub fn append(&self, mut entry: HistoryEntry) -> Result<(), StoreError> {
        if entry.sql.chars().count() > MAX_SQL_CHARS {
            entry.sql = entry.sql.chars().take(MAX_SQL_CHARS).collect();
        }
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut line = String::new();
        // A crash mid-write can leave a torn last line without a newline: start on a fresh line so
        // the new entry is not glued to it.
        if fs::read(&self.path).is_ok_and(|b| !b.is_empty() && b.last() != Some(&b'\n')) {
            line.push('\n');
        }
        line.push_str(&serde_json::to_string(&entry)?);
        line.push('\n');
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?
            .write_all(line.as_bytes())?;
        let mut count = self.count.lock().unwrap_or_else(|e| e.into_inner());
        *count += 1;
        if *count > self.max_entries {
            // Keep the newest `max_entries`.
            let all = self.read_all();
            let keep = &all[all.len().saturating_sub(self.max_entries)..];
            let mut out = String::new();
            for e in keep {
                out.push_str(&serde_json::to_string(e)?);
                out.push('\n');
            }
            atomic_write(&self.path, out.as_bytes(), false)?;
            *count = keep.len();
        }
        Ok(())
    }

    /// Newest first. `profile` restricts to one profile; `query` is a case-insensitive substring of the SQL.
    pub fn search(&self, query: &str, profile: Option<&str>, limit: usize) -> Vec<HistoryEntry> {
        let q = query.trim().to_lowercase();
        self.read_all()
            .into_iter()
            .rev()
            .filter(|e| profile.is_none_or(|p| e.profile_id == p))
            .filter(|e| q.is_empty() || e.sql.to_lowercase().contains(&q))
            .take(limit)
            .collect()
    }

    /// Delete every entry.
    pub fn clear(&self) -> Result<(), StoreError> {
        atomic_write(&self.path, b"", false)?;
        *self.count.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        Ok(())
    }

    pub fn len(&self) -> usize {
        *self.count.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sql: &str, profile: &str, ts: u64) -> HistoryEntry {
        HistoryEntry {
            ts,
            profile_id: profile.into(),
            database: "db".into(),
            sql: sql.into(),
            duration_ms: 5,
            outcome: "ok".into(),
            rows: Some(1),
            truncated: false,
        }
    }

    fn store(max: usize) -> (tempfile::TempDir, HistoryStore) {
        let d = tempfile::tempdir().unwrap();
        let h = HistoryStore::open(d.path().join("data/history.jsonl"), max);
        (d, h)
    }

    #[test]
    fn append_persists_and_searches_newest_first() {
        let (d, h) = store(100);
        h.append(entry("select 1", "p1", 1)).unwrap();
        h.append(entry("select * from Users", "p2", 2)).unwrap();
        h.append(entry("update users set a = 1", "p1", 3)).unwrap();
        // A new handle (a restart) sees everything.
        let h2 = HistoryStore::open(d.path().join("data/history.jsonl"), 100);
        assert_eq!(h2.len(), 3);
        let all = h2.search("", None, 10);
        assert_eq!(all.iter().map(|e| e.ts).collect::<Vec<_>>(), [3, 2, 1]);
        assert_eq!(h2.search("USERS", None, 10).len(), 2);
        assert_eq!(h2.search("users", Some("p1"), 10).len(), 1);
        assert_eq!(h2.search("", None, 2).len(), 2);
    }

    #[test]
    fn rotation_keeps_the_newest_entries() {
        let (_d, h) = store(5);
        for i in 0..12 {
            h.append(entry(&format!("select {i}"), "p", i)).unwrap();
        }
        assert_eq!(h.len(), 5);
        let all = h.search("", None, 100);
        assert_eq!(all.first().unwrap().sql, "select 11");
        assert_eq!(all.last().unwrap().sql, "select 7");
    }

    #[test]
    fn corrupt_lines_are_skipped_and_long_sql_is_cut() {
        let (d, h) = store(100);
        h.append(entry(&"x".repeat(MAX_SQL_CHARS + 50), "p", 1))
            .unwrap();
        let path = d.path().join("data/history.jsonl");
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "{{not json").unwrap();
        write!(f, "{{\"ts\":1").unwrap(); // torn last line
        h.append(entry("select 2", "p", 2)).unwrap();
        let all = h.search("", None, 10);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].sql.chars().count(), MAX_SQL_CHARS);
    }

    #[test]
    fn first_line_skips_blank_lines() {
        assert_eq!(
            entry("\n\n  select 1\nfrom t", "p", 1).first_line(),
            "select 1"
        );
    }

    #[test]
    fn clear_empties_the_history_and_it_keeps_working() {
        let d = tempfile::tempdir().unwrap();
        let h = HistoryStore::open(d.path().join("history.jsonl"), 100);
        let e = HistoryEntry {
            ts: 1,
            profile_id: "p".into(),
            database: "d".into(),
            sql: "select 1".into(),
            duration_ms: 1,
            outcome: "ok".into(),
            rows: Some(1),
            truncated: false,
        };
        h.append(e.clone()).unwrap();
        assert_eq!(h.len(), 1);
        h.clear().unwrap();
        assert!(h.is_empty() && h.search("", None, 10).is_empty());
        h.append(e).unwrap();
        assert_eq!(h.len(), 1);
    }
}

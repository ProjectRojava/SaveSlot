//! Query history in `saveslot.db` (ADR-012). Only the SQL text and run metadata are stored, never
//! result data. Substring search runs on an FTS5 trigram index; the old `history.jsonl` is imported
//! once and renamed.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::{ToSql, params, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::{LocalDb, Store, StoreError};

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

/// What to look for. Every field narrows the result; `Default` matches everything.
#[derive(Debug, Clone, Default)]
pub struct HistoryQuery {
    /// Case-insensitive substring of the SQL.
    pub text: String,
    pub profile: Option<String>,
    pub database: Option<String>,
    /// `ok`, `error` or `cancelled`.
    pub outcome: Option<String>,
    /// Unix seconds, inclusive.
    pub since: Option<u64>,
    pub until: Option<u64>,
    pub limit: usize,
}

pub struct HistoryStore {
    db: Arc<LocalDb>,
    max_entries: usize,
    /// Rows in `history` (counting would scan the table on every append).
    count: AtomicUsize,
}

impl Store {
    /// Open `saveslot.db` in the data directory. The message is set when the file had to be replaced.
    pub fn open_db(&self) -> (Arc<LocalDb>, Option<String>) {
        let (db, note) = LocalDb::open(&self.data_dir.join("saveslot.db"));
        (Arc::new(db), note)
    }

    /// The history, importing a leftover `history.jsonl` the first time.
    pub fn history(&self, db: Arc<LocalDb>, max_entries: usize) -> HistoryStore {
        let h = HistoryStore::new(db, max_entries);
        let legacy = self.data_dir.join("history.jsonl");
        if legacy.exists() {
            match h.import_jsonl(&legacy) {
                Ok(n) => {
                    let mut done = legacy.as_os_str().to_owned();
                    done.push(".imported");
                    let _ = fs::rename(&legacy, done);
                    tracing::info!(entries = n, "imported history.jsonl");
                }
                Err(e) => tracing::warn!(error = %e, "could not import history.jsonl; it is kept"),
            }
        }
        h
    }
}

fn row_to_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryEntry> {
    Ok(HistoryEntry {
        ts: r.get::<_, i64>(0)? as u64,
        profile_id: r.get(1)?,
        database: r.get(2)?,
        sql: r.get(3)?,
        duration_ms: r.get::<_, i64>(4)? as u64,
        outcome: r.get(5)?,
        rows: r.get::<_, Option<i64>>(6)?.map(|n| n as u64),
        truncated: r.get::<_, i64>(7)? != 0,
    })
}

const COLUMNS: &str =
    "h.ts, h.profile_id, h.database, h.sql, h.duration_ms, h.outcome, h.rows, h.truncated";

fn insert(c: &rusqlite::Connection, e: &HistoryEntry) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO history(ts, profile_id, database, sql, duration_ms, outcome, rows, truncated) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            e.ts as i64,
            e.profile_id,
            e.database,
            e.sql,
            e.duration_ms as i64,
            e.outcome,
            e.rows.map(|n| n as i64),
            i64::from(e.truncated)
        ],
    )
    .map(|_| ())
}

impl HistoryStore {
    pub fn new(db: Arc<LocalDb>, max_entries: usize) -> Self {
        let n = db
            .with(|c| c.query_row("SELECT count(*) FROM history", [], |r| r.get::<_, i64>(0)))
            .unwrap_or(0) as usize;
        let this = Self {
            db,
            max_entries: max_entries.max(1),
            count: AtomicUsize::new(n),
        };
        // The limit may have been lowered since the last run.
        if let Err(e) = this.trim() {
            tracing::warn!(error = %e, "could not trim the query history");
        }
        this
    }

    fn trim(&self) -> Result<(), StoreError> {
        if self.count.load(Ordering::Relaxed) <= self.max_entries {
            return Ok(());
        }
        let keep = self.max_entries as i64;
        let left = self.db.with(|c| {
            c.execute(
                "DELETE FROM history WHERE id <= (SELECT id FROM history ORDER BY id DESC LIMIT 1 OFFSET ?1)",
                [keep],
            )?;
            c.query_row("SELECT count(*) FROM history", [], |r| r.get::<_, i64>(0))
        })?;
        self.count.store(left as usize, Ordering::Relaxed);
        Ok(())
    }

    pub fn append(&self, mut entry: HistoryEntry) -> Result<(), StoreError> {
        if entry.sql.chars().count() > MAX_SQL_CHARS {
            entry.sql = entry.sql.chars().take(MAX_SQL_CHARS).collect();
        }
        self.db.with(|c| insert(c, &entry))?;
        self.count.fetch_add(1, Ordering::Relaxed);
        self.trim()
    }

    /// Record how a background statement ended: the newest entry of that statement still marked
    /// `unknown` gets its outcome and duration. No such entry (pruned, cleared) is not an error.
    pub fn finish(
        &self,
        started: &HistoryEntry,
        outcome: &str,
        duration_ms: u64,
    ) -> Result<(), StoreError> {
        self.db.with(|c| {
            c.execute(
                "UPDATE history SET outcome = ?1, duration_ms = ?2 WHERE rowid = \
                 (SELECT max(rowid) FROM history WHERE ts = ?3 AND profile_id = ?4 AND sql = ?5 AND outcome = 'unknown')",
                params![outcome, duration_ms as i64, started.ts as i64, started.profile_id, started.sql],
            )
            .map(|_| ())
        })
    }

    /// Newest first. `profile` restricts to one profile; `query` is a case-insensitive substring of the SQL.
    pub fn search(&self, query: &str, profile: Option<&str>, limit: usize) -> Vec<HistoryEntry> {
        self.find(&HistoryQuery {
            text: query.trim().to_owned(),
            profile: profile.map(str::to_owned),
            limit,
            ..Default::default()
        })
    }

    /// Newest first, with every filter of `q` applied.
    pub fn find(&self, q: &HistoryQuery) -> Vec<HistoryEntry> {
        let mut sql = format!("SELECT {COLUMNS} FROM history h WHERE 1=1");
        let mut args: Vec<Box<dyn ToSql>> = Vec::new();
        let mut and = |clause: &str, v: Box<dyn ToSql>| {
            args.push(v);
            sql.push_str(&format!(
                " AND {}",
                clause.replace('?', &format!("?{}", args.len()))
            ));
        };
        if let Some(p) = &q.profile {
            and("h.profile_id = ?", Box::new(p.clone()));
        }
        if let Some(d) = &q.database {
            and("h.database = ?", Box::new(d.clone()));
        }
        if let Some(o) = &q.outcome {
            and("h.outcome = ?", Box::new(o.clone()));
        }
        if let Some(t) = q.since {
            and("h.ts >= ?", Box::new(t as i64));
        }
        if let Some(t) = q.until {
            and("h.ts <= ?", Box::new(t as i64));
        }
        let text = q.text.trim();
        if text.chars().count() >= 3 {
            // The trigram index answers substring queries; the phrase quoting keeps FTS operators
            // in the user's text (`AND`, `*`, quotes) from being interpreted.
            and(
                "h.id IN (SELECT rowid FROM history_fts WHERE history_fts MATCH ?)",
                Box::new(format!("\"{}\"", text.replace('"', "\"\""))),
            );
        } else if !text.is_empty() {
            let like = format!(
                "%{}%",
                text.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            and("h.sql LIKE ? ESCAPE '\\'", Box::new(like));
        }
        sql.push_str(" ORDER BY h.id DESC");
        if q.limit > 0 {
            sql.push_str(&format!(" LIMIT {}", q.limit));
        }
        self.db
            .with(|c| {
                let mut st = c.prepare(&sql)?;
                st.query_map(
                    params_from_iter(args.iter().map(|a| a.as_ref())),
                    row_to_entry,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default()
    }

    /// Delete entries older than `days` days. Returns how many were removed.
    pub fn prune_older_than(&self, days: u64, now_secs: u64) -> Result<usize, StoreError> {
        let cutoff = now_secs.saturating_sub(days.saturating_mul(86_400)) as i64;
        let (removed, left) = self.db.with(|c| {
            let n = c.execute("DELETE FROM history WHERE ts < ?1", [cutoff])?;
            let left = c.query_row("SELECT count(*) FROM history", [], |r| r.get::<_, i64>(0))?;
            Ok((n, left))
        })?;
        self.count.store(left as usize, Ordering::Relaxed);
        Ok(removed)
    }

    /// Delete every entry.
    pub fn clear(&self) -> Result<(), StoreError> {
        self.db
            .with(|c| c.execute("DELETE FROM history", []).map(|_| ()))?;
        self.count.store(0, Ordering::Relaxed);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Import a `history.jsonl` (one JSON entry per line; torn or hand-edited lines are skipped) in
    /// one transaction, oldest first. Returns the number of entries imported. Nothing changes on error.
    pub fn import_jsonl(&self, path: &Path) -> Result<usize, StoreError> {
        let f = fs::File::open(path)?;
        let entries: Vec<HistoryEntry> = BufReader::new(f)
            .lines()
            .map_while(Result::ok)
            .filter_map(|l| serde_json::from_str(&l).ok())
            .collect();
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            for e in &entries {
                insert(&tx, e)?;
            }
            tx.commit()
        })?;
        self.count.fetch_add(entries.len(), Ordering::Relaxed);
        self.trim()?;
        Ok(entries.len())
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

    #[test]
    fn a_background_statement_gets_its_outcome_when_it_ends() {
        let (_d, s) = store(10);
        let mut e = entry("VACUUM t", "p", 7);
        e.outcome = "unknown".into();
        s.append(e.clone()).unwrap();
        s.append(entry("VACUUM t", "p", 8)).unwrap();
        s.finish(&e, "error", 1500).unwrap();
        let rows = s.search("VACUUM", None, 10);
        let done = rows.iter().find(|r| r.ts == 7).unwrap();
        assert_eq!((done.outcome.as_str(), done.duration_ms), ("error", 1500));
        assert_eq!(rows.iter().find(|r| r.ts == 8).unwrap().outcome, "ok");
        // Finishing twice, or something that was never recorded, changes nothing.
        s.finish(&e, "ok", 1).unwrap();
        s.finish(&entry("other", "p", 9), "ok", 1).unwrap();
        assert_eq!(
            s.search("VACUUM", None, 10)
                .iter()
                .find(|r| r.ts == 7)
                .unwrap()
                .outcome,
            "error"
        );
    }

    fn store(max: usize) -> (tempfile::TempDir, HistoryStore) {
        let d = tempfile::tempdir().unwrap();
        let (db, _) = LocalDb::open(&d.path().join("saveslot.db"));
        (d, HistoryStore::new(Arc::new(db), max))
    }

    #[test]
    fn append_persists_and_searches_newest_first() {
        let (d, h) = store(100);
        h.append(entry("select 1", "p1", 1)).unwrap();
        h.append(entry("select * from Users", "p2", 2)).unwrap();
        h.append(entry("update users set a = 1", "p1", 3)).unwrap();
        drop(h);
        // A new handle (a restart) sees everything.
        let (db, _) = LocalDb::open(&d.path().join("saveslot.db"));
        let h2 = HistoryStore::new(Arc::new(db), 100);
        assert_eq!(h2.len(), 3);
        let all = h2.search("", None, 10);
        assert_eq!(all.iter().map(|e| e.ts).collect::<Vec<_>>(), [3, 2, 1]);
        assert_eq!(h2.search("USERS", None, 10).len(), 2);
        assert_eq!(h2.search("users", Some("p1"), 10).len(), 1);
        assert_eq!(h2.search("", None, 2).len(), 2);
    }

    #[test]
    fn substring_search_works_for_short_and_awkward_text() {
        let (_d, h) = store(100);
        h.append(entry("select 100% from t where a_b = 'x'", "p", 1))
            .unwrap();
        h.append(entry("select \"quoted\" AND other*", "p", 2))
            .unwrap();
        h.append(entry("select 1", "p", 3)).unwrap();
        assert_eq!(
            h.search("sel", None, 10).len(),
            3,
            "partial word, 3 letters"
        );
        assert_eq!(
            h.search("lect 1", None, 10).len(),
            2,
            "substring across words"
        );
        assert_eq!(h.search("%", None, 10).len(), 1, "short query: literal %");
        assert_eq!(h.search("a_b", None, 10).len(), 1);
        assert_eq!(
            h.search("\"quoted\" and", None, 10).len(),
            1,
            "quotes and AND are plain text"
        );
        assert_eq!(h.search("other*", None, 10).len(), 1);
        assert_eq!(h.search("nothing like this", None, 10).len(), 0);
    }

    #[test]
    fn filters_combine() {
        let (_d, h) = store(100);
        let mut e = entry("select 1", "p1", 100);
        e.outcome = "error".into();
        h.append(e).unwrap();
        let mut e = entry("select 2", "p1", 200);
        e.database = "other".into();
        h.append(e).unwrap();
        h.append(entry("select 3", "p2", 300)).unwrap();
        let q = |f: &dyn Fn(&mut HistoryQuery)| {
            let mut q = HistoryQuery::default();
            f(&mut q);
            h.find(&q).len()
        };
        assert_eq!(q(&|q| q.outcome = Some("error".into())), 1);
        assert_eq!(q(&|q| q.database = Some("other".into())), 1);
        assert_eq!(q(&|q| q.since = Some(150)), 2);
        assert_eq!(q(&|q| q.until = Some(250)), 2);
        assert_eq!(
            q(&|q| {
                q.profile = Some("p1".into());
                q.since = Some(150);
            }),
            1
        );
        assert_eq!(q(&|q| q.limit = 2), 2);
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
        // Deleted rows leave the search index too.
        assert!(
            h.search("select 0", None, 10)
                .iter()
                .all(|e| e.sql != "select 0")
        );
    }

    #[test]
    fn retention_by_age_and_a_lowered_limit() {
        let (d, h) = store(100);
        let now = 10 * 86_400;
        h.append(entry("old", "p", 1)).unwrap();
        h.append(entry("recent", "p", now - 3_600)).unwrap();
        assert_eq!(h.prune_older_than(7, now).unwrap(), 1);
        assert_eq!(h.len(), 1);
        for i in 0..10 {
            h.append(entry(&format!("select {i}"), "p", now)).unwrap();
        }
        drop(h);
        let (db, _) = LocalDb::open(&d.path().join("saveslot.db"));
        let h = HistoryStore::new(Arc::new(db), 4);
        assert_eq!(h.len(), 4, "a smaller limit trims at startup");
    }

    #[test]
    fn long_sql_is_cut() {
        let (_d, h) = store(100);
        h.append(entry(&"x".repeat(MAX_SQL_CHARS + 50), "p", 1))
            .unwrap();
        assert_eq!(h.search("", None, 1)[0].sql.chars().count(), MAX_SQL_CHARS);
    }

    #[test]
    fn clear_empties_the_history_and_it_keeps_working() {
        let (_d, h) = store(100);
        h.append(entry("select 1", "p", 1)).unwrap();
        assert_eq!(h.len(), 1);
        h.clear().unwrap();
        assert!(h.is_empty() && h.search("", None, 10).is_empty());
        assert!(
            h.search("select", None, 10).is_empty(),
            "the index is empty too"
        );
        h.append(entry("select 1", "p", 1)).unwrap();
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn first_line_skips_blank_lines() {
        assert_eq!(
            entry("\n\n  select 1\nfrom t", "p", 1).first_line(),
            "select 1"
        );
        assert_eq!(entry("", "p", 1).first_line(), "");
    }

    #[test]
    fn the_jsonl_import_is_lossless_skips_bad_lines_and_renames_the_file() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::new(d.path().join("cfg"), d.path().join("data"));
        fs::create_dir_all(&store.data_dir).unwrap();
        let originals: Vec<HistoryEntry> = (0..50)
            .map(|i| HistoryEntry {
                ts: 1_000 + i,
                profile_id: format!("p{}", i % 3),
                database: "app".into(),
                sql: format!("select {i} -- é表😀 \"q\" \n from t"),
                duration_ms: i * 7,
                outcome: ["ok", "error", "cancelled"][(i % 3) as usize].into(),
                rows: (i % 2 == 0).then_some(i),
                truncated: i % 5 == 0,
            })
            .collect();
        let mut text = String::new();
        for (i, e) in originals.iter().enumerate() {
            text.push_str(&serde_json::to_string(e).unwrap());
            text.push('\n');
            if i == 10 {
                text.push_str("{not json\n");
            }
        }
        text.push_str("{\"ts\":1"); // torn last line
        fs::write(store.data_dir.join("history.jsonl"), text).unwrap();
        let (db, _) = store.open_db();
        let h = store.history(db, 1000);
        assert_eq!(h.len(), 50);
        let mut got = h.search("", None, 100);
        got.reverse();
        assert_eq!(got, originals, "every field survives");
        assert!(!store.data_dir.join("history.jsonl").exists());
        assert!(store.data_dir.join("history.jsonl.imported").exists());
        // A second start imports nothing again.
        let (db, _) = store.open_db();
        assert_eq!(store.history(db, 1000).len(), 50);
    }

    #[test]
    fn one_hundred_thousand_entries_search_fast() {
        let (_d, h) = store(1_000_000);
        h.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            for i in 0..100_000u64 {
                insert(
                    &tx,
                    &entry(
                        &format!(
                            "select col_{i}, other from table_{} where id = {i}",
                            i % 997
                        ),
                        &format!("p{}", i % 4),
                        i,
                    ),
                )?;
            }
            tx.commit()
        })
        .unwrap();
        h.count.store(100_000, Ordering::Relaxed);
        for q in ["table_500", "col_99999", "where id = 5", "zzzz_nothing"] {
            let t = std::time::Instant::now();
            let found = h.search(q, None, 200);
            let took = t.elapsed();
            assert!(
                took < std::time::Duration::from_millis(100),
                "{q}: {took:?}"
            );
            assert_eq!(found.is_empty(), q == "zzzz_nothing", "{q}");
        }
    }
}

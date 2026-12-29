//! Console drafts: the text of every open console, saved while you type so a crash, a power cut or a
//! kill does not lose it. Rows live in `saveslot.db`; a console's row is removed when the user closes it.

use std::sync::Arc;

use rusqlite::params;

use crate::{LocalDb, StoreError};

/// Texts above this size are not saved (a pasted data dump is not a draft worth restoring).
pub const MAX_DRAFT_CHARS: usize = 2_000_000;
/// The largest file the editor opens, with room for what was typed.
const MAX_RECOVERY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub profile_id: String,
    /// Identifies the console within its profile; stable while it stays open.
    pub slot: i64,
    pub database: String,
    pub title: String,
    pub text: String,
    /// Cursor position as a byte offset into `text`.
    pub caret: usize,
}

/// The unsaved text of an open file, and the hash of the content it was typed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    pub path: std::path::PathBuf,
    pub text: String,
    pub base: [u8; 32],
}

#[derive(Clone)]
pub struct DraftStore {
    db: Arc<LocalDb>,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl DraftStore {
    pub fn new(db: Arc<LocalDb>) -> Self {
        Self { db }
    }

    /// Insert or replace a console's draft. Over-long texts are skipped (and any older draft removed).
    pub fn save(&self, d: &Draft) -> Result<(), StoreError> {
        if d.text.chars().count() > MAX_DRAFT_CHARS {
            return self.delete(&d.profile_id, d.slot);
        }
        self.db.with(|c| {
            c.execute(
                "INSERT INTO console_drafts(profile_id, slot, database, title, text, caret, updated)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(profile_id, slot) DO UPDATE SET
                    database = excluded.database, title = excluded.title, text = excluded.text,
                    caret = excluded.caret, updated = excluded.updated",
                params![d.profile_id, d.slot, d.database, d.title, d.text, d.caret as i64, now()],
            )
            .map(|_| ())
        })
    }

    pub fn delete(&self, profile_id: &str, slot: i64) -> Result<(), StoreError> {
        self.db.with(|c| {
            c.execute(
                "DELETE FROM console_drafts WHERE profile_id = ?1 AND slot = ?2",
                params![profile_id, slot],
            )
            .map(|_| ())
        })
    }

    /// Keep a file's unsaved text. A path that is not UTF-8, or a text too long for a draft, is
    /// not kept.
    pub fn keep_recovery(&self, r: &Recovery) -> Result<(), StoreError> {
        let Some(path) = r.path.to_str() else {
            return Ok(());
        };
        if r.text.len() > MAX_RECOVERY_BYTES {
            return self.drop_recovery(&r.path);
        }
        self.db.with(|c| {
            c.execute(
                "INSERT INTO file_recovery(path, text, base, saved) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(path) DO UPDATE SET
                    text = excluded.text, base = excluded.base, saved = excluded.saved",
                params![path, r.text, r.base.as_slice(), now()],
            )
            .map(|_| ())
        })
    }

    pub fn drop_recovery(&self, path: &std::path::Path) -> Result<(), StoreError> {
        let Some(path) = path.to_str() else {
            return Ok(());
        };
        self.db.with(|c| {
            c.execute("DELETE FROM file_recovery WHERE path = ?1", [path])
                .map(|_| ())
        })
    }

    pub fn recoveries(&self) -> Vec<Recovery> {
        self.db
            .with(|c| {
                let mut st =
                    c.prepare("SELECT path, text, base FROM file_recovery ORDER BY path")?;
                st.query_map([], |r| {
                    let base: Vec<u8> = r.get(2)?;
                    Ok(Recovery {
                        path: r.get::<_, String>(0)?.into(),
                        text: r.get(1)?,
                        base: base.try_into().unwrap_or_default(),
                    })
                })?
                .collect()
            })
            .unwrap_or_default()
    }

    /// The number for the next new console: one that no console of this profile ever had. `kept`
    /// is what [`Self::load`] gave.
    pub fn next_slot(&self, profile_id: &str, kept: Option<&[Draft]>) -> i64 {
        let Some(kept) = kept else {
            // Which there are is not known, but none has the time as its number.
            return now();
        };
        let last = self.db.kv_get(&last_slot_key(profile_id));
        let last = last.and_then(|n| n.parse().ok()).unwrap_or(0);
        kept.iter().map(|d| d.slot).fold(last, i64::max) + 1
    }

    /// A new console has this number.
    pub fn note_slot(&self, profile_id: &str, slot: i64) -> Result<(), StoreError> {
        self.db
            .kv_set(&last_slot_key(profile_id), &slot.to_string())
    }

    /// The profile's drafts, in the order the consoles were opened; `None` when they cannot be
    /// read.
    pub fn load(&self, profile_id: &str) -> Option<Vec<Draft>> {
        if self.db.stands_in() {
            return None;
        }
        self.db
            .with(|c| {
                let mut st = c.prepare(
                    "SELECT slot, database, title, text, caret FROM console_drafts WHERE profile_id = ?1 ORDER BY slot",
                )?;
                st.query_map([profile_id], |r| {
                    Ok(Draft {
                        profile_id: profile_id.to_owned(),
                        slot: r.get(0)?,
                        database: r.get(1)?,
                        title: r.get(2)?,
                        text: r.get(3)?,
                        caret: r.get::<_, i64>(4)? as usize,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .inspect_err(|e| tracing::warn!(error = %e, "could not read the console drafts"))
            .ok()
    }
}

fn last_slot_key(profile_id: &str) -> String {
    format!("last-console:{profile_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, DraftStore) {
        let d = tempfile::tempdir().unwrap();
        let (db, _) = LocalDb::open(&d.path().join("saveslot.db"));
        (d, DraftStore::new(Arc::new(db)))
    }

    fn draft(profile: &str, slot: i64, text: &str) -> Draft {
        Draft {
            profile_id: profile.into(),
            slot,
            database: "app".into(),
            title: format!("Query {slot}"),
            text: text.into(),
            caret: text.len().min(3),
        }
    }

    #[test]
    fn a_console_number_is_not_given_twice() {
        let (d, s) = store();
        assert_eq!(s.next_slot("p", Some(&[])), 1);
        s.note_slot("p", 3).unwrap();
        assert_eq!(s.next_slot("p", Some(&[])), 4, "no draft is left");
        assert_eq!(s.next_slot("p", Some(&[draft("p", 7, "x")])), 8);
        assert_eq!(s.next_slot("other", Some(&[])), 1);
        // The file cannot be used: neither the consoles nor their numbers are known.
        std::fs::write(d.path().join("a-file"), "").unwrap();
        let (db, said) = LocalDb::open(&d.path().join("a-file/saveslot.db"));
        assert!(said.is_some());
        let s = DraftStore::new(Arc::new(db));
        assert_eq!(s.load("p"), None);
        assert!(s.next_slot("p", None) > 1_000_000);
    }

    #[test]
    fn drafts_are_saved_replaced_and_listed_per_profile_in_order() {
        let (d, s) = store();
        s.save(&draft("p1", 2, "select 2")).unwrap();
        s.save(&draft("p1", 1, "select é表😀 1")).unwrap();
        s.save(&draft("p2", 1, "other profile")).unwrap();
        s.save(&draft("p1", 2, "select 2 -- edited")).unwrap();
        let got = s.load("p1").unwrap();
        assert_eq!(got.iter().map(|d| d.slot).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(got[1].text, "select 2 -- edited");
        assert_eq!(got[0].text, "select é表😀 1");
        assert_eq!(s.load("p2").unwrap().len(), 1);
        assert!(s.load("nobody").unwrap().is_empty());
        // A restart sees them.
        drop(s);
        let (db, _) = LocalDb::open(&d.path().join("saveslot.db"));
        assert_eq!(DraftStore::new(Arc::new(db)).load("p1").unwrap().len(), 2);
    }

    #[test]
    fn closing_a_console_removes_its_draft() {
        let (_d, s) = store();
        s.save(&draft("p", 1, "a")).unwrap();
        s.save(&draft("p", 2, "b")).unwrap();
        s.delete("p", 1).unwrap();
        assert_eq!(
            s.load("p")
                .unwrap()
                .iter()
                .map(|d| d.slot)
                .collect::<Vec<_>>(),
            [2]
        );
        s.delete("p", 99).unwrap();
    }

    #[test]
    fn huge_texts_are_not_kept() {
        let (_d, s) = store();
        s.save(&draft("p", 1, "small")).unwrap();
        s.save(&draft("p", 1, &"x".repeat(MAX_DRAFT_CHARS + 1)))
            .unwrap();
        assert!(
            s.load("p").unwrap().is_empty(),
            "the old draft is dropped rather than left stale"
        );
    }
}

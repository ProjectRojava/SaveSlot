//! Values entered for query parameters (ADR-029), remembered per console so the next run offers
//! them again. Rows live in `saveslot.db` and go with the console; values of secret-looking names
//! are never passed in here (the caller decides).

use std::sync::Arc;

use rusqlite::params;

use crate::{LocalDb, StoreError};

/// Values kept per console and parameter name; older ones are dropped.
pub const MAX_REMEMBERED: usize = 10;

#[derive(Clone)]
pub struct ParamStore {
    db: Arc<LocalDb>,
}

impl ParamStore {
    pub fn new(db: Arc<LocalDb>) -> Self {
        Self { db }
    }

    /// Remember that `value` (`None` is NULL) was used for `name`. It becomes the most recent.
    pub fn remember(
        &self,
        profile_id: &str,
        slot: i64,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), StoreError> {
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let next: i64 = tx.query_row(
                "SELECT COALESCE(MAX(used), 0) + 1 FROM param_values
                 WHERE profile_id = ?1 AND slot = ?2 AND name = ?3",
                params![profile_id, slot, name],
                |r| r.get(0),
            )?;
            tx.execute(
                "DELETE FROM param_values
                 WHERE profile_id = ?1 AND slot = ?2 AND name = ?3 AND value IS ?4",
                params![profile_id, slot, name, value],
            )?;
            tx.execute(
                "INSERT INTO param_values(profile_id, slot, name, value, used)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![profile_id, slot, name, value, next],
            )?;
            tx.execute(
                "DELETE FROM param_values
                 WHERE profile_id = ?1 AND slot = ?2 AND name = ?3 AND used <= ?4",
                params![profile_id, slot, name, next - MAX_REMEMBERED as i64],
            )?;
            tx.commit()
        })
    }

    /// The remembered values of `name`, most recent first (`None` is NULL).
    pub fn recent(&self, profile_id: &str, slot: i64, name: &str) -> Vec<Option<String>> {
        self.db
            .with(|c| {
                let mut st = c.prepare(
                    "SELECT value FROM param_values
                     WHERE profile_id = ?1 AND slot = ?2 AND name = ?3 ORDER BY used DESC",
                )?;
                st.query_map(params![profile_id, slot, name], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default()
    }

    /// Forget everything of a console (it was closed).
    pub fn forget(&self, profile_id: &str, slot: i64) -> Result<(), StoreError> {
        self.db.with(|c| {
            c.execute(
                "DELETE FROM param_values WHERE profile_id = ?1 AND slot = ?2",
                params![profile_id, slot],
            )
            .map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, ParamStore) {
        let d = tempfile::tempdir().unwrap();
        let (db, _) = LocalDb::open(&d.path().join("saveslot.db"));
        (d, ParamStore::new(Arc::new(db)))
    }

    #[test]
    fn the_last_value_comes_first_and_a_repeat_moves_up_instead_of_duplicating() {
        let (_d, s) = store();
        for v in [Some("1"), Some("2"), None, Some("1")] {
            s.remember("p", 1, "id", v).unwrap();
        }
        assert_eq!(
            s.recent("p", 1, "id"),
            [Some("1".to_owned()), None, Some("2".to_owned())]
        );
        assert!(s.recent("p", 2, "id").is_empty());
        assert!(s.recent("q", 1, "id").is_empty());
    }

    #[test]
    fn only_the_newest_values_are_kept_and_closing_forgets_them() {
        let (d, s) = store();
        for i in 0..(MAX_REMEMBERED + 5) {
            s.remember("p", 1, "n", Some(&i.to_string())).unwrap();
        }
        s.remember("p", 1, "other", Some("x")).unwrap();
        let got = s.recent("p", 1, "n");
        assert_eq!(got.len(), MAX_REMEMBERED);
        assert_eq!(got[0].as_deref(), Some("14"));
        // A restart sees them; closing the console removes them.
        drop(s);
        let (db, _) = LocalDb::open(&d.path().join("saveslot.db"));
        let s = ParamStore::new(Arc::new(db));
        assert_eq!(s.recent("p", 1, "n").len(), MAX_REMEMBERED);
        s.forget("p", 1).unwrap();
        assert!(s.recent("p", 1, "n").is_empty() && s.recent("p", 1, "other").is_empty());
    }
}

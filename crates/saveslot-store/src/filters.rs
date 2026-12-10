//! Filters applied in a table's data view, remembered per table (Phase 12d) so the filter bar can
//! offer them again. Rows live in `saveslot.db`. Only the free-text filter is kept, as typed by the
//! user; filter-by-value conditions are per tab (ADR-037).

use std::collections::BTreeMap;
use std::sync::Arc;

use rusqlite::params;

use crate::{LocalDb, StoreError};

/// Filters kept per table; older ones are dropped.
pub const MAX_FILTERS: usize = 20;

#[derive(Clone)]
pub struct FilterHistory {
    db: Arc<LocalDb>,
}

impl FilterHistory {
    pub fn new(db: Arc<LocalDb>) -> Self {
        Self { db }
    }

    /// Remember that `filter` was applied to the table `key` (`profile/db/schema.table`). It
    /// becomes the most recent; a repeat moves to the top instead of being kept twice.
    pub fn remember(&self, key: &str, filter: &str) -> Result<(), StoreError> {
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let next: i64 = tx.query_row(
                "SELECT COALESCE(MAX(used), 0) + 1 FROM filter_history WHERE table_key = ?1",
                params![key],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO filter_history(table_key, filter, used) VALUES (?1, ?2, ?3)
                 ON CONFLICT(table_key, filter) DO UPDATE SET used = excluded.used",
                params![key, filter, next],
            )?;
            // By rank, not by `used`: a repeat leaves a gap in the numbers.
            tx.execute(
                "DELETE FROM filter_history WHERE table_key = ?1 AND used NOT IN (
                     SELECT used FROM filter_history WHERE table_key = ?1
                     ORDER BY used DESC LIMIT ?2)",
                params![key, MAX_FILTERS as i64],
            )?;
            tx.commit()
        })
    }

    /// The filters of `key`, most recent first.
    pub fn recent(&self, key: &str) -> Vec<String> {
        self.db
            .with(|c| {
                let mut st = c.prepare(
                    "SELECT filter FROM filter_history WHERE table_key = ?1 ORDER BY used DESC",
                )?;
                st.query_map(params![key], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default()
    }

    /// Bring in the lists SaveSlot ≤ 0.4 kept in the UI state file (most recent first per table).
    /// Filters already in `saveslot.db` stay more recent than imported ones.
    pub fn import(&self, lists: &BTreeMap<String, Vec<String>>) -> Result<(), StoreError> {
        for (key, filters) in lists {
            let have = self.recent(key);
            for f in filters.iter().rev().filter(|f| !have.contains(f)) {
                self.remember(key, f)?;
            }
            // Re-assert the existing ones so they stay the newest.
            for f in have.iter().rev() {
                self.remember(key, f)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> FilterHistory {
        FilterHistory::new(Arc::new(LocalDb::open_in_memory()))
    }

    #[test]
    fn filters_are_most_recent_first_without_repeats_and_capped() {
        let h = store();
        for i in 0..25 {
            h.remember("p/db/public.t", &format!("id > {i}")).unwrap();
        }
        h.remember("p/db/public.t", "id > 10").unwrap();
        h.remember("p/db/public.other", "x").unwrap();
        let recent = h.recent("p/db/public.t");
        assert_eq!(recent.len(), MAX_FILTERS);
        assert_eq!(recent[0], "id > 10", "a repeat moves to the top");
        assert_eq!(recent[1], "id > 24");
        assert!(
            !recent.contains(&"id > 4".to_owned()),
            "the oldest were dropped"
        );
        assert_eq!(recent.iter().filter(|f| *f == "id > 10").count(), 1);
        assert_eq!(h.recent("p/db/public.other"), ["x"]);
    }

    #[test]
    fn importing_the_old_state_list_keeps_its_order_behind_newer_filters() {
        let h = store();
        h.remember("k", "new").unwrap();
        let old = BTreeMap::from([(
            "k".to_owned(),
            vec!["a".to_owned(), "b".to_owned(), "new".to_owned()],
        )]);
        h.import(&old).unwrap();
        assert_eq!(h.recent("k"), ["new", "a", "b"]);
        h.import(&old).unwrap();
        assert_eq!(
            h.recent("k"),
            ["new", "a", "b"],
            "importing twice changes nothing"
        );
    }
}

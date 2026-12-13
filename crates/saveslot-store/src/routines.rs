//! The compiled versions of routines and triggers (Phase 14j), so an earlier text can be
//! brought back. Rows live in `saveslot.db` until Phase 17's local history takes over. A
//! definition is code, not row data.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;

use crate::{LocalDb, StoreError};

/// Versions kept per object; older ones are dropped.
pub const MAX_VERSIONS: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutineVersion {
    pub source: String,
    /// Unix seconds.
    pub compiled: u64,
}

#[derive(Clone)]
pub struct RoutineVersions {
    db: Arc<LocalDb>,
}

impl RoutineVersions {
    pub fn new(db: Arc<LocalDb>) -> Self {
        Self { db }
    }

    /// Keep `source` as the newest version of `key`, unless it already is.
    pub fn add(&self, key: &str, source: &str) -> Result<(), StoreError> {
        if self.list(key)?.first().is_some_and(|v| v.source == source) {
            return Ok(());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO routine_versions(object_key, source, compiled) VALUES (?1, ?2, ?3)",
                params![key, source, now],
            )?;
            tx.execute(
                "DELETE FROM routine_versions WHERE object_key = ?1 AND id NOT IN (
                     SELECT id FROM routine_versions WHERE object_key = ?1
                     ORDER BY id DESC LIMIT ?2)",
                params![key, MAX_VERSIONS as i64],
            )?;
            tx.commit()
        })
    }

    /// The versions of `key`, newest first.
    pub fn list(&self, key: &str) -> Result<Vec<RoutineVersion>, StoreError> {
        self.db.with(|c| {
            let mut st = c.prepare(
                "SELECT source, compiled FROM routine_versions WHERE object_key = ?1
                 ORDER BY id DESC",
            )?;
            st.query_map(params![key], |r| {
                Ok(RoutineVersion {
                    source: r.get(0)?,
                    compiled: u64::try_from(r.get::<_, i64>(1)?).unwrap_or_default(),
                })
            })?
            .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_newest_first_without_repeats_and_bounded() {
        let versions = RoutineVersions::new(Arc::new(LocalDb::open_in_memory()));
        for n in 0..MAX_VERSIONS + 2 {
            versions.add("a", &format!("v{n}")).expect("added");
            versions.add("a", &format!("v{n}")).expect("a repeat");
        }
        versions.add("b", "other").expect("added");
        let list = versions.list("a").expect("listed");
        assert_eq!(list.len(), MAX_VERSIONS);
        assert_eq!(list[0].source, format!("v{}", MAX_VERSIONS + 1));
        assert_eq!(list[1].source, format!("v{MAX_VERSIONS}"));
    }
}

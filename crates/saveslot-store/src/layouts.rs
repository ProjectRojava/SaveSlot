//! Column layouts per table (Phase 12i, ADR-043), in `saveslot.db`: the data view's column order,
//! hidden and frozen columns and display formats, keyed like filters by `profile/db/schema.table`.
//! A layout that no longer reads (a newer SaveSlot wrote it) is treated as no layout.

use std::sync::Arc;

use rusqlite::{OptionalExtension as _, params};
use saveslot_core::ColumnLayout;

use crate::{LocalDb, StoreError};

#[derive(Clone)]
pub struct ColumnLayouts {
    db: Arc<LocalDb>,
}

impl ColumnLayouts {
    pub fn new(db: Arc<LocalDb>) -> Self {
        Self { db }
    }

    /// The layout of table `key`, or the default.
    pub fn get(&self, key: &str) -> ColumnLayout {
        self.db
            .with(|c| {
                c.query_row(
                    "SELECT layout FROM column_layouts WHERE table_key = ?1",
                    params![key],
                    |r| r.get::<_, String>(0),
                )
                .optional()
            })
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    /// Save `layout` for `key`; the default layout removes the row.
    pub fn put(&self, key: &str, layout: &ColumnLayout) -> Result<(), StoreError> {
        if layout.is_default() {
            return self.db.with(|c| {
                c.execute(
                    "DELETE FROM column_layouts WHERE table_key = ?1",
                    params![key],
                )
                .map(|_| ())
            });
        }
        let json = serde_json::to_string(layout)?;
        self.db.with(|c| {
            c.execute(
                "INSERT INTO column_layouts(table_key, layout) VALUES (?1, ?2)
                 ON CONFLICT(table_key) DO UPDATE SET layout = excluded.layout",
                params![key, json],
            )
            .map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_core::ColumnFormat;

    #[test]
    fn layouts_are_kept_per_table_and_default_removes_them() {
        let db = Arc::new(LocalDb::open_in_memory());
        let l = ColumnLayouts::new(db.clone());
        assert!(l.get("p/db/public.t").is_default());
        let mut layout = ColumnLayout {
            order: vec!["b".into(), "a".into()],
            frozen: 1,
            ..Default::default()
        };
        layout.set_hidden("c", true);
        layout.set_format(
            "a",
            ColumnFormat {
                grouping: true,
                ..Default::default()
            },
        );
        l.put("p/db/public.t", &layout).unwrap();
        assert_eq!(l.get("p/db/public.t"), layout);
        assert!(l.get("p/db/public.other").is_default());
        layout.frozen = 2;
        l.put("p/db/public.t", &layout).unwrap();
        assert_eq!(l.get("p/db/public.t").frozen, 2);
        l.put("p/db/public.t", &ColumnLayout::default()).unwrap();
        assert!(l.get("p/db/public.t").is_default());
        let rows: i64 = db
            .with(|c| c.query_row("SELECT count(*) FROM column_layouts", [], |r| r.get(0)))
            .unwrap();
        assert_eq!(rows, 0);
        // Unreadable JSON is no layout.
        db.with(|c| c.execute("INSERT INTO column_layouts VALUES ('x', '{not json')", []))
            .unwrap();
        assert!(l.get("x").is_default());
    }
}

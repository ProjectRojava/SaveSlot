//! Saved model snapshots (Phase 14o): a schema's model at a point in time, kept until the user
//! deletes it. Unlike the model cache, a snapshot in a format this version does not read is never
//! discarded: it is listed as unreadable.

use std::sync::Arc;

use rusqlite::{OptionalExtension as _, params};
use saveslot_core::EngineKind;
use saveslot_model::{MODEL_VERSION, SchemaModel, decode_schema, encode_schema, is_readable};

use crate::StoreError;
use crate::db::LocalDb;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInfo {
    pub id: i64,
    /// The profile's name when it was taken.
    pub profile: String,
    pub database: String,
    pub schema: String,
    /// `None` for an engine this version does not know.
    pub engine: Option<EngineKind>,
    /// Unix seconds.
    pub taken: i64,
    /// Written in a model format this version reads.
    pub readable: bool,
}

#[derive(Clone)]
pub struct ModelSnapshots {
    db: Arc<LocalDb>,
}

impl ModelSnapshots {
    pub fn new(db: Arc<LocalDb>) -> Self {
        Self { db }
    }

    pub fn save(
        &self,
        profile: &str,
        database: &str,
        engine: EngineKind,
        schema: &SchemaModel,
        taken: i64,
    ) -> Result<i64, StoreError> {
        let blob = encode_schema(schema).map_err(|e| StoreError::Serialize(e.to_string()))?;
        self.db.with(|c| {
            c.execute(
                "INSERT INTO model_snapshots \
                 (profile, database, schema, engine, taken, model_version, model) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    profile,
                    database,
                    schema.name,
                    engine.display_name(),
                    taken,
                    MODEL_VERSION,
                    blob
                ],
            )?;
            Ok(c.last_insert_rowid())
        })
    }

    /// Newest first.
    pub fn list(&self) -> Result<Vec<SnapshotInfo>, StoreError> {
        self.db.with(|c| {
            let mut statement = c.prepare(
                "SELECT id, profile, database, schema, engine, taken, model_version \
                 FROM model_snapshots ORDER BY taken DESC, id DESC",
            )?;
            let rows = statement.query_map([], |r| {
                Ok(SnapshotInfo {
                    id: r.get(0)?,
                    profile: r.get(1)?,
                    database: r.get(2)?,
                    schema: r.get(3)?,
                    engine: EngineKind::from_display_name(&r.get::<_, String>(4)?),
                    taken: r.get(5)?,
                    readable: is_readable(r.get(6)?),
                })
            })?;
            rows.collect()
        })
    }

    /// `None` when it is gone or another version wrote it.
    pub fn load(&self, id: i64) -> Result<Option<SchemaModel>, StoreError> {
        let blob: Option<Vec<u8>> = self.db.with(|c| {
            c.query_row(
                "SELECT model FROM model_snapshots WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
        })?;
        match blob {
            Some(blob) => decode_schema(&blob).map_err(|e| StoreError::Serialize(e.to_string())),
            None => Ok(None),
        }
    }

    pub fn delete(&self, id: i64) -> Result<(), StoreError> {
        self.db.with(|c| {
            c.execute("DELETE FROM model_snapshots WHERE id = ?1", [id])
                .map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use saveslot_model::Level;

    use super::*;

    #[test]
    fn a_snapshot_is_kept_listed_loaded_and_deleted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Arc::new(LocalDb::open(&dir.path().join("saveslot.db")).0);
        let store = ModelSnapshots::new(db.clone());
        let schema = SchemaModel::new("public", Level::Sources);
        let id = store
            .save("dev", "shop", EngineKind::Postgres, &schema, 7)
            .expect("saved");
        let listed = store.list().expect("list");
        assert_eq!(listed.len(), 1);
        assert!(listed[0].readable);
        assert_eq!(listed[0].schema, "public");
        assert_eq!(store.load(id).expect("load"), Some(schema));
        db.with(|c| {
            c.execute("UPDATE model_snapshots SET model_version = 1", [])
                .map(|_| ())
        })
        .expect("aged");
        assert!(!store.list().expect("list")[0].readable);
        // SaveSlot 0.9 wrote version 6 (ADR-098).
        let old = include_bytes!("../../saveslot-model/src/fixtures/schema_v6.bin");
        db.with(|c| {
            c.execute(
                "UPDATE model_snapshots SET model_version = 6, model = ?1",
                [&old[..]],
            )
            .map(|_| ())
        })
        .expect("of 0.9");
        assert!(store.list().expect("list")[0].readable);
        let loaded = store.load(id).expect("load").expect("read");
        assert_eq!((loaded.name.as_str(), loaded.below), ("Public", None));
        store.delete(id).expect("delete");
        assert!(store.list().expect("list").is_empty());
    }
}

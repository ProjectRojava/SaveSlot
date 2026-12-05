//! The cached object model (ADR-019): what the explorer shows on the next start before the
//! server has answered. One blob per schema in `saveslot.db`, so a refresh rewrites only the
//! schemas that changed and a damaged or outdated blob costs one schema, not the cache.
//!
//! The cache holds no secrets: names, types and definitions of objects, no row data.

use std::sync::Arc;

use rusqlite::params;
use saveslot_model::{
    DatabaseModel, SchemaModel, decode_schema, decode_shared, encode_schema, encode_shared,
};

use crate::{LocalDb, StoreError};

#[derive(Clone)]
pub struct ModelStore {
    db: Arc<LocalDb>,
}

impl ModelStore {
    pub fn new(db: Arc<LocalDb>) -> Self {
        Self { db }
    }

    /// Insert or replace one schema.
    pub fn save_schema(
        &self,
        profile_id: &str,
        database: &str,
        schema: &SchemaModel,
    ) -> Result<(), StoreError> {
        let blob = encode_schema(schema).map_err(|e| StoreError::Serialize(e.to_string()))?;
        self.db.with(|c| {
            c.execute(
                "INSERT INTO model_schema(profile_id, database, schema, model_version, level, fingerprint, introspected_at, blob)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(profile_id, database, schema) DO UPDATE SET
                    model_version = excluded.model_version, level = excluded.level,
                    fingerprint = excluded.fingerprint, introspected_at = excluded.introspected_at,
                    blob = excluded.blob",
                params![
                    profile_id,
                    database,
                    schema.name,
                    i64::from(saveslot_model::MODEL_VERSION),
                    i64::from(schema.level.number()),
                    schema.fingerprint,
                    schema.introspected_at as i64,
                    blob
                ],
            )
            .map(|_| ())
        })
    }

    /// Store a whole database: its schemas and database-level objects. Schemas that are no longer
    /// in the model are removed, so the cache mirrors the last complete run. One transaction.
    pub fn save_database(&self, profile_id: &str, db: &DatabaseModel) -> Result<(), StoreError> {
        let blobs = db
            .schemas
            .iter()
            .map(|s| encode_schema(s).map(|b| (s, b)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| StoreError::Serialize(e.to_string()))?;
        let shared = encode_shared(&db.shared).map_err(|e| StoreError::Serialize(e.to_string()))?;
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM model_schema WHERE profile_id = ?1 AND database = ?2",
                params![profile_id, db.name],
            )?;
            for (s, blob) in &blobs {
                tx.execute(
                    "INSERT INTO model_schema(profile_id, database, schema, model_version, level, fingerprint, introspected_at, blob)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        profile_id,
                        db.name,
                        s.name,
                        i64::from(saveslot_model::MODEL_VERSION),
                        i64::from(s.level.number()),
                        s.fingerprint,
                        s.introspected_at as i64,
                        blob
                    ],
                )?;
            }
            tx.execute(
                "INSERT INTO model_shared(profile_id, database, introspected_at, blob) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(profile_id, database) DO UPDATE SET introspected_at = excluded.introspected_at, blob = excluded.blob",
                params![profile_id, db.name, db.schemas.iter().map(|s| s.introspected_at).max().unwrap_or(0) as i64, shared],
            )?;
            tx.commit()
        })
    }

    /// The cached model of a database, or `None` when nothing usable is stored. A blob of another
    /// model version or one that no longer decodes is deleted and skipped: that schema is simply
    /// introspected again.
    pub fn load_database(
        &self,
        profile_id: &str,
        database: &str,
    ) -> Result<Option<DatabaseModel>, StoreError> {
        let rows: Vec<(String, Vec<u8>)> = self.db.with(|c| {
            let mut st = c.prepare(
                "SELECT schema, blob FROM model_schema WHERE profile_id = ?1 AND database = ?2 ORDER BY schema",
            )?;
            st.query_map(params![profile_id, database], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })?;
        let mut out = DatabaseModel {
            name: database.to_owned(),
            schemas: Vec::with_capacity(rows.len()),
            shared: Vec::new(),
        };
        for (name, blob) in rows {
            match decode_schema(&blob) {
                Ok(Some(s)) => out.schemas.push(s),
                Ok(None) => self.forget_schema(profile_id, database, &name)?,
                Err(e) => {
                    tracing::warn!("discarding a damaged cached schema ({name}): {e}");
                    self.forget_schema(profile_id, database, &name)?;
                }
            }
        }
        let shared: Option<Vec<u8>> = self.db.with(|c| {
            use rusqlite::OptionalExtension as _;
            c.query_row(
                "SELECT blob FROM model_shared WHERE profile_id = ?1 AND database = ?2",
                params![profile_id, database],
                |r| r.get(0),
            )
            .optional()
        })?;
        if let Some(blob) = shared {
            match decode_shared(&blob) {
                Ok(Some(objects)) => out.shared = objects,
                Ok(None) | Err(_) => self.db.with(|c| {
                    c.execute(
                        "DELETE FROM model_shared WHERE profile_id = ?1 AND database = ?2",
                        params![profile_id, database],
                    )
                    .map(|_| ())
                })?,
            }
        }
        Ok((!out.schemas.is_empty() || !out.shared.is_empty()).then_some(out))
    }

    fn forget_schema(
        &self,
        profile_id: &str,
        database: &str,
        schema: &str,
    ) -> Result<(), StoreError> {
        self.db.with(|c| {
            c.execute(
                "DELETE FROM model_schema WHERE profile_id = ?1 AND database = ?2 AND schema = ?3",
                params![profile_id, database, schema],
            )
            .map(|_| ())
        })
    }

    /// Drop everything cached for a profile (it was deleted, or the user cleared the cache).
    pub fn clear_profile(&self, profile_id: &str) -> Result<(), StoreError> {
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM model_schema WHERE profile_id = ?1",
                [profile_id],
            )?;
            tx.execute(
                "DELETE FROM model_shared WHERE profile_id = ?1",
                [profile_id],
            )?;
            tx.commit()
        })
    }
}

#[cfg(test)]
mod tests {
    use saveslot_model::synthetic::{Shape, large_model};

    use super::*;

    fn store() -> ModelStore {
        ModelStore::new(Arc::new(LocalDb::open_in_memory()))
    }

    fn small() -> DatabaseModel {
        large_model(Shape {
            schemas: 3,
            tables: 12,
            columns_per_table: 4,
            views: 3,
            functions: 3,
        })
    }

    #[test]
    fn a_saved_database_loads_back_unchanged_without_a_server() {
        let s = store();
        let db = small();
        s.save_database("p1", &db).unwrap();
        assert_eq!(s.load_database("p1", "large").unwrap(), Some(db));
        assert_eq!(s.load_database("p1", "other").unwrap(), None);
        assert_eq!(s.load_database("p2", "large").unwrap(), None);
    }

    #[test]
    fn saving_a_database_removes_schemas_that_are_gone() {
        let s = store();
        let mut db = small();
        s.save_database("p1", &db).unwrap();
        db.schemas.pop();
        s.save_database("p1", &db).unwrap();
        assert_eq!(
            s.load_database("p1", "large")
                .unwrap()
                .unwrap()
                .schemas
                .len(),
            2
        );
    }

    #[test]
    fn replacing_one_schema_leaves_the_others() {
        let s = store();
        let db = small();
        s.save_database("p1", &db).unwrap();
        let mut changed = db.schemas[1].clone();
        changed.fingerprint = Some("new".into());
        s.save_schema("p1", "large", &changed).unwrap();
        let back = s.load_database("p1", "large").unwrap().unwrap();
        assert_eq!(back.schemas[1].fingerprint.as_deref(), Some("new"));
        assert_eq!(back.schemas[0], db.schemas[0]);
        assert_eq!(back.schemas[2], db.schemas[2]);
    }

    #[test]
    fn a_blob_of_another_model_version_is_discarded_not_migrated() {
        let s = store();
        s.save_database("p1", &small()).unwrap();
        s.db.with(|c| {
            // Pretend one schema was written by a future version: the prefix says so.
            c.execute(
                "UPDATE model_schema SET blob = CAST(x'ffffffff' || substr(blob, 5) AS BLOB) WHERE schema = 'schema_01'",
                [],
            )
            .map(|_| ())
        })
        .unwrap();
        let back = s.load_database("p1", "large").unwrap().unwrap();
        assert_eq!(back.schemas.len(), 2, "the outdated schema is dropped");
        let rows: i64 =
            s.db.with(|c| c.query_row("SELECT count(*) FROM model_schema", [], |r| r.get(0)))
                .unwrap();
        assert_eq!(rows, 2, "and removed from the cache");
    }

    #[test]
    fn a_truncated_blob_costs_one_schema_not_the_cache() {
        let s = store();
        s.save_database("p1", &small()).unwrap();
        s.db.with(|c| {
            c.execute(
                "UPDATE model_schema SET blob = CAST(substr(blob, 1, 30) AS BLOB) WHERE schema = 'schema_00'",
                [],
            )
            .map(|_| ())
        })
        .unwrap();
        let back = s.load_database("p1", "large").unwrap().unwrap();
        assert_eq!(back.schemas.len(), 2);
    }

    #[test]
    fn clearing_a_profile_forgets_only_its_models() {
        let s = store();
        s.save_database("p1", &small()).unwrap();
        s.save_database("p2", &small()).unwrap();
        s.clear_profile("p1").unwrap();
        assert!(s.load_database("p1", "large").unwrap().is_none());
        assert!(s.load_database("p2", "large").unwrap().is_some());
    }
}

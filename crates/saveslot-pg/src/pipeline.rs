//! The introspection pipeline (phase 10.6): one database's schemas, stepped one at a time so the
//! caller can show "schema 12/40", cancel between steps and keep what already finished.
//!
//! Boundaries: this module decides *what* to read (visibility, level, fingerprint reuse) and calls
//! the per-schema readers in `model`; storing the result is the caller's job (`saveslot-store`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use saveslot_core::{CoreError, Visibility};
use saveslot_model::{
    DatabaseModel, Level, RefreshAction, SchemaModel, choose_level, decide, wanted_level,
};

use crate::session::SessionHandle;

/// What to introspect and how deep.
#[derive(Debug, Clone, Default)]
pub struct PipelineOptions {
    /// Which schemas to read at all; excluded schemas are never queried.
    pub visibility: Visibility,
    /// Schemas the user pinned or opened: read at `Sources`.
    pub pinned: HashSet<String>,
    /// Per-schema level chosen by the user; beats the count-based default.
    pub level_overrides: HashMap<String, Level>,
    /// Include `pg_catalog`, `information_schema` and the like.
    pub include_system_schemas: bool,
}

/// One step of the pipeline, reported before the schema is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub schema: String,
    /// 1-based position among the schemas that will be looked at.
    pub index: usize,
    pub total: usize,
}

/// What a run did, for the status line and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PipelineStats {
    pub refreshed: Vec<String>,
    pub kept: Vec<String>,
    /// Schemas that were in the prior model but are gone from the server.
    pub removed: Vec<String>,
}

pub struct PipelineResult {
    pub database: DatabaseModel,
    pub stats: PipelineStats,
}

/// Cancel flag shared with the caller: set it and the run stops before the next schema.
pub type CancelFlag = AtomicBool;

impl SessionHandle {
    /// Build (or update) the model of `database`. `prior` is the stored model: schemas whose
    /// fingerprint is unchanged and whose level is deep enough are kept as they are.
    ///
    /// A cancelled run returns [`CoreError::Cancelled`] and nothing: the caller keeps its prior
    /// model, so a half-refreshed state is never stored.
    pub async fn introspect_database(
        &self,
        database: &str,
        prior: Option<&DatabaseModel>,
        opts: &PipelineOptions,
        now: u64,
        cancel: &CancelFlag,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<PipelineResult, CoreError> {
        // A DDL folder can get a new structure while this reads one schema after the other.
        let quiet = self.untimed().with_structure_as_it_is();
        self.as_one(
            saveslot_core::timing::OpKind::SchemaLoad,
            Some(database),
            &quiet,
            quiet.introspect_database_unlabelled(database, prior, opts, now, cancel, on_progress),
        )
        .await
    }

    async fn introspect_database_unlabelled(
        &self,
        database: &str,
        prior: Option<&DatabaseModel>,
        opts: &PipelineOptions,
        now: u64,
        cancel: &CancelFlag,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<PipelineResult, CoreError> {
        let mut schemas: Vec<String> = self
            .list_schemas()
            .await?
            .into_iter()
            .filter(|s| opts.include_system_schemas || !s.is_system)
            .filter(|s| opts.visibility.schemas.allows(&s.name))
            .map(|s| s.name)
            .collect();
        let mut out = DatabaseModel {
            name: database.to_owned(),
            schemas: Vec::with_capacity(schemas.len()),
            shared: Vec::new(),
        };
        let mut stats = PipelineStats::default();
        let mut dropped = Vec::new();
        for (i, schema) in schemas.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Err(CoreError::Cancelled);
            }
            on_progress(Progress {
                schema: schema.clone(),
                index: i + 1,
                total: schemas.len(),
            });
            let before = prior.and_then(|p| p.schema(schema));
            let model = match self.refresh_schema(schema, before, opts, now).await {
                Ok(model) => model,
                // Dropped since it was listed: the rest of the database is still there.
                Err(e) => {
                    if self.list_schemas().await?.iter().any(|s| &s.name == schema) {
                        return Err(e);
                    }
                    dropped.push(schema.clone());
                    continue;
                }
            };
            match model {
                Some(fresh) => {
                    stats.refreshed.push(schema.clone());
                    out.schemas.push(fresh);
                }
                None => {
                    stats.kept.push(schema.clone());
                    out.schemas.extend(before.cloned());
                }
            }
        }
        schemas.retain(|s| !dropped.contains(s));
        if let Some(p) = prior {
            stats.removed = p
                .schemas
                .iter()
                .filter(|s| !schemas.contains(&s.name))
                .map(|s| s.name.clone())
                .collect();
        }
        if cancel.load(Ordering::SeqCst) {
            return Err(CoreError::Cancelled);
        }
        out.shared = self.introspect_shared(now).await?;
        Ok(PipelineResult {
            database: out,
            stats,
        })
    }

    /// `None` when the stored model of `schema` is still good, else the fresh model.
    async fn refresh_schema(
        &self,
        schema: &str,
        prior: Option<&SchemaModel>,
        opts: &PipelineOptions,
        now: u64,
    ) -> Result<Option<SchemaModel>, CoreError> {
        let pinned = opts.pinned.contains(schema);
        let forced = opts.level_overrides.get(schema).copied();
        let wanted = wanted_level(prior, pinned, forced);
        let fingerprint = self.schema_fingerprint(schema).await.ok();
        if decide(prior, fingerprint.as_deref(), wanted) == RefreshAction::Keep {
            return Ok(None);
        }
        // An unknown schema may be huge: count its objects with the cheap names pass first, and read
        // deeper only if CN-14 allows it.
        let level = if pinned || forced.is_some() {
            wanted
        } else {
            let names = self
                .introspect_schema_retrying(schema, Level::Names, now, fingerprint.clone())
                .await?;
            let level = choose_level(names.objects.len(), false, None);
            if level == Level::Names {
                return Ok(Some(names));
            }
            level
        };
        self.introspect_schema_retrying(schema, level, now, fingerprint)
            .await
            .map(Some)
    }

    /// One retry: DDL running elsewhere can drop an object between two of the schema's queries
    /// (CockroachDB reports `XX000 could not open relation`), and the next read is consistent.
    async fn introspect_schema_retrying(
        &self,
        schema: &str,
        level: Level,
        now: u64,
        fingerprint: Option<String>,
    ) -> Result<SchemaModel, CoreError> {
        match self
            .introspect_schema_at(schema, level, now, fingerprint.clone())
            .await
        {
            Err(CoreError::Db(e)) if matches!(e.sqlstate.as_str(), "XX000" | "42P01") => {
                self.introspect_schema_at(schema, level, now, fingerprint)
                    .await
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_default_to_everything_visible_and_nothing_pinned() {
        let o = PipelineOptions::default();
        assert!(o.visibility.schemas.allows("anything"));
        assert!(o.pinned.is_empty() && o.level_overrides.is_empty());
        assert!(!o.include_system_schemas);
    }
}

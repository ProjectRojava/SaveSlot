//! Object-model introspection for PostgreSQL-wire engines (phase 10.6): runs the `model_*` catalog
//! queries of a schema and maps the rows to [`saveslot_model`] objects. SQLite runs the same
//! entry points on its engine thread.
//!
//! Every query is filtered by the schema's namespace oid and reads one catalog family, so a schema
//! costs a fixed number of round trips whatever its size (about ten at `Structure`, thirteen at
//! `Sources`).

use std::collections::HashMap;

use saveslot_core::definitions::{CrdbCreate, parse_crdb_create, parse_index_definition};
use saveslot_core::{CoreError, EngineKind, TxStatus, dialect_for, parse_fk_actions};
use saveslot_model::{
    Attribute, Body, Column, ColumnFamily, Constraint, ConstraintKind, Dependency, DependencyKind,
    DomainBody, ForeignRef, GeneratedColumn, GenericBody, Grant, Identity, Index, JobAction,
    JobInfo, Level, Object, ObjectId, ObjectKind, Partition, RelationStats, RoutineBody,
    SchemaModel, SequenceBody, SequenceOptions, TableBody, TableLink, TriggerBody, TypeBody,
    TypeShape, ViewBody,
};

use crate::catalog::{QueryId, narrowed};

/// What a model read covers.
enum Scope {
    /// The whole schema; its oid as text.
    Schema(String),
    /// Some relations of the schema only, as a text array of oids (`{16385,16390}`): the table
    /// form's narrowed read (ADR-072).
    Relations(String),
}
use crate::session::SessionHandle;
use crate::session::ddl::schema_named;

/// A `pg_class` row: the catalog number, the same for every engine of this family.
const CLASS_RELATION: u32 = 1259;
const CLASS_TRIGGER: u32 = 2620;
const CLASS_RULE: u32 = 2618;
const CLASS_POLICY: u32 = 3256;
const CLASS_TYPE: u32 = 1247;
const CLASS_PROC: u32 = 1255;
const CLASS_NAMESPACE: u32 = 2615;

/// How often a model query is sent when objects keep being dropped under it (ADR-095). CockroachDB
/// goes on listing a function until its drop is on disk, so the pauses between the attempts add up
/// to more than a second.
const MODEL_QUERY_ATTEMPTS: u32 = 8;

/// Separates the elements of an aggregated list inside one text cell (never part of a name).
const LIST_SEPARATOR: char = '\u{1f}';

type Row = Vec<saveslot_core::Cell>;

fn text(row: &Row, i: usize) -> Option<&str> {
    row.get(i).and_then(|c| c.as_str())
}

fn string(row: &Row, i: usize) -> Option<String> {
    text(row, i).map(str::to_owned)
}

fn flag(row: &Row, i: usize) -> bool {
    matches!(text(row, i), Some("true" | "t"))
}

fn number(row: &Row, i: usize) -> Option<u32> {
    text(row, i)?.parse().ok()
}

fn list(row: &Row, i: usize) -> Vec<String> {
    text(row, i)
        .filter(|s| !s.is_empty())
        .map(|s| s.split(LIST_SEPARATOR).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// `(class, oid)` key of an object of this schema.
type Key = (u32, u32);

fn object_id(key: Key) -> ObjectId {
    ObjectId::Oid {
        class: key.0,
        oid: key.1,
    }
}

impl SessionHandle {
    /// The change detector of `schema` (ADR-019): equal values mean nothing in the schema changed.
    /// A DDL folder has none and refuses, so the pipeline takes its structure anew every time: it
    /// is in memory already.
    pub async fn schema_fingerprint(&self, schema: &str) -> Result<String, CoreError> {
        if self.is_embedded() {
            let schema = schema.to_owned();
            return self
                .on_embedded(move |e| e.schema_fingerprint(&schema))
                .await;
        }
        if self.is_mysql_family() {
            let schema = schema.to_owned();
            let value = self
                .on_mysql(move |conn| {
                    Box::pin(async move {
                        saveslot_mysql::fingerprint(conn, &schema)
                            .await
                            .map_err(CoreError::from)
                    })
                })
                .await?;
            return Ok(format!("{value:016x}"));
        }
        let ns = self.namespace_oid(schema).await?;
        let rs = self.run_query_id(QueryId::ModelFingerprint, &[&ns]).await?;
        rs.rows
            .first()
            .and_then(|r| string(r, 0))
            .ok_or_else(|| CoreError::Invalid(format!("no fingerprint for schema {schema}")))
    }

    /// One schema's objects up to `level`. `now` (unix seconds) stamps the result.
    pub async fn introspect_schema(
        &self,
        schema: &str,
        level: Level,
        now: u64,
    ) -> Result<SchemaModel, CoreError> {
        let quiet = self.untimed();
        self.as_one(
            saveslot_core::timing::OpKind::SchemaLoad,
            Some(schema),
            &quiet,
            quiet.introspect_schema_at(schema, level, now, None),
        )
        .await
    }

    /// Add what only CockroachDB's `SHOW CREATE` says to a schema read at `Structure` or above:
    /// column families, and each sequence's real type and cache (the catalogs report `int8` and
    /// 1). One statement per table and sequence (about 20 ms each), so it is not part of
    /// introspection: DDL generation and compare call it. Does nothing on other engines, nor for a
    /// DDL folder, whose files already say it.
    pub async fn read_create_details(&self, schema: &mut SchemaModel) -> Result<(), CoreError> {
        self.create_details(schema, None).await
    }

    /// What the table form reads of `schema` (ADR-072), at `Sources`: `table` and the relations
    /// a change to it can touch (the views over it, its sequences and partitions, the tables
    /// whose foreign keys point at it), with what hangs off them, and CockroachDB's `SHOW CREATE`
    /// details for the table and its sequences. Nothing for a new table. Each catalog query is
    /// matched by oid: over a remote connection to CockroachDB, a schema-wide read builds the
    /// catalog of the whole database on every query, which takes minutes. SQLite, a local file,
    /// reads the whole schema, as does MySQL and MariaDB, and a DDL folder.
    pub async fn read_table_form_schema(
        &self,
        schema: &str,
        table: Option<&str>,
        now: u64,
    ) -> Result<SchemaModel, CoreError> {
        if self.is_embedded() || self.is_ddl_folder() {
            return self.introspect_schema(schema, Level::Sources, now).await;
        }
        let Some(table) = table else {
            let mut empty = SchemaModel::new(schema, Level::Sources);
            empty.introspected_at = now;
            return Ok(empty);
        };
        // The MySQL family has no oids to scope by and reads a schema quickly: the whole schema.
        if self.is_mysql_family() {
            return self.introspect_schema(schema, Level::Sources, now).await;
        }
        let dialect = dialect_for(self.info().engine);
        let qualified = format!(
            "{}.{}",
            dialect.quote_ident(schema)?,
            dialect.quote_ident(table)?
        );
        let oids: Vec<String> = self
            .run_query_id(QueryId::ModelScope, &[&qualified])
            .await?
            .rows
            .iter()
            .filter_map(|r| string(r, 0))
            .collect();
        let scope = Scope::Relations(format!("{{{}}}", oids.join(",")));
        let mut read = self
            .read_model(schema, Level::Sources, now, None, scope)
            .await?;
        self.create_details(&mut read, Some(table)).await?;
        Ok(read)
    }

    async fn create_details(
        &self,
        schema: &mut SchemaModel,
        only: Option<&str>,
    ) -> Result<(), CoreError> {
        if self.is_ddl_folder() || self.info().engine != EngineKind::Cockroach {
            return Ok(());
        }
        let dialect = dialect_for(EngineKind::Cockroach);
        for o in &mut schema.objects {
            let (noun, table) = match &o.body {
                Body::Table(_) => ("TABLE", Some(&o.meta.name)),
                Body::Sequence(q) => ("SEQUENCE", q.owned_by.as_ref().map(|(_, t, _)| t)),
                _ => continue,
            };
            if only.is_some_and(|wanted| table.is_none_or(|t| t != wanted)) {
                continue;
            }
            let sql = format!(
                "SHOW CREATE {noun} {}.{}",
                dialect.quote_ident(&schema.name)?,
                dialect.quote_ident(&o.meta.name)?
            );
            let rs = self.query(&sql, 1).await?;
            if let Some(detail) = rs
                .rows
                .first()
                .and_then(|r| text(r, 1))
                .and_then(parse_crdb_create)
            {
                apply_create_detail(&mut o.body, detail);
            }
        }
        Ok(())
    }

    /// [`Self::introspect_schema`] with a fingerprint the caller took just before (the pipeline
    /// reads it once per schema: on CockroachDB it costs seconds for a schema of hundreds of tables).
    pub(crate) async fn introspect_schema_at(
        &self,
        schema: &str,
        level: Level,
        now: u64,
        known_fingerprint: Option<String>,
    ) -> Result<SchemaModel, CoreError> {
        // As it was handed over: all of it whatever the level, without a time or a fingerprint.
        if let Some(structure) = self.structure() {
            return schema_named(&structure, schema).cloned();
        }
        if self.is_embedded() {
            let schema = schema.to_owned();
            return self
                .on_embedded(move |e| e.introspect_schema(&schema, level, now))
                .await;
        }
        if self.is_mysql_family() {
            let schema = schema.to_owned();
            return self
                .on_mysql(move |conn| {
                    Box::pin(async move {
                        // Taken first, as on the other engines: a change racing with the reads
                        // makes the next check differ, so the model is read again.
                        let fingerprint = match known_fingerprint {
                            Some(f) => f,
                            None => format!(
                                "{:016x}",
                                saveslot_mysql::fingerprint(conn, &schema)
                                    .await
                                    .map_err(CoreError::from)?
                            ),
                        };
                        let mut model = saveslot_mysql::load_schema(conn, &schema, level, now)
                            .await
                            .map_err(CoreError::from)?;
                        model.fingerprint = Some(fingerprint);
                        Ok(model)
                    })
                })
                .await;
        }
        let ns = self.namespace_oid(schema).await?;
        self.read_model(schema, level, now, known_fingerprint, Scope::Schema(ns))
            .await
    }

    /// The model of `schema` at `level`, or of some of its relations only (see [`Scope`]).
    async fn read_model(
        &self,
        schema: &str,
        level: Level,
        now: u64,
        known_fingerprint: Option<String>,
        scope: Scope,
    ) -> Result<SchemaModel, CoreError> {
        let narrowed = matches!(scope, Scope::Relations(_));
        // The fingerprint is taken first: a change racing with the reads below makes the next check
        // differ, so the model is refreshed rather than wrongly trusted.
        let fingerprint = match (known_fingerprint, &scope) {
            (Some(f), _) => Some(f),
            (None, Scope::Relations(_)) => None,
            (None, Scope::Schema(ns)) => self
                .run_query_id(QueryId::ModelFingerprint, &[ns])
                .await?
                .rows
                .first()
                .and_then(|r| string(r, 0)),
        };
        let mut out = SchemaModel::new(schema, level);
        out.introspected_at = now;
        out.fingerprint = fingerprint;
        // The schema's owner is the same on both sides of every comparison the form makes.
        if !narrowed {
            out.owner = self
                .list_schemas()
                .await?
                .into_iter()
                .find(|s| s.name == schema)
                .and_then(|s| s.owner);
        }

        let mut b = Builder::new(schema, level, now);
        b.cockroach = self.info().engine == EngineKind::Cockroach;
        for r in &self.model_query(QueryId::ModelObjects, &scope).await?.rows {
            b.object(r);
        }
        if level >= Level::Structure {
            for r in &self.model_query(QueryId::ModelColumns, &scope).await?.rows {
                b.column(r);
            }
            for r in &self.model_query(QueryId::ModelComments, &scope).await?.rows {
                b.comment(r);
            }
            for r in &self
                .model_query(QueryId::ModelConstraints, &scope)
                .await?
                .rows
            {
                b.constraint(r);
            }
            for r in &self.model_query(QueryId::ModelIndexes, &scope).await?.rows {
                b.index(r);
            }
            for r in &self
                .model_query(QueryId::ModelPartitions, &scope)
                .await?
                .rows
            {
                b.partition(r);
            }
            for r in &self
                .model_query(QueryId::ModelTableFlags, &scope)
                .await?
                .rows
            {
                b.table_flags(r);
            }
            if !narrowed {
                for r in &self.model_query(QueryId::ModelTypes, &scope).await?.rows {
                    b.type_part(r);
                }
            }
            // CockroachDB's partitions do not show in its catalog and it has no `INHERITS`, so
            // nothing is inherited.
            out.below = Some(Vec::new());
            if self.info().engine != EngineKind::Cockroach {
                for r in &self
                    .model_query(QueryId::ModelInherited, &scope)
                    .await?
                    .rows
                {
                    b.inherited(r);
                }
                let links = self.model_query(QueryId::ModelBelow, &scope).await?;
                out.below = Some(links.rows.iter().filter_map(table_link).collect());
            }
            if let Scope::Schema(ns) = &scope {
                let sources = if level >= Level::Sources {
                    "true"
                } else {
                    "false"
                };
                for r in &self
                    .describing_query(self.catalog().sql(QueryId::ModelRoutines), &[ns, sources])
                    .await?
                    .rows
                {
                    b.routine(r);
                }
            }
            for r in &self
                .model_query(QueryId::ModelSequences, &scope)
                .await?
                .rows
            {
                b.sequence(r);
            }
            out.dependencies = b.dependencies(
                &self
                    .model_query(QueryId::ModelDependencies, &scope)
                    .await?
                    .rows,
            );
        }
        if level >= Level::Sources {
            for r in &self.model_query(QueryId::ModelSources, &scope).await?.rows {
                b.source(r);
            }
            for r in &self.model_query(QueryId::ModelGrants, &scope).await?.rows {
                out.grants.extend(b.grant(r));
            }
        }
        out.objects = b.finish();
        Ok(out)
    }

    /// Database-level objects (foreign data wrappers, publications, regions, …). A server that
    /// refuses to list them (privileges, a version without the catalog) yields none: the schema
    /// model does not depend on them.
    pub async fn introspect_shared(&self, now: u64) -> Result<Vec<Object>, CoreError> {
        let quiet = self.untimed();
        self.as_one(
            saveslot_core::timing::OpKind::SchemaLoad,
            None,
            &quiet,
            quiet.introspect_shared_unlabelled(now),
        )
        .await
    }

    async fn introspect_shared_unlabelled(&self, now: u64) -> Result<Vec<Object>, CoreError> {
        if let Some(structure) = self.structure() {
            return Ok(structure.shared.clone());
        }
        if self.is_embedded() {
            return Ok(Vec::new());
        }
        if self.is_mysql_family() {
            return self.mysql_accounts(now).await;
        }
        let rs = match self.run_query_id(QueryId::ModelShared, &[]).await {
            Ok(rs) => rs,
            Err(CoreError::SessionClosed) => return Err(CoreError::SessionClosed),
            Err(e) => {
                tracing::warn!("database-level objects not listed: {e}");
                return Ok(Vec::new());
            }
        };
        Ok(rs
            .rows
            .iter()
            .filter_map(|r| shared_object(r, now))
            .collect())
    }

    /// The server's accounts and roles as database-level objects. A session that may not read the
    /// account tables lists none, with the reason in the log: the explorer still loads.
    async fn mysql_accounts(&self, now: u64) -> Result<Vec<Object>, CoreError> {
        let accounts = self
            .on_mysql(|conn| {
                Box::pin(async move {
                    saveslot_mysql::list_accounts(conn)
                        .await
                        .map_err(CoreError::from)
                })
            })
            .await?;
        let found = match accounts {
            saveslot_mysql::Accounts::Listed(found) => found,
            saveslot_mysql::Accounts::Skipped(note) => {
                tracing::info!("{note}");
                return Ok(Vec::new());
            }
        };
        Ok(found
            .into_iter()
            .map(|a| {
                let kind = if a.role {
                    ObjectKind::Role
                } else {
                    ObjectKind::User
                };
                let name = format!("{}@{}", a.user, a.host);
                let mut o = Object::named(
                    ObjectId::path([kind.label(), a.user.as_str(), a.host.as_str()]),
                    &name,
                    kind,
                    Level::Structure,
                );
                o.meta.introspected_at = now;
                o.body = Body::Generic(GenericBody {
                    attrs: vec![
                        ("user".into(), a.user),
                        ("host".into(), a.host),
                        ("locked".into(), if a.locked { "yes" } else { "no" }.into()),
                    ],
                    source: None,
                });
                o
            })
            .collect())
    }

    /// Sizes of one relation, read when the user asks (they change with every write, so they are
    /// not part of the cached model).
    pub async fn relation_stats(
        &self,
        schema: &str,
        name: &str,
    ) -> Result<RelationStats, CoreError> {
        if self.is_embedded() {
            let (schema, name) = (schema.to_owned(), name.to_owned());
            return self
                .on_embedded(move |e| e.relation_stats(&schema, &name))
                .await;
        }
        if self.is_mysql_family() {
            let (schema, name) = (schema.to_owned(), name.to_owned());
            return self
                .on_mysql(move |conn| {
                    Box::pin(async move {
                        saveslot_mysql::relation_stats(conn, &schema, &name)
                            .await
                            .map_err(CoreError::from)
                    })
                })
                .await;
        }
        if self.info().engine == EngineKind::Cockroach {
            // CockroachDB has no per-table size function: the ranges holding the table are the
            // closest measure. Identifiers cannot be bound here, so they are quoted.
            let dialect = dialect_for(EngineKind::Cockroach);
            let sql = format!(
                "SELECT coalesce(sum(range_size), 0)::text, count(*)::text FROM [SHOW RANGES FROM TABLE {}.{} WITH DETAILS]",
                dialect.quote_ident(schema)?,
                dialect.quote_ident(name)?
            );
            let rs = self.query_params(&sql, Vec::new()).await?;
            return Ok(RelationStats {
                total_bytes: rs.rows.first().and_then(|r| text(r, 0)?.parse().ok()),
                ranges: rs.rows.first().and_then(|r| text(r, 1)?.parse().ok()),
                ..RelationStats::default()
            });
        }
        let rs = self
            .run_query_id(QueryId::ModelRelationStats, &[schema, name])
            .await?;
        let at = |i| rs.rows.first().and_then(|r| text(r, i)?.parse().ok());
        Ok(RelationStats {
            total_bytes: at(0),
            table_bytes: at(1),
            index_bytes: at(2),
            ranges: None,
        })
    }

    /// The server's recent jobs, newest first (CockroachDB). Live: jobs change by the second.
    pub async fn list_jobs(&self) -> Result<Vec<JobInfo>, CoreError> {
        let rs = self
            .query_params(
                "SELECT job_id::text, job_type::text, status::text, coalesce(description, '')::text, \
                 fraction_completed::text, created::text FROM [SHOW JOBS] ORDER BY created DESC LIMIT 200",
                Vec::new(),
            )
            .await?;
        Ok(rs
            .rows
            .iter()
            .filter_map(|r| {
                Some(JobInfo {
                    id: string(r, 0)?,
                    kind: string(r, 1).unwrap_or_default(),
                    status: string(r, 2).unwrap_or_default(),
                    description: string(r, 3).unwrap_or_default(),
                    progress: text(r, 4).and_then(|t| t.parse().ok()),
                    created: string(r, 5).unwrap_or_default(),
                })
            })
            .collect())
    }

    /// Pause, resume or cancel one job. The id is parsed as a number, so nothing else can reach the
    /// statement.
    pub async fn control_job(&self, id: &str, action: JobAction) -> Result<(), CoreError> {
        let n: i64 = id
            .parse()
            .map_err(|_| CoreError::Invalid(format!("{id} is not a job id")))?;
        let verb = match action {
            JobAction::Pause => "PAUSE",
            JobAction::Resume => "RESUME",
            JobAction::Cancel => "CANCEL",
        };
        match self
            .execute(
                &format!("{verb} JOB {n}"),
                saveslot_core::ExecOptions::default(),
            )
            .await?
            .outcome
        {
            saveslot_core::StatementOutcome::Error(e) => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// The source text of one object of `schema`, read now. For an object whose schema was read
    /// below [`Level::Sources`] (large schemas are, by default), so the cached model has no text.
    /// Runs the one source query of the object's family for the schema and keeps its row: the
    /// same text a `Sources` read would store. `None` when the object has no source (collations,
    /// operators, extensions, aggregates) or no longer exists.
    pub async fn object_source(
        &self,
        schema: &str,
        id: &ObjectId,
    ) -> Result<Option<String>, CoreError> {
        if let Some(structure) = self.structure() {
            return Ok(schema_named(&structure, schema)?
                .objects
                .iter()
                .find(|o| &o.meta.id == id)
                .and_then(|o| o.source().map(str::to_owned)));
        }
        if self.is_embedded() {
            let (schema, id) = (schema.to_owned(), id.clone());
            return self
                .on_embedded(move |e| {
                    Ok(e.introspect_schema(&schema, Level::Sources, 0)?
                        .objects
                        .iter()
                        .find(|o| o.meta.id == id)
                        .and_then(|o| o.source().map(str::to_owned)))
                })
                .await;
        }
        if self.is_mysql_family() {
            let ObjectId::Path(path) = id else {
                return Ok(None);
            };
            let (schema, path) = (schema.to_owned(), path.clone());
            return self
                .on_mysql(move |conn| {
                    Box::pin(async move {
                        saveslot_mysql::object_source(conn, &schema, &path)
                            .await
                            .map_err(CoreError::from)
                    })
                })
                .await;
        }
        let &ObjectId::Oid { class, oid } = id else {
            return Ok(None);
        };
        let ns = self.namespace_oid(schema).await?;
        let oid = oid.to_string();
        if class == CLASS_PROC {
            let rs = self
                .describing_query(self.catalog().sql(QueryId::ModelRoutines), &[&ns, "true"])
                .await?;
            return Ok(rs
                .rows
                .iter()
                .find(|r| text(r, 0) == Some(oid.as_str()))
                .and_then(|r| string(r, 4)));
        }
        let rs = self
            .describing_query(self.catalog().sql(QueryId::ModelSources), &[&ns])
            .await?;
        Ok(rs
            .rows
            .iter()
            .find(|r| {
                text(r, 1) == Some(oid.as_str()) && text(r, 0).map(source_class) == Some(class)
            })
            .and_then(|r| string(r, 2)))
    }

    /// One model query over `scope`.
    async fn model_query(
        &self,
        id: QueryId,
        scope: &Scope,
    ) -> Result<std::sync::Arc<saveslot_core::ResultSet>, CoreError> {
        let sql = self.catalog().sql(id);
        match scope {
            Scope::Schema(ns) => self.describing_query(sql, &[ns]).await,
            Scope::Relations(oids) => self.describing_query(&narrowed(sql), &[oids]).await,
        }
    }

    /// A catalog query that has the server describe what it lists, read again when an object was
    /// dropped in between (ADR-095). Not inside a transaction: the error has aborted it.
    async fn describing_query(
        &self,
        sql: &str,
        params: &[&str],
    ) -> Result<std::sync::Arc<saveslot_core::ResultSet>, CoreError> {
        let mut attempt = 1;
        loop {
            let params = params.iter().map(|p| (*p).to_owned()).collect();
            match self.query_params(sql, params).await {
                Err(CoreError::Db(e))
                    if attempt < MODEL_QUERY_ATTEMPTS
                        && e.is_dropped_meanwhile()
                        && self.tx_status() == TxStatus::Idle =>
                {
                    // The server waits: this future may run without the driver's timer.
                    let pause = saveslot_core::retry_backoff(attempt).as_secs_f64();
                    self.query(&format!("SELECT pg_sleep({pause})"), 1).await?;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    async fn namespace_oid(&self, schema: &str) -> Result<String, CoreError> {
        let rs = self.run_query_id(QueryId::NamespaceOid, &[schema]).await?;
        rs.rows
            .first()
            .and_then(|r| string(r, 0))
            .ok_or_else(|| CoreError::Invalid(format!("no schema named {schema}")))
    }
}

/// `parent schema, parent, child schema, child`.
fn table_link(r: &Row) -> Option<TableLink> {
    Some(TableLink {
        parent: (string(r, 0)?, string(r, 1)?),
        child: (string(r, 2)?, string(r, 3)?),
    })
}

fn shared_object(r: &Row, now: u64) -> Option<Object> {
    let kind = match text(r, 0)? {
        "fdw" => ObjectKind::ForeignDataWrapper,
        "server" => ObjectKind::ForeignServer,
        "publication" => ObjectKind::Publication,
        "subscription" => ObjectKind::Subscription,
        "event trigger" => ObjectKind::EventTrigger,
        "region" => ObjectKind::Region,
        "changefeed" => ObjectKind::Changefeed,
        "job" => ObjectKind::Job,
        _ => return None,
    };
    let class = number(r, 1)?;
    let name = string(r, 3)?;
    // Regions and changefeed jobs have no catalog oid: they are identified by their name path.
    let id = match (class, number(r, 2)) {
        (class, Some(oid)) if class != 0 => ObjectId::Oid { class, oid },
        _ => ObjectId::path([kind.label(), name.as_str()]),
    };
    let mut o = Object::named(id, &name, kind, Level::Structure);
    o.meta.introspected_at = now;
    o.meta.owner = string(r, 4);
    let attrs = [("detail", string(r, 5)), ("options", string(r, 6))]
        .into_iter()
        .filter_map(|(k, v)| Some((k.to_owned(), v?)))
        .collect();
    o.body = Body::Generic(GenericBody {
        attrs,
        source: None,
    });
    Some(o)
}

/// Accumulates the rows of one schema. Objects are kept in query order; every detail row finds its
/// object by `(class, oid)`.
struct Builder {
    schema: String,
    level: Level,
    now: u64,
    objects: Vec<Object>,
    at: HashMap<Key, usize>,
    /// Relation name → its index, for partition children and trigger targets.
    relations: HashMap<String, usize>,
    /// Argument type names are CockroachDB's.
    cockroach: bool,
}

impl Builder {
    fn new(schema: &str, level: Level, now: u64) -> Self {
        Self {
            schema: schema.to_owned(),
            level,
            now,
            objects: Vec::new(),
            at: HashMap::new(),
            relations: HashMap::new(),
            cockroach: false,
        }
    }

    /// The objects, with each identity column given the options of the sequence it owns.
    fn finish(mut self) -> Vec<Object> {
        let owned: Vec<(String, String, SequenceOptions)> = self
            .objects
            .iter()
            .filter_map(|o| match &o.body {
                Body::Sequence(q) => q
                    .owned_by
                    .as_ref()
                    .map(|(_, t, c)| (t.clone(), c.clone(), q.options.clone())),
                _ => None,
            })
            .collect();
        for (table, column, options) in owned {
            let Some(&i) = self.relations.get(&table) else {
                continue;
            };
            if let Some(Body::Table(t)) = self.objects.get_mut(i).map(|o| &mut o.body)
                && let Some(identity) = t
                    .columns
                    .iter_mut()
                    .find(|c| c.name == column)
                    .and_then(|c| c.identity.as_mut())
            {
                identity.sequence = Some(options);
            }
        }
        self.objects
    }

    fn get(&mut self, key: Key) -> Option<&mut Object> {
        let i = *self.at.get(&key)?;
        self.objects.get_mut(i)
    }

    /// `kind, class, oid, name, owner, extra1, extra2`.
    fn object(&mut self, r: &Row) {
        let (Some(kind), Some(class), Some(oid), Some(name)) =
            (text(r, 0), number(r, 1), number(r, 2), string(r, 3))
        else {
            return;
        };
        let extra1 = text(r, 5).unwrap_or_default();
        let extra2 = text(r, 6).unwrap_or_default();
        let (kind, body) = match kind {
            "class" => {
                let kind = match extra1 {
                    "r" => ObjectKind::Table,
                    "p" => ObjectKind::PartitionedTable,
                    "v" => ObjectKind::View,
                    "m" => ObjectKind::MaterializedView,
                    "f" => ObjectKind::ForeignTable,
                    "S" => ObjectKind::Sequence,
                    _ => return,
                };
                (kind, self.empty_body(kind))
            }
            "proc" => {
                let kind = match extra1 {
                    "p" => ObjectKind::Procedure,
                    "a" => ObjectKind::Aggregate,
                    _ => ObjectKind::Function,
                };
                (kind, self.empty_body(kind))
            }
            "type" => {
                let kind = if extra1 == "d" {
                    ObjectKind::Domain
                } else {
                    ObjectKind::Type
                };
                (kind, self.type_body(extra1))
            }
            "collation" => (ObjectKind::Collation, self.attrs_body::<0>([])),
            "operator" => (ObjectKind::Operator, self.attrs_body::<0>([])),
            "extension" => (
                ObjectKind::Extension,
                self.attrs_body([("version", extra1)]),
            ),
            "trigger" => {
                let (enabled, tgtype) = extra2.split_once(':').unwrap_or((extra2, "0"));
                let (timing, events) = trigger_parts(tgtype.parse().unwrap_or(0));
                let body = if self.level >= Level::Structure {
                    Body::Trigger(TriggerBody {
                        table: (self.schema.clone(), extra1.to_owned()),
                        timing,
                        events,
                        enabled: enabled != "D",
                        definition: None,
                    })
                } else {
                    Body::None
                };
                (ObjectKind::Trigger, body)
            }
            "rule" => (ObjectKind::Rule, self.attrs_body([("table", extra1)])),
            "policy" => (ObjectKind::Policy, self.attrs_body([("table", extra1)])),
            _ => return,
        };
        let mut o = Object::named(object_id((class, oid)), &name, kind, self.level);
        o.meta.introspected_at = self.now;
        o.meta.owner = string(r, 4);
        o.body = body;
        let i = self.objects.len();
        if kind.is_relation() {
            self.relations.insert(name, i);
        }
        self.at.insert((class, oid), i);
        self.objects.push(o);
    }

    fn empty_body(&self, kind: ObjectKind) -> Body {
        if self.level < Level::Structure {
            return Body::None;
        }
        match kind {
            ObjectKind::Table | ObjectKind::PartitionedTable | ObjectKind::ForeignTable => {
                Body::Table(TableBody::default())
            }
            ObjectKind::View | ObjectKind::MaterializedView => Body::View(ViewBody::default()),
            ObjectKind::Function | ObjectKind::Procedure | ObjectKind::Aggregate => {
                Body::Routine(RoutineBody::default())
            }
            ObjectKind::Sequence => Body::Sequence(SequenceBody::default()),
            _ => Body::Generic(GenericBody::default()),
        }
    }

    /// An empty shape for [`Self::type_part`] to fill; base and multirange types have none.
    fn type_body(&self, typtype: &str) -> Body {
        let shape = match typtype {
            _ if self.level < Level::Structure => return Body::None,
            "d" => return Body::Domain(DomainBody::default()),
            "e" => TypeShape::Enum(Vec::new()),
            "c" => TypeShape::Composite(Vec::new()),
            "r" => TypeShape::Range {
                subtype: String::new(),
            },
            other => return self.attrs_body([("type", type_label(other))]),
        };
        Body::Type(TypeBody {
            shape,
            source: None,
        })
    }

    fn attrs_body<const N: usize>(&self, attrs: [(&str, &str); N]) -> Body {
        if self.level < Level::Structure {
            return Body::None;
        }
        Body::Generic(GenericBody {
            attrs: attrs
                .into_iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            source: None,
        })
    }

    fn relation(&mut self, oid: u32) -> Option<&mut Object> {
        self.get((CLASS_RELATION, oid))
    }

    /// `relation, attnum, name, type, not null, default, identity, generated, hidden, collation`.
    fn column(&mut self, r: &Row) {
        let (Some(rel), Some(ordinal), Some(name), Some(type_name)) =
            (number(r, 0), number(r, 1), string(r, 2), string(r, 3))
        else {
            return;
        };
        let expr = string(r, 5);
        let identity = match text(r, 6) {
            Some(kind @ ("a" | "d")) => Some(Identity {
                always: kind == "a",
                sequence: None,
            }),
            _ => None,
        };
        // For a generated column the stored expression is the generation, not a default.
        let (default, generated) = match (text(r, 7), expr) {
            (Some(kind @ ("s" | "v")), Some(expr)) => (
                None,
                Some(GeneratedColumn {
                    expr,
                    stored: kind == "s",
                }),
            ),
            (_, expr) => (expr, None),
        };
        let col = Column {
            auto_increment: false,
            on_update: None,
            invisible: false,
            unsigned: false,
            ordinal,
            name,
            type_name,
            nullable: !flag(r, 4),
            default,
            identity,
            generated,
            hidden: flag(r, 8),
            collation: string(r, 9),
            comment: None,
        };
        match self.relation(rel).map(|o| &mut o.body) {
            Some(Body::Table(t)) => t.columns.push(col),
            Some(Body::View(v)) => v.columns.push(col),
            _ => {}
        }
    }

    /// `relation, name, type, definition, columns, ref schema, ref table, ref columns, deferrable,
    /// validated, initially deferred, match type, check expression`.
    fn constraint(&mut self, r: &Row) {
        let (Some(rel), Some(name), Some(kind), Some(definition)) =
            (number(r, 0), string(r, 1), text(r, 2), string(r, 3))
        else {
            return;
        };
        // CockroachDB's own check behind a hash-sharded index: it comes with the index.
        if name.starts_with("check_crdb_internal_") {
            return;
        }
        let kind = match kind {
            "p" => ConstraintKind::PrimaryKey,
            "u" => ConstraintKind::Unique,
            "f" => ConstraintKind::ForeignKey,
            "x" => ConstraintKind::Exclusion,
            _ => ConstraintKind::Check,
        };
        let foreign = match (kind, string(r, 5), string(r, 6)) {
            (ConstraintKind::ForeignKey, Some(schema), Some(table)) => {
                let (on_update, on_delete) = parse_fk_actions(&definition);
                Some(ForeignRef {
                    schema,
                    table,
                    columns: list(r, 7),
                    on_update,
                    on_delete,
                    match_full: text(r, 11) == Some("f"),
                })
            }
            _ => None,
        };
        // CockroachDB also lists a partial or expression unique index as a constraint, naming
        // dropped placeholder columns; the index itself carries it.
        if kind == ConstraintKind::Unique
            && (definition.contains(" WHERE ")
                || list(r, 4).iter().any(|c| c.contains("pg.dropped")))
        {
            return;
        }
        let c = Constraint {
            name,
            kind,
            columns: list(r, 4),
            definition,
            foreign,
            deferrable: flag(r, 8),
            validated: flag(r, 9),
            initially_deferred: flag(r, 10),
            check_expr: string(r, 12),
        };
        if let Some(Body::Table(t)) = self.relation(rel).map(|o| &mut o.body) {
            t.constraints.push(c);
        }
    }

    /// `relation, name, unique, primary, method, definition`.
    fn index(&mut self, r: &Row) {
        let (Some(rel), Some(name), Some(definition)) = (number(r, 0), string(r, 1), string(r, 5))
        else {
            return;
        };
        let parsed = parse_index_definition(&definition);
        let idx = Index {
            name,
            keys: parsed.keys,
            include: parsed.include,
            unique: flag(r, 2),
            primary: flag(r, 3),
            method: string(r, 4).unwrap_or_default(),
            predicate: parsed.predicate,
            nulls_not_distinct: parsed.nulls_not_distinct,
            hash_buckets: parsed.hash_buckets,
            definition,
        };
        match self.relation(rel).map(|o| &mut o.body) {
            Some(Body::Table(t)) => t.indexes.push(idx),
            Some(Body::View(v)) => v.indexes.push(idx),
            _ => {}
        }
    }

    /// `relation, partition key, parent schema, parent table, bound`.
    fn partition(&mut self, r: &Row) {
        let Some(rel) = number(r, 0) else { return };
        let (strategy, key) = match string(r, 1) {
            Some(k) => match k.split_once(' ') {
                Some((s, rest)) => (Some(s.to_lowercase()), Some(rest.to_owned())),
                None => (Some(k.to_lowercase()), None),
            },
            None => (None, None),
        };
        let parent = string(r, 2).zip(string(r, 3));
        let name = self.relation(rel).map(|o| o.meta.name.clone());
        // Rows arrive in any order: a partition may be seen before its parent, so merge into
        // whatever the parent already collected instead of replacing it.
        if let Some(Body::Table(t)) = self.relation(rel).map(|o| &mut o.body) {
            let p = t.partition.get_or_insert_with(Partition::default);
            p.strategy = strategy;
            p.key = key;
            p.parent = parent.clone();
            p.bound = string(r, 4);
        }
        // The parent lists its partitions; only parents of this schema are known here.
        if let (Some((schema, parent)), Some(name)) = (parent, name)
            && schema == self.schema
            && let Some(&i) = self.relations.get(&parent)
            && let Some(Object {
                body: Body::Table(t),
                ..
            }) = self.objects.get_mut(i)
        {
            let child = (self.schema.clone(), name);
            t.partition
                .get_or_insert_with(Partition::default)
                .children
                .push(child);
        }
    }

    /// `relation, row security, unlogged, options`.
    fn table_flags(&mut self, r: &Row) {
        let Some(rel) = number(r, 0) else { return };
        let (security, unlogged) = (flag(r, 1), flag(r, 2));
        let options = text(r, 3).unwrap_or_default().to_owned();
        let option = |name: &str| {
            options
                .split(',')
                .find_map(|o| o.strip_prefix(name)?.strip_prefix('='))
        };
        // `schema_locked` is CockroachDB's own lock on its schema, not a choice; the view
        // options have fields of their own.
        let storage: Vec<String> = options
            .split(',')
            .filter(|o| {
                let name = o.split('=').next().unwrap_or_default();
                !matches!(
                    name,
                    "" | "schema_locked" | "check_option" | "security_barrier"
                )
            })
            .map(str::to_owned)
            .collect();
        let tablespace = string(r, 4);
        match self.relation(rel).map(|o| &mut o.body) {
            Some(Body::Table(t)) => {
                t.row_security = security;
                t.force_row_security = flag(r, 5);
                t.unlogged = unlogged;
                t.storage = storage;
                t.tablespace = tablespace;
            }
            Some(Body::View(v)) => {
                v.check_option = option("check_option").map(str::to_owned);
                v.security_barrier = option("security_barrier") == Some("true");
                v.storage = storage;
                v.tablespace = tablespace;
            }
            _ => {}
        }
    }

    /// `kind, type oid, position, text 1, text 2, flag`, ordered by type and position.
    fn type_part(&mut self, r: &Row) {
        let (Some(kind), Some(oid), Some(first)) = (text(r, 0), number(r, 1), string(r, 3)) else {
            return;
        };
        let second = string(r, 4);
        let Some(o) = self.get((CLASS_TYPE, oid)) else {
            return;
        };
        match (kind, &mut o.body) {
            ("e", Body::Type(t)) => {
                if let TypeShape::Enum(labels) = &mut t.shape {
                    labels.push(first);
                }
            }
            ("c", Body::Type(t)) => {
                if let TypeShape::Composite(attributes) = &mut t.shape {
                    attributes.push(Attribute {
                        name: first,
                        type_name: second.unwrap_or_default(),
                    });
                }
            }
            ("r", Body::Type(t)) => t.shape = TypeShape::Range { subtype: first },
            ("d", Body::Domain(d)) => {
                d.base_type = first;
                d.default = second;
                d.not_null = flag(r, 5);
            }
            ("k", Body::Domain(d)) => d
                .checks
                .extend(second.map(|definition| (first, definition))),
            _ => {}
        }
    }

    /// `relation, name of a constraint or index it has from its parent`.
    fn inherited(&mut self, r: &Row) {
        let (Some(rel), Some(name)) = (number(r, 0), string(r, 1)) else {
            return;
        };
        if let Some(Body::Table(t)) = self.relation(rel).map(|o| &mut o.body) {
            t.inherited.push(name);
        }
    }

    /// `oid, type, start, increment, min, max, cache, cycle, owner schema, table, column`.
    fn sequence(&mut self, r: &Row) {
        let Some(oid) = number(r, 0) else { return };
        let int = |i: usize| text(r, i).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
        let body = SequenceBody {
            options: SequenceOptions {
                data_type: string(r, 1).unwrap_or_default(),
                start: int(2),
                increment: int(3),
                min: int(4),
                max: int(5),
                cache: int(6),
                cycle: flag(r, 7),
            },
            owned_by: string(r, 8)
                .zip(string(r, 9))
                .zip(string(r, 10))
                .map(|((s, t), c)| (s, t, c)),
        };
        if let Some(o) = self.get((CLASS_RELATION, oid)) {
            o.body = Body::Sequence(body);
        }
    }

    /// `oid, arguments, result, language, definition, argument types`.
    fn routine(&mut self, r: &Row) {
        let Some(oid) = number(r, 0) else { return };
        let types = text(r, 5).unwrap_or_default();
        let argument_types = if self.cockroach {
            types
                .split(", ")
                .map(crdb_type_name)
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            types.to_owned()
        };
        let body = RoutineBody {
            arguments: format!("({})", text(r, 1).unwrap_or_default()),
            argument_types,
            returns: string(r, 2),
            language: string(r, 3),
            source: string(r, 4),
        };
        if let Some(o) = self.get((CLASS_PROC, oid)) {
            o.body = Body::Routine(body);
        }
    }

    /// `kind, oid, definition`.
    fn source(&mut self, r: &Row) {
        let (Some(kind), Some(oid), Some(def)) = (text(r, 0), number(r, 1), string(r, 2)) else {
            return;
        };
        match self.get((source_class(kind), oid)).map(|o| &mut o.body) {
            Some(Body::View(v)) => v.definition = Some(def),
            Some(Body::Trigger(t)) => t.definition = Some(def),
            Some(Body::Generic(g)) => g.source = Some(def),
            Some(Body::Type(t)) => t.source = Some(def),
            Some(Body::Domain(d)) => d.source = Some(def),
            _ => {}
        }
    }

    /// `catalog, object, sub-id, text`. A column comment (`sub-id` > 0) lands on the column.
    fn comment(&mut self, r: &Row) {
        let (Some(class), Some(oid), Some(sub), Some(comment)) =
            (number(r, 0), number(r, 1), number(r, 2), string(r, 3))
        else {
            return;
        };
        let Some(o) = self.get((class, oid)) else {
            return;
        };
        if sub == 0 {
            o.meta.comment = Some(comment);
            return;
        }
        let cols = match &mut o.body {
            Body::Table(t) => &mut t.columns,
            Body::View(v) => &mut v.columns,
            _ => return,
        };
        if let Some(c) = cols.iter_mut().find(|c| c.ordinal == sub) {
            c.comment = Some(comment);
        }
    }

    /// `catalog, object, column, grantee, privilege, grantable`. Returns the privileges on the
    /// schema itself.
    fn grant(&mut self, r: &Row) -> Option<Grant> {
        let (class, oid) = (number(r, 0)?, number(r, 1)?);
        let g = Grant {
            column: string(r, 2).filter(|c| !c.is_empty()),
            grantee: string(r, 3)?,
            privilege: string(r, 4)?,
            grantable: flag(r, 5),
        };
        if class == CLASS_NAMESPACE {
            return Some(g);
        }
        if let Some(o) = self.get((class, oid)) {
            o.meta.grants.push(g);
        }
        None
    }

    /// `from catalog, from oid, to catalog, to oid, type`. Edges from objects outside the schema
    /// (or into one the model does not know) are dropped when the source is unknown; targets in other
    /// schemas are kept by id.
    fn dependencies(&self, rows: &[Row]) -> Vec<Dependency> {
        let mut seen = std::collections::HashSet::new();
        rows.iter()
            .filter_map(|r| {
                let from = (number(r, 0)?, number(r, 1)?);
                let to = (number(r, 2)?, number(r, 3)?);
                if from == to || !self.at.contains_key(&from) {
                    return None;
                }
                let kind = match text(r, 4)? {
                    "a" => DependencyKind::Auto,
                    "i" => DependencyKind::Internal,
                    "e" => DependencyKind::Extension,
                    _ => DependencyKind::Normal,
                };
                let d = Dependency {
                    from: object_id(from),
                    to: object_id(to),
                    kind,
                };
                seen.insert(d.clone()).then_some(d)
            })
            .collect()
    }
}

fn apply_create_detail(body: &mut Body, detail: CrdbCreate) {
    match (body, detail) {
        (Body::Table(t), CrdbCreate::Table { families, .. }) => {
            t.families = families
                .into_iter()
                .map(|(name, columns)| ColumnFamily { name, columns })
                .collect();
        }
        (
            Body::Sequence(q),
            CrdbCreate::Sequence {
                data_type, cache, ..
            },
        ) => {
            if let Some(t) = data_type {
                q.options.data_type = t;
            }
            if let Some(c) = cache {
                q.options.cache = c;
            }
        }
        _ => {}
    }
}

/// CockroachDB's short names for argument types, as PostgreSQL spells them, so that overloads
/// match across the two (ADR-058).
fn crdb_type_name(t: &str) -> &str {
    match t {
        "int" => "bigint",
        "int4" => "integer",
        "int2" => "smallint",
        "string" => "text",
        "float" => "double precision",
        "float4" => "real",
        "bool" => "boolean",
        "decimal" => "numeric",
        other => other,
    }
}

/// The catalog of a `model_sources` row, from its kind column.
fn source_class(kind: &str) -> u32 {
    match kind {
        "view" => CLASS_RELATION,
        "trigger" => CLASS_TRIGGER,
        "rule" => CLASS_RULE,
        "policy" => CLASS_POLICY,
        _ => CLASS_TYPE,
    }
}

fn type_label(typtype: &str) -> &'static str {
    match typtype {
        "e" => "enum",
        "d" => "domain",
        "c" => "composite",
        "r" => "range",
        "m" => "multirange",
        _ => "base",
    }
}

/// Timing and events from `pg_trigger.tgtype` (bit 1 = BEFORE, 6 = INSTEAD OF; 2, 3, 4 and 5 =
/// INSERT, DELETE, UPDATE, TRUNCATE).
fn trigger_parts(tgtype: u32) -> (String, Vec<String>) {
    let timing = if tgtype & 0b100_0000 != 0 {
        "INSTEAD OF"
    } else if tgtype & 0b10 != 0 {
        "BEFORE"
    } else {
        "AFTER"
    };
    let events = [
        (0b100, "INSERT"),
        (0b1000, "DELETE"),
        (0b1_0000, "UPDATE"),
        (0b10_0000, "TRUNCATE"),
    ]
    .into_iter()
    .filter(|(bit, _)| tgtype & bit != 0)
    .map(|(_, e)| e.to_owned())
    .collect();
    (timing.to_owned(), events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_types_decode_to_timing_and_events() {
        // BEFORE INSERT OR UPDATE, row level: 1 + 2 + 4 + 16.
        assert_eq!(
            trigger_parts(23),
            ("BEFORE".into(), vec!["INSERT".into(), "UPDATE".into()])
        );
        // AFTER DELETE, statement level.
        assert_eq!(trigger_parts(8), ("AFTER".into(), vec!["DELETE".into()]));
        // INSTEAD OF UPDATE, row level: 1 + 64 + 16.
        assert_eq!(
            trigger_parts(81),
            ("INSTEAD OF".into(), vec!["UPDATE".into()])
        );
    }

    #[test]
    fn list_cells_split_on_the_unit_separator() {
        let row: Row = vec![saveslot_core::Cell::Text("a\u{1f}b c".into())];
        assert_eq!(list(&row, 0), vec!["a".to_owned(), "b c".to_owned()]);
        assert!(list(&row, 1).is_empty());
    }
}

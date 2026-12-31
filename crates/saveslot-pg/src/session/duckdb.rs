//! DuckDB sessions (ADR-109): [`saveslot_duckdb::Engine`] behind the embedded engines' loop.

use std::time::Duration;

use saveslot_core::load::LoadSpec;
use saveslot_core::{
    ApplyError, ApplyOptions, ApplyOutcome, ConnectionProfile, CoreError, DatabaseInfo, EditPlan,
    ExecOptions, ExecResult, RelationInfo, ResultSet, SchemaError, SchemaInfo, SchemaOutcome,
    SchemaStatement, ServerInfo, StreamEvent, TableColumn, TableDescription,
};
use saveslot_duckdb::Engine;
use saveslot_model::{Level, RelationStats, SchemaModel};
use tokio::sync::{mpsc, oneshot};

use super::embedded::EmbeddedEngine;
use super::{Canceller, SessionHandle};
use crate::load::LoadMsg;

impl SessionHandle {
    pub(super) async fn connect_duckdb(profile: &ConnectionProfile) -> Result<Self, CoreError> {
        Self::connect_embedded("saveslot-duckdb", profile, |profile| {
            let engine = Engine::open(profile)?;
            let cancel = Canceller::DuckDb(engine.interrupt_handle());
            Ok((engine, cancel))
        })
        .await
    }
}

impl EmbeddedEngine for Engine {
    fn info(&self) -> &ServerInfo {
        Engine::info(self)
    }
    fn ping(&self) -> Result<Duration, CoreError> {
        Engine::ping(self)
    }
    fn query_timeout(
        &mut self,
        sql: &str,
        max_rows: usize,
        timeout: Option<Duration>,
    ) -> Result<ResultSet, CoreError> {
        Engine::query_timeout(self, sql, max_rows, timeout)
    }
    fn query_params(&mut self, sql: &str, params: &[String]) -> Result<ResultSet, CoreError> {
        Engine::query_params(self, sql, params)
    }
    fn execute_bound(
        &mut self,
        sql: &str,
        binds: &[Option<String>],
        opts: ExecOptions,
    ) -> ExecResult {
        Engine::execute_bound(self, sql, binds, opts)
    }
    fn apply(&mut self, plan: &EditPlan, opts: ApplyOptions) -> Result<ApplyOutcome, ApplyError> {
        Engine::apply(self, plan, opts)
    }
    fn run_schema(
        &mut self,
        statements: &[SchemaStatement],
        atomic: bool,
    ) -> Result<SchemaOutcome, SchemaError> {
        Engine::run_schema(self, statements, atomic)
    }
    fn stream(
        &mut self,
        sql: &str,
        params: &[String],
        batch_rows: usize,
        emit: &mut dyn FnMut(StreamEvent) -> bool,
    ) {
        Engine::stream(self, sql, params, batch_rows, emit);
    }
    fn serve_load(
        &mut self,
        _spec: LoadSpec,
        _rx: mpsc::Receiver<LoadMsg>,
        ready: oneshot::Sender<Result<(), CoreError>>,
    ) {
        let _ = ready.send(Err(CoreError::Invalid(
            "Importing into DuckDB is not available yet".into(),
        )));
    }
    fn list_databases(&self) -> Result<Vec<DatabaseInfo>, CoreError> {
        Engine::list_databases(self)
    }
    fn list_schemas(&self) -> Result<Vec<SchemaInfo>, CoreError> {
        Engine::list_schemas(self)
    }
    fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, CoreError> {
        Engine::list_relations(self, schema)
    }
    fn estimate_rows(&self, schema: &str, table: &str) -> Result<Option<i64>, CoreError> {
        Engine::estimate_rows(self, schema, table)
    }
    fn table_columns(&self, schema: &str, table: &str) -> Result<Vec<TableColumn>, CoreError> {
        Engine::table_columns(self, schema, table)
    }
    fn describe(&self, schema: &str, table: &str) -> Result<TableDescription, CoreError> {
        Engine::describe(self, schema, table)
    }
    fn ddl(&self, schema: &str, table: &str) -> Result<String, CoreError> {
        Engine::ddl(self, schema, table)
    }
    fn schema_fingerprint(&self, schema: &str) -> Result<String, CoreError> {
        Engine::schema_fingerprint(self, schema)
    }
    fn introspect_schema(
        &self,
        schema: &str,
        level: Level,
        now: u64,
    ) -> Result<SchemaModel, CoreError> {
        Engine::introspect_schema(self, schema, level, now)
    }
    fn relation_stats(&self, schema: &str, name: &str) -> Result<RelationStats, CoreError> {
        Engine::relation_stats(self, schema, name)
    }
}

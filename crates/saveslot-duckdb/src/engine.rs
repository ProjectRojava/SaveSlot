//! One session on one connection, shaped like `saveslot_sqlite::Engine` (ADR-109 §2).

use std::sync::Arc;
use std::time::{Duration, Instant};

use duckdb::{Connection, InterruptHandle, params};
use saveslot_core::duckdb::{Control, Shape, Statement, statements};
use saveslot_core::{
    Cell, ConnectErrorKind, ConnectionProfile, CoreError, DbError, DuckDbOpenMode, EngineKind,
    ExecOptions, ExecResult, ResultSet, ServerInfo, StatementOutcome, StreamEvent, TlsState,
    TxStatus,
};

use crate::config::{error, refused};
use crate::deadline::Deadline;
use crate::gate::{self, GATE};
use crate::guard;
use crate::registry::{self, Lease};
use crate::text::{self, Done, Out, Part, duck_error};
use crate::tx;

pub struct Engine {
    lease: Lease,
    info: ServerInfo,
    /// Started for the first statement that has a timeout.
    deadline: Option<Deadline>,
    /// The NOT NULL columns of the table being loaded, to name the row that broke one.
    pub(crate) load_required: Vec<String>,
    /// Whether the load in progress creates the table it writes to.
    pub(crate) load_creates: bool,
    /// How many catalog queries were asked, for the test that holds a schema read to a few.
    #[cfg(test)]
    pub(crate) catalog_queries: std::cell::Cell<usize>,
}

impl Engine {
    /// A session on the profile's database. A read-only one stays read-only even when the database
    /// is open for writing by another session.
    pub fn open(profile: &ConnectionProfile) -> Result<Self, CoreError> {
        let lease = registry::open(profile)?;
        let mode = profile.duckdb.as_ref().map(|s| s.open_mode);
        let read_only = profile.read_only || mode == Some(DuckDbOpenMode::ReadOnly);
        let failed = |details: String| CoreError::Connect {
            kind: ConnectErrorKind::Other,
            details,
        };
        let conn = lease.connection();
        let info = set_up(conn, &profile.database)
            .map(|(version, database)| ServerInfo {
                engine: EngineKind::DuckDb,
                capabilities: EngineKind::DuckDb.capabilities(),
                version_string: format!("DuckDB {version}"),
                server_version: version,
                current_user: String::new(),
                current_database: database,
                tls: TlsState::Off,
                read_only,
                mysql: None,
            })
            .map_err(|e| failed(format!("could not start a session: {e}")))?;
        let mut engine = Self {
            lease,
            info,
            deadline: None,
            load_required: Vec::new(),
            load_creates: false,
            #[cfg(test)]
            catalog_queries: std::cell::Cell::new(0),
        };
        let script = &profile.session.startup_script;
        for statement in statements(script) {
            let Some(text) = script.get(statement.range.clone()) else {
                continue;
            };
            if let Err(e) = engine.dispatch(text, &[], &mut |_| true) {
                let before = script.get(..statement.range.start).unwrap_or_default();
                let line = before.matches('\n').count() + 1;
                return Err(failed(format!(
                    "the startup script failed at line {line}: {}",
                    e.message
                )));
            }
        }
        Ok(engine)
    }

    pub(crate) fn connection(&self) -> &Connection {
        self.lease.connection()
    }

    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    /// Interrupts the running statement, from any thread.
    pub fn interrupt_handle(&self) -> Arc<InterruptHandle> {
        self.lease.connection().interrupt_handle()
    }

    pub fn tx_status(&self) -> TxStatus {
        tx::status(self.lease.connection())
    }

    pub fn ping(&self) -> Result<Duration, CoreError> {
        let started = Instant::now();
        let conn = self.lease.connection();
        match conn.execute_batch("SELECT 1") {
            // A spoilt transaction answers with its error: the session is there all the same.
            Err(e) if tx::status(conn) != TxStatus::Failed => {
                Err(duck_error(&e, "SELECT 1", 0).into())
            }
            _ => Ok(started.elapsed()),
        }
    }

    /// Runs one statement and returns at most `max_rows` rows.
    pub fn query(&mut self, sql: &str, max_rows: usize) -> Result<ResultSet, CoreError> {
        let (rs, _) = self.collect(sql, &[], Some(max_rows))?;
        Ok(rs)
    }

    /// Like [`query`](Self::query), interrupted with `CoreError::Timeout` once `timeout` passes.
    pub fn query_timeout(
        &mut self,
        sql: &str,
        max_rows: usize,
        timeout: Option<Duration>,
    ) -> Result<ResultSet, CoreError> {
        let deadline = timeout.map(|t| Instant::now() + t);
        self.interrupt_at(deadline)?;
        let result = self.query(sql, max_rows);
        self.interrupt_at(None)?;
        match result {
            Err(CoreError::Db(e))
                if e.sqlstate == "57014" && deadline.is_some_and(|d| Instant::now() >= d) =>
            {
                Err(CoreError::Timeout)
            }
            other => other,
        }
    }

    /// Runs one statement with `$1`, `$2`, … bound as text.
    pub fn query_params(&mut self, sql: &str, params: &[String]) -> Result<ResultSet, CoreError> {
        let binds: Vec<Option<String>> = params.iter().cloned().map(Some).collect();
        let (rs, _) = self.collect(sql, &binds, None)?;
        Ok(rs)
    }

    /// Runs one editor statement: bounded fetch, command tag, transaction status.
    pub fn execute(&mut self, sql: &str, opts: ExecOptions) -> ExecResult {
        self.execute_bound(sql, &[], opts)
    }

    /// [`execute`](Self::execute) with `$1`, `$2`, … bound as text (ADR-029).
    #[allow(clippy::result_large_err)]
    pub fn execute_bound(
        &mut self,
        sql: &str,
        binds: &[Option<String>],
        opts: ExecOptions,
    ) -> ExecResult {
        let started = Instant::now();
        let deadline = opts.statement_timeout.map(|t| started + t);
        let result = self.interrupt_at(deadline).and_then(|()| {
            let result = self.collect(sql, binds, opts.max_rows);
            self.interrupt_at(None)?;
            result
        });
        let outcome = match result {
            Ok((rs, done)) => match done {
                Done::Rows => StatementOutcome::Rows(Arc::new(rs)),
                Done::Command { tag, rows_affected } => {
                    StatementOutcome::Command { tag, rows_affected }
                }
            },
            Err(mut e) => {
                if e.sqlstate == "57014" && deadline.is_some_and(|d| Instant::now() >= d) {
                    e.message = format!(
                        "statement timeout: cancelled after {}s",
                        opts.statement_timeout.map_or(0, |t| t.as_secs())
                    );
                }
                StatementOutcome::Error(e)
            }
        };
        ExecResult {
            outcome,
            elapsed: started.elapsed(),
            notices: vec![],
            tx: self.tx_status(),
        }
    }

    /// Streams a statement's rows in batches. `emit` returns `false` when the receiver is gone,
    /// which stops the statement.
    pub fn stream(
        &mut self,
        sql: &str,
        params: &[String],
        batch_rows: usize,
        emit: &mut dyn FnMut(StreamEvent) -> bool,
    ) {
        let binds: Vec<Option<String>> = params.iter().cloned().map(Some).collect();
        let size = batch_rows.max(1);
        let mut batch: Vec<Vec<Cell>> = Vec::new();
        let mut columns_sent = false;
        let mut listening = true;
        let result = self.dispatch(sql, &binds, &mut |part| {
            listening = match part {
                Part::Columns(columns) => {
                    columns_sent = true;
                    emit(StreamEvent::Columns(columns))
                }
                Part::Row(row) => {
                    batch.push(row);
                    batch.len() < size || emit(StreamEvent::Rows(std::mem::take(&mut batch)))
                }
            };
            listening
        });
        if !listening {
            return;
        }
        match result {
            Err(e) => {
                emit(StreamEvent::Failed(e.into()));
            }
            Ok(_) => {
                if !columns_sent && !emit(StreamEvent::Columns(Vec::new())) {
                    return;
                }
                if !batch.is_empty() && !emit(StreamEvent::Rows(batch)) {
                    return;
                }
                emit(StreamEvent::Done);
            }
        }
    }

    #[allow(clippy::result_large_err)]
    fn interrupt_at(&mut self, at: Option<Instant>) -> Result<(), DbError> {
        if at.is_some() && self.deadline.is_none() {
            let started = Deadline::new(self.interrupt_handle()).map_err(|e| {
                error(
                    "XX000",
                    &format!("could not start the statement timeout: {e}"),
                )
            })?;
            self.deadline = Some(started);
        }
        if let Some(deadline) = &self.deadline {
            deadline.set(at);
        }
        Ok(())
    }

    /// The result of one statement, with at most `max_rows` rows.
    #[allow(clippy::result_large_err)]
    fn collect(
        &mut self,
        sql: &str,
        binds: &[Option<String>],
        max_rows: Option<usize>,
    ) -> Result<(ResultSet, Done), DbError> {
        let mut rs = ResultSet::default();
        let done = self.dispatch(sql, binds, &mut |part| match part {
            Part::Columns(columns) => {
                rs.columns = columns;
                true
            }
            Part::Row(row) => {
                if max_rows.is_some_and(|max| rs.rows.len() >= max) {
                    rs.truncated = true;
                    false
                } else {
                    rs.rows.push(row);
                    true
                }
            }
        })?;
        if let Done::Command { tag, .. } = &done {
            rs.command_tag = Some(tag.clone());
        }
        Ok((rs, done))
    }

    /// Every statement that runs goes through here: one at a time, no extensions, nothing that
    /// reads an open database file, and only reading in a read-only session.
    #[allow(clippy::result_large_err)]
    fn dispatch(
        &mut self,
        sql: &str,
        binds: &[Option<String>],
        out: &mut Out<'_>,
    ) -> Result<Done, DbError> {
        let conn = self.lease.connection();
        let Some(statement) = permitted(conn, sql, binds)? else {
            return Ok(done(String::new()));
        };
        // DuckDB says a failed transaction was committed, and keeps nothing of it.
        if statement.control() == Some(Control::End)
            && statement.verb() != "ROLLBACK"
            && statement.verb() != "ABORT"
            && tx::status(conn) == TxStatus::Failed
        {
            batch(conn, "ROLLBACK")?;
            return Ok(done("ROLLBACK".into()));
        }
        // What is not a query may commit, which must not happen while an edit is applied.
        let _pass = match statement.shape() {
            Shape::Query => None,
            _ => Some(GATE.commit(gate::WAIT).ok_or_else(|| {
                error(
                    "55P03",
                    "An edit is being applied to a DuckDB database. Run this again when it has \
                     finished.",
                )
            })?),
        };
        if self.info.read_only {
            let deadline = self.deadline.as_ref();
            // Ending the transaction must not be interrupted: it would be left open.
            let settle = || {
                if let Some(deadline) = deadline {
                    deadline.set(None);
                }
            };
            run_read_only(conn, &statement, settle, || {
                text::run(conn, sql, &statement, binds, out)
            })
        } else {
            text::run(conn, sql, &statement, binds, out)
        }
    }
}

/// What no way of running text gets past: more than one statement, fetching code, or reading an
/// open database file. `None` when there is nothing to run.
#[allow(clippy::result_large_err)]
pub(crate) fn permitted(
    conn: &Connection,
    sql: &str,
    binds: &[Option<String>],
) -> Result<Option<Statement>, DbError> {
    let mut found = statements(sql);
    // DuckDB would run them all.
    if found.len() > 1 {
        return Err(error("42601", "Run one statement at a time."));
    }
    let Some(statement) = found.pop() else {
        return Ok(None);
    };
    if let Some(e) = refused(sql) {
        return Err(e);
    }
    let reached =
        guard::reached_file(conn, sql, &statement, binds).map_err(|e| duck_error(&e, "", 0))?;
    if let Some(file) = reached {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        return Err(error(
            "55006",
            &format!(
                "{name} is a database SaveSlot has open. Reading it as a file would drop \
                 DuckDB's lock, and another program could then write to it. Query its tables \
                 instead, or leave it out of the pattern."
            ),
        ));
    }
    Ok(Some(statement))
}

fn done(tag: String) -> Done {
    Done::Command {
        tag,
        rows_affected: 0,
    }
}

/// Runs a statement of SaveSlot's own.
#[allow(clippy::result_large_err)]
fn batch(conn: &Connection, sql: &str) -> Result<(), DbError> {
    conn.execute_batch(sql).map_err(|e| duck_error(&e, sql, 0))
}

/// Every statement of a read-only session runs in a `READ ONLY` transaction, which DuckDB holds to,
/// for attached databases too. That also covers a database opened read-only.
#[allow(clippy::result_large_err)]
fn run_read_only(
    conn: &Connection,
    statement: &Statement,
    settle: impl FnOnce(),
    run: impl FnOnce() -> Result<Done, DbError>,
) -> Result<Done, DbError> {
    const BEGIN: &str = "BEGIN TRANSACTION READ ONLY";
    // Such a script can end the transaction and go on to write.
    if statement.runs_a_script_from_disk() {
        return Err(error(
            "25006",
            "A read-only session cannot import a database.",
        ));
    }
    match statement.control() {
        Some(Control::Begin) => batch(conn, BEGIN).map(|()| done("BEGIN".into())),
        Some(Control::BeginWriting) => Err(error(
            "25006",
            "This session is read-only: it cannot begin a writing transaction.",
        )),
        Some(Control::End) => run(),
        None if tx::status(conn) != TxStatus::Idle => run(),
        None => {
            batch(conn, BEGIN)?;
            let result = run();
            settle();
            let end = if result.is_ok() { "COMMIT" } else { "ROLLBACK" };
            // The statement may have ended the transaction itself, so there may be none left.
            // A `COMMIT` that failed must not leave one behind.
            if conn.execute_batch(end).is_err() {
                let _ = conn.execute_batch("ROLLBACK");
            }
            result
        }
    }
}

/// The session's settings. Returns DuckDB's version and the current database.
fn set_up(conn: &Connection, database: &str) -> duckdb::Result<(String, String)> {
    conn.execute_batch("SET errors_as_json = true; SET TimeZone = 'UTC'")?;
    let attached: i64 = conn.query_row(
        "SELECT count(*) FROM duckdb_databases() WHERE lower(database_name) = lower(?)",
        params![database],
        |row| row.get(0),
    )?;
    if attached > 0 {
        conn.execute_batch(&format!("USE \"{}\"", database.replace('"', "\"\"")))?;
    }
    conn.query_row(
        "SELECT ltrim(version(), 'v'), current_database()",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
}

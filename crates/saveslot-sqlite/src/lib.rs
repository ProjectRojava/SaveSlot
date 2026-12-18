//! SQLite engine (ADR-018): one [`Engine`] owns one `rusqlite` connection and answers synchronous
//! calls. It has no runtime of its own: `saveslot-pg`'s session actor runs it on a dedicated OS
//! thread, so the UI sees the same `SessionHandle` as for PostgreSQL. Cancel is
//! `sqlite3_interrupt` through [`InterruptHandle`], callable from any thread.
//!
//! Values travel as text like every other engine (ADR-003): blobs as `\x` + hex, numbers as
//! SQLite's own text form. Errors carry a SQLSTATE-like code mapped from SQLite's result code so
//! the rest of SaveSlot (cancel, conflicts, hints) treats them alike.

mod apply;
mod backup;
mod error;
mod introspect;
mod load;
mod model;
mod schema_run;
mod values;

use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use saveslot_core::{
    Cell, ColumnMeta, ConnectErrorKind, ConnectionProfile, CoreError, EngineKind, ExecOptions,
    ExecResult, ResultSet, ServerInfo, SqliteOpenMode, SqliteSettings, StatementOutcome,
    StreamEvent, TlsState, TxStatus,
};

pub use backup::RestoreReport;
pub use error::db_error;
pub use rusqlite::InterruptHandle;
pub use values::{real_text, value_text};

/// How long a statement waits for another connection's lock before failing with `55P03`.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Engine {
    conn: Connection,
    info: ServerInfo,
    /// Set by [`Engine::execute`] while a statement timeout is armed (read by the progress handler).
    deadline: std::sync::Arc<std::sync::Mutex<Option<Instant>>>,
}

impl Engine {
    /// Open the profile's file. Read-only profiles open the file with `SQLITE_OPEN_READONLY`, so
    /// SQLite itself refuses every write; `query_only` is set as well.
    pub fn open(profile: &ConnectionProfile) -> Result<Self, CoreError> {
        let settings = profile
            .sqlite
            .as_ref()
            .ok_or_else(|| CoreError::Invalid("the profile has no SQLite settings".into()))?;
        let read_only = profile.read_only || settings.open_mode == SqliteOpenMode::ReadOnly;
        let conn = open_connection(settings, read_only)?;
        let setup = |sql: &str| {
            conn.execute_batch(sql).map_err(|e| CoreError::Connect {
                kind: ConnectErrorKind::Other,
                details: format!("{sql} failed: {}", error::db_error(&e, sql).message),
            })
        };
        if read_only {
            setup("PRAGMA query_only = ON")?;
        }
        setup(if settings.foreign_keys {
            "PRAGMA foreign_keys = ON"
        } else {
            "PRAGMA foreign_keys = OFF"
        })?;
        if let Some(mode) = settings.journal_mode.pragma_value()
            && !read_only
        {
            setup(&format!("PRAGMA journal_mode = {mode}"))?;
        }
        run_startup_script(&conn, &profile.session.startup_script)?;
        let version = rusqlite::version().to_owned();
        let info = ServerInfo {
            engine: EngineKind::Sqlite,
            capabilities: EngineKind::Sqlite.capabilities(),
            version_string: format!("SQLite {version}"),
            server_version: version,
            current_user: String::new(),
            current_database: "main".into(),
            tls: TlsState::Off,
            read_only,
            mysql: None,
        };
        let deadline = std::sync::Arc::new(std::sync::Mutex::new(None::<Instant>));
        let mut engine = Self {
            conn,
            info,
            deadline,
        };
        engine.install_progress_handler();
        Ok(engine)
    }

    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    /// Interrupts the running statement (from any thread).
    pub fn interrupt_handle(&self) -> InterruptHandle {
        self.conn.get_interrupt_handle()
    }

    pub fn tx_status(&self) -> TxStatus {
        if self.conn.is_autocommit() {
            TxStatus::Idle
        } else {
            TxStatus::InTransaction
        }
    }

    pub fn ping(&self) -> Result<Duration, CoreError> {
        let t = Instant::now();
        self.conn
            .query_row("SELECT 1", [], |_| Ok(()))
            .map_err(|e| CoreError::from(error::db_error(&e, "SELECT 1")))?;
        Ok(t.elapsed())
    }

    /// Statement timeouts: SQLite calls this every few thousand VM steps; past the deadline the
    /// statement stops with `SQLITE_INTERRUPT`.
    fn install_progress_handler(&mut self) {
        let deadline = self.deadline.clone();
        // Only fails for a closed connection, which cannot happen on one just opened.
        let _ = self.conn.progress_handler(
            10_000,
            Some(move || {
                deadline
                    .lock()
                    .map(|d| d.is_some_and(|d| Instant::now() >= d))
                    .unwrap_or(false)
            }),
        );
    }

    /// Run one statement and return at most `max_rows` rows.
    pub fn query(&mut self, sql: &str, max_rows: usize) -> Result<ResultSet, CoreError> {
        self.query_bound(sql, &[], Some(max_rows))
    }

    /// Like [`query`](Self::query), interrupted with `CoreError::Timeout` once `timeout` passes.
    pub fn query_timeout(
        &mut self,
        sql: &str,
        max_rows: usize,
        timeout: Option<Duration>,
    ) -> Result<ResultSet, CoreError> {
        let deadline = timeout.map(|d| Instant::now() + d);
        self.set_deadline(deadline);
        let res = self.query(sql, max_rows);
        self.set_deadline(None);
        match res {
            Err(CoreError::Db(e))
                if e.sqlstate == "57014" && deadline.is_some_and(|d| Instant::now() >= d) =>
            {
                Err(CoreError::Timeout)
            }
            other => other,
        }
    }

    /// Run one statement with `$1`, `$2`, … bound as text.
    pub fn query_params(&mut self, sql: &str, params: &[String]) -> Result<ResultSet, CoreError> {
        let params: Vec<Option<String>> = params.iter().cloned().map(Some).collect();
        self.query_bound(sql, &params, None)
    }

    fn query_bound(
        &mut self,
        sql: &str,
        params: &[Option<String>],
        max_rows: Option<usize>,
    ) -> Result<ResultSet, CoreError> {
        let err = |e: rusqlite::Error| CoreError::from(error::db_error(&e, sql));
        let mut stmt = self.conn.prepare(sql).map_err(err)?;
        bind_named(&mut stmt, params).map_err(err)?;
        let columns = column_meta(&stmt);
        let mut rs = ResultSet {
            columns,
            ..Default::default()
        };
        let n = rs.columns.len();
        let mut rows = stmt.raw_query();
        while let Some(row) = rows.next().map_err(err)? {
            if max_rows.is_some_and(|m| rs.rows.len() >= m) {
                rs.truncated = true;
                break;
            }
            rs.rows.push(read_row(&self.conn, row, n).map_err(err)?);
        }
        Ok(rs)
    }

    /// Run one editor statement: bounded fetch, command tag, transaction status. A statement
    /// timeout interrupts it (`57014` with a timeout message).
    pub fn execute(&mut self, sql: &str, opts: ExecOptions) -> ExecResult {
        self.execute_bound(sql, &[], opts)
    }

    /// [`execute`](Self::execute) with `$1`, `$2`, … bound as text (ADR-029).
    pub fn execute_bound(
        &mut self,
        sql: &str,
        binds: &[Option<String>],
        opts: ExecOptions,
    ) -> ExecResult {
        let started = Instant::now();
        let deadline = opts.statement_timeout.map(|d| started + d);
        self.set_deadline(deadline);
        let mut outcome = self.run_one(sql, binds, opts.max_rows);
        self.set_deadline(None);
        if let StatementOutcome::Error(e) = &mut outcome
            && e.sqlstate == "57014"
            && deadline.is_some_and(|d| Instant::now() >= d)
        {
            e.message = format!(
                "statement timeout: cancelled after {}s",
                opts.statement_timeout.map_or(0, |d| d.as_secs())
            );
        }
        ExecResult {
            outcome,
            elapsed: started.elapsed(),
            notices: vec![],
            tx: self.tx_status(),
        }
    }

    fn set_deadline(&self, d: Option<Instant>) {
        if let Ok(mut g) = self.deadline.lock() {
            *g = d;
        }
    }

    fn run_one(
        &mut self,
        sql: &str,
        binds: &[Option<String>],
        max_rows: Option<usize>,
    ) -> StatementOutcome {
        let err = |e: rusqlite::Error| StatementOutcome::Error(error::db_error(&e, sql));
        let mut stmt = match self.conn.prepare(sql) {
            Ok(s) => s,
            Err(e) => return err(e),
        };
        if let Err(e) = bind_named(&mut stmt, binds) {
            return err(e);
        }
        if stmt.column_count() == 0 {
            if let Err(e) = stmt.raw_execute() {
                return err(e);
            }
            drop(stmt);
            // `changes()` keeps the count of the last DML statement: only report it for DML.
            let first = first_word(sql);
            let affected = if matches!(first.as_str(), "INSERT" | "UPDATE" | "DELETE" | "REPLACE") {
                self.conn.changes()
            } else {
                0
            };
            return StatementOutcome::Command {
                tag: saveslot_core::sql::command_tag(sql, affected),
                rows_affected: affected,
            };
        }
        let columns = column_meta(&stmt);
        let n = columns.len();
        let mut rs = ResultSet {
            columns,
            ..Default::default()
        };
        let mut rows = stmt.raw_query();
        loop {
            match rows.next() {
                Ok(Some(row)) => {
                    if max_rows.is_some_and(|m| rs.rows.len() >= m) {
                        rs.truncated = true;
                        break;
                    }
                    match read_row(&self.conn, row, n) {
                        Ok(r) => rs.rows.push(r),
                        Err(e) => return err(e),
                    }
                }
                Ok(None) => break,
                Err(e) => return err(e),
            }
        }
        StatementOutcome::Rows(std::sync::Arc::new(rs))
    }

    /// Stream a row-returning statement in batches. `emit` returns `false` when the receiver is
    /// gone, which stops the statement; cancel interrupts it (`57014`).
    pub fn stream(
        &mut self,
        sql: &str,
        params: &[String],
        batch_rows: usize,
        emit: &mut dyn FnMut(StreamEvent) -> bool,
    ) {
        let fail = |e: rusqlite::Error| StreamEvent::Failed(error::db_error(&e, sql).into());
        let mut stmt = match self.conn.prepare(sql) {
            Ok(s) => s,
            Err(e) => {
                emit(fail(e));
                return;
            }
        };
        let columns = column_meta(&stmt);
        let n = columns.len();
        if !emit(StreamEvent::Columns(columns)) {
            return;
        }
        let bound: Vec<Option<String>> = params.iter().cloned().map(Some).collect();
        if let Err(e) = bind_named(&mut stmt, &bound) {
            emit(fail(e));
            return;
        }
        let mut rows = stmt.raw_query();
        let mut batch = Vec::with_capacity(batch_rows.min(10_000));
        loop {
            match rows.next() {
                Ok(Some(row)) => match read_row(&self.conn, row, n) {
                    Ok(r) => {
                        batch.push(r);
                        if batch.len() >= batch_rows.max(1)
                            && !emit(StreamEvent::Rows(std::mem::take(&mut batch)))
                        {
                            return;
                        }
                    }
                    Err(e) => {
                        emit(fail(e));
                        return;
                    }
                },
                Ok(None) => break,
                Err(e) => {
                    emit(fail(e));
                    return;
                }
            }
        }
        if !batch.is_empty() && !emit(StreamEvent::Rows(batch)) {
            return;
        }
        emit(StreamEvent::Done);
    }

    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }
}

fn open_connection(settings: &SqliteSettings, read_only: bool) -> Result<Connection, CoreError> {
    // No `SQLITE_OPEN_URI`: a path is a path, never `file:…?mode=` options.
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
    } else if settings.open_mode == SqliteOpenMode::Create {
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX
    };
    if settings.open_mode != SqliteOpenMode::Create && !settings.path.is_file() {
        return Err(CoreError::Connect {
            kind: ConnectErrorKind::DatabaseNotFound,
            details: format!("database file not found: {}", settings.path.display()),
        });
    }
    let conn =
        Connection::open_with_flags(&settings.path, flags).map_err(|e| CoreError::Connect {
            kind: ConnectErrorKind::Other,
            details: format!(
                "could not open {}: {}",
                settings.path.display(),
                error::db_error(&e, "").message
            ),
        })?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(|e| CoreError::Invalid(e.to_string()))?;
    // Opening never reads the file: check now that it is a database, not at the first query.
    conn.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))
        .map_err(|e| CoreError::Connect {
            kind: ConnectErrorKind::Other,
            details: format!(
                "{} is not a usable SQLite database: {}",
                settings.path.display(),
                error::db_error(&e, "").message
            ),
        })?;
    Ok(conn)
}

/// The profile's startup script, statement by statement; a failure names the line.
fn run_startup_script(conn: &Connection, script: &str) -> Result<(), CoreError> {
    for span in saveslot_core::sql::split(script) {
        let text = span.text(script);
        if let Err(e) = conn.execute_batch(text) {
            let line = script[..span.byte_range.start].matches('\n').count() + 1;
            return Err(CoreError::Connect {
                kind: ConnectErrorKind::Other,
                details: format!(
                    "the startup script failed at line {line}: {}",
                    error::db_error(&e, text).message
                ),
            });
        }
    }
    Ok(())
}

fn first_word(sql: &str) -> String {
    saveslot_core::sql::command_tag(sql, 0)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_owned()
}

/// Bind `$1`, `$2`, … by name, so the order in which they appear in the text does not matter.
pub(crate) fn bind_named(
    stmt: &mut rusqlite::Statement<'_>,
    params: &[Option<String>],
) -> rusqlite::Result<()> {
    for (i, p) in params.iter().enumerate() {
        if let Some(idx) = stmt.parameter_index(&format!("${}", i + 1))? {
            stmt.raw_bind_parameter(idx, p)?;
        }
    }
    Ok(())
}

pub(crate) fn column_meta(stmt: &rusqlite::Statement<'_>) -> Vec<ColumnMeta> {
    stmt.columns()
        .zip(stmt.columns_with_metadata())
        .map(|(c, m)| ColumnMeta {
            name: c.name().to_owned(),
            type_oid: 0,
            type_name: c.decl_type().map(str::to_owned),
            // The table column behind the value (Phase 12j); `None` for expressions.
            origin: match (m.database_name(), m.table_name(), m.origin_name()) {
                (Some(schema), Some(table), Some(column)) => {
                    Some(saveslot_core::ColumnOrigin::Named {
                        schema: schema.to_owned(),
                        table: table.to_owned(),
                        column: column.to_owned(),
                    })
                }
                _ => None,
            },
        })
        .collect()
}

pub(crate) fn read_row(
    conn: &Connection,
    row: &rusqlite::Row<'_>,
    n: usize,
) -> rusqlite::Result<Vec<Cell>> {
    (0..n)
        .map(|i| row.get_ref(i).map(|v| value_text(conn, v)))
        .collect()
}

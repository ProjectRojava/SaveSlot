//! One session on one connection, shaped like `saveslot_sqlite::Engine` (ADR-109 §2).

use std::sync::Arc;
use std::time::{Duration, Instant};

use duckdb::{Connection, InterruptHandle, params};
use saveslot_core::duckdb::{Control, Statement, db_error, statements};
use saveslot_core::{
    ConnectErrorKind, ConnectionProfile, CoreError, DuckDbOpenMode, EngineKind, ServerInfo,
    TlsState, TxStatus,
};

use crate::config::{error, refused};
use crate::guard;
use crate::registry::{self, Lease};
use crate::tx;

pub struct Engine {
    lease: Lease,
    info: ServerInfo,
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
        let mut engine = Self { lease, info };
        let script = &profile.session.startup_script;
        for statement in statements(script) {
            let Some(text) = script.get(statement.range.clone()) else {
                continue;
            };
            if let Err(e) = engine.run(text) {
                let before = script.get(..statement.range.start).unwrap_or_default();
                let line = before.matches('\n').count() + 1;
                let said = match e {
                    CoreError::Db(e) => e.message,
                    other => other.to_string(),
                };
                return Err(failed(format!(
                    "the startup script failed at line {line}: {said}"
                )));
            }
        }
        Ok(engine)
    }

    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    /// Interrupts the running statement, from any thread.
    pub fn interrupt_handle(&self) -> Arc<InterruptHandle> {
        self.lease.connection().interrupt_handle()
    }

    pub fn ping(&self) -> Result<Duration, CoreError> {
        let started = Instant::now();
        let conn = self.lease.connection();
        match conn.execute_batch("SELECT 1") {
            // A spoilt transaction answers with its error: the session is there all the same.
            Err(e) if tx::status(conn) != TxStatus::Failed => Err(duck_error(&e, "SELECT 1")),
            _ => Ok(started.elapsed()),
        }
    }

    /// Runs one statement and drops what it returns.
    pub fn run(&mut self, sql: &str) -> Result<(), CoreError> {
        let found = statements(sql);
        let statement = match found.as_slice() {
            [] => return Ok(()),
            [statement] => statement,
            // DuckDB would run them all.
            _ => return Err(refusal("42601", "Run one statement at a time.")),
        };
        if let Some(e) = refused(sql) {
            return Err(e.into());
        }
        let conn = self.lease.connection();
        if let Some(file) = guard::reached_file(conn, sql, statement) {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            return Err(refusal(
                "55006",
                &format!(
                    "{name} is a database SaveSlot has open. Reading it as a file would drop \
                     DuckDB's lock, and another program could then write to it. Query its tables \
                     instead, or leave it out of the pattern."
                ),
            ));
        }
        let run = |text: &str| conn.execute_batch(text).map_err(|e| duck_error(&e, text));
        if self.info.read_only {
            run_read_only(conn, statement, sql, run)
        } else {
            run(sql)
        }
    }
}

/// Every statement of a read-only session runs in a `READ ONLY` transaction, which DuckDB holds to,
/// for attached databases too. That also covers a database opened read-only.
fn run_read_only(
    conn: &Connection,
    statement: &Statement,
    sql: &str,
    run: impl Fn(&str) -> Result<(), CoreError>,
) -> Result<(), CoreError> {
    const BEGIN: &str = "BEGIN TRANSACTION READ ONLY";
    // Such a script can end the transaction and go on to write.
    if statement.runs_a_script_from_disk() {
        return Err(refusal(
            "25006",
            "A read-only session cannot import a database.",
        ));
    }
    match statement.control() {
        Some(Control::Begin) => run(BEGIN),
        Some(Control::BeginWriting) => Err(refusal(
            "25006",
            "This session is read-only: it cannot begin a writing transaction.",
        )),
        Some(Control::End) => run(sql),
        None if tx::status(conn) != TxStatus::Idle => run(sql),
        None => {
            run(BEGIN)?;
            let result = run(sql);
            let end = if result.is_ok() { "COMMIT" } else { "ROLLBACK" };
            // The statement may have ended the transaction itself, so there may be none left.
            // A `COMMIT` that was interrupted must not leave one behind.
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

fn duck_error(e: &duckdb::Error, sql: &str) -> CoreError {
    let said = match e {
        duckdb::Error::DuckDBFailure(_, Some(said)) => said.clone(),
        other => other.to_string(),
    };
    db_error(&said, sql, 0).into()
}

fn refusal(sqlstate: &str, message: &str) -> CoreError {
    error(sqlstate, message).into()
}

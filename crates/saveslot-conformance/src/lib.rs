//! Driver conformance suite (phase 10.3). Every engine runs the same tests (`tests/`) through the
//! [`SessionHandle`] the app uses, so an engine cannot quietly diverge from the others.
//!
//! Targets: SQLite on a temporary file (always runs), PostgreSQL and CockroachDB when
//! `SAVESLOT_TEST_PG_URL` / `SAVESLOT_TEST_CRDB_URL` are set (skipped with a message otherwise).
//! An engine-specific skip inside a test states its reason where it happens.
//!
//! This crate is test support only: nothing in the app depends on it.

use std::sync::Arc;
use std::time::Duration;

use saveslot_core::{
    ConnectionProfile, CoreError, EngineKind, ExecOptions, ExecResult, Secret, SqliteOpenMode,
    SqliteSettings, StatementOutcome, TlsMode, dialect_for,
};
use saveslot_pg::{DriverRuntime, SessionHandle};

/// One engine to run the suite against.
pub struct Target {
    pub engine: EngineKind,
    pub profile: ConnectionProfile,
    pub password: Option<Secret>,
    pub rt: Arc<DriverRuntime>,
    /// Keeps the SQLite file alive for the target's lifetime.
    _dir: Option<tempfile::TempDir>,
}

/// Every engine available here: SQLite always, the servers when their URL is set.
pub fn targets() -> Vec<Target> {
    let rt = Arc::new(DriverRuntime::new(2).expect("the test runtime starts"));
    let mut out = vec![sqlite_target(rt.clone())];
    for (var, engine) in [
        ("SAVESLOT_TEST_PG_URL", EngineKind::Postgres),
        ("SAVESLOT_TEST_CRDB_URL", EngineKind::Cockroach),
    ] {
        match std::env::var(var) {
            Ok(url) if !url.is_empty() => {
                let (mut profile, pw) =
                    ConnectionProfile::from_url(&url).expect("the test URL parses");
                profile.name = format!("conformance {}", engine.display_name());
                if profile.tls.mode != TlsMode::Disable {
                    profile.tls.mode = TlsMode::Prefer;
                }
                out.push(Target {
                    engine,
                    profile,
                    password: pw.map(Secret::new),
                    rt: rt.clone(),
                    _dir: None,
                });
            }
            _ => eprintln!(
                "SKIP {}: {var} is not set (run `just db-up` and export it)",
                engine.display_name()
            ),
        }
    }
    out
}

fn sqlite_target(rt: Arc<DriverRuntime>) -> Target {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut settings = SqliteSettings::new(dir.path().join("conformance.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    Target {
        engine: EngineKind::Sqlite,
        profile: ConnectionProfile::sqlite("conformance SQLite", settings),
        password: None,
        rt,
        _dir: Some(dir),
    }
}

impl Target {
    pub fn name(&self) -> &'static str {
        self.engine.display_name()
    }

    pub fn connect(&self) -> SessionHandle {
        self.try_connect(&self.profile)
            .unwrap_or_else(|e| panic!("{}: connect failed: {e}", self.name()))
    }

    /// A second session on the same database with the profile marked read-only.
    pub fn connect_read_only(&self) -> SessionHandle {
        let mut p = self.profile.clone();
        p.read_only = true;
        if let Some(s) = p.sqlite.as_mut() {
            s.open_mode = SqliteOpenMode::ReadOnly;
        }
        self.try_connect(&p)
            .unwrap_or_else(|e| panic!("{}: read-only connect failed: {e}", self.name()))
    }

    fn try_connect(&self, p: &ConnectionProfile) -> Result<SessionHandle, CoreError> {
        block_on(SessionHandle::connect(&self.rt, p, self.password.clone()))
    }

    pub fn database(&self) -> &str {
        &self.profile.database
    }

    pub fn schema(&self) -> &'static str {
        dialect_for(self.engine).default_schema()
    }

    /// A statement that runs until it is cancelled.
    pub fn endless_query(&self) -> &'static str {
        match self.engine {
            EngineKind::Sqlite => {
                "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c"
            }
            _ => "SELECT pg_sleep(60)",
        }
    }

    /// `table` with three rows: `(1, 'a', 10)`, `(2, 'b', 20)`, `(3, 'c', NULL)`.
    pub fn create_fixture(&self, s: &SessionHandle, table: &str) {
        for sql in [
            format!("DROP TABLE IF EXISTS {table}"),
            format!(
                "CREATE TABLE {table} (id INTEGER PRIMARY KEY, name TEXT NOT NULL, qty INTEGER)"
            ),
            format!("INSERT INTO {table} VALUES (1, 'a', 10), (2, 'b', 20), (3, 'c', NULL)"),
        ] {
            ok(self, &exec(s, &sql), &sql);
        }
    }

    /// The type fixture (Phase 13): one column per common type, `id` the primary key, and four
    /// rows: ordinary values, values that need escaping in every format (quotes, line breaks,
    /// `<`, `&`, `|`, non-ASCII), edge values (negative, zero, very long numeric), and all NULL.
    /// Column types are each engine's own spelling of the same logical type.
    pub fn create_type_fixture(&self, s: &SessionHandle, table: &str) {
        let (bytes, json, uuid, tstz) = match self.engine {
            EngineKind::Sqlite => ("BLOB", "TEXT", "TEXT", "TEXT"),
            _ => ("BYTEA", "JSONB", "UUID", "TIMESTAMPTZ"),
        };
        let blob = |hex: &str| match self.engine {
            EngineKind::Sqlite => format!("X'{hex}'"),
            _ => format!("'\\x{hex}'"),
        };
        let (true_, false_) = match self.engine {
            EngineKind::Sqlite => ("1", "0"),
            _ => ("TRUE", "FALSE"),
        };
        let rows = [
            format!(
                "(1, {true_}, 42, 12.50, 1.5, 'plain', DATE '2026-01-31', \
                 TIMESTAMP '2026-01-31 12:34:56', '2026-01-31 12:34:56+00', {}, \
                 '{{\"a\": 1}}', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11')",
                blob("00ff10")
            ),
            format!(
                "(2, {false_}, -7, -0.001, -2.25, 'it''s \"quoted\" <b>&amp; | x\nline2 caf\u{e9}', \
                 DATE '1999-12-31', TIMESTAMP '1999-12-31 23:59:59', '1999-12-31 23:59:59+00', {}, \
                 '[1, \"two\", null]', '00000000-0000-0000-0000-000000000000')",
                blob("")
            ),
            "(3, NULL, 0, 123456789012345678901234567890.123, 0, '', NULL, NULL, NULL, NULL, \
             NULL, NULL)"
                .to_owned(),
            "(4, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL)".to_owned(),
        ];
        let (date, ts) = match self.engine {
            EngineKind::Sqlite => ("TEXT", "TEXT"),
            _ => ("DATE", "TIMESTAMP"),
        };
        let mut insert = format!("INSERT INTO {table} VALUES {}", rows.join(", "));
        if self.engine == EngineKind::Sqlite {
            // SQLite has no DATE/TIMESTAMP literals: the strings stay text, as SQLite stores them.
            insert = insert.replace("DATE '", "'").replace("TIMESTAMP '", "'");
        }
        for sql in [
            format!("DROP TABLE IF EXISTS {table}"),
            format!(
                "CREATE TABLE {table} (id INTEGER PRIMARY KEY, b BOOLEAN, i BIGINT, \
                 n NUMERIC, f DOUBLE PRECISION, t TEXT, d {date}, ts {ts}, tstz {tstz}, \
                 by {bytes}, j {json}, u {uuid})"
            ),
            insert,
        ] {
            ok(self, &exec(s, &sql), &sql);
        }
    }

    pub fn drop_table(&self, s: &SessionHandle, table: &str) {
        let sql = format!("DROP TABLE IF EXISTS {table}");
        ok(self, &exec(s, &sql), &sql);
    }
}

pub fn exec(s: &SessionHandle, sql: &str) -> ExecResult {
    block_on(s.execute(sql, ExecOptions::default())).expect("the session is open")
}

/// Panics with the engine, statement and server message when `r` failed.
pub fn ok(t: &Target, r: &ExecResult, sql: &str) {
    if let StatementOutcome::Error(e) = &r.outcome {
        panic!(
            "{}: `{sql}` failed: {} ({})",
            t.name(),
            e.message,
            e.sqlstate
        );
    }
}

/// Poll `fut` on the calling thread without any runtime: the handle's futures are
/// executor-agnostic, as the UI relies on.
pub fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park_timeout(Duration::from_millis(50));
    }
}

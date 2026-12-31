//! Driver conformance suite (phase 10.3). Every engine runs the same tests (`tests/`) through the
//! [`SessionHandle`] the app uses, so an engine cannot quietly diverge from the others.
//!
//! Targets: SQLite and DuckDB on temporary files (always run), PostgreSQL, CockroachDB, MySQL and MariaDB
//! when `SAVESLOT_TEST_PG_URL` / `SAVESLOT_TEST_CRDB_URL` / `SAVESLOT_TEST_MYSQL_URL` /
//! `SAVESLOT_TEST_MARIADB_URL` are set (skipped with a message otherwise).
//! An engine-specific skip states its reason where it happens: [`targets_skipping`] names the
//! engines a test cannot run on yet and the subphase that delivers them.
//!
//! This crate is test support only: nothing in the app depends on it.

use std::sync::Arc;
use std::time::Duration;

use saveslot_core::{
    ConnectionProfile, CoreError, DuckDbOpenMode, DuckDbSettings, EngineKind, ExecOptions,
    ExecResult, Secret, SqliteOpenMode, SqliteSettings, StatementOutcome, TlsMode, dialect_for,
};
use saveslot_pg::{DriverRuntime, SessionHandle};

/// One engine to run the suite against.
pub struct Target {
    pub engine: EngineKind,
    pub profile: ConnectionProfile,
    pub password: Option<Secret>,
    pub rt: Arc<DriverRuntime>,
    /// Keeps an embedded engine's file alive for the target's lifetime.
    _dir: Option<tempfile::TempDir>,
}

/// Every engine available here: SQLite and DuckDB always, the servers when their URL is set.
pub fn targets() -> Vec<Target> {
    let rt = Arc::new(DriverRuntime::new(2).expect("the test runtime starts"));
    let mut out = vec![sqlite_target(rt.clone()), duckdb_target(rt.clone())];
    for (var, engine) in [
        ("SAVESLOT_TEST_PG_URL", EngineKind::Postgres),
        ("SAVESLOT_TEST_CRDB_URL", EngineKind::Cockroach),
        ("SAVESLOT_TEST_MYSQL_URL", EngineKind::MySql),
        ("SAVESLOT_TEST_MARIADB_URL", EngineKind::MariaDb),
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

/// Why the tests that write a schema change as SQL skip DuckDB.
pub const DUCKDB_DDL: &str = "writing DuckDB's structure as SQL arrives in DuckDB plan 5";

/// Why the tests that load rows skip DuckDB as the database loaded into.
pub const DUCKDB_LOADS: &str = "loading into DuckDB arrives in DuckDB plan 2";

/// MySQL and MariaDB: for a test whose subject they do not support yet.
pub const MYSQL_FAMILY: [EngineKind; 2] = [EngineKind::MySql, EngineKind::MariaDb];

/// [`targets`] without `skipped`, each printing `SKIP <engine>: <reason>`. The reason names the
/// subphase that delivers the feature (`introspection arrives in 16d`), so no skip is silent.
pub fn targets_skipping(skipped: &[EngineKind], reason: &str) -> Vec<Target> {
    targets()
        .into_iter()
        .filter(|t| {
            let skip = skipped.contains(&t.engine);
            if skip {
                eprintln!("SKIP {}: {reason}", t.name());
            }
            !skip
        })
        .collect()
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

fn duckdb_target(rt: Arc<DriverRuntime>) -> Target {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut settings = DuckDbSettings::new(dir.path().join("conformance.duckdb"));
    settings.open_mode = DuckDbOpenMode::Create;
    Target {
        engine: EngineKind::DuckDb,
        profile: ConnectionProfile::duckdb("conformance DuckDB", settings),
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
        // Next to the writing session, which has the database open: only the session is read-only.
        if let Some(s) = p.duckdb.as_mut() {
            s.open_mode = DuckDbOpenMode::ReadWrite;
        }
        self.try_connect(&p)
            .unwrap_or_else(|e| panic!("{}: read-only connect failed: {e}", self.name()))
    }

    fn try_connect(&self, p: &ConnectionProfile) -> Result<SessionHandle, CoreError> {
        block_on(SessionHandle::connect(&self.rt, p, self.password.clone()))
    }

    /// MySQL and MariaDB: a database of its own for a test that creates and drops objects freely,
    /// and a session in it. The test user may not create databases, so the server's root account
    /// (password `root`, as `dev/docker-compose.yml` sets) makes it and grants the test user the
    /// rights on it alone. [`Target::drop_private_database`] removes it.
    pub fn create_private_database(&self, name: &str) -> SessionHandle {
        assert!(
            name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "a plain database name"
        );
        let root = self.root_session();
        let user = &self.profile.user;
        for sql in [
            format!("DROP DATABASE IF EXISTS {name}"),
            format!("CREATE DATABASE {name}"),
            format!("GRANT ALL ON {name}.* TO '{user}'@'%'"),
        ] {
            ok(self, &exec(&root, &sql), &sql);
        }
        let mut p = self.profile.clone();
        p.database = name.to_owned();
        self.try_connect(&p)
            .unwrap_or_else(|e| panic!("{}: connect to {name} failed: {e}", self.name()))
    }

    pub fn drop_private_database(&self, name: &str) {
        let root = self.root_session();
        let user = &self.profile.user;
        for sql in [
            format!("DROP DATABASE IF EXISTS {name}"),
            format!("REVOKE ALL ON {name}.* FROM '{user}'@'%'"),
        ] {
            // The revoke fails when the grant is already gone; the database is what matters.
            let _ = exec(&root, &sql);
        }
    }

    /// MySQL and MariaDB: a session as the server's root account, for setting up what the test
    /// user may not.
    pub fn root_session(&self) -> SessionHandle {
        let mut p = self.profile.clone();
        p.user = "root".into();
        block_on(SessionHandle::connect(
            &self.rt,
            &p,
            Some(Secret::new("root")),
        ))
        .unwrap_or_else(|e| panic!("{}: the root login failed: {e}", self.name()))
    }

    pub fn database(&self) -> &str {
        &self.profile.database
    }

    /// The schema tests work in: the dialect's default, or for MySQL and MariaDB (where a
    /// database is a schema) the database the profile names.
    pub fn schema(&self) -> &str {
        if MYSQL_FAMILY.contains(&self.engine) {
            &self.profile.database
        } else {
            dialect_for(self.engine).default_schema()
        }
    }

    /// A statement that runs until it is cancelled.
    pub fn endless_query(&self) -> &'static str {
        match self.engine {
            EngineKind::Sqlite => {
                "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c"
            }
            // `SLEEP` answers 1 when it is killed instead of failing, so a join that never ends
            // is used: the server stops it with error 1317.
            EngineKind::MySql | EngineKind::MariaDb => {
                "SELECT COUNT(*) FROM information_schema.columns a, information_schema.columns b, \
                 information_schema.columns c"
            }
            EngineKind::DuckDb => "SELECT count(*) FROM range(1000000000000)",
            _ => "SELECT pg_sleep(60)",
        }
    }

    /// `1..=n` (at most 100 000) as a query of one column, `g`, in the engine's own syntax.
    pub fn series(&self, n: usize) -> String {
        match self.engine {
            EngineKind::Sqlite => format!(
                "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < {n}) \
                 SELECT x AS g FROM c"
            ),
            // No `generate_series`, and a recursive CTE stops at 1000 iterations on MySQL: five
            // digits make the numbers.
            EngineKind::MySql | EngineKind::MariaDb => {
                let digit = "(SELECT 0 AS d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL \
                             SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 \
                             UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9)";
                format!(
                    "SELECT g FROM (SELECT a.d + 10 * b.d + 100 * c.d + 1000 * e.d + 10000 * f.d + 1 \
                     AS g FROM {digit} a, {digit} b, {digit} c, {digit} e, {digit} f) s WHERE g <= {n}"
                )
            }
            EngineKind::DuckDb => format!("SELECT g FROM range(1, {n} + 1) t(g)"),
            _ => format!("SELECT generate_series(1, {n}) AS g"),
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
        if MYSQL_FAMILY.contains(&self.engine) {
            return self.create_mysql_type_fixture(s, table);
        }
        let (bytes, json, uuid, tstz) = match self.engine {
            EngineKind::Sqlite => ("BLOB", "TEXT", "TEXT", "TEXT"),
            EngineKind::DuckDb => ("BYTEA", "JSON", "UUID", "TIMESTAMPTZ"),
            _ => ("BYTEA", "JSONB", "UUID", "TIMESTAMPTZ"),
        };
        // DuckDB's plain `NUMERIC` holds 18 digits.
        let numeric = match self.engine {
            EngineKind::DuckDb => "DECIMAL(38,3)",
            _ => "NUMERIC",
        };
        // `by` is a reserved word in DuckDB.
        let by = match self.engine {
            EngineKind::DuckDb => "\"by\"",
            _ => "by",
        };
        let blob = |hex: &str| match self.engine {
            EngineKind::Sqlite => format!("X'{hex}'"),
            EngineKind::DuckDb => format!("unhex('{hex}')"),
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
                 n {numeric}, f DOUBLE PRECISION, t TEXT, d {date}, ts {ts}, tstz {tstz}, \
                 {by} {bytes}, j {json}, u {uuid})"
            ),
            insert,
        ] {
            ok(self, &exec(s, &sql), &sql);
        }
    }

    /// The same rows in MySQL's and MariaDB's types. `by` is a reserved word there, and neither
    /// server has a zoned literal both accept (sessions run in UTC).
    fn create_mysql_type_fixture(&self, s: &SessionHandle, table: &str) {
        let uuid = match self.engine {
            EngineKind::MariaDb => "UUID",
            _ => "CHAR(36)",
        };
        let rows = [
            "(1, TRUE, 42, 12.50, 1.5, 'plain', DATE '2026-01-31', \
             TIMESTAMP '2026-01-31 12:34:56', '2026-01-31 12:34:56', X'00ff10', '{\"a\": 1}', \
             'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11')",
            "(2, FALSE, -7, -0.001, -2.25, 'it''s \"quoted\" <b>&amp; | x\nline2 caf\u{e9}', \
             DATE '1999-12-31', TIMESTAMP '1999-12-31 23:59:59', '1999-12-31 23:59:59', X'', \
             '[1, \"two\", null]', '00000000-0000-0000-0000-000000000000')",
            "(3, NULL, 0, 123456789012345678901234567890.123, 0, '', NULL, NULL, NULL, NULL, \
             NULL, NULL)",
            "(4, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
        ];
        for sql in [
            format!("DROP TABLE IF EXISTS {table}"),
            format!(
                "CREATE TABLE {table} (id INTEGER PRIMARY KEY, b BOOLEAN, i BIGINT, \
                 n DECIMAL(40,3), f DOUBLE, t TEXT, d DATE, ts DATETIME, tstz TIMESTAMP NULL, \
                 `by` VARBINARY(64), j JSON, u {uuid})"
            ),
            format!("INSERT INTO {table} VALUES {}", rows.join(", ")),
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

/// Memory this process has in use, in MB. 0 on Windows, where nothing here can tell.
pub fn rss_mb() -> f64 {
    let ps = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output();
    ps.ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<f64>()
                .ok()
        })
        .map_or(0.0, |kb| kb / 1024.0)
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

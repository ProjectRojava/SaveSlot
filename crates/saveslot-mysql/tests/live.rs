//! Live tests against the dev servers (`dev/mysql/README.md`). Each reads the URLs from
//! `SAVESLOT_TEST_MYSQL_URL` and `SAVESLOT_TEST_MARIADB_URL` and skips itself when they are unset.
//! One test at a time: the memory and cancel tests measure the whole process.

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use saveslot_core::{
    Capabilities, ConnectionProfile, EngineKind, MySqlFlavor, Secret, dialect_for_server,
    error_position,
};
use saveslot_mysql::{Connection, MySqlError, Outcome, kill_query};
use tokio::sync::Mutex;

static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

struct Target {
    var: &'static str,
    url: String,
    flavor: MySqlFlavor,
}

fn targets() -> Vec<Target> {
    [
        ("SAVESLOT_TEST_MYSQL_URL", MySqlFlavor::MySql),
        ("SAVESLOT_TEST_MARIADB_URL", MySqlFlavor::MariaDb),
    ]
    .into_iter()
    .filter_map(|(var, flavor)| {
        let url = std::env::var(var).ok().filter(|u| !u.is_empty());
        if url.is_none() {
            eprintln!("SKIP {var} is not set");
        }
        url.map(|url| Target { var, url, flavor })
    })
    .collect()
}

fn parse(url: &str) -> (ConnectionProfile, Option<Secret>) {
    let (profile, password) = ConnectionProfile::from_url(url).expect("test URL parses");
    (profile, password.map(Secret::new))
}

async fn open(url: &str) -> (Connection, ConnectionProfile, Option<Secret>) {
    let (profile, password) = parse(url);
    let conn = Connection::connect(&profile, password.clone())
        .await
        .expect("connect");
    (conn, profile, password)
}

async fn run(conn: &mut Connection, sql: &str) {
    conn.query(sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}

#[tokio::test]
async fn connect_reports_flavor_and_sql_mode() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (conn, ..) = open(&t.url).await;
        let info = conn.info();
        let mysql = info
            .mysql
            .as_ref()
            .expect("a MySQL-family session carries MySqlServerInfo");
        assert_eq!(mysql.flavor, t.flavor, "{}", t.var);
        assert!(
            !mysql.sql_mode.is_empty(),
            "{}: the session reports its sql_mode",
            t.var
        );
        assert!(!mysql.character_set_server.is_empty(), "{}", t.var);
        let want = match t.flavor {
            MySqlFlavor::MySql => EngineKind::MySql,
            MySqlFlavor::MariaDb => EngineKind::MariaDb,
        };
        assert_eq!(info.engine, want);
        assert!(
            info.capabilities
                .contains(Capabilities::NETWORK | Capabilities::SERVER_CANCEL)
        );
        assert!(conn.connection_id() > 0);
        assert!(
            !info.server_version.is_empty()
                && info
                    .server_version
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
        );
    }
}

#[tokio::test]
async fn a_mysql_scheme_url_to_a_mariadb_server_reports_mariadb() {
    let _one = ONE_AT_A_TIME.lock().await;
    let Some(t) = targets()
        .into_iter()
        .find(|t| t.flavor == MySqlFlavor::MariaDb)
    else {
        return;
    };
    let url = t.url.replacen("mariadb://", "mysql://", 1);
    let (profile, _) = parse(&url);
    assert_eq!(profile.engine, EngineKind::MySql, "the URL says MySQL");
    let (conn, ..) = open(&url).await;
    assert_eq!(
        conn.info().engine,
        EngineKind::MariaDb,
        "the server says MariaDB"
    );
    assert!(conn.info().capabilities.contains(Capabilities::RETURNING));
}

#[tokio::test]
async fn read_only_profile_refuses_a_write_before_it_runs() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut writer, mut profile, password) = open(&t.url).await;
        run(&mut writer, "DROP TABLE IF EXISTS phase16_ro_write").await;
        run(&mut writer, "CREATE TABLE phase16_ro_write (id INT)").await;
        profile.read_only = true;
        let mut ro = Connection::connect(&profile, password)
            .await
            .expect("connect read-only");
        let err = ro
            .query("INSERT INTO phase16_ro_write VALUES (1)")
            .await
            .expect_err("refused");
        assert_eq!(err.code(), Some(1792), "{}: {err}", t.var);
        let sets = writer
            .query("SELECT COUNT(*) FROM phase16_ro_write")
            .await
            .expect("count");
        assert_eq!(
            sets[0].rows[0][0].as_deref(),
            Some("0"),
            "{}: nothing was written",
            t.var
        );
        run(&mut writer, "DROP TABLE phase16_ro_write").await;
    }
}

#[tokio::test]
async fn multi_statement_returns_every_result_set() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        let sets = conn
            .query("SELECT 1 AS a; DO 0; SELECT 'x', 'y'")
            .await
            .expect("run");
        assert_eq!(sets.len(), 3, "{}: {sets:?}", t.var);
        assert_eq!(sets[0].rows, vec![vec![Some("1".to_owned())]]);
        assert!(
            sets[1].columns.is_empty() && sets[1].rows.is_empty(),
            "DO returns no rows"
        );
        assert_eq!(
            sets[2].rows,
            vec![vec![Some("x".to_owned()), Some("y".to_owned())]]
        );
    }
}

#[tokio::test]
async fn column_origin_names_table_and_column() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        run(&mut conn, "DROP TABLE IF EXISTS phase16_origin").await;
        run(&mut conn, "CREATE TABLE phase16_origin (a INT)").await;
        let sets = conn
            .query("SELECT a AS renamed, a + 1 AS computed FROM phase16_origin")
            .await
            .expect("select");
        let cols = &sets[0].columns;
        assert_eq!(cols[0].name, "renamed");
        assert_eq!(
            cols[0].origin,
            Some(("phase16_origin".to_owned(), "a".to_owned())),
            "{}",
            t.var
        );
        assert_eq!(
            cols[1].origin, None,
            "{}: an expression has no origin",
            t.var
        );
        run(&mut conn, "DROP TABLE phase16_origin").await;
    }
}

#[tokio::test]
async fn an_update_that_changes_nothing_still_reports_the_matched_row() {
    // The optimistic edit check counts matched rows: a row rewritten with an equal value must not
    // look like a conflict (CLIENT_FOUND_ROWS).
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        run(&mut conn, "DROP TABLE IF EXISTS phase16_found_rows").await;
        run(
            &mut conn,
            "CREATE TABLE phase16_found_rows (id INT PRIMARY KEY, v INT)",
        )
        .await;
        run(&mut conn, "INSERT INTO phase16_found_rows VALUES (1, 7)").await;
        let sets = conn
            .query("UPDATE phase16_found_rows SET v = 7 WHERE id = 1")
            .await
            .expect("update");
        assert_eq!(sets[0].affected_rows, 1, "{}", t.var);
        run(&mut conn, "DROP TABLE phase16_found_rows").await;
    }
}

#[tokio::test]
async fn values_arrive_as_exact_text() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        run(&mut conn, "DROP TABLE IF EXISTS phase16_text").await;
        run(
            &mut conn,
            "CREATE TABLE phase16_text (u BIGINT UNSIGNED, d DECIMAL(65,30), b BIT(64), t TIME(3), s VARCHAR(20) CHARACTER SET utf8mb4, v VARBINARY(4), f FLOAT)",
        )
        .await;
        run(&mut conn, "SET SESSION sql_mode = ''").await;
        run(
            &mut conn,
            "INSERT INTO phase16_text VALUES (18446744073709551615, 12345678901234567890123456789012345.123456789012345678901234567890, b'1111111111111111111111111111111111111111111111111111111111111111', '-838:59:59.000', '😀é中', X'00FF', 16777216)",
        )
        .await;
        let sets = conn
            .query("SELECT * FROM phase16_text")
            .await
            .expect("select");
        let row: Vec<&str> = sets[0].rows[0]
            .iter()
            .map(|v| v.as_deref().expect("not null"))
            .collect();
        assert_eq!(row[0], "18446744073709551615", "{}", t.var);
        assert_eq!(
            row[1], "12345678901234567890123456789012345.123456789012345678901234567890",
            "{}",
            t.var
        );
        assert_eq!(row[2], "18446744073709551615", "{}: BIT(64)", t.var);
        assert_eq!(row[3], "-838:59:59.000", "{}", t.var);
        assert_eq!(row[4], "😀é中", "{}", t.var);
        assert_eq!(row[5], "\\x00ff", "{}", t.var);
        run(&mut conn, "DROP TABLE phase16_text").await;
    }
}

/// Peak resident memory of this process in KiB, after resetting the high-water mark.
fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmHWM:"))
                .and_then(|v| v.split_whitespace().next().and_then(|n| n.parse().ok()))
        })
        .unwrap_or(0)
}

fn reset_peak() {
    // Writing 5 resets the peak (`VmHWM`) to the current size; Linux only.
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

#[tokio::test]
async fn stream_one_million_rows_stays_bounded() {
    if !cfg!(target_os = "linux") {
        eprintln!("SKIP the memory measurement reads /proc");
        return;
    }
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        run(&mut conn, "DROP TABLE IF EXISTS phase16_stream_big").await;
        run(
            &mut conn,
            "CREATE TABLE phase16_stream_big (id INT PRIMARY KEY, pad VARCHAR(100))",
        )
        .await;
        // MySQL and MariaDB name the recursion limit differently; each ignores the other's.
        let _ = conn
            .query("SET SESSION cte_max_recursion_depth = 2000000")
            .await;
        let _ = conn
            .query("SET SESSION max_recursive_iterations = 2000000")
            .await;
        run(
            &mut conn,
            "INSERT INTO phase16_stream_big WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM s WHERE i < 1000000) SELECT i, REPEAT('x', 100) FROM s",
        )
        .await;
        reset_peak();
        let before = peak_rss_kb();
        let mut rows = 0usize;
        let mut batches = 0usize;
        let mut first_columns = None;
        {
            let mut stream = conn
                .stream("SELECT id, pad FROM phase16_stream_big", &[], 5_000)
                .await
                .expect("open");
            while let Some(batch) = stream.next().await {
                let batch = batch.expect("batch");
                if batches == 0 {
                    first_columns = batch.columns.clone();
                } else {
                    assert!(
                        batch.columns.is_none(),
                        "only the first batch carries columns"
                    );
                }
                assert!(batch.rows.len() <= 5_000);
                rows += batch.rows.len();
                batches += 1;
            }
        }
        let delta_mb = peak_rss_kb().saturating_sub(before) / 1024;
        assert_eq!(rows, 1_000_000, "{}", t.var);
        assert_eq!(batches, 200, "{}", t.var);
        assert_eq!(first_columns.map(|c| c.len()), Some(2));
        assert!(
            delta_mb < 50,
            "{}: peak memory grew by {delta_mb} MB while streaming",
            t.var
        );
        // The connection is usable after the stream ends.
        let sets = conn.query("SELECT 1").await.expect("reuse");
        assert_eq!(sets[0].rows[0][0].as_deref(), Some("1"));
        run(&mut conn, "DROP TABLE phase16_stream_big").await;
    }
}

#[tokio::test]
async fn an_empty_result_still_reports_its_columns() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        let batches: Vec<_> = conn
            .stream("SELECT 1 AS one WHERE 1 = 0", &[], 100)
            .await
            .expect("open")
            .collect()
            .await;
        assert_eq!(batches.len(), 1, "{}", t.var);
        let batch = batches.into_iter().next().expect("one").expect("ok");
        assert!(batch.rows.is_empty());
        assert_eq!(batch.columns.expect("columns").len(), 1);
    }
}

#[tokio::test]
async fn kill_query_stops_sleep_within_a_second() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, profile, password) = open(&t.url).await;
        let id = conn.connection_id();
        let started = Instant::now();
        let killer = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            kill_query(&profile, password, id).await
        });
        let err = conn.query("SELECT SLEEP(60)").await;
        killer.await.expect("join").expect("kill");
        // MySQL answers an interrupted SLEEP with a normal row (1); MariaDB with error 1317.
        // Either way it came back quickly.
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{}: took {:?}",
            t.var,
            started.elapsed()
        );
        if let Err(e) = err {
            assert!(matches!(e, MySqlError::Cancelled), "{}: {e}", t.var);
        }
        let sets = conn
            .query("SELECT 1")
            .await
            .expect("the connection is usable after a kill");
        assert_eq!(sets[0].rows[0][0].as_deref(), Some("1"));
    }
}

#[tokio::test]
async fn kill_query_with_a_stale_connection_id_changes_nothing() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (a, profile, password) = open(&t.url).await;
        let stale = a.connection_id();
        drop(a);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let (mut b, ..) = open(&t.url).await;
        assert_ne!(b.connection_id(), stale);
        let started = Instant::now();
        let killer = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            kill_query(&profile, password, stale).await
        });
        let sets = b
            .query("SELECT SLEEP(2)")
            .await
            .expect("B finishes normally");
        killer
            .await
            .expect("join")
            .expect("a stale id is not an error");
        assert_eq!(
            sets[0].rows[0][0].as_deref(),
            Some("0"),
            "{}: SLEEP ran to the end",
            t.var
        );
        assert!(
            started.elapsed() >= Duration::from_millis(1900),
            "{}",
            t.var
        );
    }
}

#[tokio::test]
async fn a_failed_login_is_an_auth_error_and_never_echoes_the_password() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (profile, _) = parse(&t.url);
        let err = Connection::connect(&profile, Some(Secret::new("definitely-wrong-pw")))
            .await
            .err()
            .expect("refused");
        assert!(
            matches!(
                &err,
                MySqlError::Connect {
                    kind: saveslot_core::ConnectErrorKind::AuthFailed,
                    ..
                }
            ),
            "{}: {err:?}",
            t.var
        );
        assert!(!format!("{err:?}").contains("definitely-wrong-pw"));
    }
}

#[tokio::test]
async fn a_real_syntax_error_is_located_from_the_servers_own_message() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        for (statement, expected) in [
            ("SELECT 1 FRO t", 13),
            ("SELECT 1,\n  2 +* 3", 15),
            ("SELECT 'a\nb' x y", 15),
            ("SELECT 'é😀', 1 FRO t", 23),
        ] {
            assert!(statement.is_char_boundary(expected), "{statement:?}");
            let err = conn.query(statement).await.expect_err("a syntax error");
            let MySqlError::Server { code, message, .. } = &err else {
                panic!("{}: not a server error: {err:?}", t.var);
            };
            assert_eq!(*code, 1064, "{}: {statement:?}", t.var);
            assert_eq!(
                error_position(message, statement),
                Some(expected),
                "{}: {statement:?}: {message}",
                t.var
            );
        }
        // The cut form: a long tail is found from its first characters.
        let tail = (0..60)
            .map(|i| format!("col_{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let statement = format!("SELECT 1 FRO {tail}");
        let err = conn.query(&statement).await.expect_err("a syntax error");
        let MySqlError::Server { message, .. } = &err else {
            panic!("{err:?}")
        };
        assert_eq!(
            error_position(message, &statement),
            Some(13),
            "{}: {message}",
            t.var
        );
        // And a statement that fails for another reason has no place.
        let err = conn
            .query("SELECT * FROM phase16_no_such_table")
            .await
            .expect_err("missing table");
        let MySqlError::Server { code, message, .. } = &err else {
            panic!("{err:?}")
        };
        assert_eq!(
            (*code, error_position(message, "SELECT 1")),
            (1146, None),
            "{}",
            t.var
        );
    }
}

#[tokio::test]
async fn literal_with_every_special_character_roundtrips_in_each_sql_mode() {
    let _one = ONE_AT_A_TIME.lock().await;
    const VALUES: &[&str] = &[
        "plain",
        "it's",
        "back\\slash",
        "trailing backslash\\",
        "quote\" and `tick`",
        "'; DROP TABLE x; --",
        "100% _like_",
        "line\nbreak\ttab\rreturn",
        "😀 é 中 ß",
        "\\' \\\" \\0 \\n",
        "",
    ];
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        let engine = conn.info().engine;
        for mode in [
            "",
            "ANSI_QUOTES",
            "NO_BACKSLASH_ESCAPES",
            "ANSI_QUOTES,NO_BACKSLASH_ESCAPES",
        ] {
            run(&mut conn, &format!("SET SESSION sql_mode = '{mode}'")).await;
            let dialect = dialect_for_server(engine, mode);
            let table = dialect
                .quote_ident("phase16_q`uote \"t")
                .expect("table name");
            let column = dialect.quote_ident("c`ol \"v").expect("column name");
            run(&mut conn, &format!("DROP TABLE IF EXISTS {table}")).await;
            run(
                &mut conn,
                &format!(
                    "CREATE TABLE {table} (id INT PRIMARY KEY, {column} TEXT CHARACTER SET utf8mb4)"
                ),
            )
            .await;
            // A NUL byte has no literal form once a backslash is an ordinary character.
            let values = VALUES
                .iter()
                .copied()
                .chain((!mode.contains("NO_BACKSLASH")).then_some("nul\0byte"));
            let values: Vec<&str> = values.collect();
            for (i, v) in values.iter().enumerate() {
                run(
                    &mut conn,
                    &format!("INSERT INTO {table} VALUES ({i}, {})", dialect.literal(v)),
                )
                .await;
            }
            let sets = conn
                .query(&format!("SELECT {column} FROM {table} ORDER BY id"))
                .await
                .expect("read back");
            let got: Vec<&str> = sets[0]
                .rows
                .iter()
                .map(|r| r[0].as_deref().unwrap_or("<NULL>"))
                .collect();
            assert_eq!(got, values, "{} under sql_mode '{mode}'", t.var);
            run(&mut conn, &format!("DROP TABLE {table}")).await;
        }
    }
}

/// How many `KILL` statements this server has run (`Com_kill`, global).
async fn kill_count(conn: &mut Connection) -> u64 {
    let sets = conn
        .query("SHOW GLOBAL STATUS LIKE 'Com_kill'")
        .await
        .expect("status");
    sets[0].rows[0][1]
        .as_deref()
        .and_then(|v| v.parse().ok())
        .expect("a number")
}

async fn big_table(conn: &mut Connection, name: &str) {
    run(conn, &format!("DROP TABLE IF EXISTS {name}")).await;
    run(
        conn,
        &format!("CREATE TABLE {name} (id INT PRIMARY KEY, pad VARCHAR(100))"),
    )
    .await;
    // MySQL and MariaDB name the recursion limit differently; each ignores the other's.
    let _ = conn
        .query("SET SESSION cte_max_recursion_depth = 2000000")
        .await;
    let _ = conn
        .query("SET SESSION max_recursive_iterations = 2000000")
        .await;
    run(
        conn,
        &format!("INSERT INTO {name} WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM s WHERE i < 1000000) SELECT i, REPEAT('x', 100) FROM s"),
    )
    .await;
}

fn rows_of(outcome: Outcome) -> (Vec<Vec<Option<String>>>, bool) {
    match outcome {
        Outcome::Rows {
            rows, truncated, ..
        } => (rows, truncated),
        Outcome::Done { .. } => panic!("expected rows"),
    }
}

#[tokio::test]
async fn a_truncated_read_stops_the_server_and_leaves_the_connection_usable() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        big_table(&mut conn, "phase16_truncate").await;
        let before = kill_count(&mut conn).await;
        let out = conn
            .run("SELECT id, pad FROM phase16_truncate", &[], Some(10))
            .await
            .expect("run");
        assert!(matches!(
            out,
            Outcome::Rows {
                truncated: true,
                ..
            }
        ));
        let after = kill_count(&mut conn).await;
        assert!(
            after > before,
            "{}: stopping a truncated read must kill the statement on the server",
            t.var
        );
        // Repeated, back to back: a kill that arrives late must never hit the next statement.
        for round in 0..12 {
            let started = Instant::now();
            let out = conn
                .run("SELECT id, pad FROM phase16_truncate", &[], Some(1_000))
                .await
                .expect("run");
            let (rows, truncated) = rows_of(out);
            assert_eq!((rows.len(), truncated), (1_000, true), "{}", t.var);
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "{} round {round}: took {:?}",
                t.var,
                started.elapsed()
            );
            let sleep = conn
                .query("SELECT SLEEP(0.3)")
                .await
                .expect("the next statement runs to its end");
            assert_eq!(
                sleep[0].rows[0][0].as_deref(),
                Some("0"),
                "{} round {round}: SLEEP was interrupted",
                t.var
            );
        }
        // Not truncated: exactly the limit.
        let (rows, truncated) = rows_of(
            conn.run(
                "SELECT id FROM phase16_truncate WHERE id <= 5",
                &[],
                Some(5),
            )
            .await
            .expect("run"),
        );
        assert_eq!((rows.len(), truncated), (5, false), "{}", t.var);
        run(&mut conn, "DROP TABLE phase16_truncate").await;
    }
}

#[tokio::test]
async fn params_bind_through_prepared_statements_and_keep_big_integers_exact() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        run(&mut conn, "DROP TABLE IF EXISTS phase16_params").await;
        run(
            &mut conn,
            "CREATE TABLE phase16_params (id BIGINT PRIMARY KEY, f FLOAT, label VARCHAR(20))",
        )
        .await;
        run(&mut conn, "INSERT INTO phase16_params VALUES (9007199254740992, 0.1, 'a'), (9007199254740993, 16777216, 'b'), (3, NULL, NULL)").await;
        let some = |s: &str| Some(s.to_owned());
        // 2^53 + 1 does not survive a trip through a double: both neighbours must stay apart.
        let (rows, _) = rows_of(
            conn.run(
                "SELECT label FROM phase16_params WHERE id = $1",
                &[some("9007199254740993")],
                None,
            )
            .await
            .expect("bigint"),
        );
        assert_eq!(rows, vec![vec![some("b")]], "{}", t.var);
        // A reused and a reordered marker bind the right values.
        let (rows, _) = rows_of(conn.run("SELECT label FROM phase16_params WHERE label = $2 OR label = $1 OR label = $2 ORDER BY label", &[some("a"), some("b")], None).await.expect("reorder"));
        assert_eq!(rows, vec![vec![some("a")], vec![some("b")]], "{}", t.var);
        // NULL binds as NULL (and `<=>` finds it).
        let (rows, _) = rows_of(
            conn.run(
                "SELECT id FROM phase16_params WHERE label <=> $1",
                &[None],
                None,
            )
            .await
            .expect("null"),
        );
        assert_eq!(rows, vec![vec![some("3")]], "{}", t.var);
        // A FLOAT is compared through its own type (S23): the planners emit this form.
        let (rows, _) = rows_of(
            conn.run(
                "SELECT label FROM phase16_params WHERE f <=> CAST($1 AS FLOAT)",
                &[some("0.1")],
                None,
            )
            .await
            .expect("float"),
        );
        assert_eq!(rows, vec![vec![some("a")]], "{}", t.var);
        let (rows, _) = rows_of(
            conn.run(
                "SELECT label FROM phase16_params WHERE f <=> CAST($1 AS FLOAT)",
                &[some("16777216")],
                None,
            )
            .await
            .expect("float"),
        );
        assert_eq!(rows, vec![vec![some("b")]], "{}", t.var);
        // A marker without a value, or a value without a marker, is refused before it runs.
        assert!(conn.run("SELECT $2", &[some("x")], None).await.is_err());
        assert!(conn.run("SELECT 1", &[some("x")], None).await.is_err());
        run(&mut conn, "DROP TABLE phase16_params").await;
    }
}

#[tokio::test]
async fn the_binary_protocol_prints_every_type_the_way_the_text_protocol_does() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        run(&mut conn, "DROP TABLE IF EXISTS phase16_same").await;
        run(
            &mut conn,
            "CREATE TABLE phase16_same (a TINYINT, b BIGINT UNSIGNED, c DECIMAL(30,10), d DOUBLE, e BIT(12), f DATE, g DATETIME(3), h TIME(2), y YEAR, s VARCHAR(10) CHARACTER SET utf8mb4, v VARBINARY(4), j JSON, ts TIMESTAMP(6) NULL)",
        )
        .await;
        run(&mut conn, "SET SESSION sql_mode = ''").await;
        run(
            &mut conn,
            "INSERT INTO phase16_same VALUES (-5, 18446744073709551615, 1234567890.0123456789, 0.1, b'101010101010', '0000-00-00', '2024-02-29 23:59:59.123', '-838:59:59.00', 2024, '😀é', X'00FF', '{\"a\": 1}', '2038-01-19 03:14:07.999999'), (NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
        )
        .await;
        let text = conn
            .query("SELECT * FROM phase16_same ORDER BY a")
            .await
            .expect("text");
        let (binary, _) = rows_of(
            conn.run(
                "SELECT * FROM phase16_same WHERE 1 = $1 ORDER BY a",
                &[Some("1".to_owned())],
                None,
            )
            .await
            .expect("binary"),
        );
        assert_eq!(binary, text[0].rows, "{}", t.var);
        run(&mut conn, "DROP TABLE phase16_same").await;
    }
}

#[tokio::test]
async fn a_stream_binds_its_params_and_run_reports_the_insert_id() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        run(&mut conn, "DROP TABLE IF EXISTS phase16_stream_params").await;
        run(
            &mut conn,
            "CREATE TABLE phase16_stream_params (id INT AUTO_INCREMENT PRIMARY KEY, n INT)",
        )
        .await;
        for i in 0..7 {
            let out = conn
                .run(
                    "INSERT INTO phase16_stream_params (n) VALUES ($1)",
                    &[Some(i.to_string())],
                    None,
                )
                .await
                .expect("insert");
            match out {
                Outcome::Done {
                    affected_rows,
                    last_insert_id,
                } => {
                    assert_eq!(
                        (affected_rows, last_insert_id),
                        (1, Some(i + 1)),
                        "{}",
                        t.var
                    );
                }
                Outcome::Rows { .. } => panic!("an INSERT returns no rows"),
            }
        }
        let batches: Vec<_> = conn
            .stream(
                "SELECT n FROM phase16_stream_params WHERE n >= $1 ORDER BY n",
                &[Some("3".to_owned())],
                2,
            )
            .await
            .expect("open")
            .collect()
            .await;
        let rows: Vec<usize> = batches
            .iter()
            .map(|b| b.as_ref().expect("batch").rows.len())
            .collect();
        assert_eq!(rows, vec![2, 2], "{}: four rows in batches of two", t.var);
        run(&mut conn, "DROP TABLE phase16_stream_params").await;
    }
}

#[tokio::test]
async fn a_kill_that_arrives_after_a_short_statement_ended_does_not_hit_the_next_one() {
    // The server finishes a 20-row statement before the kill for it is processed, so the kill
    // reaches an idle session; the statement that follows must still run to its end.
    let _one = ONE_AT_A_TIME.lock().await;
    for t in targets() {
        let (mut conn, ..) = open(&t.url).await;
        for round in 0..25 {
            let out = conn
                .run("SELECT seq FROM (SELECT 1 AS seq UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8) s", &[], Some(3))
                .await
                .expect("run");
            assert!(
                matches!(
                    out,
                    Outcome::Rows {
                        truncated: true,
                        ..
                    }
                ),
                "{}",
                t.var
            );
            let sleep = conn
                .query("SELECT SLEEP(0.2)")
                .await
                .expect("the next statement runs");
            assert_eq!(
                sleep[0].rows[0][0].as_deref(),
                Some("0"),
                "{} round {round}: SLEEP was interrupted",
                t.var
            );
        }
    }
}

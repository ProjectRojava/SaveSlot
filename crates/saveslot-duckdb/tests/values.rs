//! Every value reaches the grid as the text DuckDB itself writes for it (ADR-003, ADR-109 §6).

mod common;

use common::{check, memory, names, refusal, rows, run, text};
use saveslot_core::{Cell, ExecOptions, StatementOutcome, StreamEvent};
use saveslot_duckdb::Engine;

fn engine() -> Engine {
    Engine::open(&memory()).unwrap()
}

fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[test]
fn every_type_reads_as_text_and_casts_back_to_the_same_value() {
    let mut engine = engine();
    for (ty, value) in [
        ("BOOLEAN", "true"),
        ("TINYINT", "-128"),
        ("UTINYINT", "255"),
        ("SMALLINT", "-32768"),
        ("USMALLINT", "65535"),
        ("INTEGER", "-2147483648"),
        ("UINTEGER", "4294967295"),
        ("BIGINT", "-9223372036854775808"),
        ("UBIGINT", "18446744073709551615"),
        ("HUGEINT", "-170141183460469231731687303715884105728"),
        ("UHUGEINT", "340282366920938463463374607431768211455"),
        ("BIGNUM", "-123456789012345678901234567890123456789012345"),
        ("DECIMAL(38,10)", "1234567890123456789012345678.0123456789"),
        ("FLOAT", "3.4028235e38"),
        ("DOUBLE", "-0.0"),
        ("DOUBLE", "nan"),
        ("DOUBLE", "-inf"),
        ("DATE", "infinity"),
        ("DATE", "0044-03-15 (BC)"),
        ("TIME", "23:59:59.999999"),
        ("TIME_NS", "12:34:56.123456789"),
        ("TIMETZ", "12:34:56+05:30"),
        ("TIMESTAMP", "2026-01-31 12:34:56.123456"),
        ("TIMESTAMP", "-infinity"),
        ("TIMESTAMP_S", "2026-01-31 12:34:56"),
        ("TIMESTAMP_MS", "2026-01-31 12:34:56.123"),
        ("TIMESTAMP_NS", "2026-01-31 12:34:56.123456789"),
        ("TIMESTAMPTZ", "2026-01-31 12:34:56.123456+00"),
        ("INTERVAL", "-1 year 2 months -3 days 04:05:06.789"),
        ("ENUM('a', 'it''s')", "it's"),
        ("BIT", "010101"),
        ("UUID", "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
        ("JSON", r#"{"a": [1, null]}"#),
        ("VARCHAR", "a'b\"c\\d\ne\u{e9}"),
        ("VARCHAR[]", r#"['a', 'it\'s', NULL, 'NULL', '', '{,}']"#),
        ("VARCHAR[2]", "[a, b]"),
        ("DOUBLE[]", "[nan, -inf, 1.5]"),
        (
            "STRUCT(a VARCHAR, \"b c\" INTEGER[])",
            "{'a': 'x, y', 'b c': [1, NULL]}",
        ),
        ("MAP(VARCHAR, VARCHAR)", "{'k=1'=v, '}'=''}"),
        ("BLOB[]", r"['\x00\xFFab']"),
        ("GEOMETRY", "POINT (1 2)"),
        ("UNION(n INTEGER, s VARCHAR)", "x, y"),
    ] {
        let original = format!("{}::{ty}", quoted(value));
        let result = rows(&mut engine, &format!("SELECT {original} AS x"));
        let [ref row] = text(&result)[..] else {
            panic!("{ty}: {result:?}")
        };
        let said = row[0].unwrap_or_else(|| panic!("{ty} came back as NULL"));
        check(
            &mut engine,
            &format!("{}::{ty} IS NOT DISTINCT FROM {original}", quoted(said)),
        );
        assert!(result.columns[0].type_name.is_some(), "{ty}");
    }
    let result = rows(
        &mut engine,
        "SELECT NULL::INTEGER AS a, 'NULL' AS b, '' AS c",
    );
    assert_eq!(text(&result), [[None, Some("NULL"), Some("")]]);
}

#[test]
fn blobs_read_as_backslash_x_hex() {
    let mut engine = engine();
    let result = rows(
        &mut engine,
        r"SELECT '\x00\xFFab'::BLOB AS a, ''::BLOB AS b, NULL::BLOB AS c",
    );
    assert_eq!(text(&result), [[Some("\\x00ff6162"), Some("\\x"), None]]);
    assert_eq!(result.columns[0].type_name.as_deref(), Some("BLOB"));
}

#[test]
fn duplicate_column_names_are_kept() {
    let mut engine = engine();
    let result = rows(&mut engine, "SELECT 1 AS a, [2] AS a");
    assert_eq!(names(&result), ["a", "a"]);
    assert_eq!(text(&result), [[Some("1"), Some("[2]")]]);
    assert_eq!(result.columns[1].type_name.as_deref(), Some("INTEGER[]"));
}

#[test]
fn a_trailing_comment_or_semicolon_does_not_break_a_query() {
    let mut engine = engine();
    run(&mut engine, "CREATE TABLE phase19_t AS SELECT 1 AS i").unwrap();
    for sql in [
        "SELECT 1;",
        "SELECT 1; -- done",
        "SELECT 1 -- done",
        "SELECT 1 /* done */ ;",
        "-- first\nFROM phase19_t;",
        "DESCRIBE phase19_t -- done",
        "INSERT INTO phase19_t VALUES (1) RETURNING i; -- done",
        "EXPLAIN SELECT 1; -- done",
    ] {
        assert!(!rows(&mut engine, sql).rows.is_empty(), "{sql}");
    }
}

#[test]
fn the_order_of_a_sorted_query_is_kept() {
    let mut engine = engine();
    let mut next = 1_000_000_u32;
    engine.stream(
        "SELECT range FROM range(1000000) ORDER BY range DESC",
        &[],
        5_000,
        &mut |event| {
            if let StreamEvent::Rows(batch) = event {
                for row in batch {
                    next -= 1;
                    assert_eq!(row[0].as_str(), Some(next.to_string().as_str()));
                }
            }
            true
        },
    );
    assert_eq!(next, 0);
}

#[test]
fn insert_returning_shows_nested_values_and_runs_once() {
    let mut engine = engine();
    run(
        &mut engine,
        "CREATE TABLE phase19_t (i INTEGER, s STRUCT(a INTEGER), b BLOB, l VARCHAR[])",
    )
    .unwrap();
    let result = rows(
        &mut engine,
        r"INSERT INTO phase19_t VALUES (1, {'a': 2}, '\x00'::BLOB, ['x']) RETURNING *, i + 1 AS n",
    );
    assert_eq!(names(&result), ["i", "s", "b", "l", "n"]);
    assert_eq!(
        text(&result),
        [[
            Some("1"),
            Some("{'a': 2}"),
            Some("\\x00"),
            Some("[x]"),
            Some("2")
        ]]
    );
    let types: Vec<_> = result
        .columns
        .iter()
        .map(|c| c.type_name.as_deref())
        .collect();
    assert_eq!(
        types,
        [
            Some("INTEGER"),
            Some("STRUCT(a INTEGER)"),
            Some("BLOB"),
            Some("VARCHAR[]"),
            Some("INTEGER")
        ]
    );
    check(&mut engine, "(SELECT count(*) FROM phase19_t) = 1");
    let none = rows(
        &mut engine,
        "DELETE FROM phase19_t WHERE i = 9 RETURNING i, b",
    );
    assert_eq!(names(&none), ["i", "b"]);
    assert!(none.rows.is_empty());
}

#[test]
fn a_returning_statement_cut_short_still_changes_every_row() {
    let mut engine = engine();
    run(&mut engine, "CREATE TABLE phase19_t (i BIGINT)").unwrap();
    let result = engine
        .query(
            "INSERT INTO phase19_t SELECT * FROM range(100000) RETURNING i",
            10,
        )
        .unwrap();
    assert!(result.truncated);
    assert_eq!(result.rows.len(), 10);
    check(&mut engine, "(SELECT count(*) FROM phase19_t) = 100000");
}

#[test]
fn explain_describe_show_summarize_and_pivot_return_rows() {
    let mut engine = engine();
    run(
        &mut engine,
        "CREATE TABLE phase19_u AS SELECT * FROM (VALUES (2000, 1, 'a'), (2001, 2, 'b')) v(y, v, k)",
    )
    .unwrap();
    for sql in [
        "EXPLAIN SELECT 1",
        "EXPLAIN ANALYZE SELECT 1",
        "EXPLAIN (FORMAT json) SELECT 1",
        "DESCRIBE phase19_u",
        "SHOW phase19_u",
        "SHOW TABLES",
        "SHOW ALL TABLES",
        "SUMMARIZE phase19_u",
        "PIVOT phase19_u ON k USING sum(v)",
        "UNPIVOT phase19_u ON y, v INTO NAME n VALUE w",
        "(SELECT 1) UNION (SELECT 2)",
        "WITH q AS (SELECT 1) SELECT * FROM q",
        "VALUES (1), (2)",
        "TABLE phase19_u",
        "PRAGMA version",
        "CALL pragma_version()",
    ] {
        assert!(!rows(&mut engine, sql).rows.is_empty(), "{sql}");
    }
}

/// `EXECUTE` cannot be wrapped, so SaveSlot writes its values itself: as DuckDB would.
#[test]
fn values_that_cannot_be_asked_for_as_text_are_written_the_same() {
    let mut engine = engine();
    let select = r"SELECT true AS a, -5::TINYINT AS b, 18446744073709551615::UBIGINT AS c,
        170141183460469231731687303715884105727::HUGEINT AS d, 1.5::FLOAT AS e, 0.1::DOUBLE AS f,
        -12.340::DECIMAL(10,3) AS g, 'x' AS h, '\x00\xFF'::BLOB AS i, DATE '2026-01-31' AS j,
        TIME '12:34:56.5' AS k, TIMESTAMP '2026-01-31 12:34:56' AS l,
        TIMESTAMP '2026-01-31 12:34:56.000001' AS m, TIMESTAMPTZ '2026-01-31 12:34:56+00' AS n,
        'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::UUID AS o, 'b'::ENUM('a', 'b') AS p,
        NULL::INTEGER AS q";
    run(&mut engine, &format!("PREPARE phase19_p AS {select}")).unwrap();
    let executed = rows(&mut engine, "EXECUTE phase19_p");
    let read = rows(&mut engine, select);
    assert_eq!(names(&executed), names(&read));
    assert_eq!(text(&executed), text(&read));
}

#[test]
fn a_value_that_cannot_be_written_is_refused_before_the_statement_runs() {
    let mut engine = engine();
    run(&mut engine, "CREATE TABLE phase19_t (i INTEGER)").unwrap();
    run(
        &mut engine,
        "PREPARE phase19_p AS WITH d AS (INSERT INTO phase19_t VALUES (1) RETURNING [i] AS l) \
         SELECT l FROM d",
    )
    .unwrap();
    for sql in ["EXECUTE phase19_p", "CALL duckdb_settings()"] {
        let (sqlstate, message) = refusal(&mut engine, sql);
        assert_eq!(sqlstate, "0A000", "{sql}: {message}");
        assert!(message.contains("Cast the column to VARCHAR"), "{message}");
    }
    check(&mut engine, "(SELECT count(*) FROM phase19_t) = 0");
}

#[test]
fn bound_values_go_where_their_numbers_say() {
    let mut engine = engine();
    let binds = ["a".to_owned(), "b".to_owned()];
    let result = engine.query_params("SELECT $2 || $1, $1", &binds).unwrap();
    assert_eq!(text(&result), [[Some("ba"), Some("a")]]);

    run(&mut engine, "CREATE TABLE phase19_t (i INTEGER, s VARCHAR)").unwrap();
    let done = engine.execute_bound(
        "INSERT INTO phase19_t VALUES ($1::VARCHAR::INTEGER, $2)",
        &[Some("7".into()), None],
        ExecOptions::default(),
    );
    let StatementOutcome::Command { rows_affected, .. } = done.outcome else {
        panic!("{:?}", done.outcome)
    };
    assert_eq!(rows_affected, 1);
    let result = rows(&mut engine, "FROM phase19_t");
    assert_eq!(result.rows[0], [Cell::text("7"), Cell::Null]);
}

/// The edges of each type, where a formatter of SaveSlot's own would most easily differ.
#[test]
fn awkward_values_that_saveslot_writes_itself_are_written_the_same() {
    let mut engine = engine();
    let mut wrong = Vec::new();
    for value in [
        "'nan'::DOUBLE",
        "'inf'::DOUBLE",
        "'-inf'::DOUBLE",
        "-0.0::DOUBLE",
        "1.0::DOUBLE",
        "1e300::DOUBLE",
        "1e-7::DOUBLE",
        "123456789012345678.0::DOUBLE",
        "3.4028235e38::FLOAT",
        "0.1::FLOAT",
        "100000000000.0::FLOAT",
        "0.000::DECIMAL(10,3)",
        "-0.5::DECIMAL(38,10)",
        "DATE 'infinity'",
        "DATE '-infinity'",
        "DATE '0044-03-15 (BC)'",
        "DATE '12026-01-01'",
        "TIME '00:00:00'",
        "'12:34:56.123456789'::TIME_NS",
        "TIMESTAMP 'infinity'",
        "TIMESTAMP '-infinity'",
        "TIMESTAMP '0044-03-15 (BC) 01:02:03'",
        "'2026-01-31 12:34:56'::TIMESTAMP_S",
        "'2026-01-31 12:34:56.100'::TIMESTAMP_MS",
        "'2026-01-31 12:34:56.123456789'::TIMESTAMP_NS",
        "'infinity'::TIMESTAMPTZ",
        "'infinity'::TIMESTAMP_S",
        "'-infinity'::TIMESTAMP_MS",
        "'infinity'::TIMESTAMP_NS",
        "TIMESTAMPTZ '2026-01-31 12:34:56.5+05:30'",
        "NULL",
    ] {
        let said = rows(&mut engine, &format!("SELECT {value} AS x"));
        run(
            &mut engine,
            &format!("PREPARE phase19_p AS SELECT {value} AS x"),
        )
        .unwrap();
        let written = engine.query("EXECUTE phase19_p", 1);
        match written {
            Ok(written) if text(&written) != text(&said) => {
                wrong.push(format!(
                    "{value}: {:?} not {:?}",
                    text(&written),
                    text(&said)
                ));
            }
            Err(e) => wrong.push(format!("{value}: {e}")),
            _ => {}
        }
        run(&mut engine, "DEALLOCATE phase19_p").unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Thousands of values across each type's range, on both routes.
#[test]
fn generated_floats_dates_and_times_that_saveslot_writes_itself_are_written_the_same() {
    let mut engine = engine();
    let generated = "WITH g AS (SELECT i, (hash(i) % 2000000000000000000)::BIGINT \
            - 1000000000000000000 AS n FROM range(4000) r(i)) \
        SELECT n / 1e9 * pow(10, i % 61 - 30) AS d, (n / 1e18 * pow(10, i % 61 - 30))::FLOAT AS f, \
            pow(10, i % 61 - 30) AS tens, pow(10, i % 61 - 30)::FLOAT AS float_tens, \
            DATE '1970-01-01' + (n % 100000000)::INTEGER AS day, \
            make_timestamp(n * 4) AS far, make_timestamp(n % 100000000000000000) AS near, \
            make_timestamp(n % 100000000000000000)::TIMESTAMP_S AS seconds, \
            make_timestamp(n % 100000000000000000)::TIMESTAMP_MS AS millis, \
            make_timestamp_ns(n) AS nanos, make_timestamp(n * 4)::TIME AS time, \
            make_timestamp(n * 4)::TIMESTAMPTZ AS zoned \
        FROM g ORDER BY i";
    let said = rows(&mut engine, generated);
    run(&mut engine, &format!("PREPARE phase19_p AS {generated}")).unwrap();
    let written = rows(&mut engine, "EXECUTE phase19_p");
    assert_eq!(written.rows.len(), 4000);
    assert_eq!(names(&written), names(&said));
    let differing: Vec<String> = text(&written)
        .iter()
        .zip(text(&said))
        .flat_map(|(written, said)| {
            let pairs = written.clone().into_iter().zip(said).enumerate();
            pairs
                .filter(|(_, (written, said))| written != said)
                .map(|(at, (written, said))| format!("column {at}: {written:?} not {said:?}"))
                .collect::<Vec<_>>()
        })
        .take(20)
        .collect();
    assert!(differing.is_empty(), "{}", differing.join("\n"));
}

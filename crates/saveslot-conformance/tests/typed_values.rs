//! Phase 12b: the typed-value parsers lose nothing on real server output.
//!
//! For each type, the server generates 10,000 random values. Each value's output text (as query
//! results carry it) must parse to a typed value, not `Other`, and print back to exactly the same
//! text; its `::text` cast (as table pages carry it, ADR-003) must parse to the same value.

use std::time::Duration;

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::value::{TypeCategory, Value, canonical_text, compare_cells, parse};
use saveslot_core::{EngineKind, ExecOptions, StatementOutcome, dialect_for};
use saveslot_pg::SessionHandle;

const SKIP_MYSQL: &str = "this test draws PostgreSQL types with generate_series; the MySQL types are in typed_values_mysql.rs";

const N: usize = 10_000;

/// (label, SQL expression over `i` from `generate_series(1, N)`, engines it runs on).
type Case = (&'static str, &'static str, &'static [EngineKind]);

const BOTH: &[EngineKind] = &[EngineKind::Postgres, EngineKind::Cockroach];
const PG: &[EngineKind] = &[EngineKind::Postgres];
const CRDB: &[EngineKind] = &[EngineKind::Cockroach];

// Random integers are shifted into range in int8 arithmetic before narrowing: CockroachDB once
// reported 22003 (out of range) for the float form under full-suite load, not reproduced since.
const CASES: &[Case] = &[
    ("bool", "random() < 0.5", BOTH),
    (
        "int2",
        "(floor(random() * 65536)::int8 - 32768)::int2",
        BOTH,
    ),
    (
        "int4",
        "(floor(random() * 4294967296)::int8 - 2147483648)::int4",
        BOTH,
    ),
    (
        "int8",
        "(floor(random() * pow(2::float8, 62)) - pow(2::float8, 61))::int8 * 2",
        BOTH,
    ),
    (
        "numeric",
        "CASE i % 5 \
           WHEN 0 THEN round((random() * 2e12 - 1e12)::numeric, (i % 10)::int) \
           WHEN 1 THEN (random() * 1e40)::numeric \
           WHEN 2 THEN (random() / 1e12)::numeric \
           WHEN 3 THEN round((random() * 100)::numeric, 2) \
           ELSE (i - 5000)::numeric END",
        BOTH,
    ),
    (
        "numeric special",
        "(ARRAY['NaN', 'Infinity', '-Infinity', '0'])[i % 4 + 1]::numeric",
        PG,
    ),
    (
        "float8",
        "CASE i % 50 WHEN 0 THEN 'NaN'::float8 WHEN 1 THEN 'Infinity'::float8 \
           WHEN 2 THEN '-Infinity'::float8 WHEN 3 THEN '-0'::float8 \
           ELSE (random() - 0.5) * pow(10::float8, floor(random() * 600) - 300) END",
        BOTH,
    ),
    (
        "float4",
        "((random() - 0.5) * pow(10::float8, floor(random() * 70) - 35))::float4",
        BOTH,
    ),
    (
        "text",
        "md5(random()::text) || chr((32 + floor(random() * 2000))::int)",
        BOTH,
    ),
    ("bytea", "decode(md5(random()::text), 'hex')", BOTH),
    ("uuid", "gen_random_uuid()", BOTH),
    (
        "date",
        "date '2000-01-01' + (floor(random() * 3000000) - 1500000)::int",
        BOTH,
    ),
    (
        "date infinity",
        "(ARRAY['infinity', '-infinity'])[i % 2 + 1]::date",
        BOTH,
    ),
    (
        "timestamp",
        "timestamp '2000-01-01' + random() * interval '3000 years' - interval '1500 years'",
        BOTH,
    ),
    (
        "timestamptz",
        "timestamptz '2000-01-01 00:00:00+00' + random() * interval '3000 years' - interval '1500 years'",
        BOTH,
    ),
    (
        "time",
        "time '00:00:00' + random() * interval '24 hours'",
        BOTH,
    ),
    (
        "timetz",
        "(time '00:00:00' + random() * interval '24 hours')::timetz",
        BOTH,
    ),
    (
        "interval",
        "(floor(random() * 400) - 200)::int * interval '1 month' \
           + (floor(random() * 400) - 200)::int * interval '1 day' \
           + random() * interval '2000 hours' - interval '1000 hours'",
        BOTH,
    ),
    (
        "jsonb",
        "jsonb_build_object('a', random(), 'b', md5(random()::text), 'c', ARRAY[i, i])",
        BOTH,
    ),
    (
        "json",
        "json_build_object('a', i, 'b', md5(random()::text))",
        BOTH,
    ),
    (
        "inet v4",
        "(floor(random() * 256)::int::text || '.' || floor(random() * 256)::int::text || '.' \
           || floor(random() * 256)::int::text || '.' || floor(random() * 256)::int::text \
           || '/' || floor(random() * 33)::int::text)::inet",
        BOTH,
    ),
    (
        "inet v6",
        "('2001:db8:' || to_hex(floor(random() * 65536)::int) || '::' || to_hex(floor(random() * 65536)::int) \
           || '/' || floor(random() * 129)::int::text)::inet",
        BOTH,
    ),
    (
        "cidr",
        "network(('10.' || (i % 256)::text || '.7.9/' || (8 + i % 25)::text)::inet)",
        PG,
    ),
    ("int[]", "ARRAY[i, NULL, -i]", BOTH),
    ("float8[]", "ARRAY[random(), 'NaN'::float8, NULL]", BOTH),
    (
        "numeric[]",
        "ARRAY[round((random() * 1000)::numeric, 3), NULL]",
        BOTH,
    ),
    (
        "text[]",
        "ARRAY[md5(random()::text), NULL, chr(34) || 'x\\y', ' ', '', 'NULL', 'a,b', '{}', chr((160 + i % 500)::int)]",
        BOTH,
    ),
    (
        "timestamp[]",
        "ARRAY[timestamp '2000-01-01' + random() * interval '100 years']",
        BOTH,
    ),
    ("date[]", "ARRAY[date '2000-01-01' + i, NULL]", BOTH),
    ("bool[]", "ARRAY[random() < 0.5, NULL]", BOTH),
    ("uuid[]", "ARRAY[gen_random_uuid()]", BOTH),
    ("interval[]", "ARRAY[i * interval '1 day 01:00:00']", BOTH),
    ("bytea[]", "ARRAY[decode(md5(random()::text), 'hex')]", BOTH),
    ("int[][]", "ARRAY[ARRAY[i, 2], ARRAY[NULL, 4]]", PG),
    ("int[] with bounds", "('[0:1]={' || i || ',2}')::int[]", PG),
    ("int4range", "int4range(i, i + (i % 4))", PG),
    (
        "numrange",
        "numrange(round((random() * 10)::numeric, 2), CASE WHEN i % 3 = 0 THEN NULL ELSE 11 END)",
        PG,
    ),
    (
        "tsrange",
        "tsrange(timestamp '2000-01-01' + i * interval '1 hour', NULL, '[]')",
        PG,
    ),
    (
        "tstzrange",
        "tstzrange(NULL, timestamptz '2000-01-01 00:00:00+00' + i * interval '1 hour')",
        PG,
    ),
    (
        "daterange",
        "daterange(date '2000-01-01' + i, date '2000-01-01' + i + 30)",
        PG,
    ),
    (
        "geometry",
        "ST_SetSRID(ST_MakePoint(random() * 360 - 180, random() * 180 - 90), 4326)",
        CRDB,
    ),
    (
        "geometry line",
        "ST_GeomFromText('LINESTRING(0 0, ' || i || ' ' || i || ')')",
        CRDB,
    ),
    (
        "geography",
        "ST_MakePoint(random() * 360 - 180, random() * 180 - 90)::geography",
        CRDB,
    ),
];

fn rows(t: &Target, s: &SessionHandle, sql: &str) -> std::sync::Arc<saveslot_core::ResultSet> {
    let opts = ExecOptions {
        max_rows: Some(N + 1),
        statement_timeout: Some(Duration::from_secs(120)),
    };
    let r = block_on(s.execute(sql, opts)).expect("the session is open");
    ok(t, &r, sql);
    let StatementOutcome::Rows(rs) = r.outcome else {
        panic!("{}: `{sql}` returned no rows", t.name());
    };
    rs
}

/// Checks one case; returns how many values were checked.
fn check(t: &Target, s: &SessionHandle, label: &str, expr: &str) -> usize {
    let sql = format!(
        "SELECT v, v::text FROM (SELECT {expr} AS v FROM generate_series(1, {N}) AS g(i)) AS s"
    );
    let rs = rows(t, s, &sql);
    let column = rs.columns.first().expect("one column");
    let category = TypeCategory::of_column(dialect_for(t.engine), column);
    let mut checked = 0;
    for row in &rs.rows {
        let (Some(text), Some(cast)) = (
            row.first().and_then(|c| c.as_str()),
            row.get(1).and_then(|c| c.as_str()),
        ) else {
            continue;
        };
        let value = parse(category, text);
        assert!(
            !matches!(value, Value::Other(_)),
            "{}: {label} ({category:?}, type {:?}): `{text}` did not parse",
            t.name(),
            column.type_name
        );
        assert_eq!(
            canonical_text(&value, category.scalar(), t.engine),
            text,
            "{}: {label}: {value:?}",
            t.name()
        );
        assert_eq!(
            canonical_text(&parse(category, cast), category.scalar(), t.engine),
            text,
            "{}: {label}: `::text` gave `{cast}`",
            t.name()
        );
        checked += 1;
    }
    assert!(
        checked > N / 2,
        "{}: {label}: only {checked} values",
        t.name()
    );
    checked
}

#[test]
fn server_values_of_every_type_round_trip_through_the_typed_parsers() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        if t.engine == EngineKind::Sqlite {
            continue;
        }
        let s = t.connect();
        // UTC, then a zone whose historic offsets have seconds (local mean time before 1906).
        for zone in ["UTC", "Asia/Kolkata"] {
            let set = format!("SET TimeZone = '{zone}'");
            ok(&t, &exec(&s, &set), &set);
            for (label, expr, engines) in CASES {
                if !engines.contains(&t.engine) {
                    continue;
                }
                let n = check(&t, &s, label, expr);
                eprintln!("{} {zone}: {label}: {n} values", t.name());
            }
        }
    }
}

#[test]
fn sqlite_values_parse_by_declared_affinity() {
    const TABLE: &str = "phase12_typed_values";
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        if t.engine != EngineKind::Sqlite {
            continue;
        }
        let s = t.connect();
        t.drop_table(&s, TABLE);
        for sql in [
            format!("CREATE TABLE {TABLE} (i INTEGER, r REAL, x TEXT, b BLOB, n NUMERIC)"),
            format!(
                "WITH RECURSIVE g(k) AS (SELECT 1 UNION ALL SELECT k + 1 FROM g WHERE k < 2000) \
                 INSERT INTO {TABLE} SELECT random(), random() / 3.0, hex(randomblob(8)) || 'é', \
                 randomblob(1 + k % 16), round((k % 1000) / 7.0, 2) FROM g"
            ),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }
        let rs = rows(&t, &s, &format!("SELECT i, r, x, b, n FROM {TABLE}"));
        let d = dialect_for(t.engine);
        for row in &rs.rows {
            for (col, cell) in rs.columns.iter().zip(row) {
                let Some(text) = cell.as_str() else { continue };
                let category = TypeCategory::of_column(d, col);
                let value = parse(category, text);
                assert!(
                    !matches!(value, Value::Other(_)),
                    "{}: {category:?} `{text}` did not parse",
                    col.name
                );
                // SQLite REAL text is SQLite's own rendering (ADR-018); it is checked for parsing
                // only. The rest must print back exactly.
                if !matches!(value, Value::Float(_)) {
                    assert_eq!(canonical_text(&value, category.scalar(), t.engine), text);
                }
            }
        }
        t.drop_table(&s, TABLE);
    }
}

/// Phase 12d: the local (typed) sort agrees with the server's `ORDER BY` for every type whose
/// order does not depend on a collation or a structure the client does not model.
#[test]
fn local_typed_order_agrees_with_the_server_order() {
    // Text sorts by collation, JSON by jsonb's own rules, geometry by its bounding box.
    const UNMODELLED: &[&str] = &[
        "text",
        "jsonb",
        "json",
        "text[]",
        "geometry",
        "geometry line",
        "geography",
    ];
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        if t.engine == EngineKind::Sqlite {
            continue;
        }
        let s = t.connect();
        for (label, expr, engines) in CASES {
            // CockroachDB orders some mixed-sign intervals by a normalisation the client does not
            // model (see `saveslot_core::value::compare`).
            let crdb_interval = t.engine == EngineKind::Cockroach && *label == "interval";
            if !engines.contains(&t.engine) || UNMODELLED.contains(label) || crdb_interval {
                continue;
            }
            // The server's order travels as a row number: `rows()` wraps the statement in the
            // editor's `SELECT * FROM (…) LIMIT n`, which does not keep an inner ORDER BY on
            // CockroachDB. MATERIALIZED, because CockroachDB otherwise evaluates `random()` once
            // for the sort key and again for the output.
            let sql = format!(
                "WITH s AS MATERIALIZED (SELECT {expr} AS v FROM generate_series(1, 2000) AS g(i)) \
                 SELECT v, row_number() OVER (ORDER BY v) AS r FROM s WHERE v IS NOT NULL"
            );
            let rs = rows(&t, &s, &sql);
            let category = TypeCategory::of_column(
                dialect_for(t.engine),
                rs.columns.first().expect("one column"),
            );
            let mut ranked: Vec<(i64, &str)> = rs
                .rows
                .iter()
                .filter_map(|r| Some((r.get(1)?.as_str()?.parse().ok()?, r.first()?.as_str()?)))
                .collect();
            ranked.sort_by_key(|(rank, _)| *rank);
            let values: Vec<&str> = ranked.into_iter().map(|(_, v)| v).collect();
            for pair in values.windows(2) {
                if let [a, b] = pair {
                    assert_ne!(
                        compare_cells(t.engine, category, Some(a), Some(b)),
                        std::cmp::Ordering::Greater,
                        "{}: {label}: the server sorts `{a}` before `{b}`",
                        t.name()
                    );
                }
            }
        }
    }
}

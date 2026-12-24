//! Phase 16e: the typed-value parsers on what MySQL and MariaDB print for the extreme values of
//! every column type, read the way the grid reads a table (`fetch_page`, so through the dialect's
//! `select_expr`). `typed_values.rs` does the same for PostgreSQL's random values.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::value::{TypeCategory, Value, canonical_text, parse};
use saveslot_core::{ColumnMeta, PageRequest, RelationKind, RelationRef, dialect_for};
use saveslot_pg::SessionHandle;

/// `(column, type, values)`: the first two rows are the extremes, the third is NULL.
const COLUMNS: &[(&str, &str, [&str; 2])] = &[
    ("c_tiny", "tinyint", ["127", "-128"]),
    ("c_utiny", "tinyint unsigned", ["255", "0"]),
    (
        "c_big",
        "bigint",
        ["9223372036854775807", "-9223372036854775808"],
    ),
    ("c_ubig", "bigint unsigned", ["18446744073709551615", "0"]),
    (
        "c_dec",
        "decimal(65,30)",
        [
            "99999999999999999999999999999999999.999999999999999999999999999999",
            "-0.000000000000000000000000000001",
        ],
    ),
    ("c_float", "float", ["16777216", "-0.1"]),
    ("c_double", "double", ["1.7976931348623157e308", "1e-300"]),
    (
        "c_bit",
        "bit(64)",
        [
            "b'1111111111111111111111111111111111111111111111111111111111111111'",
            "b'0'",
        ],
    ),
    (
        "c_char",
        "varchar(40)",
        ["'it''s \\\\ \"q\" `b`'", "'日本語 😀'"],
    ),
    ("c_text", "text", ["'long text'", "''"]),
    ("c_bin", "varbinary(16)", ["0x00ff6162", "''"]),
    ("c_blob", "blob", ["0xdeadbeef", "0x00"]),
    ("c_date", "date", ["'9999-12-31'", "'1000-01-01'"]),
    ("c_time", "time(6)", ["'838:59:58.999999'", "'-838:59:59'"]),
    (
        "c_dt",
        "datetime(6)",
        ["'9999-12-31 23:59:59.999999'", "'1000-01-01 00:00:00'"],
    ),
    (
        "c_ts",
        "timestamp(6) null",
        ["'2038-01-19 03:14:07.123456'", "'1970-01-01 00:00:01'"],
    ),
    ("c_year", "year", ["'2155'", "'1901'"]),
    (
        "c_json",
        "json",
        ["'{\"a\": [1, 2, {\"b\": null}]}'", "'[]'"],
    ),
    ("c_enum", "enum('a','b c')", ["'a'", "'b c'"]),
    ("c_set", "set('x','y','z')", ["'x,z'", "''"]),
];

fn run(t: &Target, s: &SessionHandle, sql: &str) {
    ok(t, &exec(s, sql), sql);
}

fn setup(t: &Target, s: &SessionHandle, table: &str) {
    run(t, s, &format!("DROP TABLE IF EXISTS {table}"));
    let cols: Vec<String> = COLUMNS
        .iter()
        .map(|(name, ty, _)| format!("{name} {ty}"))
        .collect();
    run(
        t,
        s,
        &format!(
            "CREATE TABLE {table} (id INT PRIMARY KEY, {})",
            cols.join(", ")
        ),
    );
    for (row, pick) in [(1, 0), (2, 1)] {
        let values: Vec<&str> = COLUMNS.iter().map(|(_, _, v)| v[pick]).collect();
        run(
            t,
            s,
            &format!("INSERT INTO {table} VALUES ({row}, {})", values.join(", ")),
        );
    }
    run(t, s, &format!("INSERT INTO {table} (id) VALUES (3)"));
}

fn page(t: &Target, s: &SessionHandle, table: &str) -> saveslot_core::ResultSet {
    let meta = block_on(s.table_columns(t.schema(), table)).expect("columns");
    let req = PageRequest {
        table: RelationRef {
            database: t.database().to_owned(),
            schema: t.schema().to_owned(),
            name: table.to_owned(),
            kind: RelationKind::Table,
        },
        columns: meta.iter().map(|c| c.name.clone()).collect(),
        computed: vec![],
        order: vec![("id".into(), saveslot_core::Dir::Asc)],
        default_order: vec![],
        filter: None,
        value_filters: vec![],
        limit: 10,
        offset: 0,
    };
    let (rs, _) = block_on(s.fetch_page(&req, &meta)).expect("page");
    std::sync::Arc::try_unwrap(rs).unwrap_or_else(|a| (*a).clone())
}

#[test]
fn every_column_type_reads_as_a_typed_value_that_prints_back_unchanged() {
    let table = "phase16_typed_all";
    for t in targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
    {
        let s = t.connect();
        setup(&t, &s, table);
        let rs = page(&t, &s, table);
        assert_eq!(rs.rows.len(), 3, "{}", t.name());
        let meta = block_on(s.table_columns(t.schema(), table)).expect("columns");
        let d = dialect_for(t.engine);
        for (r, row) in rs.rows.iter().enumerate().take(2) {
            for (i, (name, ty, _)) in COLUMNS.iter().enumerate() {
                let cell = row[i + 1]
                    .as_str()
                    .unwrap_or_else(|| panic!("{}: {name} of row {} is NULL", t.name(), r + 1));
                let column = ColumnMeta {
                    name: (*name).to_owned(),
                    type_oid: 0,
                    type_name: meta.get(i + 1).map(|m| m.type_name.clone()),
                    origin: None,
                };
                let category = TypeCategory::of_column(d, &column);
                let value = parse(category, cell);
                // Spatial and enum/set text are kept as the server prints them.
                let plain = matches!(value, Value::Text(_) | Value::Other(_) | Value::Json(_));
                if !plain {
                    let back = canonical_text(&value, category.scalar(), t.engine);
                    // A float is the server's own text, parsed for sorting only.
                    if matches!(value, Value::Timestamp(_) | Value::Time(_)) {
                        // The server pads fractional seconds to the column's precision
                        // (`.000000`); the canonical text drops zeros. Same value either way.
                        assert_eq!(
                            parse(category, &back),
                            value,
                            "{}: {name} row {}",
                            t.name(),
                            r + 1
                        );
                    } else if !matches!(value, Value::Float(_)) {
                        assert_eq!(back, cell, "{}: {name} ({ty}) row {}", t.name(), r + 1);
                    }
                }
            }
        }
        // The third row is all NULL.
        assert!(rs.rows[2].iter().skip(1).all(|c| c.as_str().is_none()));
        run(&t, &s, &format!("DROP TABLE {table}"));
    }
}

#[test]
fn a_float_reads_as_the_value_the_server_compares() {
    let table = "phase16_typed_float";
    for t in targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
    {
        let s = t.connect();
        setup(&t, &s, table);
        let rs = page(&t, &s, table);
        let at = COLUMNS
            .iter()
            .position(|(n, _, _)| *n == "c_float")
            .expect("c_float")
            + 1;
        // 16777216 is representable and prints in full; the client's 6-digit text would be 16777200.
        assert_eq!(rs.rows[0][at].as_str(), Some("16777216"), "{}", t.name());
        run(&t, &s, &format!("DROP TABLE {table}"));
    }
}

#[test]
fn zero_dates_and_zero_parts_stay_as_the_text_the_server_prints() {
    let table = "phase16_typed_zero";
    for t in targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
    {
        let s = t.connect();
        run(&t, &s, &format!("DROP TABLE IF EXISTS {table}"));
        run(
            &t,
            &s,
            &format!("CREATE TABLE {table} (id INT PRIMARY KEY, d DATE, dt DATETIME)"),
        );
        run(&t, &s, "SET SESSION sql_mode = ''");
        run(
            &t,
            &s,
            &format!(
                "INSERT INTO {table} VALUES (1, '0000-00-00', '0000-00-00 00:00:00'), (2, '2024-00-10', NULL)"
            ),
        );
        let meta = block_on(s.table_columns(t.schema(), table)).expect("columns");
        let req = PageRequest {
            table: RelationRef {
                database: t.database().to_owned(),
                schema: t.schema().to_owned(),
                name: table.to_owned(),
                kind: RelationKind::Table,
            },
            columns: vec!["id".into(), "d".into(), "dt".into()],
            computed: vec![],
            order: vec![("id".into(), saveslot_core::Dir::Asc)],
            default_order: vec![],
            filter: None,
            value_filters: vec![],
            limit: 10,
            offset: 0,
        };
        let (rs, _) = block_on(s.fetch_page(&req, &meta)).expect("page");
        assert_eq!(rs.rows[0][1].as_str(), Some("0000-00-00"), "{}", t.name());
        assert_eq!(
            rs.rows[0][2].as_str(),
            Some("0000-00-00 00:00:00"),
            "{}",
            t.name()
        );
        assert_eq!(rs.rows[1][1].as_str(), Some("2024-00-10"), "{}", t.name());
        run(&t, &s, &format!("DROP TABLE {table}"));
    }
}

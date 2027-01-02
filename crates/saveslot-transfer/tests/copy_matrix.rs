//! Phase 13f: copying the type fixture between every pair of engines (SQLite, PostgreSQL,
//! CockroachDB, both directions and onto itself) with mapped types, its key and an index, then
//! comparing the copy with the fixture created natively on the target, as text, with `EXCEPT` both
//! ways. Columns whose values cannot survive a pair unchanged are listed with the reason. Tables
//! `phase13f_*`, dropped at the end.

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::load::{Creates, LoadSpec};
use saveslot_core::row_diff::{DiffMatch, DiffSide, RowChange, diff_rows};
use saveslot_core::table_copy::{
    CopyExtras, CopyMode, SourceShape, copy_ddl, load_target, map_columns, select_sql,
};
use saveslot_core::{Capabilities, Cell, EngineKind, StatementOutcome};
use saveslot_pg::SessionHandle;
use saveslot_transfer::copy::copy_stream;
use saveslot_transfer::{BATCH_ROWS, Control, ErrorPolicy, TransferError};

const SOURCE: &str = "phase13f_src";
const COPY: &str = "phase13f_copy";
const REFERENCE: &str = "phase13f_ref";
const SOURCE2: &str = "phase13f_src2";
const COPY2: &str = "phase13f_copy2";

const COLUMNS: [&str; 12] = [
    "id", "b", "i", "n", "f", "t", "d", "ts", "tstz", "by", "j", "u",
];

/// Columns that cannot be equal after the copy, and why.
fn differs(from: EngineKind, to: EngineKind, column: &str) -> Option<&'static str> {
    use EngineKind::*;
    match (from, to, column) {
        // SQLite's NUMERIC affinity stores 30 digits as a double; servers keep them all.
        (Sqlite, Postgres | Cockroach | MySql | MariaDb | DuckDb, "n") => {
            Some("SQLite rounded the source value")
        }
        (MySql | MariaDb, Sqlite, "n") => Some("SQLite stores it as a double"),
        _ => None,
    }
}

fn family(e: EngineKind) -> bool {
    matches!(e, EngineKind::MySql | EngineKind::MariaDb)
}

/// One value the way every engine would print it, for a comparison across engines.
fn normal(column: &str, v: &Cell) -> Cell {
    let Some(v) = v.as_str() else {
        return Cell::Null;
    };
    Cell::text(match column {
        "b" => match v {
            "t" | "true" | "TRUE" => "1".to_owned(),
            "f" | "false" | "FALSE" => "0".to_owned(),
            other => other.to_owned(),
        },
        // Trailing zeros follow the column's scale, not the value.
        "n" | "f" if v.contains('.') && !v.contains(['e', 'E']) => {
            v.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
        "ts" | "tstz" => {
            let v = v.strip_suffix("+00").unwrap_or(v);
            v.strip_suffix(".000000").unwrap_or(v).to_owned()
        }
        "j" => serde_json::from_str::<serde_json::Value>(v)
            .map_or_else(|_| v.to_owned(), |j| j.to_string()),
        _ => v.to_owned(),
    })
}

/// Every row of `table` by key, normalised.
fn normal_rows(t: &Target, s: &SessionHandle, table: &str, columns: &[&str]) -> Vec<Vec<Cell>> {
    if !family(t.engine) && t.engine != EngineKind::Sqlite {
        ok(t, &exec(s, "SET timezone = 'UTC'"), "timezone");
    }
    let list: Vec<String> = std::iter::once(&"id")
        .chain(columns)
        .map(|c| s.info().dialect().quote_ident(c).unwrap())
        .collect();
    let sql = format!("SELECT {} FROM {table} ORDER BY id", list.join(", "));
    let r = exec(s, &sql);
    ok(t, &r, &sql);
    match r.outcome {
        StatementOutcome::Rows(rs) => rs
            .rows
            .iter()
            .map(|row| {
                std::iter::once(&"id")
                    .chain(columns)
                    .zip(row)
                    .map(|(c, v)| normal(c, v))
                    .collect()
            })
            .collect(),
        other => panic!("{}: {sql}: {other:?}", t.name()),
    }
}

/// The round-trip check where no `EXCEPT` spans the two sides: rows matched by key, compared on
/// the client.
fn compare_on_the_client(
    (src, from): (&Target, &SessionHandle),
    (dst, to): (&Target, &SessionHandle),
    pair: &str,
) {
    let columns: Vec<&str> = COLUMNS
        .iter()
        .copied()
        .filter(|c| *c != "id" && differs(src.engine, dst.engine, c).is_none())
        .collect();
    let left = normal_rows(src, from, SOURCE, &columns);
    let right = normal_rows(dst, to, COPY, &columns);
    let names: Vec<String> = std::iter::once(&"id")
        .chain(&columns)
        .map(|c| (*c).to_owned())
        .collect();
    let side = |rows| DiffSide {
        columns: &names,
        rows,
    };
    let diff = diff_rows(
        side(&left),
        side(&right),
        &DiffMatch::Key(vec!["id".into()]),
    )
    .unwrap();
    let different: Vec<String> = diff
        .rows
        .iter()
        .filter(|r| r.change != RowChange::Same)
        .map(|r| {
            let row = |i: Option<usize>, rows: &[Vec<Cell>]| i.map(|i| format!("{:?}", rows[i]));
            format!(
                "{:?}: {:?} / {:?}",
                r.change,
                row(r.left, &left),
                row(r.right, &right)
            )
        })
        .collect();
    assert!(different.is_empty(), "{pair}: {different:#?}");
    assert_eq!(diff.summary.same, 4, "{pair}");
}

fn scalar(t: &Target, s: &SessionHandle, sql: &str) -> String {
    let r = exec(s, sql);
    ok(t, &r, sql);
    match r.outcome {
        StatementOutcome::Rows(rs) => rs.rows[0][0].as_str().unwrap_or("").to_owned(),
        other => panic!("{}: {sql}: {other:?}", t.name()),
    }
}

/// Copy `SOURCE` from `src` into `COPY` on `dst`.
fn copy(
    src: &Target,
    from: &SessionHandle,
    dst: &Target,
    to: &SessionHandle,
    mode: CopyMode,
    policy: ErrorPolicy,
) -> Result<saveslot_transfer::import::ImportSummary, TransferError> {
    copy_named(src, from, dst, to, (SOURCE, COPY), mode, policy)
}

/// Copy table `names.0` from `src` into `names.1` on `dst`.
fn copy_named(
    src: &Target,
    from: &SessionHandle,
    dst: &Target,
    to: &SessionHandle,
    (source, copy): (&str, &str),
    mode: CopyMode,
    policy: ErrorPolicy,
) -> Result<saveslot_transfer::import::ImportSummary, TransferError> {
    let desc = block_on(from.describe_table(src.database(), src.schema(), source)).unwrap();
    // The fixture has a 30-digit number, which the type DuckDB gets for an unbounded one does not
    // hold: the user would set the column's type, as here.
    let overrides: Vec<Option<String>> = desc
        .columns
        .iter()
        .map(|c| {
            (dst.engine == EngineKind::DuckDb && c.name == "n").then(|| "DECIMAL(38,3)".to_owned())
        })
        .collect();
    let columns = map_columns(src.engine, dst.engine, &desc.columns, &overrides);
    let target = load_target(None, copy, &columns);
    let ddl = copy_ddl(
        dst.engine,
        &target,
        &columns,
        mode,
        &SourceShape::of(&desc),
        CopyExtras {
            indexes: true,
            foreign_keys: false,
        },
    )
    .unwrap();
    let spec = LoadSpec {
        target,
        creates: match mode {
            CopyMode::Create => Some(Creates::NewTable),
            CopyMode::Replace => Some(Creates::Replacement),
            CopyMode::Append => None,
        },
        setup_sql: ddl.setup,
        finish_sql: ddl.finish,
        truncate: false,
        disable_triggers: false,
        commit_every: None,
    };
    let sql =
        select_sql(src.engine, dst.engine, src.schema(), source, &columns).unwrap() + " ORDER BY 1";
    let control = Control::default();
    block_on(async {
        let mut stream = from.stream(&sql, vec![], BATCH_ROWS, false).await.unwrap();
        let loader = to.load(spec).await.map_err(TransferError::Source)?;
        copy_stream(&mut stream, loader, columns.len(), policy, &control).await
    })
}

#[test]
fn the_type_fixture_copies_between_every_pair_of_engines() {
    let all = targets();
    for src in &all {
        let from = src.connect();
        src.create_type_fixture(&from, SOURCE);
        let prefix = if family(src.engine) { "(20)" } else { "" };
        let index = format!("CREATE INDEX phase13f_src_t_idx ON {SOURCE} (t{prefix})");
        ok(src, &exec(&from, &index), &index);
        for dst in &all {
            let pair = format!("{} → {}", src.name(), dst.name());
            let to = dst.connect();
            dst.drop_table(&to, COPY);
            dst.create_type_fixture(&to, REFERENCE);
            let s = copy(src, &from, dst, &to, CopyMode::Create, ErrorPolicy::Stop)
                .unwrap_or_else(|e| panic!("{pair}: {e}"));
            assert_eq!((s.loaded, s.rejected), (4, 0), "{pair}");
            if family(src.engine) || family(dst.engine) {
                compare_on_the_client((src, &from), (dst, &to), &pair);
                let dup = exec(&to, &format!("INSERT INTO {COPY} (id) VALUES (1)"));
                assert!(
                    matches!(dup.outcome, StatementOutcome::Error(_)),
                    "{pair}: the primary key was copied"
                );
                dst.drop_table(&to, COPY);
                dst.drop_table(&to, REFERENCE);
                continue;
            }
            let mut bad = Vec::new();
            for c in COLUMNS {
                if differs(src.engine, dst.engine, c).is_some() {
                    continue;
                }
                // `by` is a reserved word in DuckDB.
                let c = match (dst.engine, c) {
                    (EngineKind::DuckDb, "by") => "\"by\"",
                    (_, c) => c,
                };
                for (a, b) in [(COPY, REFERENCE), (REFERENCE, COPY)] {
                    let sql = format!(
                        "SELECT count(*) FROM (SELECT id, CAST({c} AS TEXT) FROM {a} \
                         EXCEPT SELECT id, CAST({c} AS TEXT) FROM {b}) AS x"
                    );
                    if scalar(dst, &to, &sql) != "0" {
                        let rows = format!(
                            "SELECT string_agg(CAST(id AS TEXT) || '=' || coalesce(CAST({c} AS TEXT), 'NULL'), ' | ') FROM {a}"
                        );
                        let rows = if dst.engine == EngineKind::Sqlite {
                            rows.replace("string_agg(", "group_concat(")
                        } else {
                            rows
                        };
                        bad.push(format!("{c} in {a}: {}", scalar(dst, &to, &rows)));
                        break;
                    }
                }
            }
            assert!(bad.is_empty(), "{pair}: {bad:#?}");
            // The key and the index came along: a duplicate id is refused.
            let dup = exec(&to, &format!("INSERT INTO {COPY} (id) VALUES (1)"));
            assert!(
                matches!(dup.outcome, StatementOutcome::Error(_)),
                "{pair}: the primary key was copied"
            );
            dst.drop_table(&to, COPY);
            dst.drop_table(&to, REFERENCE);
        }
        src.drop_table(&from, SOURCE);
    }
}

#[test]
fn replace_and_append_and_a_bad_row_under_each_policy() {
    for t in targets() {
        // The source streams on one session while the other loads.
        let (s, w) = (t.connect(), t.connect());
        let name = t.name();
        t.create_type_fixture(&s, SOURCE2);
        t.drop_table(&s, COPY2);
        // Same engine, same database: the copy is a second table.
        copy_named(
            &t,
            &s,
            &t,
            &w,
            (SOURCE2, COPY2),
            CopyMode::Create,
            ErrorPolicy::Stop,
        )
        .unwrap();
        // Appending the same rows again breaks the key on every row.
        let stop = copy_named(
            &t,
            &s,
            &t,
            &w,
            (SOURCE2, COPY2),
            CopyMode::Append,
            ErrorPolicy::Stop,
        );
        // A key that is already there is reported with its row where a row can be tried alone;
        // DuckDB names the key.
        let skips = t.engine.capabilities().contains(Capabilities::SAVEPOINTS);
        match &stop {
            Err(TransferError::Row(e)) if skips => assert_eq!(e.row, 1, "{name}"),
            Err(TransferError::Source(e)) if !skips => {
                assert!(e.to_string().contains("Duplicate key"), "{name}: {e}")
            }
            other => panic!("{name}: {other:?}"),
        }
        assert_eq!(
            scalar(&t, &s, &format!("SELECT count(*) FROM {COPY2}")),
            "4"
        );
        // Without savepoints a refused row cannot be skipped: DuckDB's own suite checks that.
        if skips {
            exec(&s, &format!("DELETE FROM {COPY2} WHERE id IN (2, 4)"));
            let skip = copy_named(
                &t,
                &s,
                &t,
                &w,
                (SOURCE2, COPY2),
                CopyMode::Append,
                ErrorPolicy::SkipAndLog { max_errors: 10 },
            )
            .unwrap();
            assert_eq!((skip.loaded, skip.rejected), (2, 2), "{name}");
            assert_eq!(
                skip.errors[0].row, 1,
                "{name}: rows are numbered in the source"
            );
            let too_many = copy_named(
                &t,
                &s,
                &t,
                &w,
                (SOURCE2, COPY2),
                CopyMode::Append,
                ErrorPolicy::SkipAndLog { max_errors: 1 },
            );
            assert!(
                matches!(too_many, Err(TransferError::TooManyErrors { .. })),
                "{name}"
            );
        }
        exec(&s, &format!("DELETE FROM {COPY2}"));
        exec(&s, &format!("INSERT INTO {COPY2} (id) VALUES (99)"));
        let replaced = copy_named(
            &t,
            &s,
            &t,
            &w,
            (SOURCE2, COPY2),
            CopyMode::Replace,
            ErrorPolicy::Stop,
        )
        .unwrap();
        assert_eq!(replaced.loaded, 4, "{name}");
        assert_eq!(
            scalar(
                &t,
                &s,
                &format!("SELECT count(*) FROM {COPY2} WHERE id = 99")
            ),
            "0",
            "{name}: replace starts from an empty table"
        );
        t.drop_table(&s, COPY2);
        t.drop_table(&s, SOURCE2);
    }
}

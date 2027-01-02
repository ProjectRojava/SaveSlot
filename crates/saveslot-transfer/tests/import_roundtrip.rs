//! Phase 13e acceptance (criterion 1): the type fixture exported in every format that has a
//! reader (CSV, TSV, JSON lines, a JSON array plain and typed, Excel, Parquet) imports into a new
//! table with the same column types, and `EXCEPT` both ways is empty, on every engine. Also: a bad
//! row under each error policy. Tables `phase13e_rt*`, dropped at the end.

use std::path::Path;

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::load::{LoadColumn, LoadSpec, LoadTarget, auto_match, create_table_sql};
use saveslot_core::{Capabilities, EngineKind, StatementOutcome};
use saveslot_pg::SessionHandle;
use saveslot_transfer::import::{ColumnMap, import_stream};
use saveslot_transfer::read::{ImportFormat, ReadOptions, open};
use saveslot_transfer::{
    BATCH_ROWS, Compression, Control, ErrorPolicy, ExportFormat, ExportOptions, FileSink,
    JsonOptions, TransferError, export_stream,
};

const TABLE: &str = "phase13e_rt_types";
const COPY: &str = "phase13e_rt_copy";

/// The fixture's columns with each engine's types (as `create_type_fixture` declares them).
fn fixture_columns(engine: EngineKind) -> Vec<LoadColumn> {
    if matches!(engine, EngineKind::MySql | EngineKind::MariaDb) {
        let uuid = if engine == EngineKind::MariaDb {
            "uuid"
        } else {
            "char(36)"
        };
        return [
            ("id", "int"),
            ("b", "tinyint(1)"),
            ("i", "bigint"),
            ("n", "decimal(40,3)"),
            ("f", "double"),
            ("t", "text"),
            ("d", "date"),
            ("ts", "datetime"),
            ("tstz", "timestamp"),
            ("by", "varbinary(64)"),
            ("j", "json"),
            ("u", uuid),
        ]
        .into_iter()
        .map(|(n, t)| LoadColumn {
            name: n.into(),
            type_name: t.into(),
        })
        .collect();
    }
    let lite = engine == EngineKind::Sqlite;
    let pick = |pg: &str, sqlite: &str| if lite { sqlite } else { pg }.to_owned();
    [
        ("id", pick("integer", "INTEGER")),
        ("b", pick("boolean", "BOOLEAN")),
        ("i", pick("bigint", "BIGINT")),
        // A bare `numeric` holds 18 digits in DuckDB.
        (
            "n",
            pick(
                if engine == EngineKind::DuckDb {
                    "DECIMAL(38,3)"
                } else {
                    "numeric"
                },
                "NUMERIC",
            ),
        ),
        ("f", pick("double precision", "DOUBLE PRECISION")),
        ("t", pick("text", "TEXT")),
        ("d", pick("date", "TEXT")),
        ("ts", pick("timestamp", "TEXT")),
        ("tstz", pick("timestamptz", "TEXT")),
        ("by", pick("bytea", "BLOB")),
        (
            "j",
            pick(
                if engine == EngineKind::DuckDb {
                    "JSON"
                } else {
                    "jsonb"
                },
                "TEXT",
            ),
        ),
        ("u", pick("uuid", "TEXT")),
    ]
    .into_iter()
    .map(|(n, t)| LoadColumn {
        name: n.into(),
        type_name: t,
    })
    .collect()
}

fn export(s: &SessionHandle, opts: ExportOptions, path: &Path) {
    let control = Control::default();
    let file = std::fs::File::create(path).unwrap();
    let sink = FileSink::spawn(file, opts, Compression::None, control.clone(), |f| {
        f.sync_all()
    })
    .unwrap();
    let sql = format!("SELECT * FROM {TABLE} ORDER BY id");
    block_on(async {
        let mut stream = s.stream(&sql, vec![], BATCH_ROWS, false).await.unwrap();
        export_stream(&mut stream, sink, &control).await
    })
    .unwrap();
}

fn scalar(t: &Target, s: &SessionHandle, sql: &str) -> String {
    let r = exec(s, sql);
    ok(t, &r, sql);
    match r.outcome {
        StatementOutcome::Rows(rs) => rs.rows[0][0].as_str().unwrap_or("").to_owned(),
        other => panic!("{}: {sql}: {other:?}", t.name()),
    }
}

/// Import `path` into a new table `table` with `columns`, matched by name.
fn import(
    s: &SessionHandle,
    path: &Path,
    opts: &ReadOptions,
    table: &str,
    columns: Vec<LoadColumn>,
    policy: ErrorPolicy,
    create: bool,
) -> Result<saveslot_transfer::import::ImportSummary, TransferError> {
    let source = open(path, opts)?;
    let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
    let matched = auto_match(source.columns(), &names);
    let mut map = vec![None; names.len()];
    for (src, dst) in matched.iter().enumerate() {
        if let Some(d) = dst {
            map[*d] = Some(src);
        }
    }
    let target = LoadTarget {
        schema: None,
        table: table.into(),
        columns,
    };
    let spec = LoadSpec {
        creates: create.then_some(saveslot_core::load::Creates::NewTable),
        setup_sql: if create {
            vec![create_table_sql(s.info().dialect(), &target).unwrap()]
        } else {
            vec![]
        },
        finish_sql: vec![],
        target: target.clone(),
        truncate: false,
        disable_triggers: false,
        commit_every: None,
    };
    let columns = map
        .into_iter()
        .map(|m| ColumnMap {
            source: m.expect("every column is in the file"),
            transform: Default::default(),
        })
        .collect();
    let control = Control::default();
    block_on(async {
        let loader = s.load(spec).await.map_err(TransferError::Source)?;
        import_stream(source, loader, columns, policy, &control).await
    })
}

#[test]
fn every_readable_format_round_trips_the_type_fixture_on_every_engine() {
    for t in targets() {
        let s = t.connect();
        t.create_type_fixture(&s, TABLE);
        let dir = tempfile::tempdir().unwrap();
        let mut cases = vec![
            (ExportFormat::Csv, ImportFormat::Csv, false),
            (ExportFormat::Tsv, ImportFormat::Tsv, false),
            (ExportFormat::Ndjson, ImportFormat::JsonLines, false),
            (ExportFormat::Ndjson, ImportFormat::JsonLines, true),
            (ExportFormat::Json, ImportFormat::JsonArray, false),
            (ExportFormat::Json, ImportFormat::JsonArray, true),
            (ExportFormat::Excel, ImportFormat::Excel, false),
        ];
        if cfg!(feature = "parquet") {
            cases.push((ExportFormat::Parquet, ImportFormat::Parquet, false));
        }
        for (ef, imf, typed) in cases {
            let what = format!("{} {} (typed: {typed})", t.name(), imf.label());
            let path = dir.path().join(format!("rt.{}", ef.extension()));
            let opts = ExportOptions {
                format: ef,
                source: t.engine,
                json: JsonOptions { typed },
                ..ExportOptions::default()
            };
            export(&s, opts, &path);
            t.drop_table(&s, COPY);
            let summary = import(
                &s,
                &path,
                &ReadOptions::new(imf),
                COPY,
                fixture_columns(t.engine),
                ErrorPolicy::Stop,
                true,
            )
            .unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!((summary.loaded, summary.rejected), (4, 0), "{what}");
            // Excel has no NULL: an empty string and an empty cell read back alike (documented),
            // so `t` is compared with '' as NULL there; every other value must be identical.
            let by = match t.engine {
                EngineKind::MySql | EngineKind::MariaDb => "`by`",
                // A reserved word there.
                EngineKind::DuckDb => "\"by\"",
                _ => "by",
            };
            let cols = if imf == ImportFormat::Excel {
                format!("id, b, i, n, f, NULLIF(t, '') AS t, d, ts, tstz, {by}, j, u")
            } else {
                "*".to_owned()
            };
            for (a, b) in [(TABLE, COPY), (COPY, TABLE)] {
                let sql = format!(
                    "SELECT count(*) FROM (SELECT {cols} FROM {a} EXCEPT SELECT {cols} FROM {b}) AS x"
                );
                if scalar(&t, &s, &sql) != "0" {
                    let rows = |x: &str, y: &str| {
                        let q = format!("SELECT {cols} FROM {x} EXCEPT SELECT {cols} FROM {y}");
                        match exec(&s, &q).outcome {
                            StatementOutcome::Rows(rs) => format!("{:?}", rs.rows),
                            o => format!("{o:?}"),
                        }
                    };
                    panic!(
                        "{what}: {a} EXCEPT {b} is not empty:\n{a}: {}\n{b}: {}",
                        rows(a, b),
                        rows(b, a)
                    );
                }
            }
        }
        t.drop_table(&s, COPY);
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn bad_rows_follow_the_error_policy() {
    for t in targets() {
        let s = t.connect();
        let table = "phase13e_rt_policy";
        t.drop_table(&s, table);
        let create = format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY, n INTEGER NOT NULL)");
        ok(&t, &exec(&s, &create), &create);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("in.csv");
        // Line 4 has a missing field (the reader rejects it); line 5 has no `n` (the server does).
        std::fs::write(&path, "id,n\n1,10\n2,20\n3\n4,\n5,50\n").unwrap();
        let cols = || {
            vec![
                LoadColumn {
                    name: "id".into(),
                    type_name: "integer".into(),
                },
                LoadColumn {
                    name: "n".into(),
                    type_name: "integer".into(),
                },
            ]
        };
        let opts = ReadOptions::new(ImportFormat::Csv);
        let count = format!("SELECT count(*) FROM {table}");

        let e = import(&s, &path, &opts, table, cols(), ErrorPolicy::Stop, false)
            .expect_err("stop fails");
        assert!(e.to_string().contains("line 4"), "{}: {e}", t.name());
        assert_eq!(scalar(&t, &s, &count), "0", "{}: rolled back", t.name());

        let rejects = dir.path().join("rejects.csv");
        // Skipping a row the database refuses takes a savepoint: without one it says so.
        if !t.engine.capabilities().contains(Capabilities::SAVEPOINTS) {
            let policy = ErrorPolicy::WriteRejects { path: rejects };
            let e = import(&s, &path, &opts, table, cols(), policy, false).expect_err("refused");
            assert!(e.to_string().contains("no savepoints"), "{}: {e}", t.name());
            assert_eq!(scalar(&t, &s, &count), "0", "{}: rolled back", t.name());
            t.drop_table(&s, table);
            continue;
        }
        let sum = import(
            &s,
            &path,
            &opts,
            table,
            cols(),
            ErrorPolicy::WriteRejects {
                path: rejects.clone(),
            },
            false,
        )
        .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        assert_eq!((sum.loaded, sum.rejected), (3, 2), "{}", t.name());
        let lines: Vec<_> = sum.errors.iter().map(|e| e.line).collect();
        assert_eq!(lines, [Some(4), Some(5)], "{}", t.name());
        let not_null = if matches!(t.engine, EngineKind::MySql | EngineKind::MariaDb) {
            "23000"
        } else {
            "23502"
        };
        assert!(
            sum.errors[1].message.contains(not_null),
            "{}",
            sum.errors[1]
        );
        assert_eq!(std::fs::read_to_string(&rejects).unwrap(), "3\n4,\n");
        assert_eq!(scalar(&t, &s, &count), "3", "{}", t.name());

        let truncated = ErrorPolicy::SkipAndLog { max_errors: 1 };
        let e = import(&s, &path, &opts, table, cols(), truncated, false).expect_err("too many");
        assert!(matches!(e, TransferError::TooManyErrors { .. }), "{e}");
        assert_eq!(
            scalar(&t, &s, &count),
            "3",
            "{}: the failed import left nothing",
            t.name()
        );
        t.drop_table(&s, table);
    }
}

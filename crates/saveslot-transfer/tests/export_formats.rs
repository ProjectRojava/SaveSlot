//! Phase 13c acceptance: every export format writes the type fixture table on every engine
//! (SQLite always; PostgreSQL and CockroachDB when their test URLs are set). Each file is read back
//! by a format-specific check, and the SQL formats are run against the server: `INSERT` into an
//! empty copy must reproduce the table exactly, `UPDATE` and upsert must run and change nothing.

use std::path::Path;

use calamine::{Reader, Xlsx};
#[cfg(feature = "parquet")]
use parquet::file::reader::{FileReader, SerializedFileReader};
use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::StatementOutcome;
use saveslot_core::sql::split;
use saveslot_transfer::{
    BATCH_ROWS, Compression, Control, CsvReadOptions, CsvReader, ErrorPolicy, ExportFormat,
    ExportOptions, FileSink, Rejects, SqlOptions, export_stream,
};

const SKIP_MYSQL: &str =
    "the type fixture is written in PostgreSQL types; the MySQL form of exports arrives in 16i";

const TABLE: &str = "phase13c_types";
const COPY: &str = "phase13c_types_copy";
const ROWS: usize = 4;

fn export(t: &Target, s: &saveslot_pg::SessionHandle, opts: ExportOptions, path: &Path) {
    let control = Control::default();
    let file = std::fs::File::create(path).unwrap();
    let sink = FileSink::spawn(file, opts, Compression::None, control.clone(), |f| {
        f.sync_all()
    })
    .unwrap();
    let sql = format!("SELECT * FROM {TABLE} ORDER BY id");
    let n = block_on(async {
        let mut stream = s.stream(&sql, vec![], BATCH_ROWS, false).await.unwrap();
        export_stream(&mut stream, sink, &control).await
    })
    .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
    assert_eq!(n, ROWS as u64, "{}", t.name());
}

/// Run every statement of a SQL file; each must succeed.
fn run_script(t: &Target, s: &saveslot_pg::SessionHandle, sql: &str) {
    for span in split(sql) {
        let stmt = &sql[span.byte_range];
        ok(t, &exec(s, stmt), stmt);
    }
}

fn count(t: &Target, s: &saveslot_pg::SessionHandle, sql: &str) -> String {
    let r = exec(s, sql);
    ok(t, &r, sql);
    match r.outcome {
        StatementOutcome::Rows(rs) => rs.rows[0][0].as_str().unwrap_or("").to_owned(),
        other => panic!("{}: {sql}: {other:?}", t.name()),
    }
}

#[test]
fn every_format_exports_the_type_fixture_on_every_engine() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        t.create_type_fixture(&s, TABLE);
        let dir = tempfile::tempdir().unwrap();
        for &format in ExportFormat::ALL {
            let path = dir.path().join(format!("out.{}", format.extension()));
            let opts = ExportOptions {
                format,
                source: t.engine,
                title: TABLE.into(),
                sql: SqlOptions {
                    target: t.engine,
                    table: vec![COPY.into()],
                    key: vec!["id".into()],
                    rows_per_statement: 3,
                    ..SqlOptions::default()
                },
                ..ExportOptions::default()
            };
            export(&t, &s, opts, &path);
            let what = format!("{} {}", t.name(), format.label());
            let text = || std::fs::read_to_string(&path).unwrap();
            match format {
                ExportFormat::Csv | ExportFormat::Tsv => {
                    let mut o = CsvReadOptions::default();
                    if format == ExportFormat::Tsv {
                        o.delimiter = '\t';
                    }
                    let mut r = CsvReader::new(
                        std::fs::File::open(&path)
                            .map(std::io::BufReader::new)
                            .unwrap(),
                        o,
                    )
                    .unwrap();
                    assert_eq!(r.header().unwrap().unwrap().len(), 12, "{what}");
                    let mut rej = Rejects::new(ErrorPolicy::Stop).unwrap();
                    let rows = r.read_rows(100, 12, &mut rej).unwrap();
                    assert_eq!(rows.len(), ROWS, "{what}");
                    assert!(
                        rows[1][5]
                            .as_str()
                            .unwrap()
                            .contains("\"quoted\" <b>&amp; | x\nline2 café"),
                        "{what}: {:?}",
                        rows[1][5]
                    );
                }
                ExportFormat::Json => {
                    let v: serde_json::Value = serde_json::from_str(&text()).unwrap();
                    assert_eq!(v.as_array().unwrap().len(), ROWS, "{what}");
                }
                ExportFormat::Ndjson => {
                    let lines: Vec<serde_json::Value> = text()
                        .lines()
                        .map(|l| serde_json::from_str(l).unwrap())
                        .collect();
                    assert_eq!(lines.len(), ROWS, "{what}");
                }
                ExportFormat::Xml => {
                    let x = text();
                    assert_eq!(x.matches("<row>").count(), ROWS, "{what}");
                    assert!(x.contains("&lt;b&gt;&amp;amp;"), "{what}");
                }
                ExportFormat::Html => {
                    assert_eq!(text().matches("<tr><td").count(), ROWS, "{what}");
                }
                ExportFormat::Markdown => {
                    assert_eq!(text().lines().count(), ROWS + 2, "{what}");
                }
                ExportFormat::Excel => {
                    let mut x: Xlsx<_> = calamine::open_workbook(&path).unwrap();
                    let r = x.worksheet_range("Sheet1").unwrap();
                    assert_eq!(r.height(), ROWS + 1, "{what}");
                }
                #[cfg(feature = "parquet")]
                ExportFormat::Parquet => {
                    let r = SerializedFileReader::new(std::fs::File::open(&path).unwrap()).unwrap();
                    assert_eq!(
                        r.metadata().file_metadata().num_rows(),
                        ROWS as i64,
                        "{what}"
                    );
                }
                ExportFormat::SqlInsert => {
                    t.create_type_fixture(&s, COPY);
                    run_script(&t, &s, &format!("DELETE FROM {COPY}"));
                    run_script(&t, &s, &text());
                    // Same rows both ways: nothing was lost or changed by the round trip.
                    for (a, b) in [(TABLE, COPY), (COPY, TABLE)] {
                        let q = format!(
                            "SELECT count(*) FROM (SELECT * FROM {a} EXCEPT SELECT * FROM {b}) AS d"
                        );
                        assert_eq!(count(&t, &s, &q), "0", "{what}: {a} EXCEPT {b}");
                    }
                }
                ExportFormat::Template => unreachable!("not in ExportFormat::ALL"),
                ExportFormat::SqlUpdate | ExportFormat::SqlUpsert => {
                    // Runs against the copy made by the INSERT check (ALL lists INSERT first).
                    run_script(&t, &s, &text());
                    let q = format!(
                        "SELECT count(*) FROM (SELECT * FROM {TABLE} EXCEPT SELECT * FROM {COPY}) AS d"
                    );
                    assert_eq!(count(&t, &s, &q), "0", "{what}");
                }
            }
        }
        t.drop_table(&s, COPY);
        t.drop_table(&s, TABLE);
        s.close();
    }
}

#[test]
fn every_shipped_template_exports_the_type_fixture_on_every_engine() {
    use saveslot_transfer::template::{EXAMPLES, Template};
    const T: &str = "phase13d_types";
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        t.create_type_fixture(&s, T);
        let dir = tempfile::tempdir().unwrap();
        for (name, source) in EXAMPLES {
            let template = Template::compile(name, source).unwrap();
            let path = dir.path().join(format!("out.{}", template.extension()));
            let control = Control::default();
            let opts = ExportOptions {
                format: ExportFormat::Template,
                template: Some(template),
                source: t.engine,
                source_kind: "table",
                title: T.into(),
                ..ExportOptions::default()
            };
            let file = std::fs::File::create(&path).unwrap();
            let sink = FileSink::spawn(file, opts, Compression::None, control.clone(), |f| {
                f.sync_all()
            })
            .unwrap();
            let sql = format!("SELECT * FROM {T} ORDER BY id");
            let n = block_on(async {
                let mut stream = s.stream(&sql, vec![], BATCH_ROWS, false).await.unwrap();
                export_stream(&mut stream, sink, &control).await
            })
            .unwrap_or_else(|e| panic!("{} {name}: {e}", t.name()));
            assert_eq!(n, ROWS as u64, "{} {name}", t.name());
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains("caf\u{e9}"), "{} {name}: {text}", t.name());
        }
        t.drop_table(&s, T);
        s.close();
    }
}

//! 10 million rows imported from a CSV file into PostgreSQL: time and memory, next to what
//! `\copy` of `psql` needs for the same file. Ignored by default (a minute, 600 MB of disk):
//! `cargo test --release -p saveslot-transfer --test import_perf -- --ignored --nocapture`.
//! `SAVESLOT_PERF_ROWS` changes the row count; `SAVESLOT_TEST_PSQL` names a `psql` to compare with.

use std::io::Write as _;
use std::path::Path;
use std::time::Instant;

use saveslot_conformance::{block_on, exec, ok, rss_mb, targets};
use saveslot_core::EngineKind;
use saveslot_core::load::{LoadColumn, LoadSpec, LoadTarget};
use saveslot_transfer::import::{ColumnMap, import_stream};
use saveslot_transfer::read::{ImportFormat, ReadOptions, open};
use saveslot_transfer::{Control, ErrorPolicy};

const TABLE: &str = "phase18_import_perf";
const COLUMNS: [(&str, &str); 4] = [
    ("id", "integer"),
    ("name", "text"),
    ("amount", "numeric(10,2)"),
    ("flag", "boolean"),
];

fn write_file(path: &Path, rows: u64) {
    let file = std::fs::File::create(path).expect("a temporary file");
    let mut out = std::io::BufWriter::new(file);
    writeln!(out, "id,name,amount,flag").expect("room on the disk");
    for i in 1..=rows {
        writeln!(out, "{i},name-{i},{}.00,{}", i % 1000, i % 2 == 0).expect("room on the disk");
    }
    out.flush().expect("room on the disk");
}

/// Processor seconds of this process so far, as `ps` prints them (`m:ss.cc`, or `hh:mm:ss`).
fn cpu_seconds() -> f64 {
    let ps = std::process::Command::new("ps")
        .args(["-o", "time=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&ps.stdout)
        .trim()
        .split(':')
        .fold(0.0, |all, part| all * 60.0 + part.parse().unwrap_or(0.0))
}

/// Seconds `psql` needs, if one is named.
fn psql_seconds(path: &Path) -> Option<f64> {
    let program = std::env::var("SAVESLOT_TEST_PSQL").ok()?;
    let url = std::env::var("SAVESLOT_TEST_PG_URL").ok()?;
    let started = Instant::now();
    let done = std::process::Command::new(program)
        .args([&url, "-q", "-c"])
        .arg(format!("\\copy {TABLE} from stdin csv header"))
        .stdin(std::fs::File::open(path).expect("the file was written"))
        .status()
        .expect("psql runs");
    assert!(done.success());
    Some(started.elapsed().as_secs_f64())
}

#[test]
#[ignore = "measurement, run by hand"]
fn ten_million_rows_import_from_csv_with_flat_memory() {
    let all = targets();
    let Some(t) = all.iter().find(|t| t.engine == EngineKind::Postgres) else {
        eprintln!("needs SAVESLOT_TEST_PG_URL");
        return;
    };
    let rows: u64 = std::env::var("SAVESLOT_PERF_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000_000);
    let path = std::env::temp_dir().join(format!("{TABLE}.csv"));
    write_file(&path, rows);
    let columns = COLUMNS.map(|(n, t)| format!("{n} {t}")).join(", ");
    let s = t.connect();
    let empty = || {
        for sql in [
            format!("DROP TABLE IF EXISTS {TABLE}"),
            format!("CREATE TABLE {TABLE} ({columns})"),
        ] {
            ok(t, &exec(&s, &sql), &sql);
        }
    };
    empty();

    let (before, cpu) = (rss_mb(), cpu_seconds());
    let started = Instant::now();
    let source = open(&path, &ReadOptions::new(ImportFormat::Csv)).expect("the file opens");
    let spec = LoadSpec {
        creates: None,
        setup_sql: vec![],
        finish_sql: vec![],
        target: LoadTarget {
            schema: None,
            table: TABLE.into(),
            columns: COLUMNS
                .map(|(name, type_name)| LoadColumn {
                    name: name.into(),
                    type_name: type_name.into(),
                })
                .into(),
        },
        truncate: false,
        disable_triggers: false,
        commit_every: None,
    };
    let map = (0..COLUMNS.len())
        .map(|source| ColumnMap {
            source,
            transform: Default::default(),
        })
        .collect();
    let control = Control::default();
    let done = block_on(async {
        let loader = s.load(spec).await.expect("the load starts");
        import_stream(source, loader, map, ErrorPolicy::Stop, &control).await
    })
    .expect("the import ends well");
    let secs = started.elapsed().as_secs_f64();
    let (grown, cpu) = (rss_mb() - before, cpu_seconds() - cpu);
    assert_eq!(done.loaded, rows);
    println!(
        "CSV → PostgreSQL: {rows} rows in {secs:.1} s ({:.0} rows/s), {cpu:.1} s of processor \
         time, RSS +{grown:.0} MB",
        rows as f64 / secs
    );
    assert!(grown < 200.0, "memory grew by {grown:.0} MB");
    empty();
    if let Some(psql) = psql_seconds(&path) {
        println!("psql \\copy of the same file: {psql:.1} s");
    }
    exec(&s, &format!("DROP TABLE {TABLE}"));
    std::fs::remove_file(path).ok();
}

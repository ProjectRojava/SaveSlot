//! Phase 13f acceptance (criterion 2): 10M rows copied PostgreSQL → SQLite and SQLite →
//! CockroachDB keep memory flat (< 200 MB RSS growth), and the PostgreSQL side reads within 2× of
//! `psql \copy`. Ignored by default (several minutes, about a GB of disk); run with
//! `cargo test -p saveslot-transfer --test copy_perf -- --ignored --nocapture`.
//! `SAVESLOT_PERF_ROWS` changes the row count; `SAVESLOT_TEST_PSQL` names a `psql` to compare
//! with (without it the comparison is skipped).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::EngineKind;
use saveslot_core::load::LoadSpec;
use saveslot_core::table_copy::{
    CopyExtras, CopyMode, SourceShape, copy_ddl, load_target, map_columns, select_sql,
};
use saveslot_transfer::copy::copy_stream;
use saveslot_transfer::{BATCH_ROWS, Control, ErrorPolicy};

const TABLE: &str = "phase13f_perf";

fn rss_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok())
        })
        .map_or(0.0, |kb| kb / 1024.0)
}

fn rows() -> u64 {
    std::env::var("SAVESLOT_PERF_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000_000)
}

/// Copy `TABLE` from `src` to `dst` (replacing it there); returns (seconds, peak RSS growth MB).
fn measure(src: &Target, dst: &Target) -> (f64, f64) {
    let (from, to) = (src.connect(), dst.connect());
    let desc = block_on(from.describe_table(src.database(), src.schema(), TABLE)).unwrap();
    let columns = map_columns(src.engine, dst.engine, &desc.columns, &[]);
    let target = load_target(None, TABLE, &columns);
    let ddl = copy_ddl(
        dst.engine,
        &target,
        &columns,
        CopyMode::Replace,
        &SourceShape::of(&desc),
        CopyExtras::default(),
    )
    .unwrap();
    let spec = LoadSpec {
        target,
        creates: None,
        setup_sql: ddl.setup,
        finish_sql: ddl.finish,
        truncate: false,
        disable_triggers: false,
        commit_every: None,
    };
    let sql = select_sql(src.engine, dst.engine, src.schema(), TABLE, &columns).unwrap();
    let baseline = rss_mb();
    let done = Arc::new(AtomicBool::new(false));
    let d2 = done.clone();
    let sampler = std::thread::spawn(move || {
        let mut peak = rss_mb();
        while !d2.load(Ordering::SeqCst) {
            peak = peak.max(rss_mb());
            std::thread::sleep(Duration::from_millis(50));
        }
        peak
    });
    let started = Instant::now();
    let control = Control::default();
    let summary = block_on(async {
        let mut stream = from.stream(&sql, vec![], BATCH_ROWS, false).await.unwrap();
        let loader = to.load(spec).await.unwrap();
        copy_stream(
            &mut stream,
            loader,
            columns.len(),
            ErrorPolicy::Stop,
            &control,
        )
        .await
    })
    .unwrap();
    let secs = started.elapsed().as_secs_f64();
    done.store(true, Ordering::SeqCst);
    let peak = sampler.join().unwrap();
    assert_eq!(summary.loaded, rows());
    (secs, peak - baseline)
}

/// Seconds `psql \copy (SELECT …) TO /dev/null` takes, when a `psql` is given.
fn psql_copy_seconds(pg: &Target) -> Option<f64> {
    let psql = std::env::var("SAVESLOT_TEST_PSQL").ok()?;
    let url = std::env::var("SAVESLOT_TEST_PG_URL").ok()?;
    let started = Instant::now();
    let status = std::process::Command::new(psql)
        .arg(url)
        .arg("-c")
        .arg(format!(
            "\\copy (SELECT * FROM {TABLE}) TO '/dev/null' (FORMAT csv)"
        ))
        .status()
        .ok()?;
    assert!(status.success(), "{}: psql failed", pg.name());
    Some(started.elapsed().as_secs_f64())
}

/// Seconds SaveSlot takes to stream every row of `TABLE` and drop it.
fn read_seconds(pg: &Target) -> f64 {
    let s = pg.connect();
    let started = Instant::now();
    block_on(async {
        let mut stream = s
            .stream(&format!("SELECT * FROM {TABLE}"), vec![], BATCH_ROWS, false)
            .await
            .unwrap();
        loop {
            match stream.next().await {
                saveslot_core::StreamEvent::Done => break,
                saveslot_core::StreamEvent::Failed(e) => panic!("{e}"),
                _ => {}
            }
        }
    });
    started.elapsed().as_secs_f64()
}

#[test]
#[ignore = "measurement, run by hand"]
fn ten_million_rows_copy_between_engines_with_flat_memory() {
    let all = targets();
    let find = |e: EngineKind| all.iter().find(|t| t.engine == e);
    let (Some(lite), Some(pg)) = (find(EngineKind::Sqlite), find(EngineKind::Postgres)) else {
        eprintln!("needs SAVESLOT_TEST_PG_URL");
        return;
    };
    let n = rows();
    let s = pg.connect();
    for sql in [
        format!("DROP TABLE IF EXISTS {TABLE}"),
        format!(
            "CREATE TABLE {TABLE} AS SELECT g AS id, 'name-' || g AS name, \
             (g % 1000)::numeric(10,2) AS amount, (g % 2 = 0) AS flag, \
             timestamptz '2026-01-01 00:00:00+00' + g * interval '1 second' AS at \
             FROM generate_series(1, {n}) g"
        ),
        format!("ALTER TABLE {TABLE} ADD PRIMARY KEY (id)"),
    ] {
        ok(pg, &exec(&s, &sql), &sql);
    }
    let (secs, growth) = measure(pg, lite);
    let rate = n as f64 / secs;
    println!(
        "PostgreSQL → SQLite: {n} rows in {secs:.1} s ({rate:.0} rows/s), RSS +{growth:.0} MB"
    );
    assert!(growth < 200.0, "memory grew by {growth:.0} MB");
    if let Some(psql) = psql_copy_seconds(pg) {
        // The PostgreSQL side of the copy: SaveSlot's streamed read of the same rows.
        let read = read_seconds(pg);
        println!("PostgreSQL side: SaveSlot reads in {read:.1} s, psql \\copy in {psql:.1} s");
        assert!(
            read <= 2.0 * psql,
            "the read is more than 2× slower than psql \\copy"
        );
    }
    if let Some(crdb) = find(EngineKind::Cockroach) {
        let (secs, growth) = measure(lite, crdb);
        println!(
            "SQLite → CockroachDB: {n} rows in {secs:.1} s ({:.0} rows/s), RSS +{growth:.0} MB",
            n as f64 / secs
        );
        assert!(growth < 200.0, "memory grew by {growth:.0} MB");
        exec(&crdb.connect(), &format!("DROP TABLE IF EXISTS {TABLE}"));
    }
    exec(&lite.connect(), &format!("DROP TABLE IF EXISTS {TABLE}"));
    exec(&s, &format!("DROP TABLE {TABLE}"));
}

//! Phase 7 acceptance measurement: a 10M-row export keeps memory flat. Ignored by default (it takes
//! about a minute and writes a few hundred MB); run it with
//! `cargo test -p saveslot-pg --test export_perf -- --ignored --nocapture`.

mod common;

use std::io::Write;
use std::time::Instant;

use saveslot_core::{ExportOptions, StreamEvent, writer};

/// Resident set size of this process in MB (Linux).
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

#[test]
#[ignore = "measurement, run by hand"]
fn ten_million_rows_stream_to_csv_with_flat_memory() {
    let rows: u64 = std::env::var("SAVESLOT_PERF_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000_000);
    for (name, url) in [("pg", common::pg_url()), ("crdb", common::crdb_url())] {
        let Some(url) = url else { continue };
        let rt = saveslot_pg::DriverRuntime::with_defaults().unwrap();
        let s = common::block_on(common::connect_url(&rt, &url)).unwrap();
        let path = std::env::temp_dir().join(format!("saveslot-perf-{name}.csv"));
        let file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        let baseline = rss_mb();
        let sql = format!(
            "select g as id, 'name-' || g as name, (g % 1000)::numeric(10,2) as amount, \
             (g % 2 = 0) as flag, now() as ts from generate_series(1, {rows}) g"
        );
        let started = Instant::now();
        let (mut peak, mut written) = (baseline, 0u64);
        common::block_on(async {
            let mut stream = s.stream(&sql, vec![], 5_000, false).await.unwrap();
            let mut w = writer(file, &ExportOptions::default());
            let mut batches = 0u64;
            loop {
                match stream.next().await {
                    StreamEvent::Columns(c) => w.begin(&c).unwrap(),
                    StreamEvent::Rows(r) => {
                        written += r.len() as u64;
                        w.write_rows(&r).unwrap();
                        batches += 1;
                        if batches.is_multiple_of(200) {
                            peak = peak.max(rss_mb());
                        }
                    }
                    StreamEvent::Done => break,
                    StreamEvent::Failed(e) => panic!("{name}: {e}"),
                }
            }
            w.finish().unwrap();
        });
        let secs = started.elapsed().as_secs_f64();
        let size = std::fs::metadata(&path).unwrap().len();
        let _ = std::io::stdout().flush();
        println!(
            "PERF {name}: {written} rows, {:.0} MB file, {secs:.1}s ({:.0} rows/s), RSS baseline {baseline:.0} MB, peak {peak:.0} MB (+{:.0} MB)",
            size as f64 / 1e6,
            written as f64 / secs,
            peak - baseline
        );
        assert_eq!(written, rows);
        assert!(
            peak - baseline < 150.0,
            "{name}: memory grew by {:.0} MB",
            peak - baseline
        );
        std::fs::remove_file(path).ok();
    }
}

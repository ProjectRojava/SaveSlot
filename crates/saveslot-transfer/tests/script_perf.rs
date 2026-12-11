//! Phase 13h acceptance criterion 5 (benchmark, ignored): a 2 GB SQL file runs with progress
//! and flat memory. The file (multi-row `INSERT`s with quotes, semicolons and comments in the
//! data) and the SQLite database it fills live under the target directory, on disk.
//!
//! ```text
//! cargo test --release -p saveslot-transfer --test script_perf -- --ignored --nocapture
//! ```
//! `SAVESLOT_PERF_SCRIPT_MB` sets the size (default 2048).

use std::io::{BufWriter, Write as _};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use saveslot_conformance::block_on;
use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};
use saveslot_pg::{DriverRuntime, SessionHandle};
use saveslot_transfer::script::{ScriptControl, ScriptOptions, run_script};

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
#[ignore = "benchmark: writes and runs a 2 GB SQL file"]
fn a_two_gigabyte_script_runs_with_flat_memory() {
    let mb: u64 = std::env::var("SAVESLOT_PERF_SCRIPT_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2048);
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let file = dir.path().join("big.sql");
    let started = Instant::now();
    {
        let mut w = BufWriter::new(std::fs::File::create(&file).unwrap());
        writeln!(w, "CREATE TABLE phase13h_perf (id INTEGER, note TEXT);").unwrap();
        let (mut id, mut written) = (0u64, 0u64);
        while written < mb * 1024 * 1024 {
            let mut stmt = String::from("-- batch; of rows\nINSERT INTO phase13h_perf VALUES ");
            for i in 0..1000 {
                id += 1;
                if i > 0 {
                    stmt.push_str(", ");
                }
                stmt.push_str(&format!(
                    "({id}, 'row {id}; it''s /* not a comment */ here')"
                ));
            }
            stmt.push_str(";\n");
            written += stmt.len() as u64;
            w.write_all(stmt.as_bytes()).unwrap();
        }
    }
    let size = std::fs::metadata(&file).unwrap().len();
    println!(
        "wrote {:.0} MB of SQL in {:.1} s",
        size as f64 / 1048576.0,
        started.elapsed().as_secs_f64()
    );

    let mut settings = SqliteSettings::new(dir.path().join("perf.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    let profile = ConnectionProfile::sqlite("perf", settings);
    let rt = DriverRuntime::new(2).unwrap();
    let session = block_on(SessionHandle::connect(&rt, &profile, None)).unwrap();
    let control = ScriptControl::default();
    let base = rss_mb();
    let (peak, stop) = (
        std::sync::Arc::new(std::sync::Mutex::new(base)),
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    let sampler = {
        let (peak, stop, bytes) = (peak.clone(), stop.clone(), control.bytes.clone());
        std::thread::spawn(move || {
            let mut last_report = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                let now = rss_mb();
                if let Ok(mut p) = peak.lock() {
                    *p = p.max(now);
                }
                if last_report.elapsed() > Duration::from_secs(10) {
                    let done = bytes.load(Ordering::Relaxed);
                    println!(
                        "  {:.0}% ({:.0} MB), RSS {now:.0} MB",
                        done as f64 * 100.0 / size as f64,
                        done as f64 / 1048576.0
                    );
                    last_report = Instant::now();
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    let started = Instant::now();
    let summary = block_on(run_script(
        &session,
        &file,
        ScriptOptions {
            stop_on_error: true,
            single_transaction: true,
        },
        &control,
    ))
    .unwrap();
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
    let secs = started.elapsed().as_secs_f64();
    let growth = *peak.lock().unwrap() - base;
    println!(
        "ran {} statements ({:.0} MB) in {secs:.1} s ({:.0} MB/s), RSS +{growth:.0} MB",
        summary.succeeded,
        size as f64 / 1048576.0,
        size as f64 / 1048576.0 / secs
    );
    assert_eq!(summary.failed, 0);
    assert!(
        control.bytes.load(Ordering::Relaxed) >= size - 1,
        "progress reached the end"
    );
    assert!(growth < 200.0, "RSS grew by {growth:.0} MB");
    session.close();
}

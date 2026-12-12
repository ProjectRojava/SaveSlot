//! Phase 7, 13b and 13d acceptance measurements: a 10M-row CSV export and a 1M-row export through
//! the Python list-of-dicts template keep memory flat. Ignored by default (they take about a
//! minute and write a few hundred MB); run them with
//! `cargo test -p saveslot-transfer --test export_perf -- --ignored --nocapture`.

use std::io::Write;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use saveslot_conformance::{block_on, targets};
use saveslot_core::EngineKind;
use saveslot_transfer::{BATCH_ROWS, Compression, Control, ExportOptions, FileSink, export_stream};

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
    measure(rows, "csv", ExportOptions::default());
}

#[test]
#[ignore = "measurement, run by hand"]
fn a_million_rows_stream_through_a_python_template_with_flat_memory() {
    use saveslot_transfer::ExportFormat;
    use saveslot_transfer::template::{EXAMPLES, Template};
    let (name, source) = EXAMPLES
        .iter()
        .find(|(n, _)| *n == "Python list of dicts")
        .unwrap();
    let opts = ExportOptions {
        format: ExportFormat::Template,
        template: Some(Template::compile(name, source).unwrap()),
        ..ExportOptions::default()
    };
    measure(1_000_000, "py", opts);
}

fn measure(rows: u64, ext: &str, options: ExportOptions) {
    for t in targets()
        .into_iter()
        .filter(|t| t.engine != EngineKind::Sqlite)
    {
        let name = t.name();
        let s = t.connect();
        let path =
            std::env::temp_dir().join(format!("saveslot-perf-{}.{ext}", t.engine.display_name()));
        let file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        let baseline = rss_mb();
        let sql = format!(
            "select g as id, 'name-' || g as name, (g % 1000)::numeric(10,2) as amount, \
             (g % 2 = 0) as flag, now() as ts from generate_series(1, {rows}) g"
        );
        let started = Instant::now();
        let control = Control::default();
        // Sample memory from another thread while the pipeline runs.
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let d2 = done.clone();
        let sampler = std::thread::spawn(move || {
            let mut peak = rss_mb();
            while !d2.load(Ordering::SeqCst) {
                peak = peak.max(rss_mb());
                std::thread::sleep(Duration::from_millis(50));
            }
            peak
        });
        let written = block_on(async {
            let mut stream = s.stream(&sql, vec![], BATCH_ROWS, false).await.unwrap();
            let sink = FileSink::spawn(
                file,
                options.clone(),
                Compression::None,
                control.clone(),
                |mut f| f.flush(),
            )
            .unwrap();
            export_stream(&mut stream, sink, &control).await
        })
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        done.store(true, Ordering::SeqCst);
        let peak = sampler.join().unwrap();
        let secs = started.elapsed().as_secs_f64();
        let size = std::fs::metadata(&path).unwrap().len();
        let _ = std::io::stdout().flush();
        println!(
            "PERF {name} {ext}: {written} rows, {:.0} MB file, {secs:.1}s ({:.0} rows/s), RSS baseline {baseline:.0} MB, peak {peak:.0} MB (+{:.0} MB)",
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
        s.close();
    }
}

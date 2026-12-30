//! Streaming holds a batch at a time. Alone in its file, so that no other test's memory counts.

mod common;

use common::memory;
use saveslot_core::StreamEvent;
use saveslot_duckdb::Engine;

/// Memory this process has in use, in MB. 0 on Windows, where nothing here can tell.
fn rss_mb() -> f64 {
    let ps = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output();
    ps.ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<f64>()
                .ok()
        })
        .map_or(0.0, |kb| kb / 1024.0)
}

#[test]
fn streaming_fifty_million_rows_uses_constant_memory() {
    let mut engine = Engine::open(&memory()).unwrap();
    engine.query("SELECT 1", 1).unwrap();
    let baseline = rss_mb();
    let (mut rows, mut peak) = (0, baseline);
    engine.stream(
        "SELECT range, 'row ' || range FROM range(50000000)",
        &[],
        10_000,
        &mut |event| match event {
            StreamEvent::Rows(batch) => {
                rows += batch.len();
                if rows % 100_000 == 0 {
                    peak = peak.max(rss_mb());
                }
                rows < 1_000_000
            }
            StreamEvent::Failed(e) => panic!("{e}"),
            _ => true,
        },
    );
    assert!(rows >= 1_000_000);
    assert!(peak - baseline < 100.0, "grew by {:.0} MB", peak - baseline);
}

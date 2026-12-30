//! Streaming, memory, cancel, and the wrapper that asks DuckDB for text.
use saveslot_spike_duckdb::*;
use std::time::{Duration, Instant};
fn rss_mb() -> u64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u64>()
        .unwrap_or(0)
        / 1024
}
fn main() {
    let c = memory();
    let big = "SELECT #1::VARCHAR, #2::VARCHAR FROM (\nSELECT i, 'row number ' || i FROM range(20000000) t(i) -- a comment\n)";
    let (t, before) = (Instant::now(), rss_mb());
    let mut s = c.prepare(big).unwrap();
    let (mut n, mut first, mut peak) = (0, None, 0);
    for (i, b) in s.stream_arrow([]).unwrap().enumerate() {
        first.get_or_insert(t.elapsed());
        n += b.unwrap().num_rows();
        if i % 500 == 0 {
            peak = peak.max(rss_mb());
        }
    }
    println!(
        "streamed {n} rows in {:?}, first batch after {:?}, memory {before} MB -> {peak} MB",
        t.elapsed(),
        first.unwrap()
    );
    drop(s);
    let mut s = c.prepare(big).unwrap();
    let before = rss_mb();
    let _ = s.query_arrow([]).unwrap();
    println!(
        "control, not streamed: memory {before} MB -> {} MB",
        rss_mb()
    );
    drop(s);
    let h = c.interrupt_handle();
    let t = Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        h.interrupt()
    });
    show(
        "interrupted after 300 ms ",
        &c,
        "SELECT count(*) FROM range(1000000000000)",
    );
    println!("ended after {:?}", t.elapsed());
    c.interrupt_handle().interrupt();
    show("a late interrupt ", &c, "SELECT 'no harm'");
    show(
        "names twice ",
        &c,
        "SELECT #1::VARCHAR, #2::VARCHAR FROM (SELECT 1 AS a, [2] AS a)",
    );
    c.execute_batch("CREATE TABLE t(a INT, l INT[])").unwrap();
    for s in [
        "DESCRIBE SELECT 1 AS a, [2] AS a, 'x'::JSON AS j",
        "WITH saveslot_r AS (\nINSERT INTO t VALUES (1, [2]) RETURNING *\n) SELECT COLUMNS(*)::VARCHAR FROM saveslot_r",
        "SELECT count(*)::VARCHAR FROM t",
        "WITH saveslot_r AS (\nWITH x AS (SELECT 5 AS a) INSERT INTO t SELECT a, [a] FROM x RETURNING *\n) SELECT COLUMNS(*)::VARCHAR FROM saveslot_r",
        "SELECT #1::VARCHAR FROM (\nSUMMARIZE t\n)",
        "SELECT #1::VARCHAR FROM (\nSHOW TABLES\n)",
        "SELECT #1::VARCHAR FROM (\nPIVOT t ON a USING count(*)\n)",
        "DESCRIBE PIVOT t ON a USING count(*)",
        "SELECT #1::VARCHAR FROM (\nEXPLAIN SELECT 1\n)",
        "SELECT #1::VARCHAR FROM (\nWITH x AS (SELECT 1 AS a) SELECT * FROM x\n)",
        "SELECT #1::VARCHAR FROM (\nVALUES (1), (2)\n)",
        "SELECT #1::VARCHAR FROM (\nTABLE t\n)",
        "SELECT #1::VARCHAR FROM (\nFROM t\n)",
    ] {
        show("wrapped ", &c, s);
    }
    let t = Instant::now();
    c.execute_batch("CREATE TABLE s AS SELECT (i * 7919) % 5000000 AS k FROM range(5000000) t(i)")
        .unwrap();
    let mut s = c
        .prepare("SELECT #1::BIGINT FROM (SELECT k FROM s ORDER BY k)")
        .unwrap();
    let mut r = s.query([]).unwrap();
    let (mut last, mut sorted) = (-1i64, true);
    while let Some(row) = r.next().unwrap() {
        let k: i64 = row.get(0).unwrap();
        sorted &= k >= last;
        last = k;
    }
    println!(
        "the wrapper keeps the order of 5M rows: {sorted} ({:?})",
        t.elapsed()
    );
}

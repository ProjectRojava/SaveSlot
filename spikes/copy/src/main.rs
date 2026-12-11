//! Spike S17: is `COPY FROM STDIN` the fast load path on CockroachDB as on PostgreSQL, and what are
//! its limits (atomic vs non-atomic COPY, a bad row, cancel mid-COPY, explicit transactions)?

mod raw;

use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::SinkExt;
use tokio_postgres::{Client, NoTls};

const TABLE: &str = "s17_copy";

async fn connect(url: &str) -> Client {
    let (c, conn) = tokio_postgres::connect(url, NoTls).await.expect("connect");
    tokio::spawn(async move {
        let _ = conn.await;
    });
    c
}

async fn reset(c: &Client) {
    c.batch_execute(&format!(
        "DROP TABLE IF EXISTS {TABLE}; CREATE TABLE {TABLE} (id INT8 PRIMARY KEY, name TEXT NOT NULL, \
         amount NUMERIC(12,2), at TIMESTAMPTZ, tags TEXT[], doc JSONB)"
    ))
    .await
    .expect("reset");
}

fn row_csv(i: u64, out: &mut String) {
    use std::fmt::Write;
    // Quoted field with a comma, a quote and a newline every 1000 rows to exercise CSV quoting.
    let name = if i % 1000 == 0 {
        format!("\"name, \"\"{i}\"\"\nline\"")
    } else {
        format!("name {i}")
    };
    let amount = if i % 7 == 0 {
        String::new()
    } else {
        format!("{}.{:02}", i % 100000, i % 100)
    };
    writeln!(
        out,
        "{i},{name},{amount},2026-01-01 00:00:{:02}+00,\"{{a,b{}}}\",\"{{\"\"k\"\": {i}}}\"",
        i % 60,
        i % 10
    )
    .unwrap();
}

fn row_text(i: u64, out: &mut String) {
    use std::fmt::Write;
    let name = if i % 1000 == 0 {
        format!("name, \"{i}\"\\nline")
    } else {
        format!("name {i}")
    };
    let amount = if i % 7 == 0 {
        "\\N".to_owned()
    } else {
        format!("{}.{:02}", i % 100000, i % 100)
    };
    writeln!(
        out,
        "{i}\t{name}\t{amount}\t2026-01-01 00:00:{:02}+00\t{{a,b{}}}\t{{\"k\": {i}}}",
        i % 60,
        i % 10
    )
    .unwrap();
}

/// COPY `n` rows in chunks of `chunk` rows; returns rows/s.
async fn copy(c: &Client, n: u64, csv: bool, chunk: u64) -> Result<f64, tokio_postgres::Error> {
    let stmt = if csv {
        format!("COPY {TABLE} FROM STDIN WITH (FORMAT csv)")
    } else {
        format!("COPY {TABLE} FROM STDIN")
    };
    let t = Instant::now();
    let sink = c.copy_in::<_, Bytes>(&stmt).await?;
    futures_util::pin_mut!(sink);
    let mut buf = String::new();
    for i in 0..n {
        if csv {
            row_csv(i, &mut buf)
        } else {
            row_text(i, &mut buf)
        }
        if (i + 1) % chunk == 0 {
            sink.send(Bytes::from(std::mem::take(&mut buf))).await?;
        }
    }
    if !buf.is_empty() {
        sink.send(Bytes::from(buf)).await?;
    }
    let rows = sink.finish().await?;
    assert_eq!(rows, n, "COPY reported rows");
    Ok(n as f64 / t.elapsed().as_secs_f64())
}

/// Multi-row INSERT with `$n::text::type` parameters, the way SaveSlot binds values, in batches.
async fn insert(c: &Client, n: u64, batch: u64) -> Result<f64, tokio_postgres::Error> {
    let t = Instant::now();
    let mut sql = format!("INSERT INTO {TABLE} VALUES ");
    for r in 0..batch {
        let b = r * 6;
        if r > 0 {
            sql.push(',');
        }
        sql.push_str(&format!(
            "(${}::text::int8,${}::text,${}::text::numeric,${}::text::timestamptz,${}::text::text[],${}::text::jsonb)",
            b + 1, b + 2, b + 3, b + 4, b + 5, b + 6
        ));
    }
    let stmt = c.prepare(&sql).await?;
    let mut i = 0;
    while i < n {
        let mut vals: Vec<Option<String>> = Vec::with_capacity((batch * 6) as usize);
        for j in i..i + batch {
            vals.push(Some(j.to_string()));
            vals.push(Some(format!("name {j}")));
            vals.push(if j % 7 == 0 {
                None
            } else {
                Some(format!("{}.{:02}", j % 100000, j % 100))
            });
            vals.push(Some(format!("2026-01-01 00:00:{:02}+00", j % 60)));
            vals.push(Some(format!("{{a,b{}}}", j % 10)));
            vals.push(Some(format!("{{\"k\": {j}}}")));
        }
        let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vals
            .iter()
            .map(|v| v as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();
        c.execute(&stmt, &params).await?;
        i += batch;
    }
    Ok(n as f64 / t.elapsed().as_secs_f64())
}

async fn count(c: &Client) -> i64 {
    c.query_one(&format!("SELECT count(*) FROM {TABLE}"), &[])
        .await
        .expect("count")
        .get(0)
}

fn short(e: &tokio_postgres::Error) -> String {
    let s = match e.as_db_error() {
        Some(d) => format!("{} {}", d.code().code(), d.message()),
        None => e.to_string(),
    };
    s.chars().take(160).collect()
}

async fn server(c: &Client) -> String {
    let v: String = c.query_one("SELECT version()", &[]).await.unwrap().get(0);
    v.split_whitespace().take(3).collect::<Vec<_>>().join(" ")
}

async fn run(url: &str, crdb: bool, n: u64) {
    let c = connect(url).await;
    println!("\n=== {}", server(&c).await);

    // Throughput (best of 2) per path.
    for (label, csv) in [("COPY text", false), ("COPY csv", true)] {
        let mut best: f64 = 0.0;
        for _ in 0..2 {
            reset(&c).await;
            match copy(&c, n, csv, 5000).await {
                Ok(r) => best = best.max(r),
                Err(e) => {
                    println!("{label}: error {}", short(&e));
                    break;
                }
            }
        }
        if best > 0.0 {
            println!("{label:<22} {n} rows  {:>9.0} rows/s", best);
        }
    }
    for batch in [100u64, 1000] {
        let mut best: f64 = 0.0;
        for _ in 0..2 {
            reset(&c).await;
            match insert(&c, n, batch).await {
                Ok(r) => best = best.max(r),
                Err(e) => {
                    println!("INSERT x{batch}: error {}", short(&e));
                    break;
                }
            }
        }
        if best > 0.0 {
            println!(
                "{:<22} {n} rows  {:>9.0} rows/s",
                format!("INSERT {batch}/stmt"),
                best
            );
        }
    }

    // A bad row in the middle: what is left behind?
    let atomic_modes: &[Option<&str>] = if crdb {
        &[Some("true"), Some("false")]
    } else {
        &[None]
    };
    for mode in atomic_modes {
        reset(&c).await;
        if let Some(m) = mode {
            c.batch_execute(&format!("SET copy_from_atomic_enabled = {m}"))
                .await
                .expect("set atomic");
        }
        let mut data = String::new();
        for i in 0..200_000u64 {
            row_csv(i, &mut data);
        }
        data.push_str("not-a-number,x,,,,\n");
        for i in 200_000..210_000u64 {
            row_csv(i, &mut data);
        }
        let r = async {
            let sink = c
                .copy_in::<_, Bytes>(&format!("COPY {TABLE} FROM STDIN WITH (FORMAT csv)"))
                .await?;
            futures_util::pin_mut!(sink);
            for part in data.as_bytes().chunks(256 * 1024) {
                sink.send(Bytes::copy_from_slice(part)).await?;
            }
            sink.finish().await
        }
        .await;
        let left = count(&c).await;
        println!(
            "bad row (atomic={}): {} ; rows left: {left}",
            mode.unwrap_or("n/a"),
            match &r {
                Ok(n) => format!("ok {n}"),
                Err(e) => short(e),
            }
        );
    }
    if crdb {
        c.batch_execute("RESET copy_from_atomic_enabled")
            .await
            .unwrap();
    }

    // COPY inside an explicit transaction, then ROLLBACK.
    reset(&c).await;
    c.batch_execute("BEGIN").await.unwrap();
    let r = copy(&c, 10_000, true, 5000).await;
    let rb = c.batch_execute("ROLLBACK").await;
    println!(
        "COPY in BEGIN..ROLLBACK: copy {} ; rollback {} ; rows left {}",
        r.map(|_| "ok".to_owned()).unwrap_or_else(|e| short(&e)),
        rb.map(|_| "ok".to_owned()).unwrap_or_else(|e| short(&e)),
        count(&c).await
    );

    // Two COPYs in one transaction, then COMMIT.
    reset(&c).await;
    c.batch_execute("BEGIN").await.unwrap();
    let a = copy(&c, 1000, true, 500).await.map(|_| ());
    let b = async {
        let sink = c
            .copy_in::<_, Bytes>(&format!("COPY {TABLE} FROM STDIN WITH (FORMAT csv)"))
            .await?;
        futures_util::pin_mut!(sink);
        let mut s = String::new();
        for i in 1000..2000u64 {
            row_csv(i, &mut s);
        }
        sink.send(Bytes::from(s)).await?;
        sink.finish().await
    }
    .await;
    let cm = c.batch_execute("COMMIT").await;
    println!(
        "two COPYs in one tx: {:?} {:?} commit {:?} ; rows {}",
        a.is_ok(),
        b.map_err(|e| short(&e)).is_ok(),
        cm.map_err(|e| short(&e)),
        count(&c).await
    );

    // Cancel mid-COPY, then reuse the connection.
    reset(&c).await;
    let token = c.cancel_token();
    let cancel = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let t = Instant::now();
        let r = token.cancel_query(NoTls).await;
        (r.is_ok(), t.elapsed())
    });
    let t = Instant::now();
    let r = copy(&c, 5_000_000, true, 5000).await;
    let (sent, took) = cancel.await.unwrap();
    println!(
        "cancel mid-COPY: sent={sent} ({took:?}), copy ended after {:?}: {}",
        t.elapsed(),
        r.map(|x| format!("ok {x:.0}/s"))
            .unwrap_or_else(|e| short(&e))
    );
    let reuse = c
        .query_one("SELECT 1::INT8", &[])
        .await
        .map(|r| r.get::<_, i64>(0));
    println!(
        "connection reusable after cancel: {:?} ; rows left {}",
        reuse.map_err(|e| short(&e)),
        count(&c).await
    );

    // Large atomic COPY (CockroachDB transaction size limits).
    if crdb {
        for big in [1_000_000u64, 3_000_000] {
            reset(&c).await;
            let t = Instant::now();
            let r = copy(&c, big, true, 5000).await;
            println!(
                "atomic COPY {big}: {} in {:?}",
                r.map(|x| format!("ok {x:.0}/s"))
                    .unwrap_or_else(|e| short(&e)),
                t.elapsed()
            );
        }
    }
    c.batch_execute(&format!("DROP TABLE IF EXISTS {TABLE}"))
        .await
        .unwrap();
}

/// Rows as CSV chunks of `chunk` rows each.
fn csv_chunks(from: u64, to: u64, chunk: u64) -> impl Iterator<Item = Bytes> {
    let mut i = from;
    std::iter::from_fn(move || {
        if i >= to {
            return None;
        }
        let mut s = String::new();
        let end = (i + chunk).min(to);
        while i < end {
            row_csv(i, &mut s);
            i += 1;
        }
        Some(Bytes::from(s))
    })
}

fn text_chunks(n: u64, chunk: u64) -> impl Iterator<Item = Bytes> {
    let mut i = 0;
    std::iter::from_fn(move || {
        if i >= n {
            return None;
        }
        let mut s = String::new();
        let end = (i + chunk).min(n);
        while i < end {
            row_text(i, &mut s);
            i += 1;
        }
        Some(Bytes::from(s))
    })
}

/// CockroachDB COPY through the simple query protocol.
async fn run_crdb_raw(url: &str, addr: &str, n: u64) {
    let c = connect(url).await;
    println!("\n=== simple-protocol COPY on {}", server(&c).await);
    let mut r = raw::Raw::connect(addr, "root", "defaultdb").await;
    let copy_csv = format!("COPY {TABLE} FROM STDIN WITH (FORMAT csv)");
    let copy_text = format!("COPY {TABLE} FROM STDIN");
    for (label, csv) in [("COPY text", false), ("COPY csv", true)] {
        let mut best: f64 = 0.0;
        for _ in 0..2 {
            reset(&c).await;
            let t = Instant::now();
            let res = if csv {
                r.copy(&copy_csv, csv_chunks(0, n, 5000)).await
            } else {
                r.copy(&copy_text, text_chunks(n, 5000)).await
            };
            match res {
                Ok(rows) => {
                    assert_eq!(rows, n);
                    best = best.max(n as f64 / t.elapsed().as_secs_f64());
                }
                Err(e) => {
                    println!("{label}: error {e}");
                    break;
                }
            }
        }
        if best > 0.0 {
            println!("{label:<22} {n} rows  {best:>9.0} rows/s");
        }
    }
    for m in ["true", "false"] {
        reset(&c).await;
        r.simple(&format!("SET copy_from_atomic_enabled = {m}"))
            .await
            .unwrap();
        let bad = std::iter::once(Bytes::from_static(b"not-a-number,x,,,,\n"));
        let chunks = csv_chunks(0, 200_000, 5000)
            .chain(bad)
            .chain(csv_chunks(200_000, 210_000, 5000));
        let res = r.copy(&copy_csv, chunks).await;
        println!(
            "bad row (atomic={m}): {:?} ; rows left: {}",
            res,
            count(&c).await
        );
    }
    r.simple("RESET copy_from_atomic_enabled").await.unwrap();

    reset(&c).await;
    r.simple("BEGIN").await.unwrap();
    let a = r.copy(&copy_csv, csv_chunks(0, 10_000, 5000)).await;
    let rb = r.simple("ROLLBACK").await;
    println!(
        "COPY in BEGIN..ROLLBACK: copy {a:?} ; rollback {rb:?} ; rows left {}",
        count(&c).await
    );

    reset(&c).await;
    r.simple("BEGIN").await.unwrap();
    let a = r.copy(&copy_csv, csv_chunks(0, 1000, 500)).await;
    let b = r.copy(&copy_csv, csv_chunks(1000, 2000, 500)).await;
    let cm = r.simple("COMMIT").await;
    println!(
        "two COPYs in one tx: {a:?} {b:?} commit {cm:?} ; rows {}",
        count(&c).await
    );

    reset(&c).await;
    let (addr2, key) = r.canceller();
    let cancel = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        raw::cancel(&addr2, key).await
    });
    let t = Instant::now();
    let res = r.copy(&copy_csv, csv_chunks(0, 3_000_000, 5000)).await;
    println!(
        "cancel mid-COPY: sent={} ; copy ended after {:?}: {res:?}",
        cancel.await.unwrap(),
        t.elapsed()
    );
    println!(
        "connection reusable after cancel: {:?} ; rows left {}",
        r.simple("SELECT 1").await,
        count(&c).await
    );

    for big in [1_000_000u64, 3_000_000] {
        reset(&c).await;
        let t = Instant::now();
        let res = r.copy(&copy_csv, csv_chunks(0, big, 5000)).await;
        println!("atomic COPY {big}: {res:?} in {:?}", t.elapsed());
    }
    reset(&c).await;
    r.simple("SET copy_from_atomic_enabled = false")
        .await
        .unwrap();
    let t = Instant::now();
    let res = r.copy(&copy_csv, csv_chunks(0, 3_000_000, 5000)).await;
    println!("non-atomic COPY 3000000: {res:?} in {:?}", t.elapsed());
    c.batch_execute(&format!("DROP TABLE IF EXISTS {TABLE}"))
        .await
        .unwrap();
}

#[tokio::main]
async fn main() {
    let n: u64 = std::env::var("S17_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(500_000);
    if let Ok(pg) = std::env::var("S17_PG_URL") {
        run(&pg, false, n).await;
    }
    let only_raw = std::env::var("S17_ONLY_RAW").is_ok();
    for url in std::env::var("S17_CRDB_URLS")
        .unwrap_or_default()
        .split_whitespace()
    {
        if !only_raw {
            run(url, true, n).await;
        }
        let addr = url
            .split('@')
            .nth(1)
            .and_then(|h| h.split('/').next())
            .expect("host:port in url");
        run_crdb_raw(url, addr, n).await;
    }
}

//! ADR-082 probes for `mysql_async`. Prints `PASS|FAIL|GAP <server> <criterion> <detail>`.
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use mysql_async::prelude::*;
use mysql_async::{Conn, Opts, OptsBuilder, Row, SslOpts, Value};
use saveslot_spike_mysql_driver::*;

fn opts(url: &str) -> OptsBuilder {
    OptsBuilder::from_opts(Opts::from_url(url).expect("spike URL"))
}

async fn conn(url: &str) -> Result<Conn, mysql_async::Error> {
    Conn::new(opts(url)).await
}

fn variant(v: &Value) -> &'static str {
    match v {
        Value::NULL => "NULL",
        Value::Bytes(_) => "Bytes",
        Value::Int(_) => "Int",
        Value::UInt(_) => "UInt",
        Value::Float(_) => "Float",
        Value::Double(_) => "Double",
        Value::Date(..) => "Date",
        Value::Time(..) => "Time",
    }
}

#[tokio::main]
async fn main() {
    for s in servers() {
        let n = s.name.as_str();
        if n.ends_with("tls") {
            tls(n, &s.url).await;
            continue;
        }
        let mut c = match conn(&s.url).await {
            Ok(c) => c,
            Err(e) => {
                report(n, "FAIL", "connect", e.to_string());
                continue;
            }
        };
        report(n, "PASS", "connect", format!("id {}", c.id()));
        text(&mut c, n).await;
        origin(&mut c, n).await;
        multi(&mut c, n).await;
        local_infile(&mut c, n, &s.url).await;
        cancel(&mut c, n, &s.url).await;
        stream_big(&mut c, n).await;
        auth(&mut c, n, &s.url).await;
        let _ = c.disconnect().await;
    }
}

async fn text(c: &mut Conn, n: &str) {
    for sql in TYPES_SETUP {
        if let Err(e) = c.query_drop(*sql).await {
            report(n, "FAIL", "text protocol", format!("setup {sql:.40}: {e}"));
            return;
        }
    }
    let rows: Vec<Row> = match c.query(TYPES_SELECT).await {
        Ok(r) => r,
        Err(e) => return report(n, "FAIL", "text protocol", e.to_string()),
    };
    let Some(row) = rows.first() else { return report(n, "FAIL", "text protocol", "no row") };
    let mut parsed = vec![];
    for (i, name) in TYPES_COLUMNS.iter().enumerate() {
        let v = row.as_ref(i).cloned().unwrap_or(Value::NULL);
        if !matches!(v, Value::Bytes(_) | Value::NULL) {
            parsed.push(format!("{name}={}", variant(&v)));
        }
    }
    if parsed.is_empty() {
        report(n, "PASS", "text protocol", "every column arrives as raw bytes");
    } else {
        report(n, "GAP", "text protocol", format!("parsed by the driver: {}", parsed.join(", ")));
    }
    // The same row cast to CHAR on the server is the fallback for the columns above.
    let cast = "SELECT CAST(c_dec AS CHAR), CAST(c_date AS CHAR), CAST(c_time AS CHAR), CAST(c_ubig AS CHAR), CAST(c_dbl AS CHAR) FROM phase16_spike_types";
    match c.query::<Row, _>(cast).await {
        Ok(r) => report(n, "INFO", "text via CAST", format!("{:?}", r.first().map(|r| r.clone().unwrap())),),
        Err(e) => report(n, "FAIL", "text via CAST", e.to_string()),
    }
}

async fn origin(c: &mut Conn, n: &str) {
    let res = c.query_iter("SELECT t.c_year AS alias_year FROM phase16_spike_types t").await;
    match res {
        Ok(r) => {
            let col = &r.columns_ref()[0];
            let (t, o) = (col.org_table_str().to_string(), col.org_name_str().to_string());
            let ok = t == "phase16_spike_types" && o == "c_year" && col.name_str() == "alias_year";
            report(n, if ok { "PASS" } else { "FAIL" }, "column origin", format!("org_table={t} org_name={o} name={}", col.name_str()));
            let _ = r.drop_result().await;
        }
        Err(e) => report(n, "FAIL", "column origin", e.to_string()),
    }
}

async fn multi(c: &mut Conn, n: &str) {
    match c.query_iter("SELECT 1 AS a; SELECT 'x', 'y'").await {
        Ok(mut r) => {
            let first: Vec<Row> = r.collect().await.unwrap_or_default();
            let second: Vec<Row> = r.collect().await.unwrap_or_default();
            let ok = first.len() == 1 && second.len() == 1 && second[0].len() == 2;
            report(n, if ok { "PASS" } else { "FAIL" }, "multi result sets", format!("{} + {} rows", first.len(), second.len()));
        }
        Err(e) => report(n, "FAIL", "multi result sets", e.to_string()),
    }
}

async fn local_infile(c: &mut Conn, n: &str, url: &str) {
    // Needs the server variable; root can set it on the throwaway test servers.
    let _ = c.query_drop("SET GLOBAL local_infile = 1").await;
    let _ = c.query_drop("DROP TABLE IF EXISTS phase16_spike_infile").await;
    let _ = c.query_drop("CREATE TABLE phase16_spike_infile (a INT, b VARCHAR(10))").await;
    let o = opts(url);
    let Ok(mut c2) = Conn::new(o).await else { return report(n, "FAIL", "load data local", "connect") };
    c2.set_infile_handler(async {
        let data: Vec<std::io::Result<bytes::Bytes>> = vec![Ok(bytes::Bytes::from_static(b"1,a\n2,b\n"))];
        Ok(futures_util::stream::iter(data).boxed())
    });
    let r = c2
        .query_drop("LOAD DATA LOCAL INFILE 'mem' INTO TABLE phase16_spike_infile FIELDS TERMINATED BY ','")
        .await;
    match r {
        Ok(()) => {
            let cnt: Option<u64> = c2.query_first("SELECT COUNT(*) FROM phase16_spike_infile").await.unwrap_or(None);
            report(n, if cnt == Some(2) { "PASS" } else { "FAIL" }, "load data local", format!("rows {cnt:?}"));
        }
        Err(e) => report(n, "FAIL", "load data local", e.to_string()),
    }
    let _ = c2.query_drop("DROP TABLE IF EXISTS phase16_spike_infile").await;
    let _ = c2.disconnect().await;
}

async fn cancel(c: &mut Conn, n: &str, url: &str) {
    let id = c.id();
    let killer = url.to_string();
    let t = Instant::now();
    let h = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut k = conn(&killer).await?;
        k.query_drop(format!("KILL QUERY {id}")).await?;
        k.disconnect().await
    });
    let r = c.query_drop("SELECT SLEEP(60)").await;
    let ms = t.elapsed().as_millis();
    let _ = h.await;
    let ok = ms < 1500;
    let after: Result<Option<u8>, _> = c.query_first("SELECT 1").await;
    report(n, if ok && after.is_ok() { "PASS" } else { "FAIL" }, "cancel via KILL QUERY", format!("returned in {ms} ms ({r:?}), connection usable: {}", after.is_ok()));
}

async fn stream_big(c: &mut Conn, n: &str) {
    for sql in BIG_SETUP {
        let _ = c.query_drop(*sql).await;
    }
    let _ = c.query_drop("SET SESSION cte_max_recursion_depth = 2000000").await; // MySQL
    let _ = c.query_drop("SET SESSION max_recursive_iterations = 2000000").await; // MariaDB
    let ins = "INSERT INTO phase16_spike_big WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM s WHERE i < 1000000) SELECT i, REPEAT('x', 100) FROM s";
    if let Err(e) = c.query_drop(ins).await {
        return report(n, "FAIL", "stream 1M rows", format!("fixture: {e}"));
    }
    reset_peak();
    let before = peak_rss_kb();
    let mut rows = 0u64;
    match c.query_iter("SELECT id, pad FROM phase16_spike_big").await {
        Ok(mut r) => {
            while let Ok(Some(_row)) = r.next().await {
                rows += 1;
            }
        }
        Err(e) => return report(n, "FAIL", "stream 1M rows", e.to_string()),
    }
    let delta_mb = (peak_rss_kb().saturating_sub(before)) / 1024;
    // Control: collecting rows must show up in the same measurement, or the probe proves nothing.
    reset_peak();
    let mark = peak_rss_kb();
    let held: Vec<Row> = c.query("SELECT id, pad FROM phase16_spike_big LIMIT 300000").await.unwrap_or_default();
    report(n, "INFO", "memory control", format!("collecting {} rows adds +{} MB", held.len(), peak_rss_kb().saturating_sub(mark) / 1024));
    report(n, if rows == 1_000_000 && delta_mb < 50 { "PASS" } else { "FAIL" }, "stream 1M rows", format!("{rows} rows, peak RSS +{delta_mb} MB"));
    let _ = c.query_drop("DROP TABLE IF EXISTS phase16_spike_big").await;
}

async fn tls(n: &str, url: &str) {
    // Only the TLS-only servers (named *-tls) can prove verification.
    if !n.ends_with("tls") {
        return;
    }
    let ca = std::path::PathBuf::from("../../dev/certs/ca.crt");
    let good = opts(url).ssl_opts(Some(SslOpts::default().with_root_certs(vec![ca.clone().into()])));
    match Conn::new(good).await {
        Ok(mut c) => {
            let cipher: Option<(String, String)> = c.query_first("SHOW STATUS LIKE 'Ssl_cipher'").await.unwrap_or(None);
            report(n, "PASS", "tls verify-full (CA)", format!("{cipher:?}"));
            let _ = c.disconnect().await;
        }
        Err(e) => report(n, "FAIL", "tls verify-full (CA)", e.to_string()),
    }
    let wrong = url.replace("127.0.0.1", "127.0.0.2");
    let bad = opts(&wrong).ssl_opts(Some(SslOpts::default().with_root_certs(vec![ca.clone().into()])));
    match Conn::new(bad).await {
        Ok(_) => report(n, "FAIL", "tls wrong host rejected", "connected to 127.0.0.2 (not in the certificate)"),
        Err(e) => report(n, "PASS", "tls wrong host rejected", e.to_string()),
    }
    let other = std::path::PathBuf::from("../../dev/certs/other-ca.crt");
    let wrongca = opts(url).ssl_opts(Some(SslOpts::default().with_root_certs(vec![other.into()])));
    match Conn::new(wrongca).await {
        Ok(_) => report(n, "FAIL", "tls wrong CA rejected", "connected"),
        Err(e) => report(n, "PASS", "tls wrong CA rejected", e.to_string()),
    }
}

async fn auth(c: &mut Conn, n: &str, url: &str) {
    if n.ends_with("tls") {
        return;
    }
    let u = Opts::from_url(url).expect("url");
    let (host, port) = (u.ip_or_hostname().to_string(), u.tcp_port());
    let mariadb = n.starts_with("mariadb");
    let cases: Vec<(&str, Vec<String>)> = if mariadb {
        vec![
            ("mysql_native_password", vec!["CREATE OR REPLACE USER 'p16_native'@'%' IDENTIFIED VIA mysql_native_password USING PASSWORD('pw')".into()]),
            ("ed25519", vec!["INSTALL SONAME 'auth_ed25519'".into(), "CREATE OR REPLACE USER 'p16_ed'@'%' IDENTIFIED VIA ed25519 USING PASSWORD('pw')".into()]),
        ]
    } else {
        vec![
            ("caching_sha2_password", vec!["CREATE USER IF NOT EXISTS 'p16_sha2'@'%' IDENTIFIED WITH caching_sha2_password BY 'pw'".into()]),
            ("mysql_native_password", vec!["CREATE USER IF NOT EXISTS 'p16_native'@'%' IDENTIFIED WITH mysql_native_password BY 'pw'".into()]),
        ]
    };
    for (plugin, setup) in cases {
        let mut ok_setup = true;
        for sql in &setup {
            if let Err(e) = c.query_drop(sql.as_str()).await {
                if !sql.starts_with("INSTALL") {
                    report(n, "SKIP", &format!("auth {plugin}"), format!("server cannot create the user: {e}"));
                    ok_setup = false;
                }
            }
        }
        if !ok_setup {
            continue;
        }
        let user = match plugin {
            "caching_sha2_password" => "p16_sha2",
            "ed25519" => "p16_ed",
            _ => "p16_native",
        };
        let o = OptsBuilder::default().ip_or_hostname(host.clone()).tcp_port(port).user(Some(user)).pass(Some("pw"));
        match Conn::new(o).await {
            Ok(mut cc) => {
                report(n, "PASS", &format!("auth {plugin}"), "connected without TLS");
                let _ = cc.disconnect().await;
            }
            Err(e) => report(n, "FAIL", &format!("auth {plugin}"), e.to_string()),
        }
        let _ = c.query_drop(format!("DROP USER IF EXISTS '{user}'@'%'")).await;
    }
}

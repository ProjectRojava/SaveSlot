//! ADR-082 probes for `sqlx` (MySQL). Same output as the mysql_async binary.
use std::str::FromStr;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use saveslot_spike_mysql_driver::*;
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection, MySqlSslMode};
use sqlx::{Column, ColumnOrigin, Connection, Row, TypeInfo};

async fn conn(url: &str) -> Result<MySqlConnection, sqlx::Error> {
    MySqlConnection::connect_with(&MySqlConnectOptions::from_str(url)?).await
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
        report(n, "PASS", "connect", "");
        text(&mut c, n).await;
        origin(&mut c, n).await;
        multi(&mut c, n).await;
        local_infile(&mut c, n, &s.url).await;
        cancel(&mut c, n, &s.url).await;
        stream_big(&mut c, n).await;
        auth(&mut c, n, &s.url).await;
        let _ = c.close().await;
    }
}

async fn text(c: &mut MySqlConnection, n: &str) {
    for sql in TYPES_SETUP {
        if let Err(e) = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&mut *c).await {
            return report(n, "FAIL", "text protocol", format!("setup {sql:.40}: {e}"));
        }
    }
    // The text protocol through raw_sql; every column read as the bytes the server sent.
    let rows = match sqlx::raw_sql(TYPES_SELECT).fetch_all(&mut *c).await {
        Ok(r) => r,
        Err(e) => return report(n, "FAIL", "text protocol", e.to_string()),
    };
    let Some(row) = rows.first() else { return report(n, "FAIL", "text protocol", "no row") };
    let mut bad = vec![];
    let mut shown = vec![];
    for (i, name) in TYPES_COLUMNS.iter().enumerate() {
        match row.try_get_unchecked::<Vec<u8>, _>(i) {
            Ok(b) => shown.push(format!("{name}={}", String::from_utf8_lossy(&b[..b.len().min(14)]))),
            Err(e) => bad.push(format!("{name}: {e}")),
        }
    }
    if bad.is_empty() {
        report(n, "PASS", "text protocol", shown.join(" "));
    } else {
        report(n, "GAP", "text protocol", bad.join("; "));
    }
}

async fn origin(c: &mut MySqlConnection, n: &str) {
    match sqlx::raw_sql("SELECT t.c_year AS alias_year FROM phase16_spike_types t").fetch_all(&mut *c).await {
        Ok(rows) => {
            let col = rows.first().map(|r| r.column(0).clone());
            match col {
                Some(col) => {
                    let o = col.origin();
                    let ok = matches!(o, ColumnOrigin::Table(ref t) if &*t.table == "phase16_spike_types" && &*t.name == "c_year");
                    report(n, if ok { "PASS" } else { "FAIL" }, "column origin", format!("{o:?} name={} type={}", col.name(), col.type_info().name()));
                }
                None => report(n, "FAIL", "column origin", "no row"),
            }
        }
        Err(e) => report(n, "FAIL", "column origin", e.to_string()),
    }
}

async fn multi(c: &mut MySqlConnection, n: &str) {
    let mut stream = sqlx::raw_sql("SELECT 1 AS a; SELECT 'x', 'y'").fetch_many(&mut *c);
    let (mut rows, mut sets) = (0, 0);
    while let Some(item) = stream.next().await {
        match item {
            Ok(either) => match either {
                sqlx::Either::Left(_) => sets += 1,
                sqlx::Either::Right(_) => rows += 1,
            },
            Err(e) => return report(n, "FAIL", "multi result sets", e.to_string()),
        }
    }
    report(n, if rows == 2 && sets >= 2 { "PASS" } else { "FAIL" }, "multi result sets", format!("{rows} rows, {sets} set boundaries"));
}

async fn local_infile(c: &mut MySqlConnection, n: &str, url: &str) {
    let _ = sqlx::raw_sql("SET GLOBAL local_infile = 1").execute(&mut *c).await;
    let _ = sqlx::raw_sql("DROP TABLE IF EXISTS phase16_spike_infile; CREATE TABLE phase16_spike_infile (a INT, b VARCHAR(10))").execute(&mut *c).await;
    let Ok(mut c2) = conn(url).await else { return report(n, "FAIL", "load data local", "connect") };
    let r = sqlx::raw_sql("LOAD DATA LOCAL INFILE 'mem' INTO TABLE phase16_spike_infile FIELDS TERMINATED BY ','").execute(&mut c2).await;
    // There is no API to hand the driver a reader; the server's file request goes unanswered.
    report(n, "GAP", "load data local", format!("no reader hook; the statement ends with: {}", r.map(|_| "ok".to_string()).unwrap_or_else(|e| e.to_string())));
    let _ = sqlx::raw_sql("DROP TABLE IF EXISTS phase16_spike_infile").execute(&mut *c).await;
}

async fn cancel(c: &mut MySqlConnection, n: &str, url: &str) {
    let id: i64 = match sqlx::query_scalar::<_, u64>("SELECT CONNECTION_ID()").fetch_one(&mut *c).await {
        Ok(v) => v as i64,
        Err(e) => return report(n, "FAIL", "cancel via KILL QUERY", e.to_string()),
    };
    let killer = url.to_string();
    let t = Instant::now();
    let h = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut k = conn(&killer).await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("KILL QUERY {id}"))).execute(&mut k).await?;
        k.close().await
    });
    let r = sqlx::raw_sql("SELECT SLEEP(60)").execute(&mut *c).await;
    let ms = t.elapsed().as_millis();
    let _ = h.await;
    let after = sqlx::raw_sql("SELECT 1").execute(&mut *c).await.is_ok();
    report(n, if ms < 1500 && after { "PASS" } else { "FAIL" }, "cancel via KILL QUERY", format!("returned in {ms} ms ({}), connection usable: {after}", r.map(|_| "ok".into()).unwrap_or_else(|e| e.to_string())));
}

async fn stream_big(c: &mut MySqlConnection, n: &str) {
    for sql in BIG_SETUP {
        let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&mut *c).await;
    }
    let _ = sqlx::raw_sql("SET SESSION cte_max_recursion_depth = 2000000").execute(&mut *c).await;
    let _ = sqlx::raw_sql("SET SESSION max_recursive_iterations = 2000000").execute(&mut *c).await;
    let ins = "INSERT INTO phase16_spike_big WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM s WHERE i < 1000000) SELECT i, REPEAT('x', 100) FROM s";
    if let Err(e) = sqlx::raw_sql(ins).execute(&mut *c).await {
        return report(n, "FAIL", "stream 1M rows", format!("fixture: {e}"));
    }
    reset_peak();
    let before = peak_rss_kb();
    let mut rows = 0u64;
    {
        let mut st = sqlx::raw_sql("SELECT id, pad FROM phase16_spike_big").fetch(&mut *c);
        while let Some(Ok(_)) = st.next().await {
            rows += 1;
        }
    }
    let delta = peak_rss_kb().saturating_sub(before) / 1024;
    report(n, if rows == 1_000_000 && delta < 50 { "PASS" } else { "FAIL" }, "stream 1M rows", format!("{rows} rows, peak RSS +{delta} MB"));
    reset_peak();
    let mark = peak_rss_kb();
    let held = sqlx::raw_sql("SELECT id, pad FROM phase16_spike_big LIMIT 300000").fetch_all(&mut *c).await.map(|v| v.len()).unwrap_or(0);
    report(n, "INFO", "memory control", format!("collecting {held} rows adds +{} MB", peak_rss_kb().saturating_sub(mark) / 1024));
    let _ = sqlx::raw_sql("DROP TABLE IF EXISTS phase16_spike_big").execute(&mut *c).await;
}

async fn tls(n: &str, url: &str) {
    let base = MySqlConnectOptions::from_str(url).expect("url");
    let ca = "../../dev/certs/ca.crt";
    let good = base.clone().ssl_mode(MySqlSslMode::VerifyIdentity).ssl_ca(ca);
    match MySqlConnection::connect_with(&good).await {
        Ok(mut c) => {
            let cipher: Result<(String, String), _> = sqlx::query_as("SHOW STATUS LIKE 'Ssl_cipher'").fetch_one(&mut c).await;
            report(n, "PASS", "tls verify-full (CA)", format!("{cipher:?}"));
        }
        Err(e) => report(n, "FAIL", "tls verify-full (CA)", e.to_string()),
    }
    let bad = MySqlConnectOptions::from_str(&url.replace("127.0.0.1", "127.0.0.2")).expect("url").ssl_mode(MySqlSslMode::VerifyIdentity).ssl_ca(ca);
    match MySqlConnection::connect_with(&bad).await {
        Ok(_) => report(n, "FAIL", "tls wrong host rejected", "connected to 127.0.0.2"),
        Err(e) => report(n, "PASS", "tls wrong host rejected", e.to_string()),
    }
    let wrong = base.ssl_mode(MySqlSslMode::VerifyIdentity).ssl_ca("../../dev/certs/other-ca.crt");
    match MySqlConnection::connect_with(&wrong).await {
        Ok(_) => report(n, "FAIL", "tls wrong CA rejected", "connected"),
        Err(e) => report(n, "PASS", "tls wrong CA rejected", e.to_string()),
    }
}

async fn auth(c: &mut MySqlConnection, n: &str, url: &str) {
    let base = MySqlConnectOptions::from_str(url).expect("url");
    let mariadb = n.starts_with("mariadb");
    let cases: Vec<(&str, &str, Vec<&str>)> = if mariadb {
        vec![
            ("mysql_native_password", "p16_native", vec!["CREATE OR REPLACE USER 'p16_native'@'%' IDENTIFIED VIA mysql_native_password USING PASSWORD('pw')"]),
            ("ed25519", "p16_ed", vec!["INSTALL SONAME 'auth_ed25519'", "CREATE OR REPLACE USER 'p16_ed'@'%' IDENTIFIED VIA ed25519 USING PASSWORD('pw')"]),
        ]
    } else {
        vec![
            ("caching_sha2_password", "p16_sha2", vec!["CREATE USER IF NOT EXISTS 'p16_sha2'@'%' IDENTIFIED WITH caching_sha2_password BY 'pw'"]),
            ("mysql_native_password", "p16_native", vec!["CREATE USER IF NOT EXISTS 'p16_native'@'%' IDENTIFIED WITH mysql_native_password BY 'pw'"]),
        ]
    };
    for (plugin, user, setup) in cases {
        let mut ok = true;
        for sql in setup {
            if let Err(e) = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&mut *c).await {
                if !sql.starts_with("INSTALL") {
                    report(n, "SKIP", &format!("auth {plugin}"), format!("server cannot create the user: {e}"));
                    ok = false;
                }
            }
        }
        if !ok {
            continue;
        }
        let o = base.clone().username(user).password("pw").ssl_mode(MySqlSslMode::Disabled);
        match MySqlConnection::connect_with(&o).await {
            Ok(_) => report(n, "PASS", &format!("auth {plugin}"), "connected without TLS"),
            Err(e) => report(n, "FAIL", &format!("auth {plugin}"), e.to_string()),
        }
        let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP USER IF EXISTS '{user}'@'%'"))).execute(&mut *c).await;
    }
}

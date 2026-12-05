use std::time::{Duration, Instant};

use futures_util::{TryStreamExt, pin_mut};
use tokio_postgres::{Client, NoTls, SimpleQueryMessage};

async fn connect(url: &str) -> Client {
    let (c, conn) = tokio_postgres::connect(url, NoTls).await.expect("connect");
    tokio::spawn(async move {
        let _ = conn.await;
    });
    c
}

async fn rows_text(c: &Client, sql: &str) -> Vec<Vec<Option<String>>> {
    c.simple_query(sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .into_iter()
        .filter_map(|m| match m {
            SimpleQueryMessage::Row(r) => {
                Some((0..r.len()).map(|i| r.get(i).map(str::to_owned)).collect())
            }
            _ => None,
        })
        .collect()
}

async fn run(name: &str, url: &str, crdb: bool) {
    println!("\n================ {name} ================");
    let c = connect(url).await;

    // ---- S1 text values, with the design 6.5 session SETs ----
    for set in [
        "SET application_name = 'SaveSlot'",
        "SET DateStyle = 'ISO, YMD'",
        "SET IntervalStyle = 'iso_8601'",
        "SET extra_float_digits = 3",
        "SET bytea_output = 'hex'",
        "SET TimeZone = 'UTC'",
    ] {
        match c.simple_query(set).await {
            Ok(_) => println!("S1 ok      {set}"),
            Err(e) => println!("S1 REJECTED {set}: {e}"),
        }
    }
    let cols = if crdb {
        "id,i,n,f,b,t,left(ba::string,16) ba,ts,iv,j,u,ia,ip"
    } else {
        "id,i,n,f,b,left(t,20) t,left(ba::text,16) ba,ts,iv,j,u,ia,ip,tr"
    };
    for sql in [format!("select {cols} from types_demo order by id")] {
        for r in rows_text(&c, &sql).await {
            println!("S1 row {r:?}");
        }
    }
    // text stability: same value twice after the SETs
    let a = rows_text(&c, "select 0.1::float8, 1e22::float8, '1 day 2 hours'::interval, now()::timestamptz is not null").await;
    println!("S1 floats/interval: {a:?}");

    // ---- S2 column origin ----
    let st = c.prepare("select id, t from types_demo").await.unwrap();
    for col in st.columns() {
        println!(
            "S2 col {} type={} oid={} table_oid={:?} column_id={:?}",
            col.name(),
            col.type_().name(),
            col.type_().oid(),
            col.table_oid(),
            col.column_id()
        );
    }

    // ---- S3 bounded fetch ----
    let big = "select g, md5(g::text) from generate_series(1, 5000000) g";
    // (a) cursor + FETCH
    let t = Instant::now();
    c.simple_query("BEGIN").await.unwrap();
    c.simple_query(&format!("DECLARE c NO SCROLL CURSOR FOR {big}")).await.unwrap_or_else(|e| {
        println!("S3a DECLARE failed: {e}");
        vec![]
    });
    let n = rows_text(&c, "FETCH 1000 FROM c").await.len();
    let _ = c.simple_query("CLOSE c").await;
    c.simple_query("COMMIT").await.unwrap();
    println!("S3a cursor+FETCH: {n} rows in {:?}", t.elapsed());
    // (b) streaming extended query, stop after N (binary format!)
    let t = Instant::now();
    let stream = c.query_raw::<_, &str, _>(big, std::iter::empty()).await.unwrap();
    pin_mut!(stream);
    let mut got = 0;
    while let Some(_row) = stream.try_next().await.unwrap() {
        got += 1;
        if got == 1000 {
            break;
        }
    }
    drop(stream);
    let alive = matches!(tokio::time::timeout(Duration::from_secs(5), c.simple_query("select 1")).await, Ok(Ok(_)));
    println!("S3b query_raw stream+drop: {got} rows, connection reusable within 5s={alive}, in {:?}", t.elapsed());

    // ---- S4 cancel ----
    let c2 = connect(url).await;
    let token = c2.cancel_token();
    let t = Instant::now();
    let q = tokio::spawn(async move { c2.simple_query("select pg_sleep(30)").await.map(|_| ()) });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let r = token.cancel_query(NoTls).await;
    let res = tokio::time::timeout(Duration::from_secs(10), q).await;
    println!("S4 cancel_query -> {r:?}; query result after {:?}: {:?}", t.elapsed(), res.map(|j| j.unwrap().map_err(|e| e.as_db_error().map(|d| d.code().code().to_owned()))));
    if crdb {
        // fallback: CANCEL QUERY via SHOW QUERIES
        let c3 = connect(url).await;
        let victim = tokio::spawn({
            let u = url.to_owned();
            async move {
                let v = connect(&u).await;
                v.simple_query("select pg_sleep(30)").await.map(|_| ())
            }
        });
        tokio::time::sleep(Duration::from_millis(700)).await;
        let q = rows_text(&c3, "select query_id from [show cluster queries] where query like '%pg_sleep(30)%' and query not like '%show%'").await;
        println!("S4 crdb queries found: {q:?}");
        if let Some(Some(id)) = q.first().map(|r| r[0].clone()) {
            let r = c3.simple_query(&format!("CANCEL QUERY '{id}'")).await;
            println!("S4 CANCEL QUERY -> {:?}", r.map(|_| ()));
        }
        println!("S4 victim -> {:?}", tokio::time::timeout(Duration::from_secs(10), victim).await.map(|j| j.unwrap().map_err(|e| e.as_db_error().map(|d| d.code().code().to_owned()))));
    }
}

#[tokio::main]
async fn main() {
    let pg = std::env::var("SAVESLOT_TEST_PG_URL").expect("SAVESLOT_TEST_PG_URL");
    let cr = std::env::var("SAVESLOT_TEST_CRDB_URL").expect("SAVESLOT_TEST_CRDB_URL");
    run("PostgreSQL", &pg, false).await;
    run("CockroachDB", &cr, true).await;
}

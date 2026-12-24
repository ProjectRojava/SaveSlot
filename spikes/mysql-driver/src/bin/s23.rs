//! Spike S23: the text form of every MySQL/MariaDB type under SaveSlot's session settings.
//! `SERVERS=name=url,... cargo run --bin s23 -- <out dir>` writes `<out dir>/<name>.json`.
use mysql_async::prelude::*;
use mysql_async::{Conn, Opts, Row, Value};
use saveslot_spike_mysql_driver::servers;
use serde_json::{Value as J, json};

/// One column per type, three rows: ordinary values, edge values, NULLs.
const TABLE: &str = "CREATE TABLE phase16_s23 (
  c_tinyint TINYINT, c_utinyint TINYINT UNSIGNED, c_smallint SMALLINT, c_mediumint MEDIUMINT, c_int INT,
  c_uint INT UNSIGNED, c_bigint BIGINT, c_ubigint BIGINT UNSIGNED, c_bool BOOLEAN,
  c_dec DECIMAL(10,2), c_dec65 DECIMAL(65,30), c_float FLOAT, c_double DOUBLE,
  c_bit1 BIT(1), c_bit64 BIT(64),
  c_char CHAR(4), c_varchar VARCHAR(40), c_text TEXT, c_longtext LONGTEXT,
  c_binary BINARY(4), c_varbinary VARBINARY(8), c_blob BLOB,
  c_enum ENUM('small','large'), c_set SET('a','b','c'),
  c_date DATE, c_datetime DATETIME(6), c_timestamp TIMESTAMP(6) NULL, c_time TIME(3), c_year YEAR,
  c_json JSON, c_point POINT,
  c_gen_virtual INT AS (c_int * 2) VIRTUAL, c_gen_stored INT AS (c_int + 1) STORED,
  c_hidden INT INVISIBLE
)";
const ROWS: &[&str] = &[
    "INSERT INTO phase16_s23 (c_tinyint,c_utinyint,c_smallint,c_mediumint,c_int,c_uint,c_bigint,c_ubigint,c_bool,c_dec,c_dec65,c_float,c_double,c_bit1,c_bit64,c_char,c_varchar,c_text,c_longtext,c_binary,c_varbinary,c_blob,c_enum,c_set,c_date,c_datetime,c_timestamp,c_time,c_year,c_json,c_point,c_hidden) VALUES
     (1,2,3,4,5,6,7,8,TRUE,12.50,1.5,1.5,2.25,b'1',b'101',  'ab','hello','text','long', 'abcd','vb','blob','small','a,b','2024-02-29','2024-02-29 23:59:59.123456','2024-02-29 23:59:59.123456','12:34:56.789',2024,'{\"a\": [1, 2.50, null], \"b\": \"x\"}',ST_GeomFromText('POINT(1 2)'),9)",
    "INSERT INTO phase16_s23 (c_tinyint,c_utinyint,c_smallint,c_mediumint,c_int,c_uint,c_bigint,c_ubigint,c_bool,c_dec,c_dec65,c_float,c_double,c_bit1,c_bit64,c_char,c_varchar,c_text,c_longtext,c_binary,c_varbinary,c_blob,c_enum,c_set,c_date,c_datetime,c_timestamp,c_time,c_year,c_json,c_point) VALUES
     (-128,255,-32768,-8388608,-2147483648,4294967295,-9223372036854775808,18446744073709551615,FALSE,-99999999.99,12345678901234567890123456789012345.123456789012345678901234567890,3.4028235e38,-0.1,b'0',b'1111111111111111111111111111111111111111111111111111111111111111','😀é中','😀 é 中 \\\\ \\' \"','multi\nline','','ab',X'00FF',X'00FF10','large','','0000-00-00','0000-00-00 00:00:00.000000','2038-01-19 03:14:07.999999','-838:59:59.000','0000','[]',ST_GeomFromText('POINT(-1.5 0)'))",
    "INSERT INTO phase16_s23 () VALUES ()",
];

fn text_or_hex(b: &[u8]) -> J {
    match std::str::from_utf8(b) {
        Ok(s) if !s.chars().any(|c| c == '\0') => json!(s),
        _ => json!(format!("hex:{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())),
    }
}

async fn collect(name: &str, url: &str) -> Result<J, mysql_async::Error> {
    let mut c = Conn::new(Opts::from_url(url)?).await?;
    // SaveSlot's session settings (16b): utf8mb4, UTC, and the server's own sql_mode, loosened only
    // to store a zero date for the probe.
    c.query_drop("SET NAMES utf8mb4").await?;
    c.query_drop("SET time_zone = '+00:00'").await?;
    let version: String = c.query_first("SELECT VERSION()").await?.unwrap_or_default();
    let sql_mode: String = c.query_first("SELECT @@sql_mode").await?.unwrap_or_default();
    c.query_drop("DROP TABLE IF EXISTS phase16_s23").await?;
    c.query_drop(TABLE).await?;
    c.query_drop("SET SESSION sql_mode = ''").await?;
    for r in ROWS {
        c.query_drop(*r).await?;
    }
    c.query_drop(format!("SET SESSION sql_mode = '{}'", sql_mode.replace('\'', ""))).await?;
    let mut result = c.query_iter("SELECT * FROM phase16_s23").await?;
    let columns: Vec<J> = result
        .columns_ref()
        .iter()
        .map(|col| {
            json!({
                "name": col.name_str(),
                "type": format!("{:?}", col.column_type()),
                "flags": format!("{:?}", col.flags()),
                "charset": col.character_set(),
                "decimals": col.decimals(),
            })
        })
        .collect();
    let rows: Vec<Row> = result.collect().await?;
    let rows: Vec<J> = rows
        .iter()
        .map(|r| {
            J::Array(
                (0..r.len())
                    .map(|i| match r.as_ref(i) {
                        Some(Value::NULL) | None => J::Null,
                        Some(Value::Bytes(b)) => text_or_hex(b),
                        Some(other) => json!(format!("(driver parsed) {other:?}")),
                    })
                    .collect(),
            )
        })
        .collect();
    // An invisible column is left out of `SELECT *`; naming it returns it.
    let hidden: Option<Option<String>> = c.query_first("SELECT CAST(c_hidden AS CHAR) FROM phase16_s23 LIMIT 1").await.unwrap_or(None);
    c.query_drop("DROP TABLE IF EXISTS phase16_s23").await?;
    c.disconnect().await?;
    Ok(json!({ "server": name, "version": version, "sql_mode": sql_mode, "columns": columns, "rows": rows,
               "invisible_column_in_select_star": columns_contain_hidden(&rows, &hidden) }))
}

fn columns_contain_hidden(_rows: &[J], hidden: &Option<Option<String>>) -> J {
    json!({ "named_select_returns": hidden })
}

#[tokio::main]
async fn main() {
    let out = std::env::args().nth(1).expect("an output directory");
    std::fs::create_dir_all(&out).expect("create the output directory");
    for s in servers() {
        match collect(&s.name, &s.url).await {
            Ok(j) => {
                let path = format!("{out}/{}.json", s.name);
                std::fs::write(&path, serde_json::to_string_pretty(&j).expect("json")).expect("write fixture");
                println!("wrote {path}");
            }
            Err(e) => println!("FAIL {}: {e}", s.name),
        }
    }
}

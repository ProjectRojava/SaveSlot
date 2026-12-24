//! Spike S23 fixtures against live servers: the bytes each server sends for every type must still
//! equal what was recorded (`tests/fixtures/mysql_text/`), so a server release that changes a text
//! form fails here instead of in a user's grid. Skips when no server is set or no fixture matches
//! its version.

use mysql_async::Value;
use saveslot_core::{ConnectionProfile, MySqlFlavor, Secret};
use saveslot_mysql::{Connection, value_to_text};
use serde_json::Value as Json;

const TABLE: &str = "CREATE TABLE phase16_text_formats (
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
    "INSERT INTO phase16_text_formats (c_tinyint,c_utinyint,c_smallint,c_mediumint,c_int,c_uint,c_bigint,c_ubigint,c_bool,c_dec,c_dec65,c_float,c_double,c_bit1,c_bit64,c_char,c_varchar,c_text,c_longtext,c_binary,c_varbinary,c_blob,c_enum,c_set,c_date,c_datetime,c_timestamp,c_time,c_year,c_json,c_point,c_hidden) VALUES
     (1,2,3,4,5,6,7,8,TRUE,12.50,1.5,1.5,2.25,b'1',b'101',  'ab','hello','text','long', 'abcd','vb','blob','small','a,b','2024-02-29','2024-02-29 23:59:59.123456','2024-02-29 23:59:59.123456','12:34:56.789',2024,'{\"a\": [1, 2.50, null], \"b\": \"x\"}',ST_GeomFromText('POINT(1 2)'),9)",
    "INSERT INTO phase16_text_formats (c_tinyint,c_utinyint,c_smallint,c_mediumint,c_int,c_uint,c_bigint,c_ubigint,c_bool,c_dec,c_dec65,c_float,c_double,c_bit1,c_bit64,c_char,c_varchar,c_text,c_longtext,c_binary,c_varbinary,c_blob,c_enum,c_set,c_date,c_datetime,c_timestamp,c_time,c_year,c_json,c_point) VALUES
     (-128,255,-32768,-8388608,-2147483648,4294967295,-9223372036854775808,18446744073709551615,FALSE,-99999999.99,12345678901234567890123456789012345.123456789012345678901234567890,3.4028235e38,-0.1,b'0',b'1111111111111111111111111111111111111111111111111111111111111111','😀é中','😀 é 中 \\\\ \\' \"','multi\nline','','ab',X'00FF',X'00FF10','large','','0000-00-00','0000-00-00 00:00:00.000000','2038-01-19 03:14:07.999999','-838:59:59.000','0000','[]',ST_GeomFromText('POINT(-1.5 0)'))",
    "INSERT INTO phase16_text_formats () VALUES ()",
];

/// `tests/fixtures/mysql_text/<name>.json` for a server, from its flavour and version.
fn fixture_name(flavor: MySqlFlavor, server_version: &str) -> Option<String> {
    let mut parts = server_version.split('.');
    let (major, minor) = (parts.next()?, parts.next()?);
    Some(match (flavor, major, minor) {
        (MySqlFlavor::MySql, "8", "0" | "4") => format!("mysql-8.{minor}"),
        (MySqlFlavor::MySql, "9", _) => "mysql-9".to_owned(),
        (MySqlFlavor::MariaDb, "10", "11") => "mariadb-10.11".to_owned(),
        (MySqlFlavor::MariaDb, "11", "8") => "mariadb-11.8".to_owned(),
        _ => return None,
    })
}

/// The bytes a fixture cell stands for (`hex:` marks bytes that are not plain text).
fn fixture_bytes(cell: &str) -> Vec<u8> {
    match cell.strip_prefix("hex:") {
        Some(hex) => (0..hex.len() / 2)
            .filter_map(|i| {
                hex.get(2 * i..2 * i + 2)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
            })
            .collect(),
        None => cell.as_bytes().to_vec(),
    }
}

#[tokio::test]
async fn every_type_still_reads_back_as_recorded() {
    for (var, _) in [
        ("SAVESLOT_TEST_MYSQL_URL", 0),
        ("SAVESLOT_TEST_MARIADB_URL", 1),
    ] {
        let Some(url) = std::env::var(var).ok().filter(|u| !u.is_empty()) else {
            eprintln!("SKIP {var} is not set");
            continue;
        };
        let (profile, password) = ConnectionProfile::from_url(&url).expect("test URL parses");
        let mut conn = Connection::connect(&profile, password.map(Secret::new))
            .await
            .expect("connect");
        let flavor = conn.info().mysql.as_ref().expect("mysql info").flavor;
        let version = conn.info().server_version.clone();
        let Some(name) = fixture_name(flavor, &version) else {
            eprintln!("SKIP {var}: no fixture for {flavor:?} {version}");
            continue;
        };
        let path = format!(
            "{}/tests/fixtures/mysql_text/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let fixture: Json =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture exists"))
                .expect("fixture is JSON");

        let sql_mode = conn
            .info()
            .mysql
            .as_ref()
            .map(|m| m.sql_mode.clone())
            .unwrap_or_default();
        conn.query("DROP TABLE IF EXISTS phase16_text_formats")
            .await
            .expect("drop");
        conn.query(TABLE).await.expect("create");
        // A zero date can only be stored with a permissive mode; the session's own mode comes back
        // before the table is read.
        conn.query("SET SESSION sql_mode = ''")
            .await
            .expect("loosen");
        for insert in ROWS {
            conn.query(insert).await.expect("insert");
        }
        conn.query(&format!(
            "SET SESSION sql_mode = '{}'",
            sql_mode.replace('\'', "")
        ))
        .await
        .expect("restore");
        let sets = conn
            .query("SELECT * FROM phase16_text_formats")
            .await
            .expect("select");
        conn.query("DROP TABLE phase16_text_formats")
            .await
            .expect("drop");

        let set = &sets[0];
        let want_cols = fixture["columns"].as_array().expect("columns");
        assert_eq!(
            set.columns.len(),
            want_cols.len(),
            "{name}: an invisible column stays out of SELECT *"
        );
        for (i, want) in want_cols.iter().enumerate() {
            assert_eq!(
                Some(set.columns[i].name.as_str()),
                want["name"].as_str(),
                "{name} column {i}"
            );
        }
        let want_rows = fixture["rows"].as_array().expect("rows");
        assert_eq!(set.rows.len(), want_rows.len(), "{name}");
        for (r, want_row) in want_rows.iter().enumerate() {
            for (c, cell) in want_row.as_array().expect("row").iter().enumerate() {
                let column = &set.columns[c];
                let expected = match cell {
                    Json::Null => None,
                    Json::String(s) => value_to_text(column, Value::Bytes(fixture_bytes(s))),
                    other => panic!(
                        "{name} row {r} column {}: unexpected fixture cell {other}",
                        column.name
                    ),
                };
                assert_eq!(
                    set.rows[r][c],
                    expected,
                    "{name} ({version}) row {} column {}",
                    r + 1,
                    column.name
                );
            }
        }
        eprintln!(
            "ok {var}: {name} ({} columns x {} rows)",
            want_cols.len(),
            want_rows.len()
        );
    }
}

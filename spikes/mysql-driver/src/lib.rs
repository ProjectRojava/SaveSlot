//! Shared bits of the driver probes: reporting, memory and the server list.
use std::time::Instant;

pub struct Server {
    pub name: String,
    /// `mysql://user:pass@host:port/db`; the scheme is only a label here.
    pub url: String,
}

/// `SERVERS="mysql84=mysql://root:root@127.0.0.1:33084/saveslot,mariadb118=mysql://..."`.
pub fn servers() -> Vec<Server> {
    std::env::var("SERVERS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|s| s.split_once('='))
        .map(|(n, u)| Server { name: n.into(), url: u.into() })
        .collect()
}

pub fn report(server: &str, status: &str, criterion: &str, detail: impl AsRef<str>) {
    println!("{status:5} {server:10} {criterion:28} {}", detail.as_ref());
}

/// Peak resident set (kB) of this process since start.
pub fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

pub fn timed<T>(f: impl FnOnce() -> T) -> (T, u128) {
    let t = Instant::now();
    let v = f();
    (v, t.elapsed().as_millis())
}

/// One table with the types whose text form matters (ADR-003), and the row read back with `SELECT *`.
pub const TYPES_SETUP: &[&str] = &[
    "DROP TABLE IF EXISTS phase16_spike_types",
    "CREATE TABLE phase16_spike_types (c_bit BIT(64), c_year YEAR, c_set SET('a','b'), c_enum ENUM('x','y'), \
     c_json JSON, c_dec DECIMAL(65,30), c_ubig BIGINT UNSIGNED, c_big BIGINT, c_dbl DOUBLE, c_date DATE, \
     c_dt DATETIME(6), c_time TIME(3), c_blob BLOB, c_text TEXT)",
    "SET SESSION sql_mode=''",
    "INSERT INTO phase16_spike_types VALUES (b'1010101010101010101010101010101010101010101010101010101010101010', \
     2024, 'a,b', 'y', '{\"a\": [1, 2.50, null]}', 12345678901234567890123456789012345.123456789012345678901234567890, \
     18446744073709551615, -9223372036854775808, 0.1, '0000-00-00', '2024-02-29 23:59:59.123456', '-838:59:59.999', \
     X'00FF10', '😀 é中')",
];
pub const TYPES_SELECT: &str = "SELECT * FROM phase16_spike_types";
pub const TYPES_COLUMNS: &[&str] = &[
    "c_bit", "c_year", "c_set", "c_enum", "c_json", "c_dec", "c_ubig", "c_big", "c_dbl", "c_date", "c_dt", "c_time", "c_blob", "c_text",
];
pub const BIG_SETUP: &[&str] = &[
    "DROP TABLE IF EXISTS phase16_spike_big",
    "CREATE TABLE phase16_spike_big (id INT PRIMARY KEY, pad VARCHAR(120)) ENGINE=InnoDB",
];

/// Reset the peak resident set so each measurement starts from the current usage (Linux).
pub fn reset_peak() {
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

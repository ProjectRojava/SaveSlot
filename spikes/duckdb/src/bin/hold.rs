//! The "other program" of `locks`: tries to open the file for writing, then read-only.
use duckdb::{AccessMode, Connection};
use saveslot_spike_duckdb::config;
fn main() {
    let p = std::env::args().nth(1).unwrap();
    let say = |r: duckdb::Result<Connection>| {
        r.map(|_| "opened".to_owned())
            .unwrap_or_else(|e| format!("refused ({e})"))
    };
    println!("write: {}", say(Connection::open_with_flags(&p, config())));
    println!(
        "read: {}",
        say(Connection::open_with_flags(
            &p,
            config().access_mode(AccessMode::ReadOnly).unwrap()
        ))
    );
}

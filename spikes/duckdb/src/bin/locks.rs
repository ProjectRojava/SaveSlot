//! What keeps another program out of an open file, and what quietly lets it in.
use duckdb::{AccessMode, Connection};
use saveslot_spike_duckdb::*;
fn main() {
    let p = std::env::current_dir().unwrap().join("lock.duckdb");
    let c = Connection::open_with_flags(&p, config()).unwrap();
    c.execute_batch("CREATE TABLE t(a INT); INSERT INTO t VALUES (1)")
        .unwrap();
    println!(
        "open for writing here -> other program {}",
        other_program(&p)
    );
    drop(c.try_clone().unwrap());
    println!(
        "a cloned session closed -> other program {}",
        other_program(&p)
    );
    let _ = std::fs::metadata(&p).unwrap();
    println!("after fs::metadata -> other program {}", other_program(&p));
    drop(Connection::open_with_flags(&p, config()).unwrap());
    println!(
        "opened twice here, one closed -> other program {}",
        other_program(&p)
    );
    drop(c);
    let c = Connection::open_with_flags(&p, config()).unwrap();
    let _ = std::fs::read(&p).unwrap();
    println!("after fs::read -> other program {}", other_program(&p));
    drop(c);
    let c = Connection::open_with_flags(&p, config().access_mode(AccessMode::ReadOnly).unwrap())
        .unwrap();
    println!("open read-only here -> other program {}", other_program(&p));
    show("read-only ", &c, "INSERT INTO t VALUES (2)");
    drop(c);

    std::fs::write(
        "text.duckdb",
        "not a database, only some text that is long enough to be read",
    )
    .unwrap();
    println!(
        "not a database: {:?}",
        Connection::open_with_flags("text.duckdb", config())
            .map(|_| ())
            .map_err(|e| e.to_string())
    );
    // The storage version is the number after `DUCK`, at byte 12.
    let mut bytes = std::fs::read(&p).unwrap();
    println!(
        "header {:?}, storage version {}",
        String::from_utf8_lossy(&bytes[8..12]),
        bytes[12]
    );
    bytes[12] = 250;
    std::fs::write("newer.duckdb", bytes).unwrap();
    let open = || {
        Connection::open_with_flags("newer.duckdb", config())
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    let refused = open().unwrap_err();
    println!("newer storage version, old checksum: {refused}");
    // The header starts with its checksum, and the refusal names the one it wants.
    let wanted = refused
        .split("computed checksum ")
        .nth(1)
        .and_then(|t| t.split(' ').next())
        .and_then(|n| n.parse::<u64>().ok());
    if let Some(sum) = wanted {
        let mut bytes = std::fs::read("newer.duckdb").unwrap();
        bytes[..8].copy_from_slice(&sum.to_le_bytes());
        std::fs::write("newer.duckdb", bytes).unwrap();
        println!("newer storage version: {:?}", open());
    }
}

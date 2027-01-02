//! Can `rowid` say which row an edit is for?
use duckdb::Connection;
use saveslot_spike_duckdb::*;
fn main() {
    let c = Connection::open_with_flags("rowid.duckdb", config()).unwrap();
    c.execute_batch("CREATE TABLE r(a INT, l INT[]); INSERT INTO r SELECT i, [i] FROM range(5) t(i); DELETE FROM r WHERE a < 2").unwrap();
    let all = "SELECT string_agg('row ' || a || ' has id ' || rowid, ', ' ORDER BY a) FROM r";
    show("start ", &c, all);
    show("", &c, "UPDATE r SET a = a WHERE a = 3");
    show("plain update ", &c, all);
    show("", &c, "UPDATE r SET l = [9] WHERE a = 3");
    show("list update ", &c, all);
    show("", &c, "DELETE FROM r WHERE a = 3");
    show("", &c, "CHECKPOINT");
    show("", &c, "INSERT INTO r VALUES (100, [1])");
    show("last row deleted, checkpoint, insert ", &c, all);
    drop(c);
    let c = Connection::open_with_flags("rowid.duckdb", config()).unwrap();
    show("reopened ", &c, all);
    c.execute_batch("CREATE TABLE big AS SELECT i a FROM range(1000000) t(i); CHECKPOINT; DELETE FROM big WHERE a < 800000; CHECKPOINT; CHECKPOINT").unwrap();
    show(
        "big table, most rows deleted, checkpoint ",
        &c,
        "SELECT rowid::VARCHAR FROM big WHERE a = 900000",
    );
    drop(c);
    let c = Connection::open_with_flags("rowid.duckdb", config()).unwrap();
    show(
        "reopened ",
        &c,
        "SELECT rowid::VARCHAR FROM big WHERE a = 900000",
    );
}

//! Transaction state, conflicts, and the constraint checks that refuse a correct update.
use saveslot_spike_duckdb::*;
fn main() {
    let c = memory();
    c.execute_batch(
        "CREATE TABLE u(id INT PRIMARY KEY, v INT UNIQUE, l INT[]); INSERT INTO u VALUES (1, 10, [1]), (2, 20, [2]);
         CREATE TABLE parent(id INT PRIMARY KEY, v INT, n VARCHAR[]); CREATE TABLE child(pid INT REFERENCES parent(id));
         INSERT INTO parent VALUES (1, 1, ['a']); INSERT INTO child VALUES (1)",
    ).unwrap();
    let run = |label: &str, all: &[&str]| all.iter().for_each(|s| show(label, &c, s));
    println!("is_autocommit outside {}", c.is_autocommit());
    run(
        "state ",
        &[
            "SELECT txid_current()::VARCHAR",
            "SELECT txid_current()::VARCHAR",
            "BEGIN",
        ],
    );
    println!("is_autocommit inside {}", c.is_autocommit());
    run(
        "state ",
        &[
            "SELECT txid_current()::VARCHAR",
            "SELECT txid_current()::VARCHAR",
            "ROLLBACK",
            "SAVEPOINT a",
        ],
    );
    run(
        "commit after a mistake ",
        &[
            "BEGIN",
            "INSERT INTO parent VALUES (77, 1, NULL)",
            "SELECT * FROM nope",
            "SELECT txid_current()::VARCHAR",
            "COMMIT",
            "SELECT count(*)::VARCHAR FROM parent WHERE id = 77",
        ],
    );
    run(
        "unique ",
        &[
            "BEGIN",
            "UPDATE u SET v = 11 WHERE id = 1",
            "UPDATE u SET v = 12 WHERE id = 1",
            "UPDATE u SET id = 5 WHERE id = 1",
            "DELETE FROM u WHERE id = 2",
            "INSERT INTO u VALUES (2, 20, NULL)",
            "COMMIT",
            "SELECT id::VARCHAR, v::VARCHAR FROM u ORDER BY id",
        ],
    );
    run(
        "swap through a third value ",
        &[
            "BEGIN",
            "UPDATE u SET v = -1 WHERE id = 2",
            "UPDATE u SET v = 20 WHERE id = 5",
            "UPDATE u SET v = 12 WHERE id = 2",
            "COMMIT",
            "SELECT id::VARCHAR, v::VARCHAR FROM u ORDER BY id",
        ],
    );
    run(
        "swap in one statement ",
        &["UPDATE u SET v = CASE id WHEN 2 THEN 20 ELSE 12 END"],
    );
    run(
        "move a value to another row ",
        &[
            "BEGIN",
            "UPDATE u SET v = 99 WHERE id = 5",
            "UPDATE u SET v = 20 WHERE id = 2",
            "COMMIT",
        ],
    );
    run(
        "referenced table ",
        &[
            "UPDATE parent SET v = 2 WHERE id = 1",
            "UPDATE parent SET v = 3 WHERE id = 1 RETURNING 1::VARCHAR",
            "UPDATE parent SET n = ['b'] WHERE id = 1",
        ],
    );
    let d = c.try_clone().unwrap();
    show("A ", &c, "BEGIN");
    show("B ", &d, "BEGIN");
    show("A ", &c, "UPDATE u SET v = 1000 WHERE id = 2");
    show("B ", &d, "INSERT INTO parent VALUES (88, 1, NULL)");
    show("B conflicts ", &d, "UPDATE u SET v = 2000 WHERE id = 2");
    show("B ", &d, "SELECT 'still usable?'");
    show("A ", &c, "COMMIT");
    show("B ", &d, "ROLLBACK");
    show(
        "B left nothing ",
        &d,
        "SELECT count(*)::VARCHAR FROM parent WHERE id = 88",
    );
    for s in [
        "BEGIN",
        "UPDATE u SET v = 2000 WHERE id = 2",
        "COMMIT",
        "SELECT v::VARCHAR FROM u WHERE id = 2",
    ] {
        show("B again ", &d, s);
    }
    for s in ["SET errors_as_json = true", "SELECT 1"] {
        show("B ", &d, s);
    }
    show("A ", &c, "BEGIN");
    show("B ", &d, "BEGIN");
    show(
        "A inserts a key ",
        &c,
        "INSERT INTO parent VALUES (500, 1, NULL)",
    );
    show(
        "B the same key ",
        &d,
        "INSERT INTO parent VALUES (500, 2, NULL)",
    );
    show("A ", &c, "COMMIT");
    show("B fails at COMMIT ", &d, "COMMIT");
    show("B ", &d, "SELECT 'usable'");
    run(
        "read-only transaction ",
        &[
            "BEGIN TRANSACTION READ ONLY",
            "UPDATE u SET v = 1 WHERE id = 5",
            "ROLLBACK",
        ],
    );
    run(
        "two statements at once ",
        &[
            "INSERT INTO parent VALUES (600, 1, NULL); SELECT 'last'",
            "SELECT count(*)::VARCHAR FROM parent WHERE id = 600",
        ],
    );
}

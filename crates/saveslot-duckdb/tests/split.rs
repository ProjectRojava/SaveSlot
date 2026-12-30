//! The engine runs one statement at a time, and DuckDB runs every statement of the text it gets. So
//! SaveSlot's division of a text must never find fewer statements than DuckDB does.

use duckdb::Connection;
use proptest::prelude::*;
use saveslot_core::duckdb::statements;

const MARK: &str = "CREATE TABLE phase19_mark (i int)";

/// What can stand inside a quoted or commented part and seem to end it.
const INSIDE: &[&str] = &[
    "a", "'", "''", "\\", "\\'", ";", "\"", "`", "$", "$$", "*/", "/*", "--", "\n", " ", "é",
    "\u{a0}",
];

/// The quoted and commented parts, as what opens and what closes them.
const AROUND: &[(&str, &str)] = &[
    (", '", "'"),
    (", E'", "'"),
    (", X'", "'"),
    (", 1 AS \"", "\""),
    (", 1 AS `", "`"),
    (", $$", "$$"),
    (", $t$", "$t$"),
    (" /*", "*/"),
    (" /* /*", "*/ */"),
    (" --", "\n"),
    (", 1e'", "'"),
    (",\u{a0}E'", "'"),
];

/// Pieces on their own, so that texts which are not well formed are tried too.
const LOOSE: &[&str] = &[
    ", 1", " ", ";", "'", "\"", "`", "\\", "E", "1e", ".", "_", "-", "/", "*", "$", "$1", "::",
    "\u{3000}",
];

fn part() -> impl Strategy<Value = String> {
    let wrapped = (
        prop::sample::select(AROUND),
        prop::collection::vec(prop::sample::select(INSIDE), 0..4),
    )
        .prop_map(|((open, close), inside)| format!("{open}{}{close}", inside.concat()));
    prop_oneof![
        5 => wrapped,
        1 => prop::sample::select(LOOSE).prop_map(str::to_owned),
    ]
}

fn ran_the_mark(conn: &Connection, sql: &str) -> bool {
    // Most texts do not parse, and then nothing runs.
    let _ = conn.execute_batch(sql);
    let ran = conn.execute_batch("DROP TABLE phase19_mark").is_ok();
    let _ = conn.execute_batch("ROLLBACK");
    ran
}

#[test]
fn a_statement_after_a_quoted_or_commented_part_is_seen() {
    let conn = Connection::open_in_memory().unwrap();
    for (before, runs) in [
        ("SELECT 'a;b'", true),
        ("SELECT `'`", false),
        ("SELECT 1 AS `'`", true),
        (r"SELECT E'\''", true),
        (r"SELECT 1 AS a, E'\';'", true),
        ("SELECT 1 /* /* */ ; */", true),
        ("SELECT $$ ' $$", true),
        ("SELECT 1 -- '\n", true),
        ("SELECT\u{a0}E'\\''", true),
        ("SELECT '", false),
        ("SELECT 1 /*", false),
    ] {
        let sql = format!("{before}; {MARK}");
        assert_eq!(ran_the_mark(&conn, &sql), runs, "{sql:?}");
        if runs {
            assert_eq!(statements(&sql).len(), 2, "{sql:?}");
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 30_000, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn duckdb_never_finds_a_statement_that_saveslot_missed(
        before in prop::collection::vec(part(), 0..5),
        after in prop::collection::vec(part(), 0..2),
    ) {
        thread_local!(static CONN: Connection = Connection::open_in_memory().unwrap());
        let sql = format!("SELECT 1{}; {MARK}{}", before.concat(), after.concat());
        if CONN.with(|conn| ran_the_mark(conn, &sql)) {
            let found = statements(&sql);
            prop_assert!(found.len() >= 2, "{sql:?} is {} statement(s)", found.len());
        }
    }
}

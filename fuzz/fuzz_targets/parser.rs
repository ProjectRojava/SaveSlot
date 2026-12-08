#![no_main]
//! The parser never panics or loops, and the tree holds every byte, in every dialect.
use libfuzzer_sys::fuzz_target;
use saveslot_lang::invariants::check_parse;
use saveslot_sql::Dialect;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    for dialect in [Dialect::Postgres, Dialect::CockroachDb, Dialect::Sqlite] {
        if let Err(e) = check_parse(text, dialect) {
            panic!("{dialect:?}: {e}");
        }
    }
});

#![no_main]
//! Formatting any text keeps every token and comment, and formatting twice changes nothing more.
//! Text with syntax errors is formatted too: unparsed statements must come back untouched.
use libfuzzer_sys::fuzz_target;
use saveslot_lang::FormatStyle;
use saveslot_lang::invariants::check_format;
use saveslot_sql::{Dialect, MySqlSyntax};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let style = FormatStyle::default();
    let mysql = |mariadb| {
        Dialect::MySql(MySqlSyntax {
            mariadb,
            ..MySqlSyntax::default()
        })
    };
    for dialect in [
        Dialect::Postgres,
        Dialect::CockroachDb,
        Dialect::Sqlite,
        mysql(false),
        mysql(true),
    ] {
        if let Err(e) = check_format(text, dialect, &style) {
            panic!("{dialect:?}: {e}");
        }
    }
});

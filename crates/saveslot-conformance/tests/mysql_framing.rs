//! Phase 16f: our statement framing against what the server reads. For each `sql_mode` that
//! changes what a quote means, a text our splitter calls one statement must run on the server as
//! one (`mysql_async` sends no multi-statement text), and a text it calls two must not.

use saveslot_conformance::{MYSQL_FAMILY, Target, exec, targets};
use saveslot_core::StatementOutcome;
use saveslot_core::script::{MySqlSyntax, SqlDialect};
use saveslot_core::sql::split_dialect;

/// (text, statements under default, ANSI_QUOTES, NO_BACKSLASH_ESCAPES, both)
const PIECES: [(&str, [usize; 4]); 7] = [
    (r"select 'a\'; b'", [1, 1, 2, 2]),
    (r#"select 1 as "x;y""#, [1, 1, 1, 1]),
    ("select 1 as `a;b`", [1, 1, 1, 1]),
    ("select 1 # c;\n, 2", [1, 1, 1, 1]),
    ("select 1 -- c;\n, 2", [1, 1, 1, 1]),
    ("select 1 --c; select 2", [2, 2, 2, 2]),
    (r#"select "a\";b""#, [1, 2, 2, 2]),
];

const MODES: [(&str, bool, bool); 4] = [
    ("", false, false),
    ("ANSI_QUOTES", true, false),
    ("NO_BACKSLASH_ESCAPES", false, true),
    ("ANSI_QUOTES,NO_BACKSLASH_ESCAPES", true, true),
];

#[test]
fn the_splitter_and_the_server_agree_on_where_a_statement_ends_in_every_sql_mode() {
    let mut ran = false;
    for t in targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
    {
        ran = true;
        check(&t);
    }
    if !ran {
        eprintln!("skipped: no MySQL or MariaDB server is configured");
    }
}

fn check(t: &Target) {
    let s = t.connect();
    for (mode, ansi_quotes, no_backslash_escapes) in MODES {
        let set = format!("SET SESSION sql_mode = '{mode}'");
        assert!(
            !matches!(exec(&s, &set).outcome, StatementOutcome::Error(_)),
            "{}: {set}",
            t.name()
        );
        let dialect = SqlDialect::MySql(MySqlSyntax {
            mariadb: t.engine == saveslot_core::EngineKind::MariaDb,
            ansi_quotes,
            no_backslash_escapes,
            ..Default::default()
        });
        let column = MODES
            .iter()
            .position(|m| m.0 == mode)
            .expect("the mode is in the list");
        for (text, counts) in PIECES {
            let ours = split_dialect(text, dialect).len();
            assert_eq!(ours, counts[column], "{text:?} under {mode:?}");
            let accepted = !matches!(exec(&s, text).outcome, StatementOutcome::Error(_));
            assert_eq!(
                accepted,
                ours == 1,
                "{}: the server {} {text:?} as one statement under sql_mode {mode:?}, we found {ours}",
                t.name(),
                if accepted { "ran" } else { "refused" },
            );
        }
    }
}

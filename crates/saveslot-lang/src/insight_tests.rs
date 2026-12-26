//! Diagnostics, semantic tokens and navigation fixtures.

use std::sync::Arc;

use saveslot_core::EngineKind;
use saveslot_sql::Dialect;

use crate::fixtures::{ModelBuilder, shop};
use crate::*;

fn analyse(sql: &str) -> Analysis {
    Analysis::new(
        sql,
        Dialect::Postgres,
        shop(EngineKind::Postgres),
        FileContext::default(),
    )
}

fn problems(sql: &str) -> Vec<String> {
    diagnostics(&analyse(sql))
        .into_iter()
        .map(|d| format!("{}: {}", d.code, d.message))
        .collect()
}

fn tokens(sql: &str) -> Vec<String> {
    semantic_tokens(&analyse(sql))
        .iter()
        .map(|t| {
            let mut s = format!("{}={:?}", &sql[t.range.clone()], t.kind);
            if t.modifiers & MODIFIER_DEFINITION != 0 {
                s.push_str("+def");
            }
            if t.modifiers & MODIFIER_AMBIGUOUS != 0 {
                s.push_str("+amb");
            }
            s
        })
        .collect()
}

/// Every table of the shop model with its columns.
const TABLES: &[(&str, &[&str])] = &[
    ("users", &["id", "email", "name", "created_at"]),
    ("orders", &["id", "user_id", "total", "status", "placed_at"]),
    ("order_items", &["order_id", "sku", "quantity"]),
    ("active_users", &["id", "email"]),
    ("audit.log", &["id", "message"]),
];

#[test]
fn two_hundred_cases_report_exactly_what_is_wrong() {
    let mut cases: Vec<(String, Vec<String>)> = Vec::new();
    let valid = [
        "SELECT {c} FROM {t}",
        "SELECT x.{c} FROM {t} x WHERE x.{c} IS NOT NULL",
        "SELECT count({c}) FROM {t} GROUP BY {c} ORDER BY {c}",
        "WITH w AS (SELECT {c} FROM {t}) SELECT {c} FROM w",
        "SELECT * FROM (SELECT {c} AS v FROM {t}) d WHERE d.v IS NULL",
        "SELECT {c} FROM {t} LIMIT 1",
        "SELECT DISTINCT {c} FROM {t} WHERE {c} IS NULL OR {c} IS NOT NULL",
        "SELECT 1 FROM {t} x WHERE EXISTS (SELECT 1 FROM {t} y WHERE y.{c} = x.{c})",
        "SELECT max({c}) OVER (PARTITION BY {c}) FROM {t}",
        "SELECT {c} AS shown FROM {t} ORDER BY shown",
        "SELECT a.{c}, b.{c} FROM {t} a, {t} b",
    ];
    for (t, cols) in TABLES {
        for c in *cols {
            for v in valid {
                cases.push((v.replace("{t}", t).replace("{c}", c), vec![]));
            }
        }
    }
    let ok = cases.len();
    for (t, cols) in TABLES {
        let c = cols[0];
        let bad_column = format!("{c}_x");
        cases.push((
            format!("SELECT {bad_column} FROM {t}"),
            vec![format!(
                "unknown-column: Column {bad_column} does not exist in {}.",
                t.rsplit('.').next().unwrap()
            )],
        ));
        cases.push((
            format!("SELECT x.{bad_column} FROM {t} x"),
            vec![format!(
                "unknown-column: Column x.{bad_column} does not exist in x."
            )],
        ));
        let bad_table = format!("{t}_x");
        let message = if t.contains('.') {
            format!("unknown-relation: Table or view {bad_table} does not exist.")
        } else {
            format!(
                "unknown-relation: Table or view {bad_table} does not exist in the search path (public)."
            )
        };
        cases.push((format!("SELECT 1 FROM {bad_table}"), vec![message]));
        cases.push((format!("DELETE FROM {t} WHERE {c} = 1"), vec![]));
        cases.push((
            format!("UPDATE {t} SET {bad_column} = 1"),
            vec![format!(
                "unknown-column: Column {bad_column} does not exist in {}.",
                t.rsplit('.').next().unwrap()
            )],
        ));
    }
    cases.push((
        "SELECT id FROM users u JOIN orders o ON o.user_id = u.id".into(),
        vec!["ambiguous-column: Column id is ambiguous: it exists in u and o. Qualify it, for example u.id.".into()],
    ));
    // The hint uses the names the query can use: an alias hides the table's own name.
    for (sql, owners, example) in [
        (
            "SELECT id FROM users JOIN orders ON orders.user_id = users.id",
            "users and orders",
            "users.id",
        ),
        (
            "SELECT id FROM users a JOIN users b ON a.id = b.id",
            "a and b",
            "a.id",
        ),
        (
            "WITH w AS (SELECT id FROM users) SELECT id FROM w x JOIN users ON x.id = users.id",
            "x and users",
            "x.id",
        ),
        (
            "SELECT 1 FROM users a WHERE EXISTS (SELECT id FROM users b JOIN users c ON b.id = c.id)",
            "b and c",
            "b.id",
        ),
        (
            "SELECT id FROM users a JOIN users b USING (id) JOIN users c ON c.id = a.id",
            "a and c",
            "a.id",
        ),
    ] {
        cases.push((
            sql.into(),
            vec![format!(
                "ambiguous-column: Column id is ambiguous: it exists in {owners}. Qualify it, for example {example}."
            )],
        ));
    }
    cases.push((
        "SELECT u.id FROM users u JOIN orders o ON o.user_id = u.id".into(),
        vec![],
    ));
    // Names the model cannot decide are never reported.
    for sql in [
        "SELECT blob_x FROM legacy_blob",
        "SELECT l.anything FROM legacy_blob l",
        "CREATE TEMP TABLE t1 (a int); SELECT a FROM t1",
        "CREATE TEMP TABLE t2 (a int); SELECT * FROM t2 WHERE a > 1",
        "SELECT now(), nosuch_fn(1), current_date",
        "SELECT x::mytype FROM users u, generate_series(1, 3) x",
        "SELECT * FROM othersch.t",
    ] {
        cases.push((sql.into(), vec![]));
    }
    assert!(cases.len() >= 200, "{} cases", cases.len());
    assert!(ok > 90);
    let mut failures = Vec::new();
    for (sql, want) in &cases {
        let got = problems(sql);
        if &got != want {
            failures.push(format!("{sql}\n   want {want:?}\n   got  {got:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {}:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

#[test]
fn a_half_typed_name_is_one_syntax_error_and_nothing_else() {
    let got = problems("SELECT u. FROM users u");
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].starts_with("syntax: "), "{got:?}");
}

#[test]
fn typing_a_statement_never_flags_a_table_the_finished_text_has() {
    let sql = "SELECT u.email, o.total FROM users u JOIN orders o ON o.user_id = u.id WHERE o.total > 10 ORDER BY u.email";
    assert!(problems(sql).is_empty());
    let mut checked = 0;
    for end in (0..=sql.len()).filter(|&i| sql.is_char_boundary(i)) {
        let prefix = &sql[..end];
        // The name being typed may be a prefix of a real one; every earlier name is complete.
        let semantic: Vec<_> = diagnostics(&analyse(prefix))
            .into_iter()
            // A column may name an alias that is typed further on; a table never does.
            .filter(|d| matches!(d.code, "unknown-relation" | "ambiguous-column"))
            .filter(|d| {
                // A word cut mid-way ends where the text ends.
                d.range.end != prefix.len()
            })
            .collect();
        assert!(semantic.is_empty(), "{prefix:?}: {semantic:?}");
        checked += 1;
    }
    assert!(checked > 100);
}

#[test]
fn a_local_table_with_known_columns_reports_a_missing_column() {
    assert_eq!(
        problems("CREATE TEMP TABLE t1 (a int); SELECT b FROM t1"),
        ["unknown-column: Column b does not exist in t1."]
    );
}

#[test]
fn diagnostics_carry_ranges_and_an_unmissable_empty_range() {
    let sql = "SELECT emial FROM users";
    let d = &diagnostics(&analyse(sql))[0];
    assert_eq!(&sql[d.range.clone()], "emial");
    assert_eq!(d.severity, Severity::Error);
    let d = &diagnostics(&analyse("SELECT * FROM"))[0];
    assert!(!d.range.is_empty(), "{d:?}");
}

#[test]
fn a_schema_the_model_has_not_loaded_is_not_an_error() {
    let model = ModelBuilder::new(EngineKind::Postgres)
        .unloaded_table("public", "big")
        .build();
    let a = Analysis::new(
        "SELECT anything FROM big b WHERE b.other = 1",
        Dialect::Postgres,
        model,
        FileContext::default(),
    );
    assert!(diagnostics(&a).is_empty());
}

#[test]
fn tokens_colour_names_by_what_they_are() {
    assert_eq!(
        tokens("SELECT u.email, count(*) FROM users u JOIN active_users a ON a.id = u.id"),
        [
            "SELECT=Keyword",
            "u=Alias",
            "email=Column",
            "count=Function",
            "FROM=Keyword",
            "users=Table",
            "u=Alias+def",
            "JOIN=Keyword",
            "active_users=View",
            "a=Alias+def",
            "ON=Keyword",
            "a=Alias",
            "id=Column",
            "u=Alias",
            "id=Column",
        ]
    );
    assert_eq!(
        tokens("WITH w AS (SELECT 1 AS n) SELECT n FROM w"),
        [
            "WITH=Keyword",
            "w=Cte+def",
            "AS=Keyword",
            "SELECT=Keyword",
            "AS=Keyword",
            "SELECT=Keyword",
            "n=Column",
            "FROM=Keyword",
            "w=Cte",
        ]
    );
}

#[test]
fn unresolved_ambiguous_and_parameters_have_their_own_tokens() {
    let got = tokens("SELECT nope, id FROM users u, orders o WHERE o.id = $1");
    assert!(got.contains(&"nope=Unresolved".to_owned()), "{got:?}");
    assert!(got.contains(&"id=Unresolved+amb".to_owned()), "{got:?}");
    assert!(got.contains(&"$1=Parameter".to_owned()), "{got:?}");
    // Names the model cannot decide get no semantic token.
    let got = tokens("SELECT x FROM legacy_blob");
    assert_eq!(got, ["SELECT=Keyword", "FROM=Keyword", "legacy_blob=Table"]);
}

#[test]
fn tokens_are_sorted_and_disjoint_for_any_text() {
    for sql in [
        "SELECT u. FROM users u JOIN",
        "select \"Users\".id from \"Users\"",
        "insert into users (id) values ($1), (:x)",
        "SELECT 'a' || \u{e9} FROM users WHERE",
    ] {
        let t = semantic_tokens(&analyse(sql));
        for w in t.windows(2) {
            assert!(w[0].range.end <= w[1].range.start, "{sql}: {w:?}");
        }
    }
}

fn target(sql: &str) -> Option<Declaration> {
    let at = sql.find("$0").expect("caret");
    let text = sql.replacen("$0", "", 1);
    declaration(&analyse(&text), at).map(|n| n.target)
}

#[test]
fn go_to_declaration_finds_aliases_ctes_tables_and_columns() {
    let a = analyse("SELECT u.email FROM users u");
    let users = match declaration(&a, 21).unwrap().target {
        Declaration::Object(id) => id,
        other => panic!("{other:?}"),
    };
    // The alias leads back to its definition in the file.
    let sql = "SELECT u$0.email FROM users u";
    let Some(Declaration::InFile(r)) = target(sql) else {
        panic!("{:?}", target(sql))
    };
    assert_eq!(&"SELECT u.email FROM users u"[r], "u");
    // The column leads to the model's column.
    match target("SELECT u.em$0ail FROM users u") {
        Some(Declaration::Column { object, name }) => {
            assert_eq!(object, users);
            assert_eq!(name, "email");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        target("SELECT 1 FROM us$0ers"),
        Some(Declaration::Object(users))
    );
    let sql = "WITH w AS (SELECT 1 AS n) SELECT 1 FROM w$0";
    let Some(Declaration::InFile(r)) = target(sql) else {
        panic!()
    };
    assert_eq!(&sql.replace("$0", "")[r], "w");
}

#[test]
fn declarations_work_with_quoted_names_and_leave_the_unknown_alone() {
    let model = ModelBuilder::new(EngineKind::Postgres)
        .table("public", "Mixed", &[("Id", "bigint")])
        .build();
    let sql = "SELECT m.\"Id\" FROM \"Mixed\" m";
    let a = Analysis::new(
        sql,
        Dialect::Postgres,
        Arc::clone(&model),
        FileContext::default(),
    );
    let at = sql.find("Id").unwrap();
    assert!(matches!(
        declaration(&a, at).unwrap().target,
        Declaration::Column { ref name, .. } if name == "Id"
    ));
    let at = sql.find("Mixed").unwrap() + 1;
    assert!(matches!(
        declaration(&a, at).unwrap().target,
        Declaration::Object(_)
    ));
    assert_eq!(target("SELECT nope$0 FROM users"), None);
    assert_eq!(target("SELECT $0 1"), None);
}

#[test]
fn hover_describes_the_target() {
    let sql = "SELECT u.email FROM users u";
    let a = analyse(sql);
    let h = hover(&a, sql.find("email").unwrap() + 1).unwrap();
    assert_eq!(h.text, "column public.users.email: text");
    assert_eq!(h.ty, Ty::Text);
    assert_eq!(&sql[h.range], "email");
    let h = hover(&a, sql.find("users").unwrap() + 1).unwrap();
    assert_eq!(h.text, "table public.users");
}

#[test]
fn results_carry_the_text_version() {
    let a = Analysis::new(
        "SELECT 1",
        Dialect::Postgres,
        shop(EngineKind::Postgres),
        FileContext {
            version: 42,
            ..FileContext::default()
        },
    );
    assert_eq!(a.version(), 42);
}

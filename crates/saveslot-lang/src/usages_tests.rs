//! Find usages and rename (Phase 15h): what is a usage, what a rename rewrites, what it leaves.

use crate::format::TextEdit;
use crate::inspect::tests::analyse;
use crate::{Access, UsageTarget, rename_edits, rename_statement, target_at, usages};

fn apply(text: &str, mut edits: Vec<TextEdit>) -> String {
    edits.sort_by_key(|e| std::cmp::Reverse(e.range.start));
    let mut out = text.to_owned();
    for e in edits {
        out.replace_range(e.range, &e.text);
    }
    out
}

fn target(sql: &str, marker: &str) -> UsageTarget {
    let a = analyse(sql, None, false);
    let at = sql.find(marker).unwrap() + 1;
    target_at(&a, at).unwrap_or_else(|| panic!("no target at {marker}"))
}

const SCRIPT: &str = "SELECT users.email, u.id FROM users u JOIN users ON true;\n\
    INSERT INTO users (email) VALUES ('a');\n\
    UPDATE users SET email = 'b' WHERE id = 1;\n\
    SELECT o.id FROM public.orders o WHERE o.user_id IN (SELECT id FROM users);\n\
    SELECT * FROM mystery_table";

#[test]
fn a_table_is_found_by_every_spelling_and_the_unknown_one_is_only_possible() {
    let t = target(SCRIPT, "users u");
    let a = analyse(SCRIPT, None, false);
    let found = usages(&a, &t);
    let spelled: Vec<_> = found
        .iter()
        .map(|u| (&SCRIPT[u.range.clone()], u.access, u.possible))
        .collect();
    // FROM, JOIN, INSERT target, UPDATE target, subquery, and the `users.` qualifier.
    assert_eq!(spelled.len(), 6, "{spelled:?}");
    assert!(spelled.iter().all(|s| s.0 == "users" && !s.2));
    assert_eq!(
        found.iter().filter(|u| u.access == Access::Write).count(),
        2,
        "{spelled:?}"
    );
}

#[test]
fn renaming_a_table_rewrites_resolved_names_and_quotes_when_needed() {
    let t = target(SCRIPT, "users u");
    let a = analyse(SCRIPT, None, false);
    let out = apply(SCRIPT, rename_edits(&a, &t, "app users").unwrap());
    assert!(out.contains("INSERT INTO \"app users\" (email)"), "{out}");
    assert!(
        out.contains(
            "SELECT \"app users\".email, u.id FROM \"app users\" u JOIN \"app users\" ON true"
        ),
        "{out}"
    );
    assert!(out.contains("mystery_table") && out.contains("public.orders"));
    let out = apply(SCRIPT, rename_edits(&a, &t, "people").unwrap());
    assert!(out.contains("UPDATE people SET email"), "{out}");
}

#[test]
fn renaming_a_column_covers_lists_assignments_and_conditions_and_not_other_tables() {
    let sql = "INSERT INTO users (email) VALUES ('a');\nUPDATE users SET email = 'b' WHERE email <> 'c';\nSELECT u.email FROM users u;\nSELECT o.id FROM orders o;\nSELECT email FROM other_unloaded";
    let t = target(sql, "email) VALUES");
    assert!(matches!(&t, UsageTarget::Column { name, .. } if name == "email"));
    let a = analyse(sql, None, false);
    let found = usages(&a, &t);
    let hits: Vec<_> = found.iter().filter(|u| !u.possible).collect();
    assert_eq!(hits.len(), 4, "{found:?}");
    assert_eq!(hits.iter().filter(|u| u.access == Access::Write).count(), 2);
    let out = apply(sql, rename_edits(&a, &t, "mail").unwrap());
    assert_eq!(
        out,
        "INSERT INTO users (mail) VALUES ('a');\nUPDATE users SET mail = 'b' WHERE mail <> 'c';\nSELECT u.mail FROM users u;\nSELECT o.id FROM orders o;\nSELECT email FROM other_unloaded"
    );
}

#[test]
fn star_and_syntax_errors_do_not_produce_edits_outside_names() {
    let sql = "SELECT u.* FROM users u; SELECT FROM users WHERE";
    let t = target(sql, "users u");
    let a = analyse(sql, None, false);
    for e in rename_edits(&a, &t, "people").unwrap() {
        assert_eq!(&sql[e.range], "users");
    }
}

#[test]
fn the_rename_statement_is_per_engine_and_checked_against_the_model() {
    let a = analyse(SCRIPT, None, false);
    let t = target(SCRIPT, "users u");
    assert_eq!(
        rename_statement(&a, &t, "people").unwrap(),
        "ALTER TABLE public.users RENAME TO people"
    );
    // `orders` exists.
    assert!(
        rename_statement(&a, &t, "orders")
            .unwrap_err()
            .0
            .contains("already exists")
    );
    assert!(rename_statement(&a, &t, "  ").is_err());
    let col = target("SELECT email FROM users", "email");
    let a = analyse("SELECT email FROM users", None, false);
    assert_eq!(
        rename_statement(&a, &col, "mail").unwrap(),
        "ALTER TABLE public.users RENAME COLUMN email TO mail"
    );
}

#[test]
fn a_search_over_many_sources_lists_only_those_that_use_the_target_and_honours_cancel() {
    use std::sync::atomic::AtomicBool;
    let t = target(SCRIPT, "users u");
    let sources: Vec<_> = (0..50)
        .map(|i| crate::SearchSource {
            id: format!("f{i}.sql"),
            context: Default::default(),
            text: if i % 10 == 0 {
                "SELECT id FROM users".into()
            } else {
                "SELECT 1".into()
            },
        })
        .collect();
    let a = analyse("", None, false);
    let snap = std::sync::Arc::clone(a.snapshot());
    let cancel = AtomicBool::new(false);
    let hits = crate::search(
        &sources,
        &snap,
        saveslot_sql::Dialect::Postgres,
        &t,
        &cancel,
    );
    assert_eq!(
        hits.iter().map(|h| h.source.as_str()).collect::<Vec<_>>(),
        ["f0.sql", "f10.sql", "f20.sql", "f30.sql", "f40.sql"]
    );
    let plan = crate::rename_plan(
        &sources,
        &snap,
        saveslot_sql::Dialect::Postgres,
        &t,
        "people",
        &cancel,
    )
    .unwrap();
    assert_eq!(plan.len(), 5);
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(
        crate::search(
            &sources,
            &snap,
            saveslot_sql::Dialect::Postgres,
            &t,
            &cancel
        )
        .is_empty()
    );
    assert!(
        crate::rename_plan(
            &sources,
            &snap,
            saveslot_sql::Dialect::Postgres,
            &t,
            "people",
            &cancel
        )
        .is_err()
    );
}

#[test]
fn the_code_action_menu_offers_find_usages_on_a_resolved_name_only() {
    let sql = "SELECT email FROM users u WHERE nope = 1";
    let a = analyse(sql, None, false);
    let titles = |at: usize| -> Vec<String> {
        crate::code_actions(&a, &[], at..at)
            .into_iter()
            .map(|c| c.title)
            .collect()
    };
    assert!(titles(sql.find("users").unwrap() + 1).contains(&"Find usages of users".to_owned()));
    assert!(titles(sql.find("email").unwrap() + 1).contains(&"Find usages of email".to_owned()));
    assert!(
        !titles(sql.find("nope").unwrap() + 1)
            .iter()
            .any(|t| t.starts_with("Find usages"))
    );
}

#[test]
fn edits_apply_from_the_back_and_overlaps_or_bad_ranges_are_refused() {
    use crate::{TextEdit, apply_edits, locate};
    let e = |a: usize, b: usize, t: &str| TextEdit {
        range: a..b,
        text: t.into(),
    };
    assert_eq!(
        apply_edits("a b c", &[e(0, 1, "xx"), e(4, 5, "z")]).unwrap(),
        "xx b z"
    );
    assert!(apply_edits("abc", &[e(0, 2, "x"), e(1, 3, "y")]).is_err());
    assert!(apply_edits("abc", &[e(2, 9, "x")]).is_err());
    assert!(
        apply_edits("é", &[e(1, 2, "x")]).is_err(),
        "inside a character"
    );
    assert_eq!(
        locate("one\ntwo users\r\nx", 8),
        (2, 5, "two users".to_owned())
    );
    assert_eq!(locate("", 5), (1, 1, String::new()));
}

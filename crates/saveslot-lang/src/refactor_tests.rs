//! Before/after for every refactoring, its refusals, and the property that a refactoring keeps
//! what the statement means (Phase 15g).

use saveslot_sql::Dialect;

use crate::inspect::tests::analyse;
use crate::refactor::Outcome as RefactorOutcome;
use crate::refactor::*;
use crate::result_shape::query_shape;

fn at_caret(sql: &str) -> (String, usize) {
    let at = sql.find('|').expect("a caret in the fixture");
    (sql.replace('|', ""), at)
}

fn apply(text: &str, mut edits: Vec<crate::format::TextEdit>) -> String {
    edits.sort_by_key(|e| std::cmp::Reverse((e.range.start, e.range.end)));
    let mut out = text.to_owned();
    for e in edits {
        out.replace_range(e.range, &e.text);
    }
    out
}

/// The names of the columns of the outermost select list, the shape of the result and that the
/// text parses: what the statement means as far as the analysis can say.
fn meaning(sql: &str, with_shape: bool) -> String {
    use saveslot_sql::SyntaxKind as K;
    use saveslot_sql::ast::{AstNode, ColumnRef, ident_text};
    let a = analyse(sql, None, false);
    assert!(a.syntax_errors().is_empty(), "does not parse: {sql}");
    let root = a.syntax();
    let stmt = root.children().next().expect("a statement");
    let core = stmt
        .children()
        .find(|c| c.kind() == K::SELECT_CORE)
        .expect("a select");
    let clause = core
        .children()
        .find(|c| c.kind() == K::SELECT_CLAUSE)
        .expect("a select list");
    let mut names = Vec::new();
    for item in clause.children().filter(|c| c.kind() == K::SELECT_ITEM) {
        let start = usize::from(item.text_range().start());
        let alias = item
            .children()
            .find(|c| c.kind() == K::ALIAS)
            .and_then(|al| {
                al.children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .filter(|t| matches!(t.kind(), K::WORD | K::QUOTED_IDENT))
                    .last()
            });
        let expr = item.children().next().expect("an expression");
        if let Some(al) = alias {
            names.push(ident_text(&al).to_lowercase());
        } else if let Some(cr) = ColumnRef::cast(expr.clone()).filter(|c| !c.is_star()) {
            names.push(
                cr.name()
                    .map(|n| ident_text(&n).to_lowercase())
                    .unwrap_or_default(),
            );
        } else if expr.kind() == K::STAR_EXPR
            || ColumnRef::cast(expr.clone()).is_some_and(|c| c.is_star())
        {
            let qualifier = ColumnRef::cast(expr)
                .and_then(|c| c.qualifier().first().map(|q| ident_text(q).to_lowercase()));
            for v in a.sources_at(start).into_iter().filter(|v| v.depth == 0) {
                if qualifier.as_ref().is_none_or(|q| {
                    v.source
                        .name
                        .as_ref()
                        .is_some_and(|n| n.to_lowercase() == *q)
                }) {
                    names.extend(
                        v.source
                            .columns
                            .iter()
                            .filter(|c| !c.hidden)
                            .map(|c| c.name.to_lowercase()),
                    );
                }
            }
        } else {
            names.push("?".into());
        }
    }
    // A WITH clause makes the result read-only, so only the refactorings that add or remove one
    // may change the shape.
    format!(
        "{names:?} {:?}",
        if with_shape {
            Some(query_shape(sql, Dialect::Postgres))
        } else {
            None
        }
    )
}

fn run(
    sql: &str,
    f: impl Fn(&crate::Analysis, usize) -> Result<Vec<crate::format::TextEdit>, Refusal>,
) -> Result<String, String> {
    let (text, at) = at_caret(sql);
    let a = analyse(&text, None, false);
    f(&a, at).map(|e| apply(&text, e)).map_err(|r| r.0)
}

fn renamed(sql: &str, name: &str) -> Result<String, String> {
    run(sql, |a, at| rename(a, at, name))
}

#[test]
fn renaming_an_alias_changes_its_declaration_and_every_use() {
    let cases = [
        (
            "SELECT u.id FROM users |u WHERE u.id > 1",
            "usr",
            "SELECT usr.id FROM users usr WHERE usr.id > 1",
        ),
        (
            "SELECT u|.id FROM users u WHERE u.id > 1",
            "usr",
            "SELECT usr.id FROM users usr WHERE usr.id > 1",
        ),
        (
            "SELECT u.*, o.id FROM users |u JOIN orders o ON o.user_id = u.id",
            "x",
            "SELECT x.*, o.id FROM users x JOIN orders o ON o.user_id = x.id",
        ),
        (
            "SELECT u.id FROM users AS |u",
            "Select",
            "SELECT \"Select\".id FROM users AS \"Select\"",
        ),
        (
            "SELECT u.id FROM users |u",
            "my alias",
            "SELECT \"my alias\".id FROM users \"my alias\"",
        ),
    ];
    for (sql, name, want) in cases {
        assert_eq!(renamed(sql, name).as_deref(), Ok(want), "{sql}");
    }
}

#[test]
fn an_inner_alias_with_the_same_name_is_left_alone() {
    let sql =
        "SELECT * FROM users |u WHERE EXISTS (SELECT 1 FROM orders u WHERE u.id = 1) AND u.id = 2";
    assert_eq!(
        renamed(sql, "x").as_deref(),
        Ok(
            "SELECT * FROM users x WHERE EXISTS (SELECT 1 FROM orders u WHERE u.id = 1) AND x.id = 2"
        )
    );
}

#[test]
fn a_rename_that_would_collide_is_refused_with_the_reason() {
    let sql = "SELECT * FROM users |u JOIN orders o ON o.user_id = u.id";
    let why = renamed(sql, "o").unwrap_err();
    assert!(why.contains("already used"), "{why}");
    let why = renamed(
        "WITH a AS (SELECT 1 AS n), |b AS (SELECT 2 AS n) SELECT * FROM a, b",
        "a",
    )
    .unwrap_err();
    assert!(why.contains("already a WITH query"), "{why}");
    let why = renamed("WITH |w AS (SELECT 1) SELECT * FROM w, users", "users").unwrap_err();
    assert!(why.contains("hide"), "{why}");
    assert!(renamed("SELECT 1 |FROM users", "x").is_err());
    assert!(renamed("SELECT u.id FROM users |u", "  ").is_err());
}

#[test]
fn renaming_a_with_query_changes_its_uses_and_the_qualifiers_that_name_it() {
    let cases = [
        (
            "WITH |w AS (SELECT id FROM users) SELECT * FROM w WHERE id > 1",
            "recent",
            "WITH recent AS (SELECT id FROM users) SELECT * FROM recent WHERE id > 1",
        ),
        (
            "WITH w AS (SELECT id FROM users) SELECT w.id FROM |w",
            "r",
            "WITH r AS (SELECT id FROM users) SELECT r.id FROM r",
        ),
        (
            "WITH w AS (SELECT id FROM users) SELECT |w.id FROM w",
            "r",
            "WITH r AS (SELECT id FROM users) SELECT r.id FROM r",
        ),
        (
            "WITH |w AS (SELECT id FROM users) SELECT x.id FROM w AS x",
            "r",
            "WITH r AS (SELECT id FROM users) SELECT x.id FROM r AS x",
        ),
    ];
    for (sql, name, want) in cases {
        assert_eq!(renamed(sql, name).as_deref(), Ok(want), "{sql}");
    }
}

#[test]
fn renaming_a_with_column_keeps_the_names_of_the_result() {
    let cases = [
        (
            "WITH w(|a) AS (SELECT id FROM users) SELECT a FROM w",
            "b",
            "WITH w(b) AS (SELECT id FROM users) SELECT b AS a FROM w",
        ),
        (
            "WITH w AS (SELECT id AS |a FROM users) SELECT w.a FROM w",
            "b",
            "WITH w AS (SELECT id AS b FROM users) SELECT w.b AS a FROM w",
        ),
        (
            "WITH w AS (SELECT |id FROM users) SELECT w.id FROM w WHERE w.id > 1",
            "uid",
            "WITH w AS (SELECT id AS uid FROM users) SELECT w.uid AS id FROM w WHERE w.uid > 1",
        ),
    ];
    for (sql, name, want) in cases {
        assert_eq!(renamed(sql, name).as_deref(), Ok(want), "{sql}");
    }
    let why = renamed("WITH w(|a) AS (SELECT id FROM users) SELECT * FROM w", "b").unwrap_err();
    assert!(why.contains('*'), "{why}");
    let why = renamed(
        "WITH w(|a, b) AS (SELECT id, name FROM users) SELECT a FROM w",
        "b",
    )
    .unwrap_err();
    assert!(why.contains("already has a column"), "{why}");
}

#[test]
fn a_subquery_becomes_a_with_query() {
    let go = |sql: &str| run(sql, |a, at| extract_to_cte(a, at, None));
    assert_eq!(
        go("SELECT * FROM (SELECT id FROM |users WHERE id > 1) AS d WHERE d.id < 5").as_deref(),
        Ok(
            "WITH subquery1 AS (SELECT id FROM users WHERE id > 1) SELECT * FROM subquery1 AS d WHERE d.id < 5"
        )
    );
    assert_eq!(
        go("SELECT * FROM orders WHERE user_id IN (SELECT |id FROM users)").as_deref(),
        Ok(
            "WITH subquery1 AS (SELECT id FROM users) SELECT * FROM orders WHERE user_id IN (SELECT * FROM subquery1)"
        )
    );
    assert_eq!(
        go("WITH a AS (SELECT 1 AS x) SELECT * FROM (SELECT |x FROM a) d").as_deref(),
        Ok("WITH a AS (SELECT 1 AS x), subquery1 AS (SELECT x FROM a) SELECT * FROM subquery1 d")
    );
    // Inside a WITH query it goes in front of that one, so the one that uses it can see it.
    assert_eq!(
        go("WITH a AS (SELECT * FROM (SELECT |id FROM users) d) SELECT * FROM a").as_deref(),
        Ok(
            "WITH subquery1 AS (SELECT id FROM users), a AS (SELECT * FROM subquery1 d) SELECT * FROM a"
        )
    );
}

#[test]
fn a_correlated_subquery_is_not_extracted() {
    let why = run(
        "SELECT * FROM users u WHERE EXISTS (SELECT |1 FROM orders o WHERE o.user_id = u.id)",
        |a, at| extract_to_cte(a, at, None),
    )
    .unwrap_err();
    assert!(why.contains("correlated"), "{why}");
    let ok = run(
        "SELECT * FROM users u WHERE EXISTS (SELECT |1 FROM orders o WHERE o.user_id = o.id)",
        |a, at| extract_to_cte(a, at, None),
    );
    assert!(ok.is_ok(), "{ok:?}");
}

#[test]
fn a_with_query_is_inlined_where_it_is_used() {
    let once = |sql: &str| run(sql, |a, at| inline_cte(a, at, false));
    assert_eq!(
        once("WITH |w AS (SELECT id FROM users) SELECT * FROM w").as_deref(),
        Ok("SELECT * FROM (SELECT id FROM users) AS w")
    );
    assert_eq!(
        once("WITH w AS (SELECT id FROM users) SELECT * FROM |w x WHERE x.id = 1").as_deref(),
        Ok("SELECT * FROM (SELECT id FROM users) AS x WHERE x.id = 1")
    );
    assert_eq!(
        once("WITH w(a) AS (SELECT id FROM users) SELECT w.a FROM |w").as_deref(),
        Ok("SELECT w.a FROM (SELECT id FROM users) AS w(a)")
    );
    // Other WITH queries stay.
    assert_eq!(
        once("WITH w AS (SELECT id FROM users), v AS (SELECT 1) SELECT * FROM |w, v").as_deref(),
        Ok("WITH v AS (SELECT 1) SELECT * FROM (SELECT id FROM users) AS w, v")
    );
    assert_eq!(
        once("WITH v AS (SELECT 1), |w AS (SELECT id FROM users) SELECT * FROM w, v").as_deref(),
        Ok("WITH v AS (SELECT 1) SELECT * FROM (SELECT id FROM users) AS w, v")
    );
    let every = run(
        "WITH |w AS (SELECT id FROM users) SELECT * FROM w a JOIN w b ON a.id = b.id",
        |a, at| inline_cte(a, at, true),
    );
    assert_eq!(
        every.as_deref(),
        Ok(
            "SELECT * FROM (SELECT id FROM users) AS a JOIN (SELECT id FROM users) AS b ON a.id = b.id"
        )
    );
}

#[test]
fn inlining_is_refused_where_it_would_change_the_meaning() {
    let once = |sql: &str| run(sql, |a, at| inline_cte(a, at, false)).unwrap_err();
    assert!(once("WITH |w AS (SELECT id FROM users) SELECT * FROM w a, w b").contains("2 times"));
    assert!(once("WITH RECURSIVE |w(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM w WHERE n < 3) SELECT * FROM w").contains("refers to itself"));
    assert!(
        once("WITH |w AS MATERIALIZED (SELECT id FROM users) SELECT * FROM w")
            .contains("MATERIALIZED")
    );
    assert!(
        once("WITH |w AS (DELETE FROM users RETURNING id) SELECT * FROM w")
            .contains("changes data")
    );
    assert!(once("WITH |w AS (SELECT 1) SELECT 2").contains("Nothing uses"));
}

#[test]
fn star_is_expanded_to_the_columns_of_the_model_and_collapsed_back() {
    let go = |sql: &str| run(sql, expand_star);
    assert_eq!(
        go("SELECT |* FROM users").as_deref(),
        Ok("SELECT id, email, name, created_at FROM users")
    );
    assert_eq!(
        go("SELECT |u.* FROM users u").as_deref(),
        Ok("SELECT u.id, u.email, u.name, u.created_at FROM users u")
    );
    assert_eq!(
        go("SELECT |* FROM order_items i JOIN orders o ON o.id = i.order_id").as_deref(),
        Ok(
            "SELECT i.order_id, i.sku, i.quantity, o.id, o.user_id, o.total, o.status, o.placed_at FROM order_items i JOIN orders o ON o.id = i.order_id"
        )
    );
    assert!(
        go("SELECT |* FROM nowhere")
            .unwrap_err()
            .contains("not loaded")
    );
    assert!(go("SELECT |1").unwrap_err().contains("caret"));
    let back = |sql: &str| run(sql, collapse_to_star);
    assert_eq!(
        back("SELECT |id, email, name, created_at FROM users").as_deref(),
        Ok("SELECT * FROM users")
    );
    assert_eq!(
        back("SELECT |u.id, u.email, u.name, u.created_at FROM users u WHERE u.id = 1").as_deref(),
        Ok("SELECT * FROM users u WHERE u.id = 1")
    );
    assert!(back("SELECT |id, name FROM users").is_err());
    assert!(back("SELECT |email, id, name, created_at FROM users").is_err());
    assert!(back("SELECT |id, email, name, created_at AS c FROM users").is_err());
}

#[test]
fn an_alias_is_introduced_with_its_uses() {
    let sql = "SELECT users.id FROM |users WHERE users.id = 1";
    assert_eq!(
        run(sql, introduce_alias).as_deref(),
        Ok("SELECT u.id FROM users u WHERE u.id = 1")
    );
    assert!(run("SELECT id FROM |users u", introduce_alias).is_err());
}

/// The meaning property: after any refactoring that is accepted, the statement parses and has
/// the same result shape.
#[test]
fn refactorings_keep_the_meaning_of_generated_statements() {
    let tables = [
        ("users", "id", "email"),
        ("orders", "user_id", "status"),
        ("order_items", "quantity", "sku"),
    ];
    let mut checked = 0;
    for (t, int, text) in tables {
        let statements = [
            format!("SELECT |* FROM {t}"),
            format!("SELECT |{t}.{int}, {t}.{text} FROM {t} WHERE {t}.{int} > 1"),
            format!("WITH |w AS (SELECT {int}, {text} FROM {t}) SELECT * FROM w WHERE {int} > 1"),
            format!("WITH w AS (SELECT {int}, {text} FROM {t}) SELECT w.{int} FROM |w"),
            format!("WITH w(|a, b) AS (SELECT {int}, {text} FROM {t}) SELECT a, b FROM w"),
            format!("SELECT d.{int} FROM (SELECT |{int} FROM {t}) AS d"),
            format!("SELECT x.{text} FROM {t} |x WHERE x.{int} IN (SELECT {int} FROM {t})"),
            format!(
                "SELECT * FROM {t} WHERE {int} IN (SELECT |{int} FROM {t} WHERE {text} IS NOT NULL)"
            ),
        ];
        for sql in statements {
            let (text_only, at) = at_caret(&sql);
            let a = analyse(&text_only, None, false);
            for entry in available(&a, at) {
                let edits = match entry.outcome {
                    RefactorOutcome::Edits(e) => e,
                    RefactorOutcome::AskName(target) => {
                        rename(&a, at, &format!("{}_new", target.name.to_lowercase()))
                            .unwrap_or_default()
                    }
                    RefactorOutcome::Refused(_) => continue,
                };
                let after = apply(&text_only, edits);
                let shape =
                    !(entry.title.starts_with("Extract") || entry.title.starts_with("Inline"));
                let before = meaning(&text_only, shape);
                assert_eq!(
                    meaning(&after, shape),
                    before,
                    "{} on {sql} gave {after}",
                    entry.title
                );
                checked += 1;
            }
        }
    }
    assert!(checked >= 20, "only {checked} refactorings were exercised");
}

#[test]
fn nothing_is_offered_next_to_a_syntax_error() {
    let (text, at) = at_caret("SELECT |* FROM FROM users");
    assert!(available(&analyse(&text, None, false), at).is_empty());
}

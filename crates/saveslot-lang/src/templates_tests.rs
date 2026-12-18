//! Live templates and postfix completion (Phase 15i).

use crate::inspect::tests::analyse;
use crate::layers::load_layers;
use crate::{
    TemplateContext, TemplateSet, completions, expand_template, postfix_completions,
    template_completions,
};

fn set() -> TemplateSet {
    TemplateSet::shipped()
}

/// Items for `sql` with `|` marking the caret.
fn items(sql: &str) -> Vec<crate::CompletionItem> {
    let at = sql.find('|').unwrap();
    let sql = sql.replacen('|', "", 1);
    let a = analyse(&sql, None, false);
    let mut out = template_completions(&a, at, &set(), "2026-12-14");
    out.extend(postfix_completions(&a, at));
    out
}

fn labels(sql: &str) -> Vec<String> {
    items(sql).into_iter().map(|i| i.label).collect()
}

#[test]
fn every_shipped_template_expands_to_valid_text_with_its_stops() {
    let s = set();
    assert!(s.problems.is_empty(), "{:?}", s.problems);
    let a = analyse("", None, false);
    let mut seen = Vec::new();
    for t in s.iter() {
        let e = expand_template(t, &a, 0, "2026-12-14");
        assert!(!e.text.contains('$'), "{}: {}", t.abbreviation, e.text);
        for p in &e.placeholders {
            assert!(
                e.text.is_char_boundary(p.start)
                    && e.text.is_char_boundary(p.end)
                    && p.end <= e.text.len()
            );
        }
        seen.push(t.abbreviation.clone());
    }
    seen.sort();
    assert_eq!(
        seen,
        [
            "case", "cte", "del", "exists", "ins", "sel", "selw", "tx", "upd"
        ]
    );
    let sel = expand_template(s.get("sel").unwrap(), &a, 0, "");
    assert_eq!(sel.text, "SELECT * FROM table_name");
    assert_eq!(&sel.text[sel.placeholders[0].clone()], "table_name");
    assert_eq!(sel.caret(), "SELECT * FROM ".len());
    let cte = expand_template(s.get("cte").unwrap(), &a, 0, "");
    assert_eq!(
        cte.text,
        "WITH name AS (\n    SELECT 1\n)\nSELECT * FROM name"
    );
    assert_eq!(cte.placeholders.len(), 2, "a repeated name is one stop");
}

#[test]
fn templates_are_offered_only_in_their_context() {
    assert!(labels("sel|").contains(&"sel".to_owned()));
    assert!(labels("SELECT 1;\nselw|").contains(&"selw".to_owned()));
    // `exists` and `case` are expressions: not at the start of a statement, yes inside one.
    assert!(!labels("exis|").contains(&"exists".to_owned()));
    assert!(labels("SELECT * FROM users WHERE exis|").contains(&"exists".to_owned()));
    assert!(labels("SELECT ca|").contains(&"case".to_owned()));
    // `sel` is a statement template: not inside an expression, not in DDL.
    assert!(!labels("SELECT * FROM users WHERE sel|").contains(&"sel".to_owned()));
    assert!(!labels("CREATE TABLE sel|").contains(&"sel".to_owned()));
    // Nothing typed, nothing offered.
    assert!(labels("|").is_empty());
}

#[test]
fn variable_expressions_use_the_model_and_the_date() {
    let toml = r#"
[[template]]
abbreviation = "dump"
body = "SELECT $COLS$ FROM $T$ -- $WHEN$$END$"
[template.variables.T]
default = "users"
[template.variables.COLS]
expression = "columnsOf(T)"
[template.variables.WHEN]
expression = "date()"
[[template]]
abbreviation = "mine"
body = "SELECT $X$ FROM $TABLE$"
[template.variables.TABLE]
expression = "tableName()"
"#;
    let (user, problems): (TemplateSet, _) = load_layers(&[toml]);
    assert!(problems.is_empty());
    let a = analyse("SELECT 1", None, false);
    let e = expand_template(user.get("dump").unwrap(), &a, 0, "2026-12-14");
    assert!(
        e.text.starts_with("SELECT ") && e.text.ends_with("FROM users -- 2026-12-14"),
        "{}",
        e.text
    );
    assert!(
        e.text.contains("email"),
        "columns of users from the model: {}",
        e.text
    );
    assert_eq!(e.end, Some(e.text.len()));
    // `tableName()` is the first table the statement names.
    let a = analyse("SELECT 1 FROM orders", None, false);
    assert_eq!(
        expand_template(user.get("mine").unwrap(), &a, 0, "").text,
        "SELECT x FROM orders"
    );
}

#[test]
fn a_bad_template_is_reported_and_the_rest_still_load() {
    let toml = r#"
[[template]]
abbreviation = "ok"
body = "SELECT 1"
[[template]]
abbreviation = "no body"
[[template]]
abbreviation = "ctx"
body = "x"
context = ["nowhere"]
"#;
    let (set, problems): (TemplateSet, _) = load_layers(&[toml]);
    assert!(set.get("ok").is_some() && set.get("no body").is_none() && set.get("ctx").is_none());
    assert_eq!(set.problems.len(), 2, "{:?}", set.problems);
    assert!(problems.is_empty());
    let (_, problems): (TemplateSet, _) = load_layers(&["[[template"]);
    assert_eq!(problems.len(), 1);
}

#[test]
fn a_user_template_overrides_a_shipped_one_by_abbreviation_and_scopes_merge() {
    let user = "[[template]]\nabbreviation = \"sel\"\nbody = \"SELECT count(*) FROM $T$\"\n";
    let workspace = "[[template]]\nabbreviation = \"sel\"\nbody = \"SELECT 1\"\n[[template]]\nabbreviation = \"zz\"\nbody = \"z\"\n";
    let shipped = SHIPPED_TEXT_FOR_TEST();
    let (merged, _): (TemplateSet, _) = load_layers(&[&shipped, user]);
    assert_eq!(merged.get("sel").unwrap().body, "SELECT count(*) FROM $T$");
    assert!(
        merged.get("upd").is_some(),
        "what the user did not touch stays"
    );
    let (three, _): (TemplateSet, _) = load_layers(&[&shipped, user, workspace]);
    assert_eq!(
        three.get("sel").unwrap().body,
        "SELECT 1",
        "the later scope wins"
    );
    assert!(three.get("zz").is_some());
}

#[allow(non_snake_case)]
fn SHIPPED_TEXT_FOR_TEST() -> String {
    // The shipped set as a layer: its templates re-written as TOML.
    let mut out = String::new();
    for t in set().iter() {
        out.push_str(&format!(
            "[[template]]\nabbreviation = {:?}\nbody = {:?}\n",
            t.abbreviation, t.body
        ));
    }
    out
}

#[test]
fn postfix_items_are_offered_where_the_receiver_resolves() {
    let l = labels("users.|");
    assert!(
        l.contains(&"sel".to_owned()) && l.contains(&"count".to_owned()),
        "{l:?}"
    );
    let i = items("users.co|");
    assert_eq!(i.iter().filter(|i| i.label == "count").count(), 1);
    let count = &i[0];
    assert_eq!(count.insert_text, "SELECT count(*) FROM users");
    assert_eq!(count.replace, 0.."users.co".len());
    // A name the model does not have is no receiver.
    assert!(!labels("nope.|").contains(&"sel".to_owned()));
    // Columns of a visible source.
    let l = labels("SELECT email.|, id FROM users");
    assert!(
        l.contains(&"isnull".to_owned()) && l.contains(&"cast".to_owned()),
        "{l:?}"
    );
    let cast = items("SELECT u.email.ca| FROM users u")
        .into_iter()
        .find(|i| i.label == "cast")
        .unwrap();
    assert_eq!(cast.insert_text, "CAST(u.email AS )");
    assert_eq!(cast.caret, Some("CAST(u.email AS ".len()));
    // A subquery.
    let sql = "SELECT * FROM users WHERE (SELECT 1 FROM orders).ex";
    let e = postfix_completions(&analyse(sql, None, false), sql.len())
        .into_iter()
        .find(|i| i.label == "exists")
        .unwrap();
    assert_eq!(e.insert_text, "EXISTS (SELECT 1 FROM orders)");
    let sql = "SELECT * FROM users WHERE (1 + 2).ex";
    assert!(postfix_completions(&analyse(sql, None, false), sql.len()).is_empty());
}

#[test]
fn the_ordinary_completion_is_not_disturbed_and_nothing_panics_on_odd_text() {
    let a = analyse("SELECT  FROM users", None, false);
    assert!(!completions(&a, 7).is_empty());
    for sql in ["", ".", "..|", "é.|", "(.|", ")).|", "\"a\".|", "a.b.c.d.|"] {
        let at = sql.find('|').unwrap_or(sql.len());
        let sql = sql.replace('|', "");
        let a = analyse(&sql, None, false);
        let _ = postfix_completions(&a, at.min(sql.len()));
        let _ = template_completions(&a, at.min(sql.len()), &set(), "");
    }
    let (ctx, _) = crate::context_at(&analyse("DROP TABLE x", None, false), 12);
    assert_eq!(ctx, TemplateContext::Ddl);
}

#[test]
fn every_kind_of_setting_merges_two_scopes_through_the_one_loader() {
    use crate::{InspectionProfile, StyleLayer, load_layers, merge_named};
    // Code style: the later scope wins per key, nested tables merge, a bad scope is skipped.
    let (style, problems): (StyleLayer, _) = load_layers(&[
        "indent_size = 2\nkeyword_case = \"lower\"",
        "indent_size = 8",
        "indent_sizee = 1",
    ]);
    assert_eq!(problems.len(), 1, "{problems:?}");
    let style = style.style();
    assert_eq!(style.indent_size, 8);
    assert_eq!(style.keyword_case, crate::Case::Lower);
    // Inspection profiles.
    let (profile, _): (InspectionProfile, _) = load_layers(&[
        "[inspections]\nnull-comparison = \"off\"\nunused-alias = \"error\"",
        "[inspections]\nnull-comparison = \"error\"",
    ]);
    assert_eq!(
        profile.setting("null-comparison").map(|s| s.as_str()),
        Some("error")
    );
    assert_eq!(
        profile.setting("unused-alias").map(|s| s.as_str()),
        Some("error")
    );
    // Templates.
    let set = TemplateSet::from_layers(&[
        "[[template]]\nabbreviation = \"sel\"\nbody = \"a\"",
        "[[template]]\nabbreviation = \"sel\"\nbody = \"b\"",
    ]);
    assert_eq!(set.get("sel").unwrap().body, "b");
    assert!(set.get("tx").is_some());
    // Extractors.
    let merged = merge_named(&[
        vec![("x".into(), "1".into())],
        vec![("x".into(), "2".into())],
    ]);
    assert_eq!(merged, [("x".to_owned(), "2".to_owned())]);
}

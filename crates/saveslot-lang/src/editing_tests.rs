use saveslot_sql::Dialect::Postgres;

use crate::*;

fn apply(text: &str, e: &TextEdit) -> String {
    format!(
        "{}{}{}",
        &text[..e.range.start],
        e.text,
        &text[e.range.end..]
    )
}

fn at(text: &str, needle: &str) -> usize {
    text.find(needle).unwrap()
}

#[test]
fn extending_the_selection_walks_from_the_word_to_the_whole_script() {
    let t = "select a, b from t where a > 1;\nselect 2;";
    let mut sel = at(t, "b") + 1..at(t, "b") + 1;
    let mut seen = Vec::new();
    while let Some(next) = extend_selection(t, Postgres, sel.clone()) {
        seen.push(t[next.clone()].to_owned());
        sel = next;
    }
    assert_eq!(seen.first().map(String::as_str), Some("b"));
    assert!(seen.contains(&"a, b".to_owned()), "{seen:?}");
    assert!(
        seen.contains(&"select a, b from t where a > 1".to_owned()),
        "{seen:?}"
    );
    assert_eq!(seen.last().map(String::as_str), Some(t));
    // Every step strictly grows.
    assert!(seen.windows(2).all(|w| w[0].len() < w[1].len()));
}

#[test]
fn extending_a_selection_that_is_not_on_a_char_boundary_does_nothing() {
    assert_eq!(extend_selection("é", Postgres, 1..1), None);
    assert_eq!(extend_selection("select", Postgres, 3..99), None);
}

#[test]
fn folding_offers_statements_ctes_subqueries_and_dollar_bodies() {
    let t = "with c as (\n  select 1\n)\nselect * from (\n  select 2\n) s;\n\ncreate function f() returns int as $$\n  select 1\n$$ language sql;\nselect 1;";
    let folds: Vec<&str> = fold_ranges(t, Postgres)
        .iter()
        .map(|r| &t[r.clone()])
        .collect();
    assert!(folds.iter().any(|f| f.starts_with("c as (")), "{folds:?}");
    assert!(
        folds.iter().any(|f| f.starts_with("(\n  select 2")),
        "{folds:?}"
    );
    assert!(folds.iter().any(|f| f.starts_with("$$")), "{folds:?}");
    assert!(
        folds.iter().all(|f| f.contains('\n')),
        "single lines never fold"
    );
}

#[test]
fn line_comments_toggle_on_and_off_for_every_touched_line() {
    let t = "select 1,\n  2\nfrom t;";
    let on = apply(t, &toggle_line_comment(t, 3..14));
    assert_eq!(on, "-- select 1,\n--   2\nfrom t;");
    let off = apply(&on, &toggle_line_comment(&on, 3..14));
    assert_eq!(off, t);
}

#[test]
fn a_selection_ending_at_a_line_start_does_not_comment_the_next_line() {
    let t = "a\nb\nc";
    assert_eq!(apply(t, &toggle_line_comment(t, 0..2)), "-- a\nb\nc");
}

#[test]
fn block_comments_wrap_and_unwrap() {
    let t = "select 1 /* old */ from t";
    let wrapped = apply(t, &toggle_block_comment(t, Postgres, 0..8));
    assert_eq!(wrapped, "/* select 1 */ /* old */ from t");
    let caret = at(t, "old");
    assert_eq!(
        apply(t, &toggle_block_comment(t, Postgres, caret..caret)),
        "select 1 old from t"
    );
}

#[test]
fn duplicating_lines_copies_them_below_and_moves_the_caret() {
    let t = "a\nb\nc";
    let (e, caret) = duplicate_lines(t, 2..3);
    assert_eq!(apply(t, &e), "a\nb\nb\nc");
    assert_eq!(caret, 4);
}

#[test]
fn joining_lines_single_spaces_them() {
    let t = "select a,\n    b\n  from t";
    assert_eq!(
        apply(t, &join_lines(t, 0..0).unwrap()),
        "select a, b\n  from t"
    );
    assert_eq!(
        apply(t, &join_lines(t, 0..t.len()).unwrap()),
        "select a, b from t"
    );
    assert_eq!(join_lines("one", 0..0), None);
}

#[test]
fn moving_a_statement_swaps_it_with_its_neighbour() {
    let t = "select 1;\n\nselect 2;\n\nselect 3;";
    let (e, moved) = move_statement(t, Postgres, at(t, "select 2"), true).unwrap();
    let after = apply(t, &e);
    assert_eq!(after, "select 2;\n\nselect 1;\n\nselect 3;");
    assert_eq!(&after[moved], "select 2;");
    let (e, moved) = move_statement(t, Postgres, at(t, "select 2"), false).unwrap();
    let after = apply(t, &e);
    assert_eq!(after, "select 1;\n\nselect 3;\n\nselect 2;");
    assert_eq!(&after[moved], "select 2;");
    assert!(move_statement(t, Postgres, 0, true).is_none());
    assert!(move_statement(t, Postgres, t.len(), false).is_none());
}

#[test]
fn case_conversion_leaves_strings_and_quoted_names_alone() {
    let t = "select Name, 'MiXed' from \"Tbl\"";
    let up = apply(t, &convert_case(t, 0..t.len(), CaseMode::Upper).unwrap());
    assert_eq!(up, "SELECT NAME, 'MiXed' FROM \"Tbl\"");
    let lo = apply(
        &up,
        &convert_case(&up, 0..up.len(), CaseMode::Lower).unwrap(),
    );
    assert_eq!(lo, "select name, 'MiXed' from \"Tbl\"");
    // Toggle goes up while anything is lower, then down.
    let t2 = "select";
    let t2u = apply(t2, &convert_case(t2, 0..6, CaseMode::Toggle).unwrap());
    assert_eq!(t2u, "SELECT");
    assert_eq!(
        apply(&t2u, &convert_case(&t2u, 0..6, CaseMode::Toggle).unwrap()),
        "select"
    );
    assert_eq!(convert_case("SELECT", 0..6, CaseMode::Upper), None);
}

#[test]
fn the_outline_nests_ctes_and_subqueries_under_their_statement() {
    let t = "with c as (select 1)\nselect * from (select 2) s;\n\ninsert into t values (1);";
    let o = outline(t, Postgres);
    assert_eq!(o.len(), 2);
    let kinds: Vec<_> = o[0]
        .children
        .iter()
        .map(|c| (c.kind, c.label.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [(OutlineKind::Cte, "c"), (OutlineKind::Subquery, "subquery")]
    );
    assert!(o[1].label.starts_with("insert into t"));
    let sub = at(t, "select 2");
    assert_eq!(
        o[0].deepest_at(sub).map(|i| i.kind),
        Some(OutlineKind::Subquery)
    );
    assert_eq!(
        o[0].deepest_at(1).map(|i| i.kind),
        Some(OutlineKind::Statement)
    );
}

mod properties {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn editing_functions_never_panic_and_keep_their_ranges_in_bounds(
            text in "\\PC{0,120}", a in 0usize..130, b in 0usize..130
        ) {
            let (lo, hi) = (a.min(b), a.max(b));
            let _ = extend_selection(&text, Postgres, lo..hi);
            for r in fold_ranges(&text, Postgres) { prop_assert!(r.end <= text.len()); }
            let _ = outline(&text, Postgres);
            if text.is_char_boundary(lo) && text.is_char_boundary(hi) && hi <= text.len() {
                for e in [
                    Some(toggle_line_comment(&text, lo..hi)),
                    Some(toggle_block_comment(&text, Postgres, lo..hi)),
                    join_lines(&text, lo..hi),
                    convert_case(&text, lo..hi, CaseMode::Toggle),
                    Some(duplicate_lines(&text, lo..hi).0),
                    move_statement(&text, Postgres, lo, true).map(|m| m.0),
                    move_statement(&text, Postgres, lo, false).map(|m| m.0),
                ].into_iter().flatten() {
                    prop_assert!(e.range.end <= text.len() && e.range.start <= e.range.end);
                    prop_assert!(text.is_char_boundary(e.range.start) && text.is_char_boundary(e.range.end));
                }
            }
        }
    }
}

#[test]
fn a_caret_at_the_start_of_a_word_selects_that_word_first() {
    let t = "select a, b from t";
    let b = at(t, "b from");
    assert_eq!(extend_selection(t, Postgres, b..b), Some(b..b + 1));
    // At the end of a word too (right after it), unless punctuation follows.
    let a_end = at(t, "a,") + 1;
    assert_eq!(
        extend_selection(t, Postgres, a_end..a_end),
        Some(a_end - 1..a_end)
    );
}

#[test]
fn the_inner_query_is_the_subquery_or_cte_body_under_the_caret() {
    let t = "with c(n) as (select 1 where (2) = 2)\nselect * from (select n from c) s;";
    let inner = |needle: &str| inner_query_at(t, Postgres, at(t, needle)).map(|r| t[r].to_owned());
    assert_eq!(inner("select 1").as_deref(), Some("select 1 where (2) = 2"));
    assert_eq!(inner("select n").as_deref(), Some("select n from c"));
    assert_eq!(
        inner("select *"),
        None,
        "the outer statement is not an inner query"
    );
}

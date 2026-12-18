//! PL/pgSQL bodies (Phase 15e): findings at the right place for every way of quoting a body,
//! a realistic function read without a false alarm, and no panic on any prefix of it.

use saveslot_sql::Dialect;

use crate::inspect::tests::{analyse, analyse_in};
use crate::inspect::{InspectionProfile, inspect, plpgsql_findings};
use crate::{Finding, SemanticKind, completions, semantic_tokens};

fn found(sql: &str) -> Vec<Finding> {
    plpgsql_findings(&analyse(sql, None, false))
}

fn covered(sql: &str, id: &str) -> Vec<String> {
    found(sql)
        .into_iter()
        .filter(|f| f.inspection == id)
        .map(|f| sql[f.range].to_owned())
        .collect()
}

/// A function that uses most of the language, and must read without a single finding.
const REALISTIC: &str = r#"CREATE OR REPLACE FUNCTION public.archive_orders(p_user bigint, p_limit integer DEFAULT 10)
RETURNS TABLE (order_id bigint, moved integer)
LANGUAGE plpgsql
AS $fn$
DECLARE
    v_count integer := 0;
    v_row record;
    c CURSOR (u bigint) FOR SELECT id FROM orders WHERE user_id = u;
    v_text text;
BEGIN
    IF p_limit <= 0 THEN
        RAISE EXCEPTION 'limit must be positive, got %', p_limit USING ERRCODE = '22023', HINT = 'use 1 or more';
    ELSIF p_limit > 1000 THEN
        p_limit := 1000;
    ELSE
        NULL;
    END IF;

    FOR v_row IN SELECT o.id, o.total FROM orders o WHERE o.user_id = p_user ORDER BY o.id LIMIT p_limit LOOP
        v_count := v_count + 1;
        order_id := v_row.id;
        moved := v_count;
        RETURN NEXT;
    END LOOP;

    FOR i IN REVERSE 10..1 BY 2 LOOP
        v_count := v_count + i;
        EXIT WHEN v_count > 100;
        CONTINUE WHEN i = 3;
    END LOOP;

    WHILE v_count > 0 LOOP
        v_count := v_count - 1;
    END LOOP;

    CASE v_count
        WHEN 0 THEN v_text := 'none';
        WHEN 1, 2 THEN v_text := 'few';
        ELSE v_text := 'many';
    END CASE;

    SELECT count(*) INTO v_count FROM orders WHERE user_id = p_user;
    PERFORM 1 FROM users WHERE id = p_user;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    OPEN c(p_user);
    CLOSE c;
    EXECUTE format('select count(*) from %I', 'orders') INTO v_count USING p_user;
    RETURN QUERY SELECT id, 1 FROM orders WHERE user_id = p_user;
    UPDATE orders SET status = v_text WHERE user_id = p_user;
EXCEPTION
    WHEN unique_violation OR check_violation THEN
        RAISE NOTICE 'failed: %', SQLERRM;
    WHEN OTHERS THEN
        RAISE;
END
$fn$"#;

#[test]
fn a_realistic_function_reads_without_a_finding_that_is_not_an_unused_name() {
    let findings = found(REALISTIC);
    let bad: Vec<_> = findings
        .iter()
        .filter(|f| f.inspection != "plpgsql-unused-variable")
        .map(|f| (f.inspection, &REALISTIC[f.range.clone()], f.message.clone()))
        .collect();
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn a_trigger_function_knows_new_old_and_the_tg_family() {
    let sql = "CREATE FUNCTION audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF TG_OP = 'DELETE' THEN RETURN old; END IF; NEW.name := lower(NEW.name); RAISE NOTICE '% %', TG_TABLE_NAME, TG_NARGS; RETURN new; END $$";
    assert_eq!(found(sql), Vec::new());
    // Not a trigger: `new` is just a name.
    let sql = "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN new.id; END $$";
    assert_eq!(covered(sql, "plpgsql-unresolved"), ["id"]);
}

#[test]
fn an_unresolved_name_is_underlined_where_it_is_for_every_way_of_quoting_the_body() {
    let cases = [
        "CREATE FUNCTION f(a int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN a + oops; END $$",
        "CREATE FUNCTION f(a int) RETURNS int LANGUAGE plpgsql AS $body$ BEGIN RETURN a + oops; END $body$",
        "CREATE FUNCTION f(a int) RETURNS int LANGUAGE plpgsql AS 'BEGIN RETURN a + oops; END'",
        "CREATE FUNCTION f(a int) RETURNS int LANGUAGE plpgsql AS 'BEGIN RAISE NOTICE ''é ✓ it''''s''; RETURN a + oops; END'",
        "CREATE FUNCTION f(a int) RETURNS int LANGUAGE plpgsql AS E'BEGIN\\n RETURN a + oops;\\nEND'",
        "DO $$ DECLARE a int; BEGIN a := oops; END $$",
        "DO 'DECLARE a int; BEGIN a := oops; END'",
    ];
    for sql in cases {
        assert_eq!(covered(sql, "plpgsql-unresolved"), ["oops"], "{sql}");
    }
}

#[test]
fn the_block_structure_errors_name_what_is_missing() {
    let go = |body: &str| {
        found(&format!("DO $$ {body} $$"))
            .into_iter()
            .filter(|f| f.inspection == "plpgsql-syntax")
            .map(|f| f.message)
            .collect::<Vec<_>>()
    };
    assert!(go("BEGIN IF true THEN NULL; END IF; END")[..].is_empty());
    assert!(
        go("BEGIN IF true THEN NULL; END")
            .iter()
            .any(|m| m.contains("IF")),
        "{:?}",
        go("BEGIN IF true THEN NULL; END")
    );
    assert!(go("BEGIN NULL;").iter().any(|m| m.contains("END")));
    assert!(go("NULL;").iter().any(|m| m.contains("BEGIN")));
    assert!(
        go("BEGIN LOOP NULL; END; END")
            .iter()
            .any(|m| m.contains("LOOP"))
    );
    assert!(go("").iter().any(|m| m.contains("empty")));
    assert!(
        go("BEGIN NULL; END; extra")
            .iter()
            .any(|m| m.contains("after"))
    );
}

#[test]
fn a_variable_that_is_also_a_column_is_reported_and_a_qualified_one_is_not() {
    let sql = "CREATE FUNCTION f(email text) RETURNS void LANGUAGE plpgsql AS $$ BEGIN PERFORM 1 FROM users WHERE email = email; END $$";
    // Both sides of `email = email` are ambiguous.
    assert_eq!(covered(sql, "plpgsql-ambiguous-name"), ["email", "email"]);
    let ok = "CREATE FUNCTION f(email text) RETURNS void LANGUAGE plpgsql AS $$ BEGIN PERFORM 1 FROM users u WHERE u.email = f.email; END $$";
    assert!(covered(ok, "plpgsql-ambiguous-name").is_empty());
    assert!(covered(ok, "plpgsql-unresolved").is_empty());
}

#[test]
fn unused_variables_and_parameters_are_weak_warnings_at_their_declaration() {
    let sql = "CREATE FUNCTION f(a int, _b int, c int) RETURNS int LANGUAGE plpgsql AS $$ DECLARE x int; y int := 2; BEGIN RETURN a + y; END $$";
    assert_eq!(covered(sql, "plpgsql-unused-variable"), ["c", "x"]);
    let f = found(sql);
    assert!(f.iter().all(|f| f.severity == crate::Severity::WeakWarning));
}

#[test]
fn cockroachdb_is_told_about_the_constructs_it_does_not_run() {
    let sql = "DO $$ DECLARE n int; BEGIN PERFORM 1; GET DIAGNOSTICS n = ROW_COUNT; FOREACH x IN ARRAY ARRAY[1] LOOP NULL; END LOOP; END $$";
    let a = analyse_in(Dialect::CockroachDb, sql, Some((26, 4)), false);
    let words: Vec<_> = plpgsql_findings(&a)
        .into_iter()
        .filter(|f| f.inspection == "plpgsql-cockroachdb-unsupported")
        .map(|f| sql[f.range].to_owned())
        .collect();
    assert_eq!(words, ["PERFORM", "GET", "FOREACH"]);
    // PostgreSQL runs all of them.
    assert!(covered(sql, "plpgsql-cockroachdb-unsupported").is_empty());
}

#[test]
fn findings_in_a_body_obey_the_profile_and_suppression_like_any_other() {
    let sql = "-- saveslot:ignore plpgsql-unresolved\nDO $$ BEGIN PERFORM oops; END $$";
    let a = analyse(sql, None, false);
    assert!(
        inspect(&a, &InspectionProfile::default())
            .iter()
            .all(|f| f.inspection != "plpgsql-unresolved")
    );
}

#[test]
fn colours_cover_keywords_and_variables_inside_the_body() {
    let sql = "DO $$ DECLARE counter int := 0; BEGIN counter := counter + 1; END $$";
    let a = analyse(sql, None, false);
    let tokens = semantic_tokens(&a);
    let of = |kind: SemanticKind| -> Vec<&str> {
        tokens
            .iter()
            .filter(|t| t.kind == kind)
            .map(|t| &sql[t.range.clone()])
            .collect()
    };
    let vars = of(SemanticKind::Parameter);
    assert_eq!(
        vars.iter().filter(|v| **v == "counter").count(),
        3,
        "{vars:?}"
    );
    let keywords = of(SemanticKind::Keyword);
    for k in ["DECLARE", "BEGIN", "END"] {
        assert!(keywords.contains(&k), "{k} in {keywords:?}");
    }
}

#[test]
fn completion_inside_a_body_offers_the_variables_in_reach_and_sql() {
    let sql = "CREATE FUNCTION f(p_user bigint) RETURNS void LANGUAGE plpgsql AS $$ DECLARE v_total numeric; BEGIN v_total := 1; PERFORM * FROM orders WHERE user_id = p_; END $$";
    let a = analyse(sql, None, false);
    let at = sql.find("p_;").unwrap() + 2;
    let labels: Vec<_> = completions(&a, at).into_iter().map(|c| c.label).collect();
    assert!(labels.contains(&"p_user".to_owned()), "{labels:?}");
    assert!(
        !labels.contains(&"v_total".to_owned()),
        "a prefix filters: {labels:?}"
    );
    // At the start of a statement the declared variable and keywords are both there.
    let at = sql.find("PERFORM").unwrap();
    let labels: Vec<_> = completions(&a, at).into_iter().map(|c| c.label).collect();
    assert!(labels.contains(&"v_total".to_owned()), "{labels:?}");
}

#[test]
fn blocks_loops_and_conditions_fold() {
    let a = analyse(REALISTIC, None, false);
    let folds = crate::plpgsql_folds(&a);
    assert!(folds.len() >= 7, "{} folds", folds.len());
    for f in folds {
        assert!(REALISTIC.is_char_boundary(f.start) && REALISTIC.is_char_boundary(f.end));
        assert!(REALISTIC[f].contains('\n'));
    }
}

#[test]
fn no_prefix_of_a_realistic_body_panics_or_points_outside_the_text() {
    let doc = format!("{REALISTIC}\n-- é✓");
    for end in (0..=doc.len()).filter(|i| doc.is_char_boundary(*i)) {
        let sql = &doc[..end];
        for f in found(sql) {
            assert!(
                f.range.start <= f.range.end && f.range.end <= sql.len(),
                "{end}: {f:?}"
            );
            assert!(
                sql.is_char_boundary(f.range.start) && sql.is_char_boundary(f.range.end),
                "{end}: {f:?}"
            );
        }
    }
}

#[test]
fn hostile_bodies_do_not_overflow_the_stack() {
    for body in [
        "BEGIN ".repeat(20_000),
        format!("BEGIN {} END", "IF true THEN ".repeat(20_000)),
        "(".repeat(50_000),
        format!(
            "BEGIN x := {}1{}; END",
            "(".repeat(30_000),
            ")".repeat(30_000)
        ),
    ] {
        let _ = found(&format!("DO $$ {body} $$"));
    }
}

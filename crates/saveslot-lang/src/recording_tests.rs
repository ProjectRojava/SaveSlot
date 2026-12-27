//! The steps of a PL/pgSQL body and the copy that reports them (Phase 17l).

use std::collections::BTreeSet;

use proptest::prelude::*;
use saveslot_core::recording::StepKind;

use crate::inspect::plpgsql_findings;
use crate::inspect::tests::analyse;
use crate::recording::{NotRecordable, Recordable, reached, recordable};

const MARK: &str = "ab12";

fn function(arguments: &str, returns: &str, body: &str) -> String {
    format!(
        "CREATE OR REPLACE FUNCTION app.f({arguments})\n RETURNS {returns}\n LANGUAGE plpgsql\nAS $function${body}$function$\n"
    )
}

fn read(text: &str) -> Recordable {
    recordable(text).unwrap_or_else(|e| panic!("{e:?}\n{text}"))
}

/// The line and first word of each step.
fn steps(text: &str) -> Vec<(u32, String)> {
    read(text)
        .steps
        .iter()
        .map(|s| {
            let word = text[s.range.clone()].split_whitespace().next();
            (s.line, word.unwrap_or_default().to_owned())
        })
        .collect()
}

/// The names a step reports, by the first word of its statement.
fn names(text: &str, statement: &str) -> Vec<String> {
    let r = read(text);
    let step = r
        .steps
        .iter()
        .find(|s| text[s.range.clone()].starts_with(statement))
        .unwrap_or_else(|| panic!("no step {statement}"));
    step.variables.clone()
}

const EVERYTHING: &str = r#"
DECLARE
    n integer := 0;
    r record;
    c CURSOR (u bigint) FOR SELECT id FROM orders WHERE user_id = u;
BEGIN
    IF n = 0 THEN
        n := 1;
    ELSIF n = 1 THEN
        n := 2;
    ELSE
        NULL;
    END IF;
    <<outer>>
    LOOP
        EXIT outer WHEN n > 3;
        n := n + 1;
    END LOOP outer;
    WHILE n > 0 LOOP n := n - 1; END LOOP;
    FOR i IN 1..3 LOOP
        CONTINUE WHEN i = 2;
    END LOOP;
    FOR r IN SELECT id, CASE WHEN id > 1 THEN 1 ELSE 2 END AS k FROM orders LOOP
        PERFORM 1;
    END LOOP;
    FOREACH n IN ARRAY ARRAY[1, 2] LOOP
        NULL;
    END LOOP;
    CASE n WHEN 1 THEN n := 5; ELSE n := 6; END CASE;
    CASE WHEN n = 1 THEN NULL; END CASE;
    DECLARE
        inner_one text;
    BEGIN
        inner_one := 'x';
    EXCEPTION WHEN unique_violation THEN
        RAISE NOTICE 'taken %', n USING HINT = 'other';
    END;
    EXECUTE 'SELECT $1' INTO n USING n;
    OPEN c(1);
    FETCH c INTO r;
    CLOSE c;
    GET DIAGNOSTICS n = ROW_COUNT;
    INSERT INTO orders (id) VALUES (n) ON CONFLICT DO NOTHING;
    RETURN QUERY SELECT 1;
    RETURN;
END;
"#;

#[test]
fn every_statement_is_a_step() {
    let text = function("", "SETOF integer", EVERYTHING);
    let first = 4;
    let expected = [
        (6, "IF"),
        (7, "n"),
        (9, "n"),
        (11, "NULL;"),
        (13, "<<outer>>"),
        (15, "EXIT"),
        (16, "n"),
        (18, "WHILE"),
        (18, "n"),
        (19, "FOR"),
        (20, "CONTINUE"),
        (22, "FOR"),
        (23, "PERFORM"),
        (25, "FOREACH"),
        (26, "NULL;"),
        (28, "CASE"),
        (28, "n"),
        (28, "n"),
        (29, "CASE"),
        (29, "NULL;"),
        (30, "DECLARE"),
        (33, "inner_one"),
        (35, "RAISE"),
        (37, "EXECUTE"),
        (38, "OPEN"),
        (39, "FETCH"),
        (40, "CLOSE"),
        (41, "GET"),
        (42, "INSERT"),
        (43, "RETURN"),
        (44, "RETURN;"),
        (45, "END"),
    ];
    let expected: Vec<(u32, String)> = expected
        .iter()
        .map(|(line, word)| (line + first, (*word).to_owned()))
        .collect();
    assert_eq!(steps(&text), expected);
    let r = read(&text);
    assert_eq!(r.steps[0].kind, StepKind::First);
    assert_eq!(r.steps.last().map(|s| s.kind), Some(StepKind::End));
    // The server counts from right after the opening quote.
    assert!(r.steps.iter().all(|s| s.line == s.body_line + first - 1));
}

#[test]
fn a_label_belongs_to_its_loop() {
    let text = function("", "void", "BEGIN <<a>> LOOP EXIT a; END LOOP; END");
    let copy = read(&text).copy(MARK, 0);
    let (report, label) = (copy.find("RAISE INFO"), copy.find("<<a>>"));
    assert!(report < label, "{copy}");
    assert!(copy.contains("; <<a>> LOOP RAISE INFO"), "{copy}");
}

#[test]
fn the_end_is_reported_before_the_handlers() {
    let body = "\nBEGIN\n  PERFORM 1;\nEXCEPTION\n  WHEN no_data_found THEN\n    NULL;\n  WHEN OTHERS THEN\n    NULL;\nEND\n";
    let text = function("", "void", body);
    let r = read(&text);
    let last = r.steps.len() - 1;
    assert_eq!(r.steps[last].body_line, 9);
    let copy = r.copy(MARK, 100);
    let report = format!("json_build_array({}", 100 + last);
    assert_eq!(copy.matches(&report).count(), 3, "{copy}");
    for place in ["EXCEPTION", "WHEN OTHERS", "END\n"] {
        let line = copy.lines().find(|l| format!("{l}\n").contains(place));
        assert!(line.is_some_and(|l| l.contains(&report)), "{place}\n{copy}");
    }
}

#[test]
fn an_empty_body_has_one_step() {
    let r = read(&function("", "void", "BEGIN END"));
    let kinds: Vec<_> = r.steps.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [StepKind::First]);
    // The handler's statement is not the first thing that runs.
    let r = read(&function(
        "",
        "void",
        "BEGIN EXCEPTION WHEN OTHERS THEN NULL; END",
    ));
    let kinds: Vec<_> = r.steps.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [StepKind::Statement, StepKind::First]);
}

#[test]
fn each_name_is_itself() {
    let text = function(
        "",
        "void",
        r#"
DECLARE
    Total int; "Total" int; "we ird" int; "user" text; "a""b" int;
BEGIN
    PERFORM 1;
    DECLARE total int; BEGIN NULL; END;
END"#,
    );
    let shown = [r#"total"#, r#""Total""#, r#""we ird""#, "user", r#""a""b""#];
    assert_eq!(names(&text, "PERFORM"), shown);
    let copy = read(&text).copy(MARK, 0);
    for name in [
        r#"("total")"#,
        r#"("Total")"#,
        r#"("we ird")"#,
        r#"("user")"#,
        r#"("a""b")"#,
    ] {
        assert!(copy.contains(name), "{name}\n{copy}");
    }
    // The inner `total` hides the outer one: one of them is reported, not two.
    let inner = names(&text, "NULL");
    assert_eq!(inner.iter().filter(|n| *n == "total").count(), 1);
    assert_eq!(inner.len(), 5);
}

#[test]
fn parameters_without_names_keep_their_number() {
    let of = |arguments: &str| names(&function(arguments, "record", "BEGIN NULL; END"), "NULL");
    assert_eq!(of("integer, OUT integer, INOUT text"), ["$1", "$2", "$3"]);
    assert_eq!(
        of("integer DEFAULT 5, app.kind, x app.kind, numeric(10,2), double precision"),
        ["$1", "$2", "x", "$4", "$5"]
    );
    assert_eq!(
        of(
            r#"a double precision, "B" text[], VARIADIC integer[], character varying, t app.t.c%TYPE"#
        ),
        ["a", "\"B\"", "$3", "$4", "t"]
    );
    assert_eq!(of("app.t.c%TYPE, integer = 3"), ["$1", "$2"]);
    let copy = read(&function("integer", "record", "BEGIN NULL; END")).copy(MARK, 0);
    assert!(copy.contains("to_json($1)"), "{copy}");
}

#[test]
fn the_columns_of_a_returned_table_are_variables() {
    let text = function("a int", "TABLE(id bigint, total int)", "BEGIN NULL; END");
    assert_eq!(names(&text, "NULL"), ["a", "id", "total"]);
}

#[test]
fn trigger_functions_have_their_rows() {
    let body = "DECLARE x int; BEGIN NULL; END";
    assert_eq!(
        names(&function("", "trigger", body), "NULL"),
        ["NEW", "OLD", "TG_OP", "x"]
    );
    assert_eq!(
        names(&function("", "event_trigger", body), "NULL"),
        ["TG_EVENT", "TG_TAG", "x"]
    );
}

#[test]
fn an_option_line_is_understood() {
    let text = function(
        "a int",
        "int",
        "\n#variable_conflict use_variable\n#print_strict_params on\nDECLARE x int;\nBEGIN\n  RETURN a + x;\nEND\n",
    );
    assert_eq!(steps(&text)[0], (9, "RETURN".to_owned()));
    assert!(plpgsql_findings(&analyse(&text, None, false)).is_empty());
}

#[test]
fn the_body_is_what_stands_after_as() {
    let text = "CREATE FUNCTION f(a text DEFAULT 'x;y') RETURNS int LANGUAGE plpgsql\n SET search_path TO 'app'\nAS $$BEGIN RETURN length(a); END$$";
    assert_eq!(steps(text)[0], (3, "RETURN".to_owned()));
    assert!(plpgsql_findings(&analyse(text, None, false)).is_empty());
}

#[test]
fn a_body_in_plain_quotes_works() {
    for quoted in [
        "'BEGIN PERFORM ''it''''s''; END'",
        " E'BEGIN PERFORM \\'it\\'\\'s\\'; END'",
    ] {
        let text = format!("CREATE FUNCTION f() RETURNS void AS{quoted} LANGUAGE 'plpgsql' STRICT");
        let copy = read(&text).copy(MARK, 0);
        assert!(copy.contains("PERFORM 'it''s';"), "{copy}");
        assert!(copy.contains(" $ss_ab12$BEGIN RAISE INFO"), "{copy}");
        assert!(
            copy.ends_with("END$ss_ab12$ LANGUAGE 'plpgsql' STRICT"),
            "{copy}"
        );
    }
}

#[test]
fn the_copy_replaces_what_is_there() {
    let text = function("", "integer", "BEGIN RETURN 1; END");
    for create in ["CREATE FUNCTION", "/* CREATE */ create function"] {
        let copy = read(&text.replace("CREATE OR REPLACE FUNCTION", create)).copy(MARK, 0);
        let head = copy.split("app.f").next().unwrap_or_default();
        assert!(
            head.to_uppercase().ends_with("CREATE OR REPLACE FUNCTION "),
            "{head}"
        );
    }
    assert_eq!(read(&text).copy(MARK, 0).matches("OR REPLACE").count(), 1);
}

#[test]
fn a_report_has_the_step_and_the_values() {
    let text = function("total int", "int", "BEGIN RETURN 1; END");
    let copy = read(&text).copy(MARK, 7);
    let report = "RAISE INFO 'ab12 %', pg_catalog.json_build_array(7, pg_catalog.json_build_array(pg_catalog.left(pg_catalog.to_json(\"total\")::text, 1001))); RETURN 1;";
    assert!(copy.contains(report), "{copy}");
    let none = read(&function("", "int", "BEGIN RETURN 1; END")).copy(MARK, 7);
    assert!(
        none.contains("RAISE INFO 'ab12 %', pg_catalog.json_build_array(7); RETURN 1;"),
        "{none}"
    );
}

#[test]
fn more_than_ninety_variables_come_in_groups() {
    let declared: String = (0..181).map(|i| format!("v{i} int; ")).collect();
    let text = function("", "void", &format!("DECLARE {declared} BEGIN END"));
    let copy = read(&text).copy(MARK, 0);
    assert_eq!(copy.matches("json_build_array(").count(), 1 + 3);
    assert_eq!(copy.matches("to_json(").count(), 181);
}

#[test]
fn it_refuses_what_it_does_not_understand() {
    let line = |body: &str| recordable(&function("", "void", body)).err();
    let not = |line| Some(NotRecordable::NotUnderstood { line });
    assert_eq!(line("\nBEGIN\n  FROBNICATE x;\nEND"), not(6));
    assert_eq!(line("\nBEGIN\n  IF true THEN\n    NULL;\nEND"), not(8));
    assert_eq!(
        line(
            "\nBEGIN\n  CREATE FUNCTION g() RETURNS int BEGIN ATOMIC SELECT 1; SELECT 2; END;\nEND"
        ),
        not(6)
    );
    assert_eq!(line("\nDECLARE \"a\nb\" int;\nBEGIN\nEND"), not(5));
    assert_eq!(
        line("\nBEGIN\n  COMMIT;\nEND"),
        Some(NotRecordable::EndsTransaction { line: 6 })
    );
    for text in [
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS $$SELECT 1$$",
        "DO $$BEGIN NULL; END$$",
        "SELECT 1",
        "",
    ] {
        assert_eq!(recordable(text).err(), Some(NotRecordable::NotPlpgsql));
    }
    // Written with escapes that this reader and the server may read differently.
    assert!(matches!(
        recordable(
            r"CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS E'BEGIN PERFORM \'\xC3\xA9\'; END'"
        ),
        Err(NotRecordable::NotUnderstood { .. })
    ));
}

#[test]
fn reached_names() {
    let body = r#"
BEGIN
    PERFORM App.F(1), "F" (2), x.y.g(3), f, 'h(1)'; -- i(1)
    v := l(m(1)) + n[1];
    INSERT INTO app.t (a) VALUES (1) ON CONFLICT DO UPDATE SET a = 1;
    UPDATE ONLY "T" SET a = 1;
    DELETE FROM ONLY u; MERGE INTO w USING z ON true WHEN MATCHED THEN DELETE;
    TRUNCATE TABLE a1, app.a2;
    SELECT 1 FROM only_read FOR UPDATE;
END"#;
    let (routines, tables) = reached(&function("", "void", body));
    let shown = |names: BTreeSet<(Option<String>, String)>| -> Vec<String> {
        let name = |(s, n): (Option<String>, String)| s.map_or(n.clone(), |s| format!("{s}.{n}"));
        names.into_iter().map(name).collect()
    };
    // `VALUES (` looks like a call; the server has no routine of that name.
    assert_eq!(shown(routines), ["F", "l", "m", "values", "app.f", "y.g"]);
    assert_eq!(shown(tables), ["T", "a1", "u", "w", "app.a2", "app.t"]);
    assert_eq!(reached("SELECT f(1)"), (BTreeSet::new(), BTreeSet::new()));
}

fn statement() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        Just("a := a + 1;".to_owned()),
        Just("PERFORM g(a);".to_owned()),
        Just("NULL;".to_owned()),
        Just("INSERT INTO t VALUES (a, 'é;''x');".to_owned()),
        Just("SELECT CASE WHEN a > 1 THEN 1 ELSE 2 END INTO a;".to_owned()),
        Just("RAISE NOTICE '% %', a, $q$;$q$;".to_owned()),
        Just("/* ; */ b[1] := 'END;';".to_owned()),
        Just("EXECUTE format('SELECT %L', a) INTO a; -- END;\n".to_owned()),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        let many = prop::collection::vec(inner, 0..4).prop_map(|v| v.join("\n  "));
        prop_oneof![
            many.clone()
                .prop_map(|s| format!("IF a = 1 THEN\n{s}\nELSE {s} END IF;")),
            many.clone()
                .prop_map(|s| format!("<<l>> WHILE a < 1 LOOP {s}\nEND LOOP l;")),
            many.clone()
                .prop_map(|s| format!("FOR r IN SELECT 1\n LOOP {s} END LOOP;")),
            many.clone()
                .prop_map(|s| format!("CASE a WHEN 1 THEN {s} ELSE\n NULL; END CASE;")),
            many.prop_map(|s| format!(
                "DECLARE z int := 1; BEGIN {s}\nEXCEPTION WHEN OTHERS THEN\n{s} END;"
            )),
        ]
    })
}

/// `copy` without its reports.
fn without_reports(copy: &str) -> String {
    let mut out = String::new();
    let mut rest = copy;
    while let Some(at) = rest.find("RAISE INFO 'ab12 %'") {
        out.push_str(&rest[..at]);
        let report = &rest[at..];
        let end = report.find("); ").expect("a report ends") + 3;
        assert!(!report[..end].contains('\n'));
        rest = &report[end..];
    }
    out + rest
}

proptest! {
    #[test]
    fn without_its_reports_the_copy_is_the_original(
        body in prop::collection::vec(statement(), 0..5).prop_map(|v| v.join("\n"))
    ) {
        let body = format!("\nDECLARE a int; b text[]; r record;\nBEGIN\n{body}\nEND;\n");
        let text = function("p int", "void", &body);
        let r = read(&text);
        let copy = r.copy(MARK, 0);
        let plain = without_reports(&copy).replace("AS  $ss_ab12$", "AS $function$").replace("$ss_ab12$", "$function$");
        prop_assert_eq!(&plain, &text);
        for (i, step) in r.steps.iter().enumerate() {
            // Where the report stands is the line the server names.
            let at = copy.rfind(&format!("json_build_array({i},")).expect("reported");
            let line = copy[..at].matches('\n').count() + 1;
            prop_assert_eq!(line, step.line as usize);
        }
    }

    #[test]
    fn any_text_is_read_without_a_panic(text in "(BEGIN|END|IF|<<|>>|LOOP|;|#|'|\\$\\$|a|\"|:=| |\n|é|EXCEPTION|WHEN|DECLARE)*") {
        let _ = recordable(&function("a int", "void", &text));
        let _ = recordable(&text);
    }
}

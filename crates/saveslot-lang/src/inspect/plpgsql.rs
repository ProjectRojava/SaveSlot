//! Inspections over PL/pgSQL bodies (Phase 15e): syntax, names, and unused variables, from the
//! reader in `crate::plpgsql`.

use saveslot_sql::Dialect;

use super::{Check, Finding, Inspection};
use crate::Severity;
use crate::plpgsql::{Problem, parse_bodies, unused};

fn report(
    c: &Check<'_>,
    out: &mut Vec<Finding>,
    id: &'static str,
    kind: Problem,
    severity: Severity,
) {
    for (_, parsed) in parse_bodies(c.analysis, &c.node) {
        for issue in parsed.issues.iter().filter(|i| i.kind == kind) {
            out.push(Finding::new(
                id,
                issue.range.clone(),
                issue.message.clone(),
                severity,
            ));
        }
    }
}

pub(super) struct Syntax;

impl Inspection for Syntax {
    fn id(&self) -> &'static str {
        "plpgsql-syntax"
    }
    fn title(&self) -> &'static str {
        "PL/pgSQL block structure"
    }
    fn description(&self) -> &'static str {
        "The body of a PL/pgSQL function, procedure or DO block is missing a BEGIN, END, THEN, LOOP or semicolon, so the server will not create it. Embedded SQL is not checked for syntax here."
    }
    fn default_severity(&self) -> Severity {
        Severity::Error
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        report(c, out, self.id(), Problem::Syntax, self.default_severity());
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "DO $$ BEGIN IF true THEN NULL; END $$",
            "DO $$ BEGIN NULL; $$",
            "DO $$ BEGIN LOOP NULL; END; $$",
            "DO $$ DECLARE x int BEGIN NULL; END $$",
            "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ BEGIN IF true NULL; END IF; END $$",
            "DO $$ BEGIN NULL END $$",
            "DO 'BEGIN IF true THEN NULL; END'",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "DO $$ BEGIN NULL; END $$",
            "DO $$ BEGIN IF true THEN NULL; END IF; END $$",
            "DO $$ DECLARE x int := 1; BEGIN x := x + 1; END $$",
            "DO 'BEGIN NULL; END'",
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "DO $$ BEGIN LOOP EXIT; END LOOP; END $$",
            "DO $$ <<outer>> BEGIN NULL; END outer $$",
        ]
    }
}

pub(super) struct Unresolved;

impl Inspection for Unresolved {
    fn id(&self) -> &'static str {
        "plpgsql-unresolved"
    }
    fn title(&self) -> &'static str {
        "Name that is neither a variable nor a column"
    }
    fn description(&self) -> &'static str {
        "A name in a PL/pgSQL body is not a parameter, a declared or loop variable, a trigger's NEW or OLD, or a column of the query it is in. The server reports it when the function first runs, not when it is created."
    }
    fn default_severity(&self) -> Severity {
        Severity::Error
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        report(
            c,
            out,
            self.id(),
            Problem::Unresolved,
            self.default_severity(),
        );
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "DO $$ BEGIN x := 1; PERFORM y; END $$",
            "CREATE FUNCTION f(a int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN a + b; END $$",
            "DO $$ DECLARE x int; BEGIN IF y > x THEN NULL; END IF; END $$",
            "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN new.id; END $$",
            "DO $$ BEGIN FOR i IN 1..3 LOOP RAISE NOTICE '%', j; END LOOP; END $$",
            "DO $$ BEGIN PERFORM nonexistent_col FROM users; END $$",
            "DO 'BEGIN RAISE NOTICE ''%'', missing; END'",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "DO $$ DECLARE x int := 1; BEGIN x := x + 1; END $$",
            "CREATE FUNCTION f(a int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN a + 1; END $$",
            "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; END $$",
            "DO $$ BEGIN FOR i IN 1..3 LOOP RAISE NOTICE '%', i; END LOOP; END $$",
            "DO $$ DECLARE r record; BEGIN FOR r IN SELECT id FROM users LOOP RAISE NOTICE '%', r.id; END LOOP; END $$",
            "DO $$ BEGIN PERFORM id FROM users WHERE email = 'a'; IF FOUND THEN NULL; END IF; END $$",
            "DO $$ DECLARE n int; BEGIN SELECT count(*) INTO n FROM users; RAISE NOTICE '%', n; END $$",
            "CREATE FUNCTION f(a int) RETURNS TABLE (x int) LANGUAGE plpgsql AS $$ BEGIN x := a; RETURN NEXT; END $$",
        ]
    }
}

pub(super) struct Ambiguous;

impl Inspection for Ambiguous {
    fn id(&self) -> &'static str {
        "plpgsql-ambiguous-name"
    }
    fn title(&self) -> &'static str {
        "Name that is both a variable and a column"
    }
    fn description(&self) -> &'static str {
        "A name in a query inside a PL/pgSQL body is a variable and also a column of a table in that query. PostgreSQL's default (`plpgsql.variable_conflict = error`) stops with \"column reference is ambiguous\". Qualify the column with its table or the variable with the block label, or rename the variable."
    }
    fn default_severity(&self) -> Severity {
        Severity::Error
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        report(
            c,
            out,
            self.id(),
            Problem::Ambiguous,
            self.default_severity(),
        );
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "DO $$ DECLARE email text := 'a'; BEGIN PERFORM 1 FROM users WHERE email = email; END $$",
            "CREATE FUNCTION f(name text) RETURNS void LANGUAGE plpgsql AS $$ BEGIN UPDATE users SET name = name; END $$",
            "CREATE FUNCTION f(id bigint) RETURNS void LANGUAGE plpgsql AS $$ BEGIN DELETE FROM users WHERE id = id; END $$",
            "DO $$ DECLARE status text; BEGIN PERFORM 1 FROM orders WHERE status = 'x'; END $$",
            "DO $$ DECLARE total numeric; BEGIN SELECT total INTO total FROM orders; END $$",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "DO $$ DECLARE v_email text := 'a'; BEGIN PERFORM 1 FROM users WHERE email = v_email; END $$",
            "CREATE FUNCTION f(name text) RETURNS void LANGUAGE plpgsql AS $$ BEGIN UPDATE users SET name = f.name WHERE users.id = 1; END $$",
            "DO $$ DECLARE email text := 'a'; BEGIN email := lower(email); END $$",
            "DO $$ DECLARE x int; BEGIN SELECT count(*) INTO x FROM users; END $$",
            "DO $$ BEGIN PERFORM 1 FROM users WHERE email = 'a'; END $$",
        ]
    }
}

pub(super) struct UnusedVariable;

impl Inspection for UnusedVariable {
    fn id(&self) -> &'static str {
        "plpgsql-unused-variable"
    }
    fn title(&self) -> &'static str {
        "Variable or parameter that is never used"
    }
    fn description(&self) -> &'static str {
        "A variable or parameter of a PL/pgSQL function is declared and never read or assigned. Names that start with an underscore are left alone."
    }
    fn default_severity(&self) -> Severity {
        Severity::WeakWarning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        for (_, parsed) in parse_bodies(c.analysis, &c.node) {
            for v in unused(&parsed) {
                out.push(Finding::new(
                    self.id(),
                    v.decl.clone(),
                    format!("`{}` is never used.", v.name),
                    self.default_severity(),
                ));
            }
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "DO $$ DECLARE x int; BEGIN NULL; END $$",
            "CREATE FUNCTION f(a int, b int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN a; END $$",
            "DO $$ DECLARE a int := 1; b text; BEGIN RAISE NOTICE '%', a; END $$",
            "CREATE FUNCTION f(unused_p text) RETURNS void LANGUAGE plpgsql AS $$ BEGIN NULL; END $$",
            "DO $$ DECLARE total numeric := 0; BEGIN PERFORM 1; END $$",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "DO $$ DECLARE x int := 1; BEGIN RAISE NOTICE '%', x; END $$",
            "CREATE FUNCTION f(a int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN a; END $$",
            "DO $$ DECLARE _scratch int; BEGIN NULL; END $$",
            "DO $$ DECLARE x int; BEGIN x := 2; END $$",
            "CREATE FUNCTION f(a int) RETURNS int LANGUAGE sql AS $$ SELECT $1 $$",
            "DO $$ DECLARE n int; BEGIN SELECT count(*) INTO n FROM users; END $$",
        ]
    }
}

pub(super) struct CockroachUnsupported;

impl Inspection for CockroachUnsupported {
    fn id(&self) -> &'static str {
        "plpgsql-cockroachdb-unsupported"
    }
    fn title(&self) -> &'static str {
        "PL/pgSQL construct CockroachDB does not run"
    }
    fn description(&self) -> &'static str {
        "CockroachDB runs a subset of PL/pgSQL. Measured on v26.4: PERFORM, EXECUTE, FOREACH, GET DIAGNOSTICS, CASE statements, loops over a query, FOUND and %TYPE are not implemented. Reported only on CockroachDB connections."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn applies_to(&self, dialect: Dialect) -> bool {
        dialect == Dialect::CockroachDb
    }
    fn fixture_dialect(&self) -> Dialect {
        Dialect::CockroachDb
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        report(c, out, self.id(), Problem::Crdb, self.default_severity());
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "DO $$ BEGIN PERFORM 1; END $$",
            "DO $$ DECLARE s text; BEGIN EXECUTE 'select 1' INTO s; END $$",
            "DO $$ DECLARE a int[]; BEGIN FOREACH x IN ARRAY a LOOP NULL; END LOOP; END $$",
            "DO $$ DECLARE n int; BEGIN GET DIAGNOSTICS n = ROW_COUNT; END $$",
            "DO $$ BEGIN CASE WHEN true THEN NULL; END CASE; END $$",
            "DO $$ BEGIN FOR r IN SELECT 1 LOOP NULL; END LOOP; END $$",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "DO $$ BEGIN NULL; END $$",
            "DO $$ DECLARE x int := 1; BEGIN IF x > 0 THEN x := 2; END IF; END $$",
            "DO $$ BEGIN FOR i IN 1..3 LOOP NULL; END LOOP; END $$",
            "DO $$ BEGIN RAISE NOTICE 'hi'; END $$",
            "DO $$ DECLARE x int; BEGIN LOOP x := 1; EXIT WHEN x = 1; END LOOP; END $$",
        ]
    }
}

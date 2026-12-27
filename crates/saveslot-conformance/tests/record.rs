//! Recording PL/pgSQL runs on PostgreSQL (Phase 17l, ADR-106). Each test has a schema of its own,
//! `phase17l_…`, dropped at its start and end.

use std::time::{Duration, Instant};

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::recording::{Limit, Limits, RecordedRoutine, Recording, RunEnd};
use saveslot_core::{Binds, Cell, ConnectionProfile, EngineKind, Secret, StatementOutcome};
use saveslot_pg::SessionHandle;
use saveslot_pg::record::{
    CopyToRun, Found, MayNot, NotRun, RecordError, RecordRequest, RecordRun, find_routines, record,
};

struct Env {
    t: Target,
    s: SessionHandle,
    schema: String,
}

impl Env {
    /// `None` without a PostgreSQL test server. `sql` has `{s}` for the schema.
    fn new(name: &str, sql: &[&str]) -> Option<Self> {
        let t = targets()
            .into_iter()
            .find(|t| t.engine == EngineKind::Postgres)?;
        let s = t.connect();
        let env = Self {
            t,
            s,
            schema: format!("phase17l_{name}"),
        };
        env.drop_schema();
        env.run("CREATE SCHEMA {s}");
        for sql in sql {
            env.run(sql);
        }
        Some(env)
    }

    fn text(&self, sql: &str) -> String {
        sql.replace("{s}", &self.schema)
    }

    fn run(&self, sql: &str) {
        let sql = self.text(sql);
        ok(&self.t, &exec(&self.s, &sql), &sql);
    }

    fn drop_schema(&self) {
        self.run("DROP SCHEMA IF EXISTS {s} CASCADE");
    }

    fn oid(&self, function: &str) -> u32 {
        let sql = format!("SELECT '{{s}}.{function}'::regprocedure::oid::text");
        self.first(&sql)
            .and_then(|o| o.parse().ok())
            .expect("an oid")
    }

    fn definition(&self, function: &str) -> String {
        let sql = format!("SELECT pg_get_functiondef('{{s}}.{function}'::regprocedure)");
        self.first(&sql).expect("a definition")
    }

    fn found_by(&self, s: &SessionHandle, function: &str) -> Found {
        let (oid, text) = (self.oid(function), self.definition(function));
        block_on(find_routines(s, Some(oid), &text, &saveslot_lang::reached)).expect("found")
    }

    fn found(&self, function: &str) -> Found {
        self.found_by(&self.s, function)
    }

    fn first(&self, sql: &str) -> Option<String> {
        let rows = block_on(self.s.query(&self.text(sql), 10)).expect("query");
        match rows.rows.first().and_then(|r| r.first()) {
            Some(Cell::Text(t)) => Some(t.to_string()),
            _ => None,
        }
    }

    /// A profile whose sessions can be told from those of other tests.
    fn profile(&self) -> ConnectionProfile {
        let mut p = self.t.profile.clone();
        p.session.app_name_suffix = self.schema.clone();
        p
    }

    fn sessions(&self) -> String {
        self.first(
            "SELECT count(*)::text FROM pg_stat_activity WHERE application_name = 'SaveSlot - {s}'",
        )
        .unwrap_or_default()
    }

    /// The text of every routine and all rows of every table.
    fn state(&self) -> Option<String> {
        self.first(
            "SELECT (SELECT string_agg(pg_get_functiondef(oid), '' ORDER BY oid) FROM pg_proc
                      WHERE pronamespace = '{s}'::regnamespace)
                 || coalesce((SELECT string_agg(query_to_xml(format('SELECT * FROM %I.%I', schemaname, tablename),
                              true, true, '')::text, '' ORDER BY tablename)
                      FROM pg_tables WHERE schemaname = '{s}'), '')",
        )
    }

    /// The copies of a routine and of what it reaches, as the app makes them.
    fn request(&self, function: &str, sql: &str, values: &[Option<&str>]) -> RecordRequest {
        self.request_of(self.found(function), sql, values)
    }

    fn request_of(&self, found: Found, sql: &str, values: &[Option<&str>]) -> RecordRequest {
        // Not in the text of any other test's routines.
        let mark = format!(
            "m{:x}",
            Instant::now().elapsed().as_nanos() ^ rand(&self.schema)
        );
        let (mut copies, mut next) = (Vec::new(), 0);
        let others = found.others.into_iter().map(|r| (Some(r.oid), r));
        for (oid, r) in found.root.into_iter().map(|r| (None, r)).chain(others) {
            let Ok(known) = saveslot_lang::recordable(&r.definition) else {
                continue;
            };
            copies.push(CopyToRun {
                oid,
                sql: known.copy(&mark, next),
                routine: RecordedRoutine {
                    schema: r.schema,
                    name: r.name,
                    text: r.definition,
                    steps: known.steps.clone(),
                },
            });
            next += known.steps.len() as u32;
        }
        RecordRequest {
            mark,
            copies,
            statement: self.text(sql),
            binds: Binds {
                values: values.iter().map(|v| v.map(str::to_owned)).collect(),
                hints: Vec::new(),
            },
            limits: Limits::default(),
        }
    }

    fn start(&self, profile: &ConnectionProfile, request: RecordRequest) -> RecordRun {
        record(&self.t.rt, profile, self.t.password.clone(), request)
    }

    /// Runs it, and checks that nothing of it stays.
    fn run_request(&self, request: RecordRequest) -> Result<Recording, RecordError> {
        let before = self.state();
        let mut run = self.start(&self.profile(), request);
        let r = block_on(run.finished());
        assert_eq!(self.state(), before);
        self.no_session_is_left(Duration::from_secs(5));
        r
    }

    fn record(&self, function: &str, sql: &str, values: &[Option<&str>]) -> Recording {
        self.run_request(self.request(function, sql, values))
            .expect("a recording")
    }

    fn no_session_is_left(&self, within: Duration) {
        let until = Instant::now() + within;
        while self.sessions() != "0" {
            assert!(Instant::now() < until, "a session is left");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// A session as a role without rights on anything here.
    fn as_plain_role(&self, role: &str) -> SessionHandle {
        self.run(&format!("DROP ROLE IF EXISTS {role}"));
        self.run(&format!("CREATE ROLE {role} LOGIN PASSWORD '{role}'"));
        self.run(&format!("GRANT USAGE ON SCHEMA {{s}} TO {role}"));
        let mut p = self.t.profile.clone();
        p.user = role.to_owned();
        block_on(SessionHandle::connect(
            &self.t.rt,
            &p,
            Some(Secret::new(role.to_owned())),
        ))
        .expect("connects")
    }
}

fn rand(seed: &str) -> u128 {
    use std::hash::{BuildHasher, RandomState};
    u128::from(RandomState::new().hash_one(seed))
}

/// The value of a variable at a moment, as shown.
fn value(r: &Recording, moment: usize, name: &str) -> Option<String> {
    let m = &r.moments[moment];
    let step = &r.routines[r.calls[m.call].routine].steps[m.step];
    let i = step.variables.iter().position(|v| v == name);
    let i = i.unwrap_or_else(|| panic!("no {name} in {:?}", step.variables));
    m.values[i].shown()
}

/// The statement each moment is at, cut at its first line.
fn trace(r: &Recording) -> Vec<String> {
    r.moments
        .iter()
        .map(|m| {
            let routine = &r.routines[r.calls[m.call].routine];
            let text = &routine.text[routine.steps[m.step].range.clone()];
            format!(
                "{}{}: {}",
                "  ".repeat(m.stack.len() - 1),
                routine.name,
                text.lines().next().unwrap_or("")
            )
        })
        .collect()
}

fn failure(r: &Recording) -> &str {
    match &r.end {
        RunEnd::Failed(e) => &e.sqlstate,
        other => panic!("not failed: {other:?}"),
    }
}

/// The first value of the result.
fn result(r: &Recording) -> Option<String> {
    match &r.end {
        RunEnd::Finished(StatementOutcome::Rows(rows)) => match &rows.rows[0][0] {
            Cell::Text(t) => Some(t.to_string()),
            _ => None,
        },
        other => panic!("no rows: {other:?}"),
    }
}

fn names(f: &Found) -> Vec<String> {
    f.others.iter().map(|r| r.name.clone()).collect()
}

const PLAIN: &str = "LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$";

#[test]
fn it_finds_what_a_routine_reaches() {
    let Some(e) = Env::new(
        "reach",
        &[
            "CREATE TABLE {s}.written (id int)",
            "CREATE TABLE {s}.read (id int)",
            "CREATE FUNCTION {s}.on_write() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; END $$",
            "CREATE FUNCTION {s}.on_read() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; END $$",
            "CREATE FUNCTION {s}.is_off() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; END $$",
            "CREATE TRIGGER a BEFORE INSERT ON {s}.written FOR EACH ROW EXECUTE FUNCTION {s}.on_write()",
            "CREATE TRIGGER b BEFORE INSERT ON {s}.read FOR EACH ROW EXECUTE FUNCTION {s}.on_read()",
            "CREATE TRIGGER c BEFORE INSERT ON {s}.written FOR EACH ROW EXECUTE FUNCTION {s}.is_off()",
            "ALTER TABLE {s}.written DISABLE TRIGGER c",
            "CREATE FUNCTION {s}.third() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN {s}.root(); END $$",
            "CREATE FUNCTION {s}.second() RETURNS int LANGUAGE plpgsql AS $$ BEGIN INSERT INTO {s}.written VALUES (1); RETURN {s}.third(); END $$",
            "CREATE FUNCTION {s}.second(x numeric(10,2), y {s}.read[]) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "CREATE FUNCTION {s}.in_sql() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "CREATE FUNCTION {s}.root() RETURNS int LANGUAGE plpgsql AS $$ BEGIN PERFORM id, {s}.in_sql() FROM {s}.read; RETURN {s}.second(); END $$",
        ],
    ) else {
        return;
    };
    let f = e.found("root()");
    assert_eq!(names(&f), ["second", "second", "on_write", "third"]);
    assert!(!f.more && !f.values_are_logged);
    assert_eq!(f.root.as_ref().map(|r| r.name.as_str()), Some("root"));
    assert!(f.others.iter().all(|r| r.may_replace.is_ok()));
    let arguments = &f.others[1].arguments;
    assert_eq!(arguments[0].shown, "numeric");
    assert_eq!(arguments[1].schema, e.schema);
    assert!(arguments[1].shown.ends_with("read[]"));
    e.drop_schema();
}

#[test]
fn what_may_not_be_replaced_says_why() {
    let Some(e) = Env::new(
        "rights",
        &[
            &format!("CREATE FUNCTION {{s}}.theirs() RETURNS int {PLAIN}"),
            "CREATE FUNCTION {s}.root() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN {s}.theirs() + {s}.mine(); END $$",
            &format!("CREATE FUNCTION {{s}}.mine() RETURNS int {PLAIN}"),
        ],
    ) else {
        return;
    };
    let plain = e.as_plain_role("phase17l_reader");
    e.run("ALTER FUNCTION {s}.mine() OWNER TO phase17l_reader");
    let f = e.found_by(&plain, "root()");
    let why: Vec<_> = f.others.iter().map(|r| r.may_replace.clone()).collect();
    assert_eq!(
        why,
        [
            Err(MayNot::NoCreate(e.schema.clone())),
            Err(MayNot::NotOwner("saveslot".into()))
        ]
    );
    plain.close();
    e.drop_schema();
    e.run("DROP ROLE phase17l_reader");
}

#[test]
fn fifty_is_the_most() {
    let Some(e) = Env::new("many", &[]) else {
        return;
    };
    let mut calls = String::new();
    for i in 0..60 {
        e.run(&format!("CREATE FUNCTION {{s}}.f{i}() RETURNS int {PLAIN}"));
        calls.push_str(&format!("PERFORM {{s}}.f{i}();"));
    }
    e.run(&format!(
        "CREATE FUNCTION {{s}}.root() RETURNS void LANGUAGE plpgsql AS $$ BEGIN {calls} END $$"
    ));
    let f = e.found("root()");
    assert_eq!((f.others.len(), f.more), (49, true));
    e.drop_schema();
}

#[test]
fn nothing_of_a_run_stays() {
    let Some(e) = Env::new(
        "stays",
        &[
            "CREATE TABLE {s}.t (id int)",
            "INSERT INTO {s}.t VALUES (1)",
            "CREATE FUNCTION {s}.f(n int, wait float8) RETURNS int LANGUAGE plpgsql AS $$
DECLARE x int := 0;
BEGIN
    INSERT INTO {s}.t VALUES (n);
    FOR i IN 1..n LOOP
        x := x + 1;
        PERFORM pg_sleep(wait);
    END LOOP;
    RETURN 10 / (n - 3);
END $$",
        ],
    ) else {
        return;
    };
    let f = "f(int, float8)";
    let r = e.record(f, "SELECT {s}.f(2, 0)", &[]);
    assert_eq!(result(&r).as_deref(), Some("-10"));
    assert_eq!(value(&r, 1, "x").as_deref(), Some("0"));
    assert_eq!(value(&r, 2, "i").as_deref(), Some("1"));

    let r = e.record(f, "SELECT {s}.f(3, 0)", &[]);
    assert_eq!(failure(&r), "22012");
    // The error is at its line.
    assert_eq!(
        r.error_at
            .map(|(_, line)| r.routines[0].text.lines().nth(line as usize - 1)),
        Some(Some("    RETURN 10 / (n - 3);"))
    );

    // Long enough that it cannot end before the cancel arrives.
    let mut q = e.request(f, "SELECT {s}.f(2000, 0.01)", &[]);
    q.limits.steps = 50;
    let r = e.run_request(q).expect("a recording");
    assert_eq!((r.moments.len(), r.limit), (50, Some(Limit::Steps)));
    assert!(matches!(r.end, RunEnd::Cancelled));

    let mut q = e.request(f, "SELECT {s}.f(200, 0)", &[]);
    q.limits.bytes = 5_000;
    let r = e.run_request(q).expect("a recording");
    assert_eq!(r.limit, Some(Limit::Bytes));
    assert!(!r.moments.is_empty());

    // Someone else calls the original while the copy runs, then the run is cancelled.
    let before = e.state();
    let mut run = e.start(&e.profile(), e.request(f, "SELECT {s}.f(1000, 0.05)", &[]));
    wait_for_steps(&run, 3);
    assert_eq!(e.first("SELECT {s}.f(1, 0)::text").as_deref(), Some("-5"));
    e.run("DELETE FROM {s}.t WHERE ctid = (SELECT max(ctid) FROM {s}.t)");
    assert_eq!(e.state(), before);
    run.cancel();
    let r = block_on(run.finished()).expect("a recording");
    assert!(matches!(r.end, RunEnd::Cancelled) && r.moments.len() >= 3);
    assert_eq!(e.state(), before);
    e.no_session_is_left(Duration::from_secs(5));

    // The server ends the session.
    let mut run = e.start(&e.profile(), e.request(f, "SELECT {s}.f(1000, 0.05)", &[]));
    wait_for_steps(&run, 3);
    e.run("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = 'SaveSlot - {s}'");
    let r = block_on(run.finished()).expect("a recording");
    assert!(matches!(r.end, RunEnd::ConnectionLost(_)), "{:?}", r.end);
    assert!(r.moments.len() >= 3);
    assert_eq!(e.state(), before);
    e.drop_schema();
}

fn wait_for_steps(run: &RecordRun, steps: usize) {
    let until = Instant::now() + Duration::from_secs(20);
    while run.steps() < steps {
        assert!(Instant::now() < until, "no steps");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn no_statement_can_keep_the_copies() {
    let Some(e) = Env::new(
        "keep",
        &[
            "CREATE TABLE {s}.t (id int)",
            "CREATE PROCEDURE {s}.commits() LANGUAGE plpgsql AS $$ BEGIN COMMIT; END $$",
            "CREATE PROCEDURE {s}.p() LANGUAGE plpgsql AS $$ BEGIN INSERT INTO {s}.t VALUES (1); CALL {s}.commits(); END $$",
        ],
    ) else {
        return;
    };
    for (sql, why) in [
        ("COMMIT", NotRun::EndsTransaction),
        ("PREPARE TRANSACTION 'phase17l'", NotRun::EndsTransaction),
        ("CALL {s}.p(); COMMIT", NotRun::MoreThanOne),
    ] {
        let r = e.run_request(e.request("p()", sql, &[]));
        assert!(
            matches!(r, Err(RecordError::Statement(w)) if w == why),
            "{sql}"
        );
    }
    for sql in ["CALL {s}.p()", "DO $$ BEGIN CALL {s}.p(); COMMIT; END $$"] {
        let r = e.record("p()", sql, &[]);
        assert_eq!(failure(&r), "2D000", "{sql}");
        assert_eq!(r.moments.len(), 2);
    }
    let mut p = e.profile();
    p.session.extra_sets.push(saveslot_core::SetOption {
        key: "standard_conforming_strings".into(),
        value: "off".into(),
    });
    let before = e.state();
    let mut run = e.start(&p, e.request("p()", "CALL {s}.p()", &[]));
    match block_on(run.finished()) {
        // PostgreSQL 19 and later cannot turn it off any more.
        Err(RecordError::OldStrings) | Ok(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(e.state(), before);
    e.drop_schema();
}

#[test]
fn the_recorded_function_returns_what_the_original_returns() {
    let Some(e) = Env::new(
        "same",
        &[
            "CREATE TABLE {s}.t (id int, name text)",
            "INSERT INTO {s}.t SELECT i, 'n' || i FROM generate_series(1, 5) i",
            "CREATE TYPE {s}.pair AS (a int, b text)",
            "CREATE DOMAIN {s}.small AS int CHECK (value < 100)",
        ],
    ) else {
        return;
    };
    let functions = [
        ("found(x int) RETURNS text", "DECLARE n int; BEGIN
            PERFORM 1 FROM {s}.t WHERE id = x; IF NOT FOUND THEN RETURN 'none'; END IF;
            UPDATE {s}.t SET name = 'z' WHERE id >= x; GET DIAGNOSTICS n = ROW_COUNT; RETURN n || ' rows'; END", "2"),
        ("rows_of(x int) RETURNS TABLE (a int, b text)", "BEGIN
            RETURN QUERY SELECT id, name FROM {s}.t WHERE id > x; IF FOUND THEN a := 99; RETURN NEXT; END IF; END", "3"),
        ("caught(x int) RETURNS text", "DECLARE m text; BEGIN BEGIN RETURN 1 / x; EXCEPTION
            WHEN division_by_zero THEN GET STACKED DIAGNOSTICS m = MESSAGE_TEXT; RETURN SQLSTATE || m; END; END", "0"),
        ("loops(x int) RETURNS text", "DECLARE o text := ''; c CURSOR FOR SELECT id FROM {s}.t ORDER BY id; BEGIN
            <<outer>> FOR i IN REVERSE 5..1 BY 2 LOOP FOR r IN c LOOP CONTINUE outer WHEN r.id > x; o := o || i || r.id; END LOOP; END LOOP;
            WHILE x < 5 LOOP x := x + 1; EXIT WHEN x = 4; END LOOP;
            CASE x WHEN 4, 5 THEN o := o || 'c'; ELSE NULL; END CASE; RETURN o || x; END", "2"),
        ("dynamic(x int) RETURNS text", "DECLARE o text; BEGIN EXECUTE format('SELECT name FROM %I.t WHERE id = $1', '{s}') INTO STRICT o USING x; RETURN o; END", "4"),
        ("outs(x int, OUT double int, OUT txt text) ", "BEGIN double := x * 2; txt := 'x' || double; END", "4"),
        ("poly(x anyelement, VARIADIC y anyarray) RETURNS anyarray", "BEGIN RETURN array_prepend(x, y); END", "1, 2, 3"),
        ("pair(x int) RETURNS {s}.pair", "DECLARE p {s}.pair; q {s}.small := 5; BEGIN p.a := x; p.b := q; RETURN p; END", "4"),
        ("nothing(x int) RETURNS void", "BEGIN END", "4"),
        ("nulls(\"user\" int, \"Total\" int) RETURNS int", "DECLARE total int; r record; a {s}.t; n {s}.t[]; BEGIN
            SELECT * INTO a FROM {s}.t WHERE false; RETURN \"user\"; END", "4, NULL"),
    ];
    for (head, body, arguments) in functions {
        let quoted = e.text(body).replace('\'', "''");
        e.run(&format!(
            "CREATE FUNCTION {{s}}.{head} LANGUAGE plpgsql AS '{quoted}'"
        ));
        let name = head.split('(').next().unwrap_or_default();
        let signature = e
            .first(&format!("SELECT oid::regprocedure::text FROM pg_proc WHERE proname = '{name}' AND pronamespace = '{{s}}'::regnamespace"))
            .expect("a signature");
        let signature = signature.split_once('.').expect("a schema").1.to_owned();
        let sql = format!("SELECT string_agg(f::text, '|') FROM {{s}}.{name}({arguments}) f");
        e.run("BEGIN");
        let original = e.first(&sql);
        e.run("ROLLBACK");
        let r = e.record(&signature, &sql, &[]);
        assert!(!r.moments.is_empty(), "{name}");
        assert_eq!(result(&r), original, "{name}");
    }
    e.drop_schema();
}

#[test]
fn values_are_right() {
    let many: String = (0..101).map(|i| format!("v{i} int := {i}; ")).collect();
    let many = format!(
        "CREATE FUNCTION {{s}}.many() RETURNS void LANGUAGE plpgsql AS $$ DECLARE {many} BEGIN END $$"
    );
    let Some(e) = Env::new(
        "values",
        &[
            "CREATE TABLE {s}.t (id int, note text)",
            "CREATE FUNCTION {s}.f(int, \"user\" int, \"Total\" int, OUT total int) LANGUAGE plpgsql AS $$
#variable_conflict use_variable
DECLARE
    \"order\" int := 4;
    r record;
    empty record;
    j json := '{\"a\": \"\\u0000\"}';
    big numeric := 1234567890123456789012345678901234567890.5;
    inf float8 := 'Infinity';
    x int := 1;
    long text := repeat('é', 2000);
BEGIN
    total := 9;
    SELECT 1 AS a, 'b' AS b INTO r;
    DECLARE x int := 2;
    BEGIN
        x := 3;
    END;
    RETURN;
END $$",
            &many,
            "CREATE FUNCTION {s}.tr() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF tg_op = 'DELETE' THEN RETURN old; END IF; RETURN new; END $$",
            "CREATE TRIGGER t BEFORE INSERT OR UPDATE OR DELETE ON {s}.t FOR EACH ROW EXECUTE FUNCTION {s}.tr()",
        ],
    ) else {
        return;
    };
    let r = e.record(
        "f(int, int, int)",
        "SELECT {s}.f($1, $2, $3)",
        &[Some("1"), Some("2"), None],
    );
    let show = |moment: usize, name: &str| value(&r, moment, name).unwrap_or("NULL".into());
    let n = r.moments.len() - 1;
    let shown: Vec<String> = [
        "$1",
        "user",
        "\"Total\"",
        "order",
        "total",
        "j",
        "big",
        "inf",
        "empty",
    ]
    .iter()
    .map(
        |v| match r.routines[0].steps[0].variables.iter().any(|x| x == v) {
            true => show(n, v),
            false => show(n, &format!("\"{v}\"")),
        },
    )
    .collect();
    assert_eq!(
        shown,
        [
            "1",
            "2",
            "NULL",
            "4",
            "9",
            r#"{"a": "\u0000"}"#,
            "1234567890123456789012345678901234567890.5",
            "Infinity",
            "NULL"
        ]
    );
    assert_eq!(show(0, "r"), "NULL");
    assert_eq!(show(n, "r"), r#"{"a":1,"b":"b"}"#);
    let at = trace(&r)
        .iter()
        .position(|t| t.contains("x := 3"))
        .expect("the step");
    assert_eq!((show(at, "x"), show(n, "x")), ("2".into(), "1".into()));
    let long = r.routines[0].steps[0]
        .variables
        .iter()
        .position(|v| v == "long")
        .expect("long");
    assert!(r.moments[0].values[long].cut);

    let r = e.record("many()", "SELECT {s}.many()", &[]);
    assert_eq!(value(&r, 0, "v100").as_deref(), Some("100"));

    for (sql, new, old) in [
        (
            "INSERT INTO {s}.t VALUES (1, 'a')",
            Some(r#"{"id":1,"note":"a"}"#),
            None,
        ),
        (
            "WITH i AS (SELECT 1) UPDATE {s}.t SET note = 'c' WHERE id = 5",
            Some(r#"{"id":5,"note":"c"}"#),
            Some(r#"{"id":5,"note":"b"}"#),
        ),
        (
            "DELETE FROM {s}.t WHERE id = 5",
            None,
            Some(r#"{"id":5,"note":"b"}"#),
        ),
    ] {
        e.run("TRUNCATE {s}.t");
        e.run("INSERT INTO {s}.t VALUES (5, 'b')");
        let r = e.record("tr()", sql, &[]);
        assert_eq!(value(&r, 0, "NEW").as_deref(), new, "{sql}");
        assert_eq!(value(&r, 0, "OLD").as_deref(), old, "{sql}");
        assert!(
            matches!(
                &r.end,
                RunEnd::Finished(StatementOutcome::Command {
                    rows_affected: 1,
                    ..
                })
            ),
            "{:?}",
            r.end
        );
    }
    e.drop_schema();
}

#[test]
fn calls_are_right() {
    let Some(e) = Env::new(
        "calls",
        &[
            "CREATE TABLE {s}.t (id int)",
            "CREATE FUNCTION {s}.fact(n int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN
IF n < 2 THEN RETURN 1; END IF;
RETURN n * {s}.fact(n - 1); END $$",
            "CREATE FUNCTION {s}.g(n int) RETURNS int LANGUAGE plpgsql SET search_path = {s} AS $$ BEGIN
RETURN n; END $$",
            "CREATE FUNCTION {s}.two() RETURNS int LANGUAGE plpgsql AS $$
DECLARE x int := {s}.g(7);
BEGIN
x := {s}.g(1) + {s}.g(2);
EXECUTE 'SELECT {s}.g(3)' INTO x;
RETURN x; END $$",
            "CREATE FUNCTION {s}.fails(n int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN
RETURN 1 / {s}.g(n); END $$",
            "CREATE FUNCTION {s}.passes(n int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN
RETURN {s}.fails(n); END $$",
            "CREATE FUNCTION {s}.catches() RETURNS int LANGUAGE plpgsql AS $$ BEGIN
BEGIN
RETURN {s}.passes(0);
EXCEPTION WHEN division_by_zero THEN
RETURN {s}.g(5);
END;
END $$",
            "CREATE FUNCTION {s}.tr() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
RETURN new; END $$",
            "CREATE TRIGGER t BEFORE INSERT ON {s}.t FOR EACH ROW EXECUTE FUNCTION {s}.tr()",
            "CREATE FUNCTION {s}.inserts() RETURNS void LANGUAGE plpgsql AS $$ BEGIN
INSERT INTO {s}.t VALUES (1), (2);
END $$",
        ],
    ) else {
        return;
    };
    let schema = e.schema.clone();
    let lines = |r: &Recording| -> Vec<String> {
        trace(r)
            .iter()
            .map(|l| l.replace(&format!("{schema}."), "").replace(';', ""))
            .collect()
    };
    let r = e.record("fact(int)", "SELECT {s}.fact(3)", &[]);
    assert_eq!(
        lines(&r),
        [
            "fact: IF n < 2 THEN RETURN 1 END IF",
            "fact: RETURN n * fact(n - 1)",
            "  fact: IF n < 2 THEN RETURN 1 END IF",
            "  fact: RETURN n * fact(n - 1)",
            "    fact: IF n < 2 THEN RETURN 1 END IF",
            "    fact: RETURN 1",
        ]
    );
    let r = e.record("two()", "SELECT {s}.two()", &[]);
    assert_eq!(
        lines(&r),
        [
            "  g: RETURN n",
            "two: x := g(1) + g(2)",
            "  g: RETURN n",
            "  g: RETURN n",
            "two: EXECUTE 'SELECT g(3)' INTO x",
            "  g: RETURN n",
            "two: RETURN x",
        ]
    );
    // Two calls in the line, and the call of the variable's first value.
    let g: Vec<usize> = r.moments.iter().map(|m| m.call).collect();
    assert_eq!(g, [1, 0, 2, 3, 0, 4, 0]);
    let r = e.record("catches()", "SELECT {s}.catches()", &[]);
    let depth: Vec<(&str, usize)> = r
        .moments
        .iter()
        .map(|m| {
            (
                r.routines[r.calls[m.call].routine].name.as_str(),
                m.stack.len(),
            )
        })
        .collect();
    assert_eq!(
        depth,
        [
            ("catches", 1),
            ("catches", 1),
            ("passes", 2),
            ("fails", 3),
            ("g", 4),
            ("catches", 1),
            ("g", 2)
        ]
    );
    let r = e.record("inserts()", "SELECT {s}.inserts()", &[]);
    assert_eq!(
        lines(&r),
        [
            "inserts: INSERT INTO t VALUES (1), (2)",
            "  tr: RETURN new",
            "  tr: RETURN new",
            "inserts: END",
        ]
    );
    e.drop_schema();
}

#[test]
fn sql_over_several_lines_shows_the_right_callers() {
    let Some(e) = Env::new(
        "lines",
        &[
            "CREATE FUNCTION {s}.next_id() RETURNS int LANGUAGE plpgsql AS $$ BEGIN
RETURN 1; END $$",
            "CREATE FUNCTION {s}.zero() RETURNS int LANGUAGE plpgsql AS $$ BEGIN
RETURN 0; END $$",
            "CREATE FUNCTION {s}.inserts() RETURNS int LANGUAGE plpgsql SET search_path = {s} AS $$
DECLARE n int;
BEGIN
SELECT
 next_id() + zero()
INTO n;
RETURN n; END $$",
            "CREATE FUNCTION {s}.divides() RETURNS int LANGUAGE plpgsql SET search_path = {s} AS $$
DECLARE n int;
BEGIN
n := 1;
SELECT 10 /
 zero() + 2
INTO n;
RETURN n; END $$",
        ],
    ) else {
        return;
    };
    let shown = |r: &Recording| -> Vec<Vec<(String, Option<u32>)>> {
        let name = |c: usize| r.routines[r.calls[c].routine].name.clone();
        let stack = |s: &[saveslot_core::recording::Frame]| {
            s.iter().map(|f| (name(f.call), f.line)).collect()
        };
        r.moments.iter().map(|m| stack(&m.stack)).collect()
    };
    let r = e.record("inserts()", "SELECT {s}.inserts()", &[]);
    let depths: Vec<usize> = shown(&r).iter().map(Vec::len).collect();
    assert_eq!(depths, [1, 2, 2, 1], "{:?}", shown(&r));
    for m in &r.moments[1..3] {
        assert_eq!(m.stack[1].call, 0);
        assert_eq!(m.stack[1].line, r.moments[0].stack[0].line);
    }
    let r = e.record("divides()", "SELECT {s}.divides()", &[]);
    assert_eq!(failure(&r), "22012");
    let (routine, line) = r.error_at.expect("a place");
    assert_eq!(r.routines[routine].name, "divides");
    let text = r.routines[routine].text.lines().nth(line as usize - 1);
    assert_eq!(text, Some("SELECT 10 /"));
    e.drop_schema();
}

#[test]
fn checking_the_returned_value_is_not_a_new_call() {
    let Some(e) = Env::new(
        "casts",
        &[
            "CREATE FUNCTION {s}.fits(n int) RETURNS bool LANGUAGE plpgsql AS $$ BEGIN
RETURN n < 10; END $$",
            "CREATE DOMAIN {s}.small AS int CHECK ({s}.fits(VALUE))",
            "CREATE FUNCTION {s}.root() RETURNS {s}.small LANGUAGE plpgsql AS $$ BEGIN
PERFORM {s}.fits(1);
RETURN 5; END $$",
        ],
    ) else {
        return;
    };
    let r = e.record("root()", "SELECT {s}.root()", &[]);
    let last = r.moments.last().expect("moments");
    assert_eq!(last.stack.len(), 2);
    assert_eq!(last.stack[1].call, 0);
    assert_eq!(last.stack[1].line, r.moments[2].stack[0].line);
    e.drop_schema();
}

#[test]
fn the_first_copy_of_a_routine_is_the_one_that_runs() {
    let Some(e) = Env::new(
        "first",
        &[
            "CREATE FUNCTION {s}.fact(n int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN
IF n < 2 THEN RETURN 1; END IF;
RETURN n * {s}.fact(n - 1); END $$",
        ],
    ) else {
        return;
    };
    // As from an editor that does not know that the server has it: found by what the text calls.
    let text = e
        .definition("fact(int)")
        .replace("RETURN 1;", "RETURN 100;");
    let mut found =
        block_on(find_routines(&e.s, None, &text, &saveslot_lang::reached)).expect("found");
    assert_eq!(names(&found), ["fact"]);
    let mut edited = found.others[0].clone();
    edited.definition = text;
    found.root = Some(edited);
    let r = e
        .run_request(e.request_of(found, "SELECT {s}.fact(3)", &[]))
        .expect("a recording");
    assert_eq!(result(&r).as_deref(), Some("600"));
    assert_eq!(r.calls.len(), 3);
    assert!(r.calls.iter().all(|c| c.routine == 0));
    e.drop_schema();
}

#[test]
fn an_error_of_the_function_is_not_a_lost_connection() {
    let Some(e) = Env::new(
        "codes",
        &[
            "CREATE FUNCTION {s}.f(code text) RETURNS int LANGUAGE plpgsql AS $$ BEGIN
RAISE EXCEPTION 'not reached' USING ERRCODE = code; END $$",
        ],
    ) else {
        return;
    };
    for code in ["08001", "08006", "57P01"] {
        let r = e.record("f(text)", "SELECT {s}.f($1)", &[Some(code)]);
        assert_eq!(failure(&r), code);
        assert!(r.error_at.is_some());
    }
    e.drop_schema();
}

#[test]
fn some_calls_run_no_step_or_only_one() {
    let Some(e) = Env::new(
        "once",
        &[
            "CREATE FUNCTION {s}.im(n int) RETURNS int IMMUTABLE LANGUAGE plpgsql AS $$ BEGIN RETURN n; END $$",
            "CREATE FUNCTION {s}.st(n int) RETURNS int STRICT LANGUAGE plpgsql AS $$ BEGIN RETURN n; END $$",
            "CREATE PROCEDURE {s}.io(INOUT n int) LANGUAGE plpgsql AS $$ BEGIN n := n + 1; END $$",
        ],
    ) else {
        return;
    };
    let r = e.record("im(int)", "SELECT {s}.im(3)", &[]);
    assert_eq!((r.moments.len(), result(&r).as_deref()), (1, Some("3")));
    // Without a cast the server finds the type of the parameter by itself.
    let r = e.record("im(int)", "SELECT {s}.im($1)", &[Some("3")]);
    assert_eq!((r.moments.len(), result(&r).as_deref()), (1, Some("3")));
    let r = e.record("st(int)", "SELECT {s}.st(NULL)", &[]);
    assert_eq!((r.moments.len(), result(&r)), (0, None));
    // Both columns are called `st`.
    let r = e.record("st(int)", "SELECT {s}.st(1), {s}.st(2)", &[]);
    assert_eq!((r.moments.len(), result(&r).as_deref()), (2, Some("1")));
    let r = e.record("io(int)", "CALL {s}.io(4)", &[]);
    assert_eq!(value(&r, 1, "n").as_deref(), Some("5"));
    assert!(matches!(
        r.end,
        RunEnd::Finished(StatementOutcome::Command { .. })
    ));
    e.drop_schema();
}

/// It catches every cancel and goes on.
const STUBBORN: &str = "CREATE FUNCTION {s}.stubborn() RETURNS int LANGUAGE plpgsql AS $$ BEGIN
LOOP BEGIN PERFORM pg_sleep(0.2); EXCEPTION WHEN query_canceled THEN NULL; END; END LOOP; END $$";

#[test]
fn cancel_ends_a_function_that_catches_everything() {
    let Some(e) = Env::new("stubborn", &[STUBBORN]) else {
        return;
    };
    let mut run = e.start(
        &e.profile(),
        e.request("stubborn()", "SELECT {s}.stubborn()", &[]),
    );
    wait_for_steps(&run, 3);
    let started = Instant::now();
    run.cancel();
    let r = block_on(run.finished()).expect("a recording");
    assert!(matches!(r.end, RunEnd::Cancelled) && r.moments.len() >= 3);
    assert!(started.elapsed() < Duration::from_secs(15));
    e.no_session_is_left(Duration::from_secs(5));
    e.drop_schema();
}

#[test]
fn dropping_the_run_leaves_no_session() {
    let Some(e) = Env::new(
        "dropped",
        &[
            "CREATE FUNCTION {s}.f() RETURNS void LANGUAGE plpgsql AS $$ BEGIN NULL; PERFORM pg_sleep(60); END $$",
        ],
    ) else {
        return;
    };
    let before = e.state();
    let run = e.start(&e.profile(), e.request("f()", "SELECT {s}.f()", &[]));
    wait_for_steps(&run, 2);
    drop(run);
    e.no_session_is_left(Duration::from_secs(5));
    // Before it has even connected.
    drop(e.start(&e.profile(), e.request("f()", "SELECT {s}.f()", &[])));
    std::thread::sleep(Duration::from_millis(300));
    e.no_session_is_left(Duration::from_secs(5));
    assert_eq!(e.state(), before);
    e.drop_schema();
}

#[test]
fn a_run_that_cannot_be_says_why() {
    let Some(e) = Env::new(
        "refused",
        &[
            "CREATE TABLE {s}.t (id int)",
            &format!("CREATE FUNCTION {{s}}.f() RETURNS int {PLAIN}"),
        ],
    ) else {
        return;
    };
    let insert = "INSERT INTO {s}.t VALUES (1)";
    let mut q = e.request("f()", insert, &[]);
    q.copies[0].sql = q.copies[0].sql.replace("RETURNS integer", "RETURNS text");
    match e.run_request(q) {
        Err(RecordError::Refused { routine, error }) => {
            assert_eq!(routine, format!("{}.f", e.schema));
            assert_eq!(error.sqlstate, "42P13");
        }
        other => panic!("{other:?}"),
    }
    let mut p = e.profile();
    p.read_only = true;
    // It does not even connect.
    p.host = "phase17l.invalid".into();
    let mut run = e.start(&p, e.request("f()", insert, &[]));
    assert!(matches!(
        block_on(run.finished()),
        Err(RecordError::ReadOnly)
    ));
    let mut p = e.profile();
    p.session.extra_sets.push(saveslot_core::SetOption {
        key: "default_transaction_read_only".into(),
        value: "on".into(),
    });
    let mut run = e.start(&p, e.request("f()", insert, &[]));
    assert!(matches!(
        block_on(run.finished()),
        Err(RecordError::ReadOnly)
    ));

    e.run("CREATE FUNCTION {s}.slow() RETURNS void LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(30); END $$");
    let mut p = e.profile();
    p.session.statement_timeout_secs = Some(1);
    let mut run = e.start(&p, e.request("slow()", "SELECT {s}.slow()", &[]));
    let r = block_on(run.finished()).expect("a recording");
    assert_eq!((failure(&r), r.moments.len()), ("57014", 1));
    e.drop_schema();
}

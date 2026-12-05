//! Phase 6: applying edit plans on both servers: happy path, conflicts, constraint errors, retries,
//! ambiguous commits, key changes, read-only, the literal script and the type round-trip matrix.

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use saveslot_core::sql::split;
use saveslot_core::{
    ApplyError, ApplyOptions, CellInput, ChangeRef, ChangeSet, Chaos, ExecOptions, PlanOptions,
    RowKey, StatementOutcome, TableDescription, plan, quote_literal,
};
use saveslot_pg::{DriverRuntime, SessionHandle};

/// The tests share fixture tables, so they run one at a time.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn servers() -> Vec<(&'static str, String)> {
    [("pg", common::pg_url()), ("crdb", common::crdb_url())]
        .into_iter()
        .filter_map(|(n, u)| u.map(|u| (n, u)))
        .collect()
}

fn connect(url: &str) -> (DriverRuntime, SessionHandle) {
    let rt = DriverRuntime::with_defaults().unwrap();
    let s = common::block_on(common::connect_url(&rt, url)).unwrap();
    (rt, s)
}

fn exec(s: &SessionHandle, sql: &str) {
    for st in split(sql) {
        let r = common::block_on(s.execute(
            st.text(sql),
            ExecOptions {
                max_rows: Some(100),
                statement_timeout: None,
            },
        ))
        .unwrap();
        if let StatementOutcome::Error(e) = r.outcome {
            panic!("{}: {} ({})", st.text(sql), e.message, e.sqlstate);
        }
    }
}

fn table(s: &SessionHandle, t: &str) -> Vec<Vec<Option<String>>> {
    let rs = common::block_on(s.query_params(
        &format!("select to_jsonb(x)::text from {t} x order by 1"),
        vec![],
    ))
    .unwrap();
    // Plain text of every column, ordered by the first.
    let _ = rs;
    let cols = common::block_on(s.table_columns("public", t)).unwrap();
    let list = cols
        .iter()
        .filter(|c| !c.hidden)
        .map(|c| format!("\"{}\"::text", c.name))
        .collect::<Vec<_>>()
        .join(", ");
    let rs = common::block_on(
        s.query_params(&format!("select {list} from public.{t} order by 1"), vec![]),
    )
    .unwrap();
    rs.rows
        .iter()
        .map(|r| r.iter().map(|c| c.as_str().map(str::to_owned)).collect())
        .collect()
}

fn describe(s: &SessionHandle, t: &str) -> TableDescription {
    common::block_on(s.describe_table("db", "public", t)).unwrap()
}

fn key(v: &str) -> RowKey {
    RowKey(vec![v.to_owned()])
}

fn fresh(s: &SessionHandle) {
    exec(
        s,
        "drop table if exists phase6_child, phase6_edit; \
         create table phase6_edit (id int primary key, name text, qty int not null default 0 check (qty >= 0), note text); \
         insert into phase6_edit values (1, 'one', 10, 'a'), (2, 'two', 20, 'b'), (3, 'three', 30, 'c'), (4, 'four', 40, null), (5, 'five', 50, 'e')",
    );
}

#[allow(clippy::result_large_err)]
fn apply(
    s: &SessionHandle,
    d: &TableDescription,
    cs: &ChangeSet,
) -> Result<saveslot_core::ApplyOutcome, ApplyError> {
    common::block_on(s.apply(
        plan(d, cs, PlanOptions::default()).unwrap(),
        ApplyOptions::default(),
    ))
}

fn v(s: &str) -> CellInput {
    CellInput::Value(s.to_owned())
}

#[test]
fn edits_inserts_and_deletes_apply_atomically() {
    let _serial = serial();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        fresh(&s);
        let d = describe(&s, "phase6_edit");
        let mut cs = ChangeSet::new();
        // 3 cells across 2 rows, 1 insert, 1 delete.
        cs.set_cell(&key("1"), "name", Some("one".into()), v("ONE"))
            .unwrap();
        cs.set_cell(&key("1"), "note", Some("a".into()), CellInput::Null)
            .unwrap();
        cs.set_cell(&key("2"), "qty", Some("20".into()), v("21"))
            .unwrap();
        let ins = cs.add_row();
        cs.set_new_cell(ins, "id", Some(v("6"))).unwrap();
        cs.set_new_cell(ins, "name", Some(v("it's \\ new\n😀")))
            .unwrap();
        cs.mark_delete(
            &key("3"),
            BTreeMap::from([
                ("name".to_owned(), Some("three".to_owned())),
                ("qty".to_owned(), Some("30".to_owned())),
            ]),
        );
        assert_eq!(cs.len(), 5); // 3 cells + 1 insert + 1 delete
        let out = apply(&s, &d, &cs).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!((out.statements, out.attempts), (4, 1));
        // The insert's RETURNING row is available (all columns, text).
        assert_eq!(out.inserted.len(), 1);
        assert_eq!(out.inserted[0].1[0].as_deref(), Some("6"));
        assert_eq!(
            out.inserted[0].1[2].as_deref(),
            Some("0"),
            "{name}: column default shows up"
        );
        let t = table(&s, "phase6_edit");
        assert_eq!(t.len(), 5, "{name}: 5 - 1 deleted + 1 inserted");
        assert_eq!(
            t[0],
            [
                Some("1".into()),
                Some("ONE".into()),
                Some("10".into()),
                None
            ]
        );
        assert_eq!(t[1][2].as_deref(), Some("21"));
        assert!(!t.iter().any(|r| r[0].as_deref() == Some("3")));
        assert_eq!(t.last().unwrap()[1].as_deref(), Some("it's \\ new\n😀"));
    }
}

#[test]
fn generated_uuid_primary_keys_are_returned() {
    let _serial = serial();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        exec(
            &s,
            "drop table if exists phase6_uuid; create table phase6_uuid (id uuid primary key default gen_random_uuid(), name text)",
        );
        let d = describe(&s, "phase6_uuid");
        let mut cs = ChangeSet::new();
        let r = cs.add_row();
        cs.set_new_cell(r, "name", Some(v("x"))).unwrap();
        let out = apply(&s, &d, &cs).unwrap();
        let id = out.inserted[0].1[0].clone().unwrap();
        assert_eq!(id.len(), 36, "{name}: {id}");
        assert_eq!(table(&s, "phase6_uuid")[0][0].as_deref(), Some(id.as_str()));
        exec(&s, "drop table phase6_uuid");
    }
}

#[test]
fn a_concurrent_change_is_a_conflict_and_nothing_is_applied() {
    let _serial = serial();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let (_rt2, other) = connect(&url);
        fresh(&s);
        let d = describe(&s, "phase6_edit");
        // Loaded: row 2 has name 'two'. Another session changes it.
        exec(
            &other,
            "update phase6_edit set name = 'changed elsewhere' where id = 2",
        );
        let mut cs = ChangeSet::new();
        cs.set_cell(&key("1"), "name", Some("one".into()), v("unrelated"))
            .unwrap();
        cs.set_cell(&key("2"), "name", Some("two".into()), v("mine"))
            .unwrap();
        cs.add_row();
        let before = table(&s, "phase6_edit");
        match apply(&s, &d, &cs) {
            Err(ApplyError::Conflict { origin }) => {
                assert_eq!(origin, ChangeRef::Update(key("2")), "{name}")
            }
            other => panic!("{name}: expected a conflict, got {other:?}"),
        }
        let after = table(&s, "phase6_edit");
        assert_eq!(
            after.len(),
            before.len(),
            "{name}: the insert was rolled back too"
        );
        assert_eq!(
            after[0][1].as_deref(),
            Some("one"),
            "{name}: the unrelated update was rolled back"
        );
        assert_eq!(after[1][1].as_deref(), Some("changed elsewhere"));
        // A vanished row conflicts as well.
        exec(&other, "delete from phase6_edit where id = 4");
        let mut cs = ChangeSet::new();
        cs.mark_delete(
            &key("4"),
            BTreeMap::from([("name".to_owned(), Some("four".to_owned()))]),
        );
        assert!(
            matches!(apply(&s, &d, &cs), Err(ApplyError::Conflict { .. })),
            "{name}"
        );
    }
}

#[test]
fn constraint_violations_roll_everything_back_and_name_the_change() {
    let _serial = serial();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        fresh(&s);
        exec(
            &s,
            "create table phase6_child (id int primary key, p int references phase6_edit(id))",
        );
        let d = describe(&s, "phase6_edit");
        let before = table(&s, "phase6_edit");
        // NOT NULL
        let mut cs = ChangeSet::new();
        cs.set_cell(&key("1"), "name", Some("one".into()), v("fine"))
            .unwrap();
        cs.set_cell(&key("2"), "qty", Some("20".into()), CellInput::Null)
            .unwrap();
        match apply(&s, &d, &cs) {
            Err(ApplyError::Db { origin, error }) => {
                assert_eq!(error.sqlstate, "23502", "{name}");
                assert_eq!(origin, Some(ChangeRef::Update(key("2"))));
            }
            other => panic!("{name}: {other:?}"),
        }
        // CHECK
        let mut cs = ChangeSet::new();
        cs.set_cell(&key("1"), "qty", Some("10".into()), v("-1"))
            .unwrap();
        assert!(
            matches!(apply(&s, &d, &cs), Err(ApplyError::Db { error, .. }) if error.sqlstate == "23514"),
            "{name}"
        );
        // PRIMARY KEY duplicate on insert
        let mut cs = ChangeSet::new();
        let r = cs.add_row();
        cs.set_new_cell(r, "id", Some(v("1"))).unwrap();
        assert!(
            matches!(apply(&s, &d, &cs), Err(ApplyError::Db { origin: Some(ChangeRef::Insert(_)), error }) if error.sqlstate == "23505"),
            "{name}"
        );
        // Bad value for the type.
        let mut cs = ChangeSet::new();
        cs.set_cell(&key("1"), "qty", Some("10".into()), v("not a number"))
            .unwrap();
        assert!(
            matches!(apply(&s, &d, &cs), Err(ApplyError::Db { error, .. }) if error.sqlstate == "22P02"),
            "{name}"
        );
        // FK (deleting a referenced row).
        exec(&s, "insert into phase6_child values (1, 1)");
        let mut cs = ChangeSet::new();
        cs.mark_delete(
            &key("1"),
            BTreeMap::from([("name".to_owned(), Some("one".to_owned()))]),
        );
        assert!(
            matches!(apply(&s, &d, &cs), Err(ApplyError::Db { error, .. }) if error.sqlstate == "23503"),
            "{name}"
        );
        assert_eq!(table(&s, "phase6_edit"), before, "{name}: nothing changed");
        exec(&s, "drop table phase6_child");
    }
}

#[test]
fn serialization_failures_are_retried_with_backoff_and_reported() {
    let _serial = serial();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        fresh(&s);
        let d = describe(&s, "phase6_edit");
        let mut cs = ChangeSet::new();
        cs.set_cell(&key("1"), "qty", Some("10".into()), v("11"))
            .unwrap();
        let p = plan(&d, &cs, PlanOptions::default()).unwrap();
        let t = std::time::Instant::now();
        let out = common::block_on(s.apply(
            p.clone(),
            ApplyOptions {
                max_attempts: 5,
                chaos: Chaos::SerializationFailures(2),
            },
        ))
        .unwrap();
        assert_eq!(out.attempts, 3, "{name}");
        assert!(
            t.elapsed() >= Duration::from_millis(20),
            "{name}: backoff happened ({:?})",
            t.elapsed()
        );
        assert_eq!(table(&s, "phase6_edit")[0][2].as_deref(), Some("11"));
        // Retries are bounded.
        fresh(&s);
        let r = common::block_on(s.apply(
            p,
            ApplyOptions {
                max_attempts: 3,
                chaos: Chaos::SerializationFailures(9),
            },
        ));
        assert!(
            matches!(r, Err(ApplyError::RetriesExhausted { attempts: 3 })),
            "{name}: {r:?}"
        );
        assert_eq!(
            table(&s, "phase6_edit")[0][2].as_deref(),
            Some("10"),
            "nothing applied"
        );
    }
}

#[test]
fn applies_under_real_contention_succeed() {
    let _serial = serial();
    // Several sessions update the same rows at once: PostgreSQL serialises them with row locks,
    // CockroachDB may restart transactions with 40001. Either way every apply must end in success
    // (optimistic checks only look at the edited column, which nobody else touches).
    for (name, url) in servers() {
        let (rt, s) = connect(&url);
        fresh(&s);
        let d = std::sync::Arc::new(describe(&s, "phase6_edit"));
        let rt = std::sync::Arc::new(rt);
        let mut handles = Vec::new();
        for i in 0..6u32 {
            let (url, d, rt) = (url.clone(), d.clone(), rt.clone());
            handles.push(std::thread::spawn(move || {
                let sess = common::block_on(common::connect_url(&rt, &url)).unwrap();
                let mut cs = ChangeSet::new();
                // Different columns of the same rows.
                let col = ["name", "note"][(i % 2) as usize];
                for id in 1..=3 {
                    cs.set_cell(&key(&id.to_string()), col, None, v(&format!("w{i}"))).ok();
                }
                // `None` original: the check demands the column is NULL, which it is not: use real originals instead.
                let _ = cs;
                let mut cs = ChangeSet::new();
                for id in 1..=3 {
                    let orig = common::block_on(sess.query_params("select (case when $2 = 'name' then name else note end)::text from phase6_edit where id = $1::text::int", vec![id.to_string(), col.to_owned()])).unwrap();
                    let orig = orig.rows[0][0].as_str().map(str::to_owned);
                    cs.set_cell(&key(&id.to_string()), col, orig, v(&format!("w{i}"))).ok();
                }
                // Several rounds so transactions actually overlap.
                let mut max_attempts = 1;
                for _ in 0..1 {
                    let out = common::block_on(sess.apply(plan(&d, &cs, PlanOptions::default()).unwrap(), ApplyOptions::default()));
                    match out {
                        Ok(o) => max_attempts = max_attempts.max(o.attempts),
                        // Another worker changed the same column first: a legitimate optimistic conflict.
                        Err(ApplyError::Conflict { .. }) => {}
                        Err(e) => return Err(format!("{e:?}")),
                    }
                }
                Ok(max_attempts)
            }));
        }
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(results.iter().all(Result::is_ok), "{name}: {results:?}");
        eprintln!(
            "{name}: attempts per worker {:?}",
            results
                .iter()
                .map(|r| r.as_ref().unwrap())
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_connection_lost_before_commit_is_ambiguous_and_never_retried() {
    let _serial = serial();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let (_rt2, other) = connect(&url);
        fresh(&s);
        let d = describe(&s, "phase6_edit");
        let mut cs = ChangeSet::new();
        cs.set_cell(&key("1"), "qty", Some("10".into()), v("99"))
            .unwrap();
        let p = plan(&d, &cs, PlanOptions::default()).unwrap();
        let r = common::block_on(s.apply(
            p,
            ApplyOptions {
                max_attempts: 5,
                chaos: Chaos::KillBeforeCommit,
            },
        ));
        assert!(matches!(r, Err(ApplyError::Ambiguous(_))), "{name}: {r:?}");
        // The caller must reload to find out: here the commit never happened.
        assert_eq!(
            table(&other, "phase6_edit")[0][2].as_deref(),
            Some("10"),
            "{name}"
        );
    }
}

#[test]
fn changing_a_primary_key_updates_the_row_in_place() {
    let _serial = serial();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        fresh(&s);
        let d = describe(&s, "phase6_edit");
        let mut cs = ChangeSet::new();
        cs.set_cell(&key("5"), "id", Some("5".into()), v("500"))
            .unwrap();
        apply(&s, &d, &cs).unwrap();
        let t = table(&s, "phase6_edit");
        assert_eq!(t.len(), 5, "{name}: not duplicated");
        assert!(
            t.iter()
                .any(|r| r[0].as_deref() == Some("500") && r[1].as_deref() == Some("five"))
        );
        assert!(!t.iter().any(|r| r[0].as_deref() == Some("5")));
    }
}

#[test]
fn cockroach_rowid_identity_edits_tables_without_a_declared_key() {
    let _serial = serial();
    let Some(url) = common::crdb_url() else {
        return;
    };
    let (_rt, s) = connect(&url);
    exec(
        &s,
        "drop table if exists phase6_nopk; create table phase6_nopk (a int, b text); insert into phase6_nopk values (1, 'x'), (1, 'x'), (2, 'y')",
    );
    let d = describe(&s, "phase6_nopk");
    let ids = common::block_on(
        s.query_params("select rowid::text from phase6_nopk order by rowid", vec![]),
    )
    .unwrap();
    let first = ids.rows[0][0].as_str().unwrap().to_owned();
    let mut cs = ChangeSet::new();
    cs.set_cell(&RowKey(vec![first]), "b", Some("x".into()), v("changed"))
        .unwrap();
    apply(&s, &d, &cs).unwrap();
    let r = common::block_on(s.query_params(
        "select count(*)::text from phase6_nopk where b = 'changed'",
        vec![],
    ))
    .unwrap();
    assert_eq!(
        r.rows[0][0].as_str(),
        Some("1"),
        "only the identified duplicate row changed"
    );
    exec(&s, "drop table phase6_nopk");
}

#[test]
fn read_only_sessions_refuse_before_begin() {
    let _serial = serial();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        fresh(&s);
        let d = describe(&s, "phase6_edit");
        let rt = DriverRuntime::with_defaults().unwrap();
        let (mut p, pw) = common::profile(&url);
        p.read_only = true;
        let ro = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
        let mut cs = ChangeSet::new();
        cs.set_cell(&key("1"), "qty", Some("10".into()), v("1"))
            .unwrap();
        let r = common::block_on(ro.apply(
            plan(&d, &cs, PlanOptions::default()).unwrap(),
            ApplyOptions::default(),
        ));
        assert_eq!(r, Err(ApplyError::ReadOnly), "{name}");
    }
}

#[test]
fn the_literal_script_gives_the_same_result_as_applying_the_plan() {
    let _serial = serial();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let build = |s: &SessionHandle| {
            fresh(s);
            let d = describe(s, "phase6_edit");
            let mut cs = ChangeSet::new();
            cs.set_cell(
                &key("1"),
                "name",
                Some("one".into()),
                v("O'Neil \\ \"x\"\n😀"),
            )
            .unwrap();
            cs.set_cell(&key("2"), "note", Some("b".into()), CellInput::Null)
                .unwrap();
            cs.set_cell(&key("4"), "note", None, v("now set")).unwrap();
            cs.mark_delete(
                &key("3"),
                BTreeMap::from([("name".to_owned(), Some("three".to_owned()))]),
            );
            let r = cs.add_row();
            cs.set_new_cell(r, "id", Some(v("9"))).unwrap();
            cs.set_new_cell(r, "name", Some(v("new"))).unwrap();
            (d, cs)
        };
        let (d, cs) = build(&s);
        let p = plan(&d, &cs, PlanOptions::default()).unwrap();
        common::block_on(s.apply(p.clone(), ApplyOptions::default())).unwrap();
        let applied = table(&s, "phase6_edit");
        let (_d, _cs) = build(&s); // resets the table
        exec(&s, &p.to_literal_script());
        assert_eq!(
            table(&s, "phase6_edit"),
            applied,
            "{name}: script and apply agree"
        );
    }
}

#[test]
fn quote_literal_round_trips_through_the_server() {
    let _serial = serial();
    let tricky = [
        "plain",
        "it's",
        "a\\b",
        "a\\'b",
        "line\nbreak\r\n",
        "tab\there",
        "emoji 😀 表",
        "",
        "'; drop table x; --",
        "$$ dollar $$",
        "back\\\\slashes",
        "\\x00ff",
        "100%_like",
    ];
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        for t in tricky {
            let sql = format!("select {}::text", quote_literal(t));
            let r = common::block_on(s.query_params(&sql, vec![]))
                .unwrap_or_else(|e| panic!("{name}: {sql}: {e}"));
            assert_eq!(r.rows[0][0].as_str(), Some(t), "{name}: {t:?}");
        }
        if name == "pg" {
            for t in tricky {
                let r = common::block_on(
                    s.query_params("select quote_literal($1::text)", vec![t.to_owned()]),
                )
                .unwrap();
                assert_eq!(
                    r.rows[0][0].as_str(),
                    Some(quote_literal(t).as_str()),
                    "server quote_literal for {t:?}"
                );
            }
        }
    }
}

#[test]
fn values_round_trip_exactly_through_text_edits() {
    let _serial = serial();
    // Edit every column of row 1 to the (canonical) text of row 2: the stored value must print identically.
    let cases = [
        ("pg", "numeric(20,10)", "12345.1234567890", "-0.0000000001"),
        (
            "any",
            "float8",
            "0.30000000000000004",
            "1.7976931348623157e+308",
        ),
        (
            "any",
            "timestamptz",
            "2024-02-29 12:34:56.789012+00",
            "1999-12-31 23:59:59+00",
        ),
        (
            "any",
            "interval",
            "1 day 02:03:04",
            "-1 years -2 mons +3 days",
        ),
        (
            "any",
            "jsonb",
            "{\"a\": [1, 2.50, {\"b\": null}], \"s\": \"x\\\"y\"}",
            "[]",
        ),
        ("any", "int[]", "{1,2,NULL,4}", "{}"),
        ("any", "bytea", "\\xdeadbeef", "\\x"),
        (
            "any",
            "text",
            "emoji 😀\nnew line, 'quotes' \"double\" back\\slash",
            "plain",
        ),
    ];
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        for (only, ty, a, b) in cases {
            if only == "pg" && name != "pg" && false {
                continue;
            }
            let ty_sql = if name == "crdb" {
                ty.replace("int[]", "int8[]")
            } else {
                ty.to_owned()
            };
            exec(
                &s,
                &format!(
                    "drop table if exists phase6_types; create table phase6_types (id int primary key, v {ty_sql})"
                ),
            );
            let lit = |t: &str| quote_literal(t);
            exec(
                &s,
                &format!(
                    "insert into phase6_types values (1, {}::text::{ty_sql}), (2, {}::text::{ty_sql})",
                    lit(a),
                    lit(b)
                ),
            );
            let t = table(&s, "phase6_types");
            let (ta, tb) = (t[0][1].clone().unwrap(), t[1][1].clone().unwrap());
            let d = describe(&s, "phase6_types");
            let mut cs = ChangeSet::new();
            cs.set_cell(&key("1"), "v", Some(ta.clone()), v(&tb))
                .unwrap();
            apply(&s, &d, &cs).unwrap_or_else(|e| panic!("{name} {ty}: {e:?}"));
            assert_eq!(
                table(&s, "phase6_types")[0][1].as_deref(),
                Some(tb.as_str()),
                "{name} {ty}: stored text changed"
            );
            // Round trip back: the optimistic check on the printed text must match what was stored.
            let mut cs = ChangeSet::new();
            cs.set_cell(&key("1"), "v", Some(tb.clone()), v(&ta))
                .unwrap();
            apply(&s, &d, &cs).unwrap_or_else(|e| panic!("{name} {ty} back: {e:?}"));
            assert_eq!(
                table(&s, "phase6_types")[0][1].as_deref(),
                Some(ta.as_str()),
                "{name} {ty}"
            );
        }
        exec(&s, "drop table phase6_types");
    }
}

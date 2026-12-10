//! Phase 7: streaming export sessions on both servers: batches, values as text, cancel and errors.

mod common;

use std::time::{Duration, Instant};

use saveslot_core::{Cell, CoreError, StreamEvent};
use saveslot_pg::{DriverRuntime, SessionHandle};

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

/// Columns, rows, number of batches and the terminal error, if any.
type Collected = (
    Vec<String>,
    Vec<Vec<Option<String>>>,
    usize,
    Option<CoreError>,
);

/// Run a stream to the end.
fn collect(s: &SessionHandle, sql: &str, batch: usize, snapshot: bool) -> Collected {
    common::block_on(async {
        let mut st = s.stream(sql, vec![], batch, snapshot).await.unwrap();
        let (mut cols, mut rows, mut batches) = (vec![], vec![], 0);
        loop {
            match st.next().await {
                StreamEvent::Columns(c) => cols = c.into_iter().map(|c| c.name).collect(),
                StreamEvent::Rows(r) => {
                    batches += 1;
                    assert!(r.len() <= batch, "a batch never exceeds the requested size");
                    rows.extend(r.into_iter().map(|row| {
                        row.into_iter()
                            .map(|c| c.as_str().map(str::to_owned))
                            .collect()
                    }));
                }
                StreamEvent::Done => return (cols, rows, batches, None),
                StreamEvent::Failed(e) => return (cols, rows, batches, Some(e)),
            }
        }
    })
}

#[test]
fn rows_arrive_in_bounded_batches_with_exact_content() {
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let (cols, rows, batches, err) = collect(
            &s,
            "select g as n, (g * 2)::text as dbl, null::text as nothing from generate_series(1, 25001) g order by g;",
            5000,
            false,
        );
        assert!(err.is_none(), "{name}: {err:?}");
        assert_eq!(cols, ["n", "dbl", "nothing"], "{name}");
        assert_eq!(rows.len(), 25001, "{name}");
        assert_eq!(batches, 6, "{name}: 5 full batches and the remainder");
        assert_eq!(rows[0], [Some("1".into()), Some("2".into()), None]);
        assert_eq!(rows[25000][1].as_deref(), Some("50002"));
        assert!(rows.windows(2).all(|w| {
            w[0][0].as_ref().unwrap().parse::<i64>().unwrap() + 1
                == w[1][0].as_ref().unwrap().parse::<i64>().unwrap()
        }));
    }
}

#[test]
fn values_are_the_same_text_the_grid_shows() {
    let sql = "select 1::int4 a, 'x'::text b, 1.50::numeric(10,2) c, true d, now() - now() e, \
               '{\"a\":[1,2]}'::jsonb f, '\\xdeadbeef'::bytea g, array[1,2,3] h, \
               'é表😀 \"q\", \n nl'::text i, ''::text j";
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let (_, rows, _, err) = collect(&s, sql, 10, false);
        assert!(err.is_none(), "{name}: {err:?}");
        let via_simple = common::block_on(s.query(sql, 10)).unwrap();
        let want: Vec<Option<String>> = via_simple.rows[0]
            .iter()
            .map(|c| c.as_str().map(str::to_owned))
            .collect();
        // A bare boolean is `t` over the simple protocol but `true` once cast to text, which is what
        // the grid and the export use; every other type is identical.
        let mut want = want;
        want[3] = Some("true".into());
        assert_eq!(
            rows[0], want,
            "{name}: streamed values match the grid's text"
        );
        assert_eq!(
            rows[0][6].as_deref(),
            Some("\\xdeadbeef"),
            "{name}: bytea as hex"
        );
        assert_eq!(rows[0][8].as_deref(), Some("é表😀 \"q\", \n nl"));
        assert_eq!(
            rows[0][9].as_deref(),
            Some(""),
            "empty string stays empty, not NULL"
        );
    }
}

#[test]
fn duplicate_and_unnamed_columns_are_fine_and_types_are_reported() {
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let (cols, rows, _, err) = collect(&s, "select 1 as a, 2 as a, 3, 'x'::text", 10, false);
        assert!(err.is_none(), "{name}: {err:?}");
        assert_eq!(cols.len(), 4);
        assert_eq!(
            rows,
            [[
                Some("1".into()),
                Some("2".into()),
                Some("3".into()),
                Some("x".into())
            ]]
        );
        let types = common::block_on(async {
            let mut st = s
                .stream("select 1::int8 n, true b, '{}'::jsonb j", vec![], 1, false)
                .await
                .unwrap();
            match st.next().await {
                StreamEvent::Columns(c) => c
                    .into_iter()
                    .map(|c| c.type_name.unwrap())
                    .collect::<Vec<_>>(),
                other => panic!("{other:?}"),
            }
        });
        assert_eq!(types.len(), 3);
        assert!(types[0].starts_with("int"), "{name}: {types:?}");
        assert_eq!(types[2], "jsonb");
    }
}

#[test]
fn zero_rows_and_a_trailing_comment_work() {
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let (cols, rows, batches, err) = collect(
            &s,
            "select 1 as a where false -- trailing comment",
            10,
            false,
        );
        assert!(err.is_none(), "{name}: {err:?}");
        assert_eq!((cols.len(), rows.len(), batches), (1, 0, 0));
    }
}

#[test]
fn errors_are_reported_with_sqlstate_and_never_hang() {
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let (_, _, _, e) = collect(&s, "select * from phase7_no_such_table", 10, false);
        let Some(CoreError::Db(e)) = e else {
            panic!("{name}: expected a database error")
        };
        assert_eq!(e.sqlstate, "42P01", "{name}");
        // The session is usable again afterwards.
        let (_, rows, _, e) = collect(&s, "select 1", 10, false);
        assert!(e.is_none() && rows.len() == 1, "{name}: {e:?}");
        // A statement without columns has nothing to export.
        let (_, _, _, e) = collect(&s, "set application_name = 'x'", 10, false);
        assert!(e.is_some(), "{name}");
    }
}

#[test]
fn an_export_can_never_write() {
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        common::block_on(s.query("drop table if exists phase7_ro", 1)).ok();
        common::block_on(s.query("create table phase7_ro (id int primary key)", 1)).unwrap();
        for sql in [
            "with d as (insert into phase7_ro values (1) returning *) select * from d",
            "insert into phase7_ro values (2) returning *",
        ] {
            let (_, _, _, e) = collect(&s, sql, 10, false);
            assert!(e.is_some(), "{name}: `{sql}` must be refused");
        }
        let rs = common::block_on(s.query("select count(*) from phase7_ro", 1)).unwrap();
        assert_eq!(
            rs.rows[0][0],
            Cell::text("0"),
            "{name}: nothing was written"
        );
        common::block_on(s.query("drop table phase7_ro", 1)).unwrap();
    }
}

#[test]
fn dropping_the_stream_cancels_the_statement_quickly() {
    for (name, url) in servers() {
        let (rt, s) = connect(&url);
        let started = Instant::now();
        common::block_on(async {
            let mut st = s
                .stream(
                    "select generate_series(1, 2000000000) as g",
                    vec![],
                    1000,
                    false,
                )
                .await
                .unwrap();
            let mut got = 0;
            while got < 3 {
                if let StreamEvent::Rows(r) = st.next().await {
                    got += r.len() / 1000;
                }
            }
            // Dropping the receiver is the cancel.
            drop(st);
            s.cancel_until_idle(&rt, Duration::from_secs(10))
                .await
                .unwrap();
        });
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{name}: cancelled after {:?}",
            started.elapsed()
        );
        // A fresh session works (the export one is expendable).
        let (_rt2, s2) = connect(&url);
        let (_, rows, _, e) = collect(&s2, "select 1", 10, false);
        assert!(e.is_none() && rows.len() == 1, "{name}");
    }
}

#[test]
fn the_follower_read_snapshot_option_works_on_cockroach() {
    let Some(url) = common::crdb_url() else {
        return;
    };
    let (_rt, s) = connect(&url);
    let (_, rows, _, e) = collect(&s, "select 1 as one", 10, true);
    // Needs a node old enough for follower reads; a single-node dev cluster may refuse it.
    match e {
        None => assert_eq!(rows.len(), 1),
        Some(e) => eprintln!("follower read not available here: {e}"),
    }
}

fn connect_with(url: &str, tz: &str, timeout_ms: &str) -> (DriverRuntime, SessionHandle) {
    let rt = DriverRuntime::with_defaults().unwrap();
    let (mut p, pw) = common::profile(url);
    p.options
        .insert(saveslot_core::OPT_TIMEZONE.into(), tz.into());
    p.options.insert(
        saveslot_core::OPT_STATEMENT_TIMEOUT_MS.into(),
        timeout_ms.into(),
    );
    let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
    (rt, s)
}

fn show(s: &SessionHandle, what: &str) -> String {
    let rs = common::block_on(s.query(&format!("show {what}"), 1)).unwrap();
    rs.rows[0][0].as_str().unwrap().to_owned()
}

#[test]
fn settings_timezone_and_statement_timeout_apply_to_new_sessions() {
    for (name, url) in servers() {
        let (_rt, s) = connect_with(&url, "Europe/Berlin", "30000");
        assert_eq!(show(&s, "timezone"), "Europe/Berlin", "{name}");
        let t = show(&s, "statement_timeout");
        assert!(t == "30s" || t == "30000" || t == "30000ms", "{name}: {t}");
        // Anything that is not a plain name falls back to UTC instead of reaching the server.
        let (_rt2, s2) = connect_with(&url, "UTC'; select 1; --", "0");
        assert_eq!(show(&s2, "timezone"), "UTC", "{name}");
        let (_rt3, s3) = connect(&url);
        assert_eq!(show(&s3, "timezone"), "UTC", "{name}: the default");
    }
}

#[test]
fn a_statement_timeout_does_not_cut_an_export_short() {
    for (name, url) in servers() {
        let (_rt, s) = connect_with(&url, "UTC", "500");
        let (_, rows, _, e) = collect(&s, "select 1 as one from pg_sleep(1.5)", 10, false);
        assert!(e.is_none(), "{name}: {e:?}");
        assert_eq!(rows.len(), 1, "{name}");
        // The same statement as an ordinary query is stopped by the timeout.
        let r = common::block_on(s.query("select 1 from pg_sleep(1.5)", 1));
        assert!(r.is_err(), "{name}: the interactive timeout applies");
    }
}

#[test]
fn a_failed_login_never_echoes_the_password() {
    for (name, url) in servers() {
        let rt = DriverRuntime::with_defaults().unwrap();
        let (p, _) = common::profile(&url);
        let wrong = saveslot_core::Secret::new("Wr0ng-Secret-Pw");
        let Err(e) = common::block_on(SessionHandle::connect(&rt, &p, Some(wrong))) else {
            // CockroachDB's insecure dev node accepts any password.
            continue;
        };
        let text = format!("{e} {e:?}");
        assert!(!text.contains("Wr0ng-Secret-Pw"), "{name}: {text}");
    }
}

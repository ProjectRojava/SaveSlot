//! Phase 9: per-profile session options, the startup script and keep-alive on both servers.

mod common;

use std::time::Duration;

use saveslot_core::{ConnectionProfile, CoreError, SessionOptions, SetOption};
use saveslot_pg::{DriverRuntime, SessionHandle, SessionState};

fn servers() -> Vec<(&'static str, String)> {
    [("pg", common::pg_url()), ("crdb", common::crdb_url())]
        .into_iter()
        .filter_map(|(n, u)| u.map(|u| (n, u)))
        .collect()
}

fn connect(
    url: &str,
    f: impl FnOnce(&mut ConnectionProfile),
) -> Result<(DriverRuntime, SessionHandle), CoreError> {
    let rt = DriverRuntime::with_defaults().unwrap();
    let (mut p, pw) = common::profile(url);
    f(&mut p);
    let s = common::block_on(SessionHandle::connect(&rt, &p, pw))?;
    Ok((rt, s))
}

fn show(s: &SessionHandle, what: &str) -> String {
    let rs = common::block_on(s.query(&format!("show {what}"), 1)).unwrap();
    rs.rows[0][0].as_str().unwrap().to_owned()
}

#[test]
fn timeouts_application_name_and_extra_sets_apply() {
    for (name, url) in servers() {
        let (_rt, s) = connect(&url, |p| {
            p.session = SessionOptions {
                statement_timeout_secs: Some(42),
                lock_timeout_secs: Some(7),
                idle_in_transaction_timeout_secs: Some(600),
                app_name_suffix: "reports".into(),
                extra_sets: vec![SetOption {
                    key: "search_path".into(),
                    value: "pg_catalog, public".into(),
                }],
                ..Default::default()
            };
        })
        .unwrap();
        let ms = |v: String| v.trim_end_matches("ms").trim_end_matches('s').to_owned();
        let st = show(&s, "statement_timeout");
        assert!(
            st == "42s" || st == "42000" || st == "42000ms",
            "{name}: {st}"
        );
        let lt = show(&s, "lock_timeout");
        assert!(lt == "7s" || lt == "7000" || lt == "7000ms", "{name}: {lt}");
        let it = show(&s, "idle_in_transaction_session_timeout");
        assert!(
            it == "10min" || it == "600s" || it == "600000" || it == "600000ms",
            "{name}: {it}"
        );
        assert_eq!(show(&s, "application_name"), "SaveSlot - reports", "{name}");
        assert!(show(&s, "search_path").contains("pg_catalog"), "{name}");
        let _ = ms;
    }
}

#[test]
fn a_profile_timeout_wins_over_the_global_setting() {
    for (name, url) in servers() {
        let (_rt, s) = connect(&url, |p| {
            p.options.insert(
                saveslot_core::OPT_STATEMENT_TIMEOUT_MS.into(),
                "99000".into(),
            );
            p.session.statement_timeout_secs = Some(11);
        })
        .unwrap();
        let st = show(&s, "statement_timeout");
        assert!(
            st == "11s" || st == "11000" || st == "11000ms",
            "{name}: {st}"
        );
    }
}

#[test]
fn the_startup_script_runs_in_the_new_session() {
    for (name, url) in servers() {
        let (_rt, s) = connect(&url, |p| {
            p.session.startup_script =
                "-- prepare\nset search_path = pg_catalog, public;\nset lock_timeout = '3s';\n"
                    .into();
        })
        .unwrap();
        assert!(show(&s, "search_path").starts_with("pg_catalog"), "{name}");
        let lt = show(&s, "lock_timeout");
        assert!(lt == "3s" || lt == "3000" || lt == "3000ms", "{name}: {lt}");
    }
}

#[test]
fn a_failing_startup_script_fails_the_connection_and_names_the_line() {
    for (name, url) in servers() {
        let err = connect(&url, |p| {
            p.session.startup_script =
                "select 1;\n\nselect * from phase9_no_such_table;\nselect 3;".into();
        })
        .err()
        .unwrap_or_else(|| panic!("{name}: the connection must fail"));
        let text = err.to_string();
        assert!(
            text.contains("startup script failed at line 3"),
            "{name}: {text}"
        );
        assert!(text.contains("42P01"), "{name}: {text}");
    }
}

#[test]
fn keepalive_pings_an_idle_session() {
    let Some(url) = common::pg_url() else { return };
    let age = |s: &SessionHandle, app: &str| -> f64 {
        let rs = common::block_on(s.query(
            &format!(
                "select extract(epoch from now() - state_change)::float8::text from pg_stat_activity where application_name = '{app}' and pid <> pg_backend_pid()"
            ),
            5,
        ))
        .unwrap();
        rs.rows
            .first()
            .and_then(|r| r[0].as_str())
            .and_then(|v| v.parse().ok())
            .expect("the session is listed")
    };
    let (_rt, observer) = connect(&url, |_| {}).unwrap();
    let (_rt1, _alive) = connect(&url, |p| {
        p.session.app_name_suffix = "ka-on".into();
        p.session.keepalive_secs = 1;
    })
    .unwrap();
    let (_rt2, _quiet) = connect(&url, |p| p.session.app_name_suffix = "ka-off".into()).unwrap();
    std::thread::sleep(Duration::from_millis(3500));
    let on = age(&observer, "SaveSlot - ka-on");
    let off = age(&observer, "SaveSlot - ka-off");
    assert!(on < 2.2, "pinged within the last interval: {on}s");
    assert!(off > 3.0, "without keep-alive nothing happens: {off}s");
}

#[test]
fn a_lost_connection_stays_broken_when_another_query_is_sent() {
    let rt = DriverRuntime::with_defaults().unwrap();
    // PostgreSQL only: CockroachDB has no `pg_terminate_backend`.
    let Some(url) = common::pg_url() else { return };
    let s = common::block_on(common::connect_url(&rt, &url)).unwrap();
    let other = common::block_on(common::connect_url(&rt, &url)).unwrap();
    let pid = common::block_on(s.query("select pg_backend_pid()", 1)).unwrap();
    let pid = pid.rows[0][0].as_str().expect("a pid").to_owned();
    common::block_on(other.query(&format!("select pg_terminate_backend({pid})"), 1)).unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while s.state() != SessionState::Broken {
        assert!(std::time::Instant::now() < until, "never became broken");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(common::block_on(s.query("select 1", 1)).is_err());
    assert_eq!(s.state(), SessionState::Broken);
}

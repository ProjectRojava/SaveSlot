//! Query parameters (ADR-029) in the query tab: the question, what it remembers, what the guard
//! rails see, and that a value stays a value on real servers. They drive the tab's methods; the
//! dialog's widgets only forward to them.

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::{ConnectionProfile, EnvTag};

use crate::query_tab::{QueryTab, RunScope};
use crate::query_ui_tests::{
    fake_main_window, fake_main_window_with, finished, new_query, run, set_text,
};
use crate::ui_tests::connect_main_window;

fn confirm(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    q: &Entity<QueryTab>,
    values: &[Option<&str>],
) {
    let values = values.iter().map(|v| v.map(str::to_owned)).collect();
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.confirm_params(values, w, cx))
    })
    .unwrap();
}

fn entry(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> crate::query_tab::ParamEntry {
    q.read_with(cx, |q, _| {
        q.pending_params()
            .expect("the script waits for its parameters")
            .entries[0]
            .clone()
    })
}

#[gpui_kit::test]
fn a_script_with_a_parameter_asks_and_offers_the_last_value_next_time(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    set_text(cx, window, &q, "select * from t where id = :id", 0);
    run(cx, window, &q, RunScope::All);
    // Nothing runs before the values are in.
    assert!(!q.read_with(cx, |q, _| q.is_running()));
    let e = entry(cx, &q);
    assert_eq!((e.name.as_str(), e.notation.as_str()), ("id", ":id"));
    assert_eq!(e.value, "");

    confirm(cx, window, &q, &[Some("42")]);
    finished(cx, &q);
    assert_eq!(q.read_with(cx, |q, _| q.results.len()), 1);
    assert!(q.read_with(cx, |q, _| q.pending_params().is_none()));

    run(cx, window, &q, RunScope::All);
    let e = entry(cx, &q);
    assert_eq!(e.value, "42", "the dialog offers the last value");
    assert_eq!(e.recent, [Some("42".to_owned())]);
    // NULL is a value too, and is remembered as one.
    confirm(cx, window, &q, &[None]);
    finished(cx, &q);
    run(cx, window, &q, RunScope::All);
    let e = entry(cx, &q);
    assert!(e.null);
    assert_eq!(e.recent, [None, Some("42".to_owned())]);
}

#[gpui_kit::test]
fn cancelling_the_question_runs_nothing(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    set_text(cx, window, &q, "select :a", 0);
    run(cx, window, &q, RunScope::All);
    assert!(q.read_with(cx, |q, _| q.pending_params().is_some()));
    cx.update_window(window, |_, _, cx| q.update(cx, |q, cx| q.cancel_params(cx)))
        .unwrap();
    assert!(q.read_with(cx, |q, _| q.pending_params().is_none()
        && q.results.is_empty()));
}

#[gpui_kit::test]
fn names_that_look_like_secrets_are_never_remembered(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    set_text(
        cx,
        window,
        &q,
        "select * from t where token = :api_token",
        0,
    );
    run(cx, window, &q, RunScope::All);
    assert!(entry(cx, &q).secret);
    confirm(cx, window, &q, &[Some("hunter2")]);
    finished(cx, &q);
    run(cx, window, &q, RunScope::All);
    let e = entry(cx, &q);
    assert_eq!((e.value.as_str(), e.recent.len()), ("", 0));
}

#[gpui_kit::test]
fn text_substitution_shows_the_final_statement_and_the_guard_rails_judge_it(
    cx: &mut TestAppContext,
) {
    let mut profile = ConnectionProfile::new("prod");
    profile.color = EnvTag::Prod;
    let (window, _ws, q) = fake_main_window_with(cx, profile);
    set_text(cx, window, &q, "delete from ${tbl}", 0);
    run(cx, window, &q, RunScope::All);
    let preview = q.read_with(cx, |q, _| {
        let p = q.pending_params().expect("asks first");
        assert!(p.has_text_substitution());
        // NULL cannot be pasted into the text.
        assert!(p.bind(&[None]).is_err());
        p.preview(&[Some("orders".to_owned())]).unwrap()
    });
    assert_eq!(preview, ["delete from orders"]);

    confirm(cx, window, &q, &[Some("orders")]);
    // An unbounded DELETE on production waits for its own confirmation, naming the final text.
    let findings = q.read_with(cx, |q, _| q.pending_guard().map(|p| p.findings.clone()));
    let findings = findings.expect("the guard rails ask");
    assert_eq!(findings[0].sql, "delete from orders");
}

#[gpui_kit::test]
fn the_same_name_used_twice_is_asked_once_and_text_is_the_fallback_type(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    set_text(cx, window, &q, "select :x, :x, :y", 0);
    run(cx, window, &q, RunScope::All);
    let names = q.read_with(cx, |q, _| {
        q.pending_params()
            .unwrap()
            .entries
            .iter()
            .map(|e| (e.name.clone(), e.type_name.clone()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        names,
        [("x".into(), "text".into()), ("y".into(), "text".into())]
    );
}

#[gpui_kit::test]
fn a_value_that_looks_like_sql_is_only_ever_a_value_on_a_real_server(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let q = new_query(cx, c.window, &c.ws, None);
        let setup = "drop table if exists phase11_ui_params;\ncreate table phase11_ui_params (id int primary key, name text);\ninsert into phase11_ui_params values (1, 'a'), (2, 'b')";
        set_text(cx, c.window, &q, setup, 0);
        run(cx, c.window, &q, RunScope::All);
        finished(cx, &q);

        let evil = "a'; drop table phase11_ui_params; --";
        set_text(
            cx,
            c.window,
            &q,
            "select count(*) from phase11_ui_params where name = :name",
            0,
        );
        run(cx, c.window, &q, RunScope::All);
        confirm(cx, c.window, &q, &[Some(evil)]);
        finished(cx, &q);
        // The table is still there and nothing matched.
        set_text(
            cx,
            c.window,
            &q,
            "select count(*) from phase11_ui_params",
            0,
        );
        run(cx, c.window, &q, RunScope::All);
        finished(cx, &q);
        let titles = q.read_with(cx, |q, _| {
            q.results
                .iter()
                .map(|r| r.title.to_string())
                .collect::<Vec<_>>()
        });
        assert!(
            titles[0].starts_with("Result 1 (1 rows"),
            "{var}: {titles:?}"
        );

        set_text(
            cx,
            c.window,
            &q,
            "select name from phase11_ui_params where id = :id",
            0,
        );
        run(cx, c.window, &q, RunScope::All);
        let e = entry(cx, &q);
        assert_eq!(
            e.type_name, "text",
            "no model is loaded here, so nothing to infer from"
        );
        confirm(cx, c.window, &q, &[Some("2")]);
        finished(cx, &q);
        let rows = q.read_with(cx, |q, _| q.results.len());
        assert_eq!(rows, 1, "{var}");

        set_text(cx, c.window, &q, "drop table phase11_ui_params", 0);
        run(cx, c.window, &q, RunScope::All);
        finished(cx, &q);
    }
}

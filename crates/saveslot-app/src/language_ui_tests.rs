//! The language service in the query tab (Phase 11k): analysis after edits, diagnostics in the
//! editor, completion and formatting. The logic is tested in `saveslot-lang`; these tests prove
//! the wiring, on the fake session. Nothing here was seen in a real window.

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

use crate::query_tab::QueryTab;
use crate::query_ui_tests::{fake_main_window, set_text};
use crate::ui_tests::wait_for;

fn diagnostics(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> Vec<String> {
    q.read_with(cx, |q, cx| {
        q.editor
            .read(cx)
            .diagnostics()
            .map(|d| d.iter().map(|e| e.diagnostic.message.to_string()).collect())
            .unwrap_or_default()
    })
}

/// Set the text and wait until the analysis of exactly that text has finished. The test clock is
/// manual, so every round lets the debounce timer start and then lets its 100 ms pass.
pub(crate) fn edit_at(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    q: &Entity<QueryTab>,
    text: &str,
    at: usize,
) {
    set_text(cx, window, q, text, at);
    for _ in 0..750 {
        cx.executor().allow_parking();
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(150));
        if q.read_with(cx, |q, _| q.analysis_is_current_for_test()) {
            cx.run_until_parked();
            return;
        }
    }
    panic!("timed out waiting for the analysis of {text:?}");
}

fn edit(cx: &mut TestAppContext, window: AnyWindowHandle, q: &Entity<QueryTab>, text: &str) {
    edit_at(cx, window, q, text, 0);
}

#[gpui_kit::test]
fn a_syntax_error_is_underlined_after_the_edit_and_goes_when_fixed(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(cx, window, &q, "select * from where");
    wait_for(cx, "a diagnostic", |cx| !diagnostics(cx, &q).is_empty());
    edit(cx, window, &q, "select 1");
    wait_for(cx, "diagnostics gone", |cx| diagnostics(cx, &q).is_empty());
    assert!(q.read_with(cx, |q, _| q.analysis_for_test().is_some()));
}

#[gpui_kit::test]
fn a_script_with_parameters_is_analysed_without_noise(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(
        cx,
        window,
        &q,
        "select * from t where id = :id and name = ${who} and n > $1",
    );
    wait_for(cx, "an analysis", |cx| {
        q.read_with(cx, |q, _| q.analysis_for_test().is_some())
    });
    assert_eq!(diagnostics(cx, &q), Vec::<String>::new());
}

#[gpui_kit::test]
fn completion_answers_from_the_current_text_even_before_the_analysis_catches_up(
    cx: &mut TestAppContext,
) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(cx, window, &q, "sel");
    // No waiting: the provider analyses the text it is given.
    let labels = q.read_with(cx, |q, _| q.completions_for_test("sel", 3));
    assert!(
        labels.iter().any(|l| l.eq_ignore_ascii_case("select")),
        "{labels:?}"
    );
}

#[gpui_kit::test]
fn format_rewrites_the_script_and_is_stable(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let text = "select a,b from t where x=1;\nselect   2;";
    edit(cx, window, &q, text);
    let whole = saveslot_lang::format_text(
        text,
        saveslot_lang::SqlDialect::Postgres,
        &saveslot_lang::FormatStyle::default(),
    );
    assert_ne!(whole, text);
    cx.update_window(window, |_, w, cx| q.update(cx, |q, cx| q.format_sql(w, cx)))
        .unwrap();
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), whole);
    // Formatting what is already formatted changes nothing.
    cx.update_window(window, |_, w, cx| q.update(cx, |q, cx| q.format_sql(w, cx)))
        .unwrap();
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), whole);
}

#[gpui_kit::test]
fn formatting_a_selection_leaves_the_rest_of_the_script_alone(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let text = "select   1;\nselect a,b from t where x=1;";
    edit(cx, window, &q, text);
    let from = text.find("select a").unwrap();
    q.update(cx, |q, cx| {
        q.editor
            .update(cx, |e, cx| e.set_selected_range(from..text.len(), cx))
    });
    cx.update_window(window, |_, w, cx| q.update(cx, |q, cx| q.format_sql(w, cx)))
        .unwrap();
    let after = q.read_with(cx, |q, cx| q.text(cx));
    assert!(after.starts_with("select   1;\n"), "{after:?}");
    assert_ne!(after, text);
}

#[gpui_kit::test]
fn choosing_a_schema_runs_set_search_path_and_tells_the_analysis(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.set_schema("my schema".into(), w, cx))
    })
    .unwrap();
    crate::query_ui_tests::finished(cx, &q);
    assert_eq!(
        q.read_with(cx, |q, _| q.schema.clone()),
        Some("my schema".into())
    );
    assert_eq!(
        q.read_with(cx, |q, _| q.search_path_for_test()),
        ["my schema"]
    );
    let sql = q.read_with(cx, |q, _| {
        q.messages
            .iter()
            .find_map(|m| m.source.as_ref().map(|_| m.text.to_string()))
    });
    assert!(
        sql.is_some_and(|t| t.contains("SET search_path TO \"my schema\"")),
        "the statement quotes the name"
    );
}

#[gpui_kit::test]
fn the_schema_choice_reaches_a_real_session(cx: &mut TestAppContext) {
    for (var, schema, ask) in [
        ("SAVESLOT_TEST_PG_URL", "pg_catalog", "show search_path"),
        ("SAVESLOT_TEST_CRDB_URL", "pg_catalog", "show search_path"),
        (
            "SAVESLOT_TEST_MYSQL_URL",
            "information_schema",
            "select database()",
        ),
        (
            "SAVESLOT_TEST_MARIADB_URL",
            "information_schema",
            "select database()",
        ),
    ] {
        let Some(c) = crate::ui_tests::connect_main_window(cx, var) else {
            continue;
        };
        let q = crate::query_ui_tests::new_query(cx, c.window, &c.ws, None);
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.set_schema(schema.into(), w, cx))
        })
        .unwrap();
        crate::query_ui_tests::finished(cx, &q);
        set_text(cx, c.window, &q, ask, 0);
        crate::query_ui_tests::run(cx, c.window, &q, crate::query_tab::RunScope::All);
        crate::query_ui_tests::finished(cx, &q);
        let shown = q.read_with(cx, |q, cx| q.first_cell_for_test(cx));
        assert!(
            shown.as_ref().is_some_and(|v| v.contains(schema)),
            "{var}: {shown:?}"
        );
    }
}

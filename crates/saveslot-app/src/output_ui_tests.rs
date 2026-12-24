//! Result tabs and the Output timeline (Phase 11l) on the fake session: pinning, closing,
//! renaming, and click-to-source. They call the tab's methods; the buttons only forward to them.

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

use crate::query_tab::{QueryTab, RunScope};
use crate::query_ui_tests::{fake_main_window, finished, run, set_text};

fn titles(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> Vec<String> {
    q.read_with(cx, |q, _| {
        q.results.iter().map(|r| r.title.to_string()).collect()
    })
}

fn run_text(cx: &mut TestAppContext, w: AnyWindowHandle, q: &Entity<QueryTab>, text: &str) {
    set_text(cx, w, q, text, 0);
    run(cx, w, q, RunScope::All);
    finished(cx, q);
}

#[gpui_kit::test]
fn a_pinned_result_survives_the_next_run_and_an_unpinned_one_does_not(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    run_text(cx, window, &q, "select 1");
    assert_eq!(titles(cx, &q).len(), 1);
    q.update(cx, |q, cx| q.toggle_pin(0, cx));
    run_text(cx, window, &q, "select 2");
    let t = titles(cx, &q);
    assert_eq!(
        t.len(),
        2,
        "the pinned result stays and the new one opens beside it: {t:?}"
    );
    assert_eq!(
        q.read_with(cx, |q, _| q.active),
        Some(1),
        "the new result is shown"
    );
    run_text(cx, window, &q, "select 3");
    assert_eq!(titles(cx, &q).len(), 2, "the unpinned one was replaced");
    // Unpinning makes it go with the next run.
    q.update(cx, |q, cx| q.toggle_pin(0, cx));
    run_text(cx, window, &q, "select 4");
    assert_eq!(titles(cx, &q).len(), 1);
}

#[gpui_kit::test]
fn close_others_keeps_the_chosen_and_the_pinned_results(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    run_text(cx, window, &q, "select 1; select 2; select 3; select 4");
    assert_eq!(titles(cx, &q).len(), 4);
    q.update(cx, |q, cx| q.toggle_pin(0, cx));
    q.update(cx, |q, cx| q.close_other_results(2, cx));
    let t = titles(cx, &q);
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(
        t[0].starts_with("Result 1") && t[1].starts_with("Result 3"),
        "{t:?}"
    );
    assert_eq!(q.read_with(cx, |q, _| q.active), Some(1));
    // An unpinned result closes at once.
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.close_result(1, w, cx))
    })
    .unwrap();
    assert_eq!(titles(cx, &q).len(), 1);
}

#[gpui_kit::test]
fn closing_a_pinned_result_asks_first(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    run_text(cx, window, &q, "select 1");
    q.update(cx, |q, cx| q.toggle_pin(0, cx));
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.close_result(0, w, cx))
    })
    .unwrap();
    assert_eq!(titles(cx, &q).len(), 1, "still there: the question is open");
}

#[gpui_kit::test]
fn a_result_can_be_renamed_and_an_empty_name_is_ignored(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    run_text(cx, window, &q, "select 1");
    q.update(cx, |q, cx| q.rename_result(0, "orders today", cx));
    assert_eq!(titles(cx, &q), ["orders today"]);
    q.update(cx, |q, cx| q.rename_result(0, "", cx));
    assert_eq!(titles(cx, &q), ["orders today"]);
}

#[gpui_kit::test]
fn output_lists_every_statement_across_runs_and_points_back_at_it(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let first = "select 1;\nupdate t set a = 2;\nselect 3";
    run_text(cx, window, &q, first);
    // Click-to-source moves the caret to the statement.
    let source = q.read_with(cx, |q, _| {
        q.messages
            .iter()
            .filter_map(|m| m.source.clone())
            .nth(1)
            .unwrap()
    });
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.jump_to_source(&source, w, cx))
    })
    .unwrap();
    assert_eq!(
        q.read_with(cx, |q, cx| q.editor.read(cx).cursor()),
        first.find("update").unwrap()
    );

    run_text(cx, window, &q, "select 4");
    let entries = q.read_with(cx, |q, _| {
        q.messages
            .iter()
            .filter_map(|m| {
                m.source
                    .as_ref()
                    .map(|s| (m.text.to_string(), s.stmt_start, m.time.len()))
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(
        entries.len(),
        4,
        "three then one, kept across runs: {entries:?}"
    );
    assert_eq!(entries[1].1, first.find("update").unwrap());
    assert!(entries[1].0.contains("update t set a = 2"), "{entries:?}");
    assert!(entries.iter().all(|e| e.2 == 8), "HH:MM:SS");

    q.update(cx, |q, cx| q.clear_output(cx));
    assert!(q.read_with(cx, |q, _| q.messages.is_empty()));
}

#[gpui_kit::test]
fn an_error_entry_jumps_to_the_failing_position(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let text = "select 1;\nerror";
    run_text(cx, window, &q, text);
    let source = q.read_with(cx, |q, _| {
        q.messages
            .iter()
            .rev()
            .find_map(|m| m.source.clone().filter(|s| s.error.is_some()))
    });
    let source = source.expect("the failed statement has an Output entry");
    assert_eq!(source.stmt_start, text.find("error").unwrap());
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.jump_to_source(&source, w, cx))
    })
    .unwrap();
    let caret = q.read_with(cx, |q, cx| q.editor.read(cx).cursor());
    assert!(caret >= text.find("error").unwrap(), "{caret}");
}

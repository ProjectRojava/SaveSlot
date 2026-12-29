//! UI tests of the guided filter bar (issue 17), on SQLite so they always run. What is offered and
//! what a message says is tested in `saveslot-lang`; these prove the wiring.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::table::TableState;
use gpui_kit::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};
use saveslot_core::{
    CellInput, ConnectionProfile, Dir, SqliteOpenMode, SqliteSettings, ValueFilter, ValueOp,
};

use crate::data_tab::DataTab;
use crate::data_ui_tests::{drawn, frame, open_relation_no_wait, val};
use crate::grid::PagedTableDelegate;
use crate::ui_tests::{Connected, wait_for};

type Table = Entity<TableState<PagedTableDelegate>>;

/// A new SQLite file with `sql` run in it. The directory lives as long as the test needs it.
fn sqlite(cx: &mut TestAppContext, sql: &[&str]) -> (Connected, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let profile = ConnectionProfile::sqlite(
        "filter-bar",
        SqliteSettings {
            path: dir.path().join("filter.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let c = crate::ui_tests::connect_profile(cx, profile, None, |_| {});
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    for sql in sql {
        assert!(
            crate::table_dialog_ui_tests::run_sql(cx, &session, sql),
            "{sql}"
        );
    }
    (c, dir)
}

/// `table` of a new SQLite file, open with its rows and the model loaded, the caret in the filter.
fn sqlite_table(
    cx: &mut TestAppContext,
    sql: &[&str],
    table: &str,
) -> (Connected, Entity<DataTab>, Table, tempfile::TempDir) {
    let (c, dir) = sqlite(cx, sql);
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.conns.update(cx, |p, cx| p.load_model(&db, true, cx));
    wait_for(cx, "the table is in the model", |cx| {
        c.conns.read_with(cx, |p, _| {
            p.models
                .get(&db)
                .and_then(|m| m.model.as_ref())
                .is_some_and(|m| {
                    m.schemas
                        .iter()
                        .flat_map(|s| &s.objects)
                        .any(|o| o.meta.name == table)
                })
        })
    });
    let (data, grid) = open_relation_no_wait(cx, &c, "main", table);
    wait_for(cx, "the rows", |cx| val(cx, &grid, 0, 0).is_some());
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
    })
    .unwrap();
    frame(cx, &c);
    (c, data, grid, dir)
}

/// Type into the focused field as a user does, one character at a time.
fn type_text(cx: &mut TestAppContext, c: &Connected, text: &str) {
    for ch in text.chars() {
        cx.simulate_input(c.window, &ch.to_string());
        cx.run_until_parked();
    }
}

fn press(cx: &mut TestAppContext, c: &Connected, keys: &str) {
    cx.simulate_keystrokes(c.window, keys);
    cx.run_until_parked();
}

fn text(cx: &mut TestAppContext, data: &Entity<DataTab>) -> String {
    data.read_with(cx, |d, cx| d.filter_text_for_test(cx))
}

#[gpui_kit::test]
fn choosing_an_operator_writes_it_and_enter_applies_a_finished_filter(cx: &mut TestAppContext) {
    let (c, data, grid, _dir) = sqlite_table(
        cx,
        &[
            "CREATE TABLE phase12_ops (id INTEGER PRIMARY KEY, name TEXT)",
            "INSERT INTO phase12_ops VALUES (1, 'ada'), (2, 'bob')",
        ],
        "phase12_ops",
    );
    type_text(cx, &c, "id ");
    press(cx, &c, "enter");
    assert_eq!(text(cx, &data), "id = ");
    let recent = data.read_with(cx, |d, _| d.recent_filters_for_test().to_vec());
    assert!(recent.is_empty(), "nothing was applied: {recent:?}");
    // After a finished condition the menu is closed, so Enter applies.
    type_text(cx, &c, "2 ");
    press(cx, &c, "enter");
    wait_for(cx, "only row 2", |cx| {
        val(cx, &grid, 0, 0) == Some(Some("2".into())) && val(cx, &grid, 1, 0).is_none()
    });
}

#[gpui_kit::test]
fn enter_applies_a_finished_filter_with_no_space_after_it(cx: &mut TestAppContext) {
    let (c, _data, grid, _dir) = sqlite_table(
        cx,
        &[
            "CREATE TABLE phase12_enter (id INTEGER PRIMARY KEY, name TEXT, active BOOLEAN)",
            "INSERT INTO phase12_enter VALUES (1, 'ada', 0), (2, NULL, 1)",
        ],
        "phase12_enter",
    );
    for filter in ["name IS NULL", "active", "active = true"] {
        type_text(cx, &c, filter);
        press(cx, &c, "enter");
        settled(cx, &grid, Some(filter));
        press(cx, &c, "secondary-a backspace");
    }
}

#[gpui_kit::test]
fn applying_a_filter_shows_the_problem_at_its_end(cx: &mut TestAppContext) {
    let (c, data, grid, _dir) = sqlite_table(
        cx,
        &[
            "CREATE TABLE phase12_hint (id INTEGER PRIMARY KEY, name TEXT)",
            "INSERT INTO phase12_hint VALUES (1, 'ada')",
        ],
        "phase12_hint",
    );
    let problem =
        |cx: &mut TestAppContext| data.read_with(cx, |d, cx| d.filter_suggestions_for_test(cx).1);
    type_text(cx, &c, "name = bob");
    assert_eq!(problem(cx), None, "the word may be unfinished");
    press(cx, &c, "enter");
    wait_for(cx, "the server refuses it", |cx| {
        grid.read_with(cx, |t, _| t.delegate().error.is_some())
    });
    assert_eq!(
        problem(cx).as_deref(),
        Some("There is no column bob. For text, use single quotes: 'bob'.")
    );
    assert_eq!(text(cx, &data), "name = bob");
    assert_eq!(val(cx, &grid, 0, 0), Some(Some("1".into())), "rows stay");
    // Typing on makes the word unfinished again.
    type_text(cx, &c, "b");
    assert_eq!(problem(cx), None);
}

#[gpui_kit::test]
fn the_placeholder_is_an_example_from_the_table(cx: &mut TestAppContext) {
    // The model is not loaded: the example comes from the grid's own columns.
    let (c, _dir) = sqlite(
        cx,
        &["CREATE TABLE phase12_example (name TEXT, id INTEGER PRIMARY KEY)"],
    );
    let (data, _) = open_relation_no_wait(cx, &c, "main", "phase12_example");
    assert_eq!(
        data.read_with(cx, |d, cx| d.filter_placeholder_for_test(cx)),
        "Example: id = 101  (Enter to apply, Esc to revert)"
    );
}

#[gpui_kit::test]
fn a_refused_filter_leaves_nothing_loading(cx: &mut TestAppContext) {
    let (c, _data, grid, _dir) = sqlite_table(
        cx,
        &[
            "CREATE TABLE phase12_refused (id INTEGER PRIMARY KEY, name TEXT)",
            "INSERT INTO phase12_refused VALUES (1, 'ada')",
        ],
        "phase12_refused",
    );
    type_text(cx, &c, "name = bob");
    press(cx, &c, "enter");
    wait_for(cx, "the server refuses it", |cx| {
        grid.read_with(cx, |t, _| t.delegate().error.is_some())
    });
    grid.read_with(cx, |t, _| {
        assert_eq!(t.delegate().status().fetching, 0, "the footer says so");
        assert!(!t.delegate().is_loading());
    });
}

const CLEAR: &str = "clear-filter";

fn clear_table(cx: &mut TestAppContext) -> (Connected, Entity<DataTab>, Table, tempfile::TempDir) {
    sqlite_table(
        cx,
        &[
            "CREATE TABLE phase12_clear (id INTEGER PRIMARY KEY, name TEXT)",
            "INSERT INTO phase12_clear VALUES (1, 'ada'), (2, 'bob'), (3, 'cyd')",
        ],
        "phase12_clear",
    )
}

fn clear(cx: &mut TestAppContext, c: &Connected, data: &Entity<DataTab>) {
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.clear_filter_for_test(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
}

fn settled(cx: &mut TestAppContext, grid: &Table, filter: Option<&str>) {
    wait_for(cx, "the rows of the filter", |cx| {
        grid.read_with(cx, |t, _| {
            t.delegate().filter.as_deref() == filter && !t.delegate().is_loading()
        })
    });
}

#[gpui_kit::test]
fn clearing_shows_every_row_and_keeps_the_sort_and_chips(cx: &mut TestAppContext) {
    let (c, data, grid, _dir) = clear_table(cx);
    let chip = ValueFilter {
        column: "id".into(),
        type_name: "INTEGER".into(),
        op: ValueOp::Gt,
        values: vec!["1".into()],
    };
    let order = vec![("id".to_owned(), Dir::Desc)];
    grid.update(cx, |t, cx| t.delegate_mut().reload(None, order.clone(), cx));
    settled(cx, &grid, None);
    grid.update(cx, |t, cx| {
        t.delegate_mut().set_value_filters(vec![chip.clone()], cx)
    });
    settled(cx, &grid, None);
    type_text(cx, &c, "id = 2 ");
    press(cx, &c, "enter");
    settled(cx, &grid, Some("id = 2"));
    cx.update_window(c.window, |_, w, cx| w.blur(cx)).unwrap();
    clear(cx, &c, &data);
    settled(cx, &grid, None);
    assert_eq!(text(cx, &data), "");
    assert_eq!(val(cx, &grid, 0, 0), Some(Some("3".into())));
    assert_eq!(val(cx, &grid, 1, 0), Some(Some("2".into())));
    assert_eq!(val(cx, &grid, 2, 0), None, "the chip still hides row 1");
    grid.read_with(cx, |t, _| {
        assert_eq!(t.delegate().order, order);
        assert_eq!(t.delegate().value_filters, [chip]);
    });
    // The caret is back in the bar.
    type_text(cx, &c, "n");
    assert_eq!(text(cx, &data), "n");
}

#[gpui_kit::test]
fn clearing_text_that_was_never_applied_does_not_reload(cx: &mut TestAppContext) {
    let (c, data, grid, _dir) = clear_table(cx);
    type_text(cx, &c, "nope = 2 ");
    assert_eq!(
        data.update(cx, |d, cx| d.filter_squiggles_for_test(cx)),
        1,
        "the unknown column is underlined"
    );
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.clear_filter_for_test(w, cx))
    })
    .unwrap();
    assert!(!grid.read_with(cx, |t, _| t.delegate().is_loading()));
    assert_eq!(text(cx, &data), "");
    assert_eq!(data.update(cx, |d, cx| d.filter_squiggles_for_test(cx)), 0);
}

#[gpui_kit::test]
fn clearing_with_pending_changes_asks_first(cx: &mut TestAppContext) {
    let (c, data, grid, _dir) = clear_table(cx);
    type_text(cx, &c, "id = 2 ");
    press(cx, &c, "enter");
    settled(cx, &grid, Some("id = 2"));
    grid.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("x".into()))
            .unwrap()
    });
    clear(cx, &c, &data);
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    assert_eq!(text(cx, &data), "id = 2 ", "the bar is untouched");
    grid.read_with(cx, |t, _| {
        assert_eq!(t.delegate().filter.as_deref(), Some("id = 2"));
        assert_eq!(t.delegate().pending_count(), 1);
    });
}

#[gpui_kit::test]
fn the_clear_button_shows_only_when_there_is_something_to_clear(cx: &mut TestAppContext) {
    let (c, data, grid, _dir) = clear_table(cx);
    assert!(drawn(cx, &c, CLEAR).is_none());
    type_text(cx, &c, "id = 2 ");
    frame(cx, &c);
    let button = drawn(cx, &c, CLEAR).expect("text can be cleared");
    press(cx, &c, "enter");
    settled(cx, &grid, Some("id = 2"));
    VisualTestContext::from_window(c.window, cx)
        .simulate_click(button.center(), Modifiers::default());
    settled(cx, &grid, None);
    assert_eq!(text(cx, &data), "");
    frame(cx, &c);
    assert!(drawn(cx, &c, CLEAR).is_none());
}

#[gpui_kit::test]
fn typing_in_the_sort_field_with_a_cell_selected_stays_in_the_field(cx: &mut TestAppContext) {
    let (c, data, grid, _dir) = sqlite_table(
        cx,
        &[
            "CREATE TABLE phase18_sort (id INTEGER PRIMARY KEY, name TEXT)",
            "INSERT INTO phase18_sort VALUES (1, 'a'), (2, 'b')",
        ],
        "phase18_sort",
    );
    grid.update(cx, |t, cx| {
        t.delegate_mut().select_cell(0, 1, false);
        cx.notify();
    });
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.focus_order_for_test(w, cx))
    })
    .unwrap();
    frame(cx, &c);

    type_text(cx, &c, "id desc");

    let order = data.read_with(cx, |d, cx| d.order_text_for_test(cx));
    let editing = grid.read_with(cx, |t, _| t.delegate().editing_cell());
    assert_eq!((order.as_str(), editing), ("id desc", None));
}

#[gpui_kit::test]
fn typing_on_a_selected_cell_still_starts_an_edit(cx: &mut TestAppContext) {
    let (c, _data, grid, _dir) = sqlite_table(
        cx,
        &[
            "CREATE TABLE phase18_type (id INTEGER PRIMARY KEY, name TEXT)",
            "INSERT INTO phase18_type VALUES (1, 'a')",
        ],
        "phase18_type",
    );
    cx.update_window(c.window, |_, w, cx| {
        grid.update(cx, |t, cx| {
            t.delegate_mut().select_cell(0, 1, false);
            cx.notify();
        });
        gpui_kit::Focusable::focus_handle(grid.read(cx), cx).focus(w, cx);
    })
    .unwrap();
    frame(cx, &c);

    press(cx, &c, "x");

    let editing = grid.read_with(cx, |t, _| t.delegate().editing_cell());
    assert_eq!(editing, Some((0, 1)));
}

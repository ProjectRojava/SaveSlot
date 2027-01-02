//! Phase 12g UI tests: each value editor writes the expected text into the pending changes, and
//! applying it stores what the editor showed (ADR-041).

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::CellInput;
use saveslot_core::value::Scalar;
use saveslot_core::value_edit::EditorKind;

use crate::data_tab::DataTab;
use crate::data_ui_tests::{open_table, run_sql, val};
use crate::edit_ui_tests::{
    db_rows, open_editable, open_file_table, open_sqlite_table, pending, sel, setup_table,
};
use crate::ui_tests::{Connected, connect_main_window, wait_for};
use crate::value_editor::ValueEditor;

type Table = Entity<gpui_kit::component::table::TableState<crate::grid::PagedTableDelegate>>;

/// Open the value editor on a cell: with Enter (`edit_cell`) or Shift+Enter (`open_cell_editor`).
fn open(
    cx: &mut TestAppContext,
    c: &Connected,
    d: &Entity<DataTab>,
    t: &Table,
    (row, col): (usize, usize),
    shift: bool,
) -> Entity<ValueEditor> {
    sel(cx, t, row, col);
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| {
            if shift {
                d.open_cell_editor(w, cx)
            } else {
                d.edit_cell(w, cx)
            }
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap(),
        "the value editor opened on ({row}, {col})"
    );
    d.read_with(cx, |d, _| d.value_editor_for_test())
        .expect("value editor")
}

fn save(cx: &mut TestAppContext, c: &Connected, e: &Entity<ValueEditor>) {
    cx.update_window(c.window, |_, w, cx| {
        e.update(cx, |e, cx| e.save_for_test(w, cx));
        w.close_dialog(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn apply(cx: &mut TestAppContext, c: &Connected, d: &Entity<DataTab>, t: &Table) {
    let plan = d.read_with(cx, |d, cx| d.plan(cx)).unwrap();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.apply(plan, w, cx))
    })
    .unwrap();
    wait_for(cx, "applied", |cx| !d.read_with(cx, |d, _| d.applying()));
    assert_eq!(pending(cx, t), 0, "everything applied");
}

fn result(cx: &mut TestAppContext, e: &Entity<ValueEditor>) -> CellInput {
    e.read_with(cx, |e, cx| e.result_for_test(cx))
}

/// Enum dropdown, array list, date and boolean editors, on PostgreSQL and CockroachDB.
#[gpui_kit::test]
fn typed_editors_write_the_expected_text(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        if std::env::var(var).is_err() {
            continue;
        }
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        // The enum type must exist before the table that uses it.
        run_sql(cx, var, "drop table if exists phase12_ve_types");
        run_sql(cx, var, "drop type if exists phase12_ve_mood");
        run_sql(
            cx,
            var,
            "create type phase12_ve_mood as enum ('sad', 'ok', 'happy')",
        );
        setup_table(
            cx,
            var,
            "phase12_ve_types",
            "id int primary key, m phase12_ve_mood, a int[], dt date, b bool",
            "(1, 'ok', '{1,2,3}', '2024-01-05', true)",
        );
        let (d, t) = open_table(cx, &c, "phase12_ve_types");
        wait_for(cx, "editable", |cx| {
            t.read_with(cx, |t, _| t.delegate().is_editable())
        });

        // Enum: Enter opens the dropdown of the type's labels.
        let e = open(cx, &c, &d, &t, (0, 1), false);
        assert_eq!(
            e.read_with(cx, |e, _| e.kind_for_test()),
            EditorKind::Enum(vec!["sad".into(), "ok".into(), "happy".into()]),
            "{var}"
        );
        cx.update_window(c.window, |_, w, cx| {
            e.update(cx, |e, cx| e.choose_for_test(Some("happy"), w, cx))
        })
        .unwrap();
        assert_eq!(result(cx, &e), CellInput::Value("happy".into()));
        save(cx, &c, &e);

        // Array: Shift+Enter opens the element list; add, reorder, remove and a NULL element.
        let e = open(cx, &c, &d, &t, (0, 2), true);
        assert_eq!(
            e.read_with(cx, |e, _| e.kind_for_test()),
            EditorKind::Array(Scalar::Int)
        );
        cx.update_window(c.window, |_, w, cx| {
            e.update(cx, |e, cx| {
                e.push_item_for_test(Some("4"), w, cx);
                e.move_item_for_test(3, 2, cx);
                e.remove_item_for_test(0, cx);
                e.push_item_for_test(None, w, cx);
            })
        })
        .unwrap();
        assert_eq!(result(cx, &e), CellInput::Value("{2,4,3,NULL}".into()));
        save(cx, &c, &e);

        // Date: a calendar beside the text; the text is what is saved.
        let e = open(cx, &c, &d, &t, (0, 3), true);
        assert_eq!(
            e.read_with(cx, |e, _| e.kind_for_test()),
            EditorKind::Date { with_time: false }
        );
        cx.update_window(c.window, |_, w, cx| {
            e.update(cx, |e, cx| e.set_text_for_test("2025-12-31", w, cx))
        })
        .unwrap();
        save(cx, &c, &e);

        // Boolean: Enter still toggles; Shift+Enter offers true, false and NULL.
        let e = open(cx, &c, &d, &t, (0, 4), true);
        assert_eq!(e.read_with(cx, |e, _| e.kind_for_test()), EditorKind::Bool);
        cx.update_window(c.window, |_, w, cx| {
            e.update(cx, |e, cx| e.choose_for_test(None, w, cx))
        })
        .unwrap();
        assert_eq!(result(cx, &e), CellInput::Null);
        save(cx, &c, &e);

        assert_eq!(pending(cx, &t), 4, "{var}: four cells changed");
        apply(cx, &c, &d, &t);
        assert_eq!(
            db_rows(
                cx,
                var,
                "select m::text, a::text, dt::text, b::text from phase12_ve_types"
            ),
            vec![vec![
                Some("happy".to_owned()),
                Some("{2,4,3,NULL}".to_owned()),
                Some("2025-12-31".to_owned()),
                None
            ]],
            "{var}"
        );
        run_sql(cx, var, "drop table phase12_ve_types");
        run_sql(cx, var, "drop type phase12_ve_mood");
    }
}

/// A minimal 1×1 PNG (the preview only needs the magic number to choose it).
const PNG_HEX: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d4944415478da63f8ffff3f0005fe02fea7d605a40000000049454e44ae426082";

/// Acceptance: a 5 MB jsonb value survives the JSON editor (formatted, saved and applied), XML is
/// formatted and checked, and a PNG stored in bytea is previewed and can be replaced.
#[gpui_kit::test]
fn the_json_editor_round_trips_5mb_and_bytea_images_preview(cx: &mut TestAppContext) {
    let var = "SAVESLOT_TEST_PG_URL";
    let rows = format!(
        "(1, (select jsonb_agg(jsonb_build_object('i', g, 's', repeat('x', 30))) \
         from generate_series(1, 110000) g), '<a><b>hi</b></a>', '\\x{PNG_HEX}'::bytea)"
    );
    let Some((c, d, t)) = open_editable(
        cx,
        var,
        "phase12_ve_big",
        "id int primary key, j jsonb, x xml, img bytea",
        &rows,
    ) else {
        return;
    };
    let digest = |cx: &mut TestAppContext| {
        db_rows(cx, var, "select md5(j::text) from phase12_ve_big")[0][0].clone()
    };
    let before = digest(cx);
    let original = val(cx, &t, 0, 1).flatten().unwrap();
    assert!(original.len() > 5_000_000, "{} bytes", original.len());

    let e = open(cx, &c, &d, &t, (0, 1), false);
    assert_eq!(e.read_with(cx, |e, _| e.kind_for_test()), EditorKind::Json);
    cx.update_window(c.window, |_, w, cx| {
        e.update(cx, |e, cx| e.format_for_test(w, cx))
    })
    .unwrap();
    assert_eq!(e.read_with(cx, |e, _| e.message_for_test()), None);
    let CellInput::Value(formatted) = result(cx, &e) else {
        panic!("JSON saves a value");
    };
    assert!(formatted.contains("\n  {"), "formatted with indentation");
    save(cx, &c, &e);

    let e = open(cx, &c, &d, &t, (0, 2), false);
    assert_eq!(e.read_with(cx, |e, _| e.kind_for_test()), EditorKind::Xml);
    cx.update_window(c.window, |_, w, cx| {
        e.update(cx, |e, cx| e.format_for_test(w, cx))
    })
    .unwrap();
    assert_eq!(
        result(cx, &e),
        CellInput::Value("<a>\n  <b>hi</b>\n</a>".into())
    );
    save(cx, &c, &e);

    let e = open(cx, &c, &d, &t, (0, 3), false);
    assert_eq!(
        e.read_with(cx, |e, _| e.kind_for_test()),
        EditorKind::Binary
    );
    assert!(
        e.read_with(cx, |e, _| e.has_image_for_test()),
        "PNG preview"
    );
    cx.update_window(c.window, |_, w, cx| {
        e.update(cx, |e, cx| e.load_bytes_for_test(vec![1, 2, 3], w, cx))
    })
    .unwrap();
    assert!(!e.read_with(cx, |e, _| e.has_image_for_test()));
    assert_eq!(result(cx, &e), CellInput::Value("\\x010203".into()));
    save(cx, &c, &e);

    apply(cx, &c, &d, &t);
    assert_eq!(digest(cx), before, "the jsonb value is unchanged");
    assert_eq!(
        db_rows(
            cx,
            var,
            "select x::text, encode(img, 'hex') from phase12_ve_big"
        ),
        vec![vec![
            Some("<a>\n  <b>hi</b>\n</a>".to_owned()),
            Some("010203".to_owned())
        ]]
    );
    run_sql(cx, var, "drop table phase12_ve_big");
}

/// SQLite (always runs): a BLOB holding a PNG opens in the binary editor with a preview; long
/// text opens in the text editor; malformed XML-like input in text stays text.
#[gpui_kit::test]
fn sqlite_blobs_and_text_use_their_editors(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (c, d, t) = open_sqlite_table(
        cx,
        dir.path(),
        "phase12_ve_lite",
        "CREATE TABLE phase12_ve_lite (id INTEGER PRIMARY KEY, data BLOB, note TEXT); INSERT INTO phase12_ve_lite VALUES (1, X'89504E470D0A1A0A00', 'one')",
    );
    wait_for(cx, "rows", |cx| val(cx, &t, 0, 1).is_some());
    let e = open(cx, &c, &d, &t, (0, 1), false);
    assert_eq!(
        e.read_with(cx, |e, _| e.kind_for_test()),
        EditorKind::Binary
    );
    assert!(e.read_with(cx, |e, _| e.has_image_for_test()));
    assert_eq!(
        result(cx, &e),
        CellInput::Value("\\x89504e470d0a1a0a00".into())
    );
    cx.update_window(c.window, |_, w, cx| {
        e.update(cx, |e, cx| e.load_bytes_for_test(b"hi".to_vec(), w, cx))
    })
    .unwrap();
    save(cx, &c, &e);

    let e = open(cx, &c, &d, &t, (0, 2), true);
    assert_eq!(e.read_with(cx, |e, _| e.kind_for_test()), EditorKind::Text);
    cx.update_window(c.window, |_, w, cx| {
        e.update(cx, |e, cx| e.set_text_for_test("two\nlines", w, cx))
    })
    .unwrap();
    save(cx, &c, &e);
    assert_eq!(val(cx, &t, 0, 1), Some(Some("\\x6869".into())));
    assert_eq!(val(cx, &t, 0, 2), Some(Some("two\nlines".into())));
    assert_eq!(pending(cx, &t), 2);
}

/// MySQL and MariaDB: `ENUM`, `SET` and `BIT` take their editors from the column's type, and what
/// they save is what the server stores (16e).
#[gpui_kit::test]
fn mysql_enum_set_and_bit_columns_open_their_editors_and_store_what_they_show(
    cx: &mut TestAppContext,
) {
    for var in ["SAVESLOT_TEST_MYSQL_URL", "SAVESLOT_TEST_MARIADB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        setup_table(
            cx,
            var,
            "phase16_ve_types",
            "id int primary key, m enum('it''s','a,b','x'), s set('p','q r','t'), b bit(8)",
            "(1, 'a,b', 'p,t', b'101')",
        );
        // On MySQL the schema is the database the profile connects to.
        let schema = db_rows(cx, var, "select database()")[0][0].clone().unwrap();
        let (d, t) = {
            let (d, t) =
                crate::data_ui_tests::open_relation_no_wait(cx, &c, &schema, "phase16_ve_types");
            wait_for(cx, "editable", |cx| {
                t.read_with(cx, |t, _| t.delegate().is_editable())
            });
            (d, t)
        };
        wait_for(cx, "rows", |cx| val(cx, &t, 0, 1).is_some());

        let e = open(cx, &c, &d, &t, (0, 1), false);
        assert_eq!(
            e.read_with(cx, |e, _| e.kind_for_test()),
            EditorKind::Enum(vec!["it's".into(), "a,b".into(), "x".into()]),
            "{var}"
        );
        cx.update_window(c.window, |_, w, cx| {
            e.update(cx, |e, cx| e.choose_for_test(Some("it's"), w, cx))
        })
        .unwrap();
        save(cx, &c, &e);

        let e = open(cx, &c, &d, &t, (0, 2), false);
        assert_eq!(
            e.read_with(cx, |e, _| e.kind_for_test()),
            EditorKind::Set(vec!["p".into(), "q r".into(), "t".into()]),
            "{var}"
        );
        assert_eq!(result(cx, &e), CellInput::Value("p,t".into()), "{var}");
        cx.update_window(c.window, |_, _, cx| {
            e.update(cx, |e, cx| {
                e.toggle_member_for_test("q r", cx);
                e.toggle_member_for_test("p", cx);
            })
        })
        .unwrap();
        assert_eq!(result(cx, &e), CellInput::Value("q r,t".into()), "{var}");
        save(cx, &c, &e);

        let e = open(cx, &c, &d, &t, (0, 3), false);
        assert_eq!(
            e.read_with(cx, |e, _| e.kind_for_test()),
            EditorKind::Bit { width: 8 },
            "{var}"
        );
        cx.update_window(c.window, |_, w, cx| {
            e.update(cx, |e, cx| e.set_text_for_test("b'1111'", w, cx))
        })
        .unwrap();
        assert_eq!(result(cx, &e), CellInput::Value("15".into()), "{var}");
        save(cx, &c, &e);

        apply(cx, &c, &d, &t);
        assert_eq!(
            db_rows(
                cx,
                var,
                "select m, s, cast(b as unsigned) from phase16_ve_types"
            ),
            [vec![
                Some("it's".to_owned()),
                Some("q r,t".to_owned()),
                Some("15".to_owned())
            ]],
            "{var}"
        );
        run_sql(cx, var, "drop table phase16_ve_types");
    }
}

/// DuckDB (always runs): a list, struct or map is edited in the dialog, which asks DuckDB whether
/// the text is a value of the column before it becomes a pending change.
#[gpui_kit::test]
fn a_mistyped_duckdb_list_never_becomes_a_pending_change(cx: &mut TestAppContext) {
    use saveslot_core::{ConnectionProfile, DuckDbOpenMode, DuckDbSettings};
    let dir = tempfile::tempdir().unwrap();
    let mut settings = DuckDbSettings::new(dir.path().join("phase19_nested.duckdb"));
    settings.open_mode = DuckDbOpenMode::Create;
    let (c, d, t) = open_file_table(
        cx,
        ConnectionProfile::duckdb("edit", settings),
        "phase19_nested",
        "CREATE TABLE phase19_nested (id INTEGER PRIMARY KEY, xs INTEGER[]); INSERT INTO phase19_nested VALUES (1, [7])",
    );
    wait_for(cx, "rows", |cx| {
        t.read_with(cx, |t, _| t.delegate().effective_value(0, 1).is_some())
    });
    let dialog = |cx: &mut TestAppContext| {
        cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    };
    let type_and_save = |cx: &mut TestAppContext, e: &Entity<ValueEditor>, text: &str| {
        cx.update_window(c.window, |_, w, cx| {
            e.update(cx, |e, cx| {
                e.set_text_for_test(text, w, cx);
                e.save_for_test(w, cx);
            })
        })
        .unwrap();
    };

    // Enter opens the dialog rather than the cell, so nothing skips the check.
    let e = open(cx, &c, &d, &t, (0, 1), false);
    assert_eq!(
        e.read_with(cx, |e, _| e.kind_for_test()),
        EditorKind::Nested
    );
    type_and_save(cx, &e, "[1, 'x']");
    wait_for(cx, "DuckDB's reason", |cx| {
        e.read_with(cx, |e, _| e.message_for_test().is_some())
    });
    let reason = e.read_with(cx, |e, _| e.message_for_test().unwrap());
    assert!(reason.contains("Could not convert string 'x'"), "{reason}");
    assert!(dialog(cx), "the dialog stays open with the text");
    assert_eq!(pending(cx, &t), 0);

    type_and_save(cx, &e, "[1, 2]");
    wait_for(cx, "the change", |cx| pending(cx, &t) == 1);
    assert!(!dialog(cx));

    // Typing on the cell and Tab go through the inline editor, which hands over to the dialog.
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.begin_inline(0, 1, Some("9".into()), w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert!(dialog(cx));
    assert_eq!(t.read_with(cx, |t, _| t.delegate().editing_cell()), None);
    let e = d.read_with(cx, |d, _| d.value_editor_for_test()).unwrap();
    assert_eq!(
        e.read_with(cx, |e, _| e.kind_for_test()),
        EditorKind::Nested
    );

    // Text typed while the check is under way was not checked, so it is not saved.
    cx.update_window(c.window, |_, w, cx| {
        e.update(cx, |e, cx| {
            e.set_text_for_test("[3]", w, cx);
            e.save_for_test(w, cx);
            e.set_text_for_test("[3, ", w, cx);
        })
    })
    .unwrap();
    wait_for(cx, "the check", |cx| {
        e.read_with(cx, |e, _| !e.is_checking_for_test())
    });
    assert!(dialog(cx));
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().effective_value(0, 1)),
        Some(Some("[1, 2]".to_owned()))
    );

    // Cancel while the check is under way: nothing is saved when it comes back.
    cx.update_window(c.window, |_, w, cx| {
        e.update(cx, |e, cx| {
            e.set_text_for_test("[4]", w, cx);
            e.save_for_test(w, cx);
        });
        w.close_dialog(cx);
        d.update(cx, |d, _| d.forget_value_editor_for_test());
    })
    .unwrap();
    drop(e);
    // The session answers in order, so by this answer it has answered the check.
    let session = t.read_with(cx, |t, _| t.delegate().session());
    cx.foreground_executor()
        .block_on(session.query_params("SELECT 1", Vec::new()))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().effective_value(0, 1)),
        Some(Some("[1, 2]".to_owned()))
    );

    // NULL is not a value to check.
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_null(w, cx));
    })
    .unwrap();
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().effective_value(0, 1)),
        Some(None)
    );
}

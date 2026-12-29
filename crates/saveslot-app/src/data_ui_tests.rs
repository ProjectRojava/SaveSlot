//! Phase 3 UI tests: the data grid on GPUI's test harness against real PG / CRDB servers.

use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::table::{TableDelegate as _, TableEvent, TableState};
use gpui_kit::{
    AppContext as _, Bounds, Entity, Focusable as _, Modifiers, Pixels, TestAppContext,
    VisualTestContext,
};
use saveslot_core::{
    CellInput, ConnectionProfile, CoreError, Dir, RelationKind, RelationRef, Secret, TlsMode,
    VirtualForeignKey, VirtualSchema,
};
use saveslot_pg::SessionHandle;

use crate::data_tab::DataTab;
use crate::grid::PagedTableDelegate;
use crate::state::AppState;
use crate::tabs::SubView;
use crate::ui_tests::{Connected, connect_main_window, wait_for};
use saveslot_core::extract::CopyAs;

type Table = Entity<TableState<PagedTableDelegate>>;

pub(crate) fn open_table(
    cx: &mut TestAppContext,
    c: &Connected,
    name: &str,
) -> (Entity<DataTab>, Table) {
    let (data, table) = open_table_no_wait(cx, c, name);
    wait_for(cx, "first page", |cx| {
        table.read_with(cx, |t, _| t.delegate().raw_value(0, 0).is_some())
    });
    (data, table)
}

/// Open a table and wait for the grid to exist (not for any rows: the table may be empty).
pub(crate) fn open_table_no_wait(
    cx: &mut TestAppContext,
    c: &Connected,
    name: &str,
) -> (Entity<DataTab>, Table) {
    open_relation_no_wait(cx, c, "public", name)
}

/// As `open_table_no_wait`, in any schema (SQLite's is `main`).
pub(crate) fn open_relation_no_wait(
    cx: &mut TestAppContext,
    c: &Connected,
    schema: &str,
    name: &str,
) -> (Entity<DataTab>, Table) {
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    let target = RelationRef {
        database: db,
        schema: schema.into(),
        name: name.into(),
        kind: RelationKind::Table,
    };
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.open_relation(target, SubView::Data, w, cx))
    })
    .unwrap();
    let data = c.ws.read_with(cx, |w, cx| {
        w.tabs
            .last()
            .unwrap()
            .table_view()
            .unwrap()
            .read(cx)
            .data
            .clone()
    });
    wait_for(cx, "table ready", |cx| {
        data.read_with(cx, |d, _| {
            assert_eq!(d.failure_for_test(), None, "{name} did not open");
            d.is_ready()
        })
    });
    let table = data.read_with(cx, |d, _| d.table_for_test().unwrap());
    (data, table)
}

/// Scroll like a user: move the real table and render frames so it reports its visible rows.
fn scroll_to(cx: &mut TestAppContext, c: &Connected, table: &Table, row: usize) {
    use gpui_kit::test::TestWindowExt as _;
    table.update(cx, |t, cx| t.scroll_to_row(row, cx));
    cx.update_window(c.window, |_, w, cx| w.render_frame(cx))
        .unwrap();
}

pub(crate) fn frame(cx: &mut TestAppContext, c: &Connected) {
    use gpui_kit::test::TestWindowExt as _;
    cx.update_window(c.window, |_, w, cx| w.render_frame(cx))
        .unwrap();
}

pub(crate) fn val(
    cx: &mut TestAppContext,
    t: &Table,
    r: usize,
    c: usize,
) -> Option<Option<String>> {
    t.read_with(cx, |t, _| t.delegate().raw_value(r, c))
}

pub(crate) fn run_sql(cx: &mut TestAppContext, var: &str, sql: &str) {
    let (p, pw) = crate::ui_tests::profile_from(var).unwrap();
    let sql = sql.to_owned();
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let rt2 = rt.clone();
    rt.spawn(async move {
        let s = SessionHandle::connect(&rt2, &p, pw).await.unwrap();
        s.query(&sql, 1).await.unwrap();
        let _ = tx.send(());
    });
    wait_for(cx, "setup SQL", |_| rx.try_recv().is_ok());
}

#[gpui_kit::test]
fn opening_a_big_table_shows_the_first_page_and_an_estimate(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let (_data, table) = open_table(cx, &c, "big");
        assert_eq!(val(cx, &table, 0, 0), Some(Some("1".into())));
        assert_eq!(val(cx, &table, 499, 0), Some(Some("500".into())));
        // Row 500 is on the (prefetched) second page; deeper rows are not loaded yet.
        assert!(val(cx, &table, 900_000, 0).is_none());
        let st = table.read_with(cx, |t, _| t.delegate().status());
        assert!(
            st.rows_label_for_test().starts_with('≈') || st.rows_label_for_test().ends_with("rows"),
            "{}",
            st.rows_label_for_test()
        );
        assert!(st.elapsed.is_some());
        assert!(
            matches!(
                st.total,
                crate::grid::TotalRows::Estimate(_) | crate::grid::TotalRows::Exact(_)
            ),
            "{:?}",
            st.total
        );
        assert!(st.loaded >= 500, "the first page is held: {}", st.loaded);
        // The prefetched second page may still be on its way; then nothing is in flight.
        wait_for(cx, "prefetch", |cx| {
            table.read_with(cx, |t, _| t.delegate().status().fetching == 0)
        });
        // NULL vs empty string stay distinct in the raw/display data.
        let d = table.read_with(cx, |t, _| t.delegate().raw_value(9, 1));
        assert_eq!(d, Some(None), "row 10 has a NULL email");
        // A new sort asks for a first page: the status line counts it until it arrives.
        table.update(cx, |t, cx| {
            t.delegate_mut()
                .reload(None, vec![("id".into(), saveslot_core::Dir::Desc)], cx)
        });
        let st = table.read_with(cx, |t, _| t.delegate().status());
        assert_eq!(st.fetching, 500, "one page of rows is being fetched");
        wait_for(cx, "sorted", |cx| {
            table.read_with(cx, |t, _| t.delegate().status().fetching == 0)
        });
    }
}

/// Scroll to `row` and wait until it shows `big`'s id for that row (ids are 1..=1,000,000 in order).
fn scroll_and_check(cx: &mut TestAppContext, c: &Connected, table: &Table, row: usize) {
    scroll_to(cx, c, table, row);
    wait_for(cx, "row after scrolling", |cx| {
        frame(cx, c);
        val(cx, table, row, 0).is_some()
    });
    assert_eq!(val(cx, table, row, 0), Some(Some((row + 1).to_string())));
}

#[gpui_kit::test]
fn scrolling_seeks_by_key_and_a_far_jump_uses_offset_once_and_is_marked_approximate(
    cx: &mut TestAppContext,
) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let (_data, table) = open_table(cx, &c, "big");
        let offsets = |cx: &mut TestAppContext| {
            table.read_with(cx, |t, _| t.delegate().offset_fetches_for_test())
        };
        let approx = |cx: &mut TestAppContext| {
            table.read_with(cx, |t, _| t.delegate().status().approximate_position)
        };
        for row in (500..5_000).step_by(500) {
            scroll_and_check(cx, &c, &table, row);
        }
        assert_eq!(
            offsets(cx),
            0,
            "{var}: adjacent pages seek from the previous page's key"
        );
        assert!(
            !approx(cx),
            "{var}: positions reached from the top are exact"
        );

        // A far jump lands with one OFFSET read; its prefetched neighbours seek from it...
        scroll_and_check(cx, &c, &table, 500_000);
        let landed = offsets(cx);
        assert_eq!(landed, 1, "{var}: OFFSET reads for one jump");
        assert!(
            approx(cx),
            "{var}: a far jump marks the position as approximate"
        );
        // ...then paging on from there, forwards and backwards, seeks by key again.
        for row in [500_500, 501_000, 501_500, 499_000, 498_500, 498_000] {
            scroll_and_check(cx, &c, &table, row);
        }
        assert_eq!(
            offsets(cx),
            landed,
            "{var}: paging around the landing used keys"
        );
        assert!(
            approx(cx),
            "{var}: pages reached by key from the landing stay approximate"
        );

        // With an exact count, the last page is read by the reversed query, not OFFSET.
        table.update(cx, |t, _| t.delegate_mut().set_exact_count(Some(1_000_000)));
        scroll_and_check(cx, &c, &table, 999_999);
        assert_eq!(offsets(cx), landed, "{var}: the end was read by key");
        assert!(!approx(cx), "{var}: the end of an exact count is exact");
        scroll_and_check(cx, &c, &table, 2_000);
        assert!(
            !approx(cx),
            "{var}: back near the top, positions are exact again"
        );
    }
}

fn filter_by_value(
    cx: &mut TestAppContext,
    c: &Connected,
    data: &Entity<DataTab>,
    table: &Table,
    cells: ((usize, usize), (usize, usize)),
    op: saveslot_core::ValueOp,
) {
    let ((r0, c0), (r1, c1)) = cells;
    table.update(cx, |t, _| {
        t.delegate_mut().select_cell(r0, c0, false);
        t.delegate_mut().select_cell(r1, c1, true);
    });
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.filter_by_value_for_test(op, w, cx))
    })
    .unwrap();
}

#[gpui_kit::test]
fn filter_by_value_from_cells_narrows_rows_and_count_and_clears(cx: &mut TestAppContext) {
    use saveslot_core::ValueOp;
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let (data, table) = open_table(cx, &c, "big");
        let filters = |cx: &mut TestAppContext| {
            table.read_with(cx, |t, _| {
                t.delegate()
                    .value_filters
                    .iter()
                    .map(|f| f.label())
                    .collect::<Vec<_>>()
            })
        };
        // id > 5 (row 5 holds id 5).
        filter_by_value(cx, &c, &data, &table, ((4, 0), (4, 0)), ValueOp::Gt);
        wait_for(cx, "id > 5", |cx| {
            val(cx, &table, 0, 0) == Some(Some("6".into()))
        });
        assert_eq!(filters(cx), ["id > 5"], "{var}");
        // ANDed: any of the ids in rows 0..=2 (6, 7, 8) → three rows.
        filter_by_value(cx, &c, &data, &table, ((0, 0), (2, 0)), ValueOp::In);
        wait_for(cx, "id in (6, 7, 8)", |cx| {
            table.read_with(cx, |t, _| t.delegate().value_filters.len() == 2)
                && val(cx, &table, 3, 0).is_none()
        });
        assert_eq!(filters(cx), ["id > 5", "id in (6, 7, 8)"], "{var}");
        assert_eq!(val(cx, &table, 2, 0), Some(Some("8".into())), "{var}");

        // A NULL cell turns "equal" into IS NULL; the exact count honours it.
        cx.update_window(c.window, |_, w, cx| {
            data.update(cx, |d, cx| d.clear_value_filters_for_test(w, cx))
        })
        .unwrap();
        wait_for(cx, "cleared", |cx| {
            filters(cx).is_empty() && val(cx, &table, 0, 0) == Some(Some("1".into()))
        });
        filter_by_value(cx, &c, &data, &table, ((9, 1), (9, 1)), ValueOp::Eq);
        wait_for(cx, "email is null", |cx| {
            table.read_with(cx, |t, _| t.delegate().value_filters.len() == 1)
                && val(cx, &table, 0, 0) == Some(Some("10".into()))
        });
        assert_eq!(filters(cx), ["email is NULL"], "{var}");
        data.update(cx, |d, cx| d.count_exact_for_test(cx));
        wait_for(cx, "count", |cx| {
            table.read_with(cx, |t, _| t.delegate().exact_count.is_some())
        });
        assert_eq!(
            table.read_with(cx, |t, _| t.delegate().exact_count),
            Some(100_000),
            "{var}"
        );
    }
}

#[gpui_kit::test]
fn scrolling_loads_the_needed_pages_and_evicts_far_ones(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (_data, table) = open_table(cx, &c, "big");
    let before = table.read_with(cx, |t, _| t.delegate().requests_issued);
    scroll_to(cx, &c, &table, 500_000);
    wait_for(cx, "middle pages", |cx| {
        frame(cx, &c);
        val(cx, &table, 500_000, 0).is_some()
    });
    assert_eq!(val(cx, &table, 500_000, 0), Some(Some("500001".into())));
    // prefetch ±1 page around the viewport
    wait_for(cx, "prefetch", |cx| {
        frame(cx, &c);
        val(cx, &table, 499_600, 0).is_some() && val(cx, &table, 500_600, 0).is_some()
    });
    let after = table.read_with(cx, |t, _| t.delegate().requests_issued);
    assert!(
        after - before <= 4,
        "only the pages around the viewport were requested ({})",
        after - before
    );
    // Page 0 is far away now and has been evicted.
    assert!(val(cx, &table, 0, 0).is_none());
    // Scrolling back reloads it.
    scroll_to(cx, &c, &table, 0);
    wait_for(cx, "back to the top", |cx| {
        frame(cx, &c);
        val(cx, &table, 0, 0).is_some()
    });
}

#[gpui_kit::test]
fn sort_filter_and_stale_responses(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (data, table) = open_table(cx, &c, "big");

    // Two sorts in a row: only the last one may apply, whichever response arrives first.
    table.update(cx, |t, cx| {
        t.delegate_mut()
            .reload(None, vec![("payload".into(), Dir::Asc)], cx)
    });
    table.update(cx, |t, cx| {
        t.delegate_mut()
            .reload(None, vec![("id".into(), Dir::Desc)], cx)
    });
    wait_for(cx, "sorted desc", |cx| {
        val(cx, &table, 0, 0) == Some(Some("1000000".into()))
    });
    cx.run_until_parked();
    assert_eq!(val(cx, &table, 1, 0), Some(Some("999999".into())));
    assert_eq!(
        table.read_with(cx, |t, _| t.delegate().order.clone()),
        vec![("id".to_owned(), Dir::Desc)]
    );

    // Filter: only NULL e-mails.
    data.update(cx, |d, cx| d.set_filter("email is null".into(), cx));
    wait_for(cx, "filtered", |cx| {
        table.read_with(cx, |t, _| t.delegate().filter.is_some())
            && val(cx, &table, 0, 1) == Some(None)
    });
    for r in 0..50 {
        assert_eq!(val(cx, &table, r, 1), Some(None), "row {r}");
    }
    // Filtered results end where the filtered table ends.
    data.update(cx, |d, cx| d.set_filter("id < 5".into(), cx));
    wait_for(cx, "short result", |cx| {
        table.read_with(cx, |t, _| {
            t.delegate()
                .status()
                .rows_label_for_test()
                .starts_with("4 rows")
        })
    });

    // An invalid filter shows an error and keeps the old results.
    data.update(cx, |d, cx| d.set_filter("nope = ".into(), cx));
    wait_for(cx, "filter error", |cx| {
        table.read_with(cx, |t, _| t.delegate().error.is_some())
    });
    assert!(table.read_with(cx, |t, _| {
        t.delegate().error.clone().unwrap().contains("SQLSTATE")
    }));
    assert_eq!(
        val(cx, &table, 0, 0),
        Some(Some("4".into())),
        "previous rows are still shown, ordered desc"
    );
    assert_eq!(
        table.read_with(cx, |t, _| t.delegate().filter.clone()),
        Some("id < 5".to_owned())
    );
    // Recent filters were recorded (most recent first).
    let recent = data.read_with(cx, |d, _| d.recent_filters_for_test().to_vec());
    assert_eq!(recent[0], "nope =");
    assert!(recent.contains(&"email is null".to_owned()));
}

#[gpui_kit::test]
fn cancelling_a_slow_sort_keeps_the_old_rows(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (data, table) = open_table(cx, &c, "big");
    table.update(cx, |t, cx| {
        t.delegate_mut().reload(
            None,
            vec![("payload".into(), Dir::Desc), ("email".into(), Dir::Asc)],
            cx,
        )
    });
    assert!(table.read_with(cx, |t, _| t.delegate().is_loading()));
    data.update(cx, |d, cx| d.cancel_load(cx));
    assert!(!table.read_with(cx, |t, _| t.delegate().is_loading()));
    // Old results are intact and the session is usable again after the server-side cancel.
    assert_eq!(val(cx, &table, 0, 0), Some(Some("1".into())));
    assert!(table.read_with(cx, |t, _| t.delegate().order.is_empty()));
    data.update(cx, |d, cx| d.set_filter("id = 7".into(), cx));
    wait_for(cx, "usable after cancel", |cx| {
        val(cx, &table, 0, 0) == Some(Some("7".into()))
    });
}

#[gpui_kit::test]
fn exact_count_honours_the_filter(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (data, table) = open_table(cx, &c, "big");
    data.update(cx, |d, cx| d.set_filter("email is null".into(), cx));
    wait_for(cx, "filtered", |cx| {
        table.read_with(cx, |t, _| t.delegate().filter.is_some())
    });
    data.update(cx, |d, cx| d.count_exact_for_test(cx));
    wait_for(cx, "count", |cx| {
        table.read_with(cx, |t, _| t.delegate().exact_count.is_some())
    });
    assert_eq!(
        table.read_with(cx, |t, _| t.delegate().status().rows_label_for_test()),
        "100,000 rows"
    );
}

#[gpui_kit::test]
fn the_row_estimate_is_hidden_by_a_filter_and_returns_when_it_is_cleared(cx: &mut TestAppContext) {
    use crate::grid::TotalRows;
    use saveslot_core::ValueOp;
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (data, table) = open_table(cx, &c, "big");
    let total = |cx: &mut TestAppContext| table.read_with(cx, |t, _| t.delegate().status().total);
    let before = total(cx);
    assert!(matches!(before, TotalRows::Estimate(_)), "{before:?}");

    data.update(cx, |d, cx| d.set_filter("id > 5".into(), cx));
    wait_for(cx, "filtered", |cx| {
        val(cx, &table, 0, 0) == Some(Some("6".into()))
    });
    assert!(matches!(total(cx), TotalRows::Unknown), "{:?}", total(cx));
    data.update(cx, |d, cx| d.set_filter(String::new(), cx));
    wait_for(cx, "cleared", |cx| {
        val(cx, &table, 0, 0) == Some(Some("1".into()))
    });
    assert_eq!(format!("{:?}", total(cx)), format!("{before:?}"));

    // A filter by value narrows the rows just the same.
    filter_by_value(cx, &c, &data, &table, ((4, 0), (4, 0)), ValueOp::Gt);
    wait_for(cx, "id > 5 by value", |cx| {
        val(cx, &table, 0, 0) == Some(Some("6".into()))
    });
    assert!(matches!(total(cx), TotalRows::Unknown), "{:?}", total(cx));
}

#[gpui_kit::test]
fn copying_a_range_produces_spreadsheet_safe_tsv(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    run_sql(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "drop table if exists public.phase3_copy",
    );
    run_sql(
        cx,
        "SAVESLOT_TEST_PG_URL",
        "create table public.phase3_copy as select * from (values (1, E'a\\tb', E'line1\\nline2', 'q\"x'), (2, '', null, 'plain'), (3, 'x', 'y', 'z')) v(id, t, n, q)",
    );
    let (data, table) = open_table(cx, &c, "phase3_copy");
    wait_for(cx, "rows", |cx| val(cx, &table, 2, 3).is_some());
    // Select a 3x4 range with shift-extend semantics.
    table.update(cx, |t, cx| {
        t.delegate_mut().select_cell(0, 0, false);
        t.delegate_mut().select_cell(2, 3, true);
        cx.notify();
    });
    let tsv = data
        .read_with(cx, |d, cx| d.copy_text(CopyAs::Tsv, cx))
        .unwrap();
    assert_eq!(
        tsv,
        "1\t\"a\tb\"\t\"line1\nline2\"\t\"q\"\"x\"\n2\t\t\tplain\n3\tx\ty\tz"
    );
    let with_h = data
        .read_with(cx, |d, cx| d.copy_text(CopyAs::TsvWithHeaders, cx))
        .unwrap();
    assert!(with_h.starts_with("id\tt\tn\tq\n1\t"));
    // The action writes to the clipboard.
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.copy(CopyAs::Csv, w, cx))
    })
    .unwrap();
    let clip = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert!(clip.starts_with("id,t,n,q\r\n1,"));
    // JSON keeps types and null.
    let json = data
        .read_with(cx, |d, cx| d.copy_text(CopyAs::Json, cx))
        .unwrap();
    assert!(json.contains("\"id\": 1") && json.contains("\"n\": null"));
    // SQL IN needs one column.
    assert!(
        data.read_with(cx, |d, cx| d.copy_text(CopyAs::SqlInList, cx))
            .is_err()
    );
    table.update(cx, |t, cx| {
        t.delegate_mut().select_cell(0, 0, false);
        t.delegate_mut().select_cell(2, 0, true);
        cx.notify();
    });
    assert_eq!(
        data.read_with(cx, |d, cx| d.copy_text(CopyAs::SqlInList, cx))
            .unwrap(),
        "(1, 2, 3)"
    );
    run_sql(cx, "SAVESLOT_TEST_PG_URL", "drop table public.phase3_copy");
}

#[gpui_kit::test]
fn cockroach_hides_rowid_until_asked(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_CRDB_URL") else {
        return;
    };
    let (data, table) = open_table(cx, &c, "no_pk");
    assert_eq!(
        table.read_with(cx, |t, cx| t.delegate().columns_count(cx)),
        2
    );
    assert!(table.read_with(cx, |t, _| t.delegate().has_hidden_columns()));
    data.update(cx, |d, cx| d.toggle_hidden_for_test(cx));
    wait_for(cx, "rowid shown", |cx| {
        table.read_with(cx, |t, cx| t.delegate().columns_count(cx)) == 3
            && val(cx, &table, 0, 2).is_some()
    });
    assert_eq!(
        table.read_with(cx, |t, _| t.delegate().column_name(2).map(str::to_owned)),
        Some("rowid".to_owned())
    );
}

#[gpui_kit::test]
fn column_widths_are_remembered_per_table(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (_data, table) = open_table(cx, &c, "types_demo");
    table.update(cx, |_, cx| {
        cx.emit(TableEvent::ColumnWidthsChanged(vec![
            gpui_kit::px(321.),
            gpui_kit::px(123.),
        ]));
    });
    cx.run_until_parked();
    let saved = cx.update(|cx| {
        let st = cx.global::<AppState>();
        st.flush();
        st.store.load_state().column_widths
    });
    let widths = saved
        .values()
        .next()
        .expect("widths persisted in state.json");
    assert_eq!(widths.get("id"), Some(&321.0));
    // A re-opened tab starts with the remembered width.
    let w = {
        let ws = c.ws.clone();
        let db = c.conns.read_with(cx, |p, _| p.primary_database());
        let target = RelationRef {
            database: db,
            schema: "public".into(),
            name: "types_demo".into(),
            kind: RelationKind::Table,
        };
        c.ws.update(cx, |w, cx| w.close_active_tab(cx));
        cx.update_window(c.window, |_, win, cx| {
            ws.update(cx, |w, cx| w.open_relation(target, SubView::Data, win, cx))
        })
        .unwrap();
        let data = c.ws.read_with(cx, |w, cx| {
            w.tabs
                .last()
                .unwrap()
                .table_view()
                .unwrap()
                .read(cx)
                .data
                .clone()
        });
        wait_for(cx, "ready", |cx| data.read_with(cx, |d, _| d.is_ready()));
        data.read_with(cx, |d, _| d.table_for_test().unwrap())
    };
    let first = w.read_with(cx, |t, cx| t.delegate().column(0, cx).width);
    assert_eq!(f32::from(first), 321.0);
}

#[gpui_kit::test]
fn a_missing_table_shows_an_error_instead_of_a_grid(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    let target = RelationRef {
        database: db,
        schema: "public".into(),
        name: "no_such_table_xyz".into(),
        kind: RelationKind::Table,
    };
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.open_relation(target, SubView::Data, w, cx))
    })
    .unwrap();
    let data = c.ws.read_with(cx, |w, cx| {
        w.tabs
            .last()
            .unwrap()
            .table_view()
            .unwrap()
            .read(cx)
            .data
            .clone()
    });
    wait_for(cx, "failure", |cx| data.read_with(cx, |d, _| d.is_failed()));
    let _ = (
        CoreError::Cancelled,
        TlsMode::Disable,
        Duration::ZERO,
        ConnectionProfile::new(""),
        Secret::new(""),
    );
}

#[gpui_kit::test]
fn the_inspector_offers_json_and_hex_views_only_when_they_apply(cx: &mut TestAppContext) {
    use crate::inspector::{InspectView, Inspector};
    use saveslot_core::TypeClass;
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let mk = |cx: &mut TestAppContext, class, value: Option<&str>| {
        let v = value.map(str::to_owned);
        let mut out = None;
        cx.update_window(c.window, |_, w, cx| {
            out = Some(cx.new(|cx| Inspector::new("c".into(), "t".into(), class, v, w, cx)));
        })
        .unwrap();
        let i = out.unwrap();
        i.read_with(cx, |i, _| (i.available_views().to_vec(), i.view))
    };
    assert_eq!(
        mk(cx, TypeClass::Text, Some("plain")),
        (vec![InspectView::Text], InspectView::Text)
    );
    let (views, current) = mk(cx, TypeClass::Json, Some("{\"a\":[1,2]}"));
    assert_eq!(
        (views, current),
        (
            vec![InspectView::Text, InspectView::Json],
            InspectView::Json
        )
    );
    assert_eq!(
        mk(cx, TypeClass::Text, Some("{\"looks\": \"like json\"}"))
            .0
            .len(),
        2
    );
    assert_eq!(
        mk(cx, TypeClass::Bytea, Some("\\xdeadbeef")).0,
        vec![InspectView::Text, InspectView::Hex]
    );
    assert_eq!(mk(cx, TypeClass::Text, None).0, vec![InspectView::Text]);
}

#[gpui_kit::test]
fn the_filter_bar_completes_columns_and_flags_unknown_ones(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.conns.update(cx, |p, cx| p.load_model(&db, false, cx));
    wait_for(cx, "model loaded", |cx| {
        c.conns.read_with(cx, |p, _| {
            p.models.get(&db).is_some_and(|m| m.model.is_some())
        })
    });
    let (data, _table) = open_table(cx, &c, "big");
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
    })
    .unwrap();
    frame(cx, &c);
    cx.simulate_input(c.window, "em");
    cx.run_until_parked();
    let (labels, problem) = data.read_with(cx, |d, cx| d.filter_suggestions_for_test(cx));
    assert!(labels.contains(&"email".to_owned()), "{labels:?}");
    assert_eq!(
        problem, None,
        "an unfinished word is offered, not flagged: {problem:?}"
    );
    // Accepting the highlighted suggestion writes it into the field.
    cx.simulate_keystrokes(c.window, "enter");
    cx.run_until_parked();
    let text = data.read_with(cx, |d, cx| d.filter_text_for_test(cx));
    assert!(text.starts_with("em") && text.len() > 2, "{text}");
    // An unknown column is named under the bar; the filter can still be applied.
    cx.simulate_keystrokes(c.window, "secondary-a backspace");
    cx.simulate_input(c.window, "nope_col = 1");
    cx.run_until_parked();
    let (_, problem) = data.read_with(cx, |d, cx| d.filter_suggestions_for_test(cx));
    assert!(problem.is_some_and(|p| p.contains("nope_col")));
}

#[gpui_kit::test]
fn the_order_by_bar_follows_header_sorts_and_applies_typed_columns(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (data, table) = open_table(cx, &c, "big");
    // A header sort shows in the bar.
    table.update(cx, |t, cx| {
        t.delegate_mut()
            .reload(None, vec![("id".into(), Dir::Desc)], cx)
    });
    wait_for(cx, "sorted desc", |cx| {
        val(cx, &table, 0, 0) == Some(Some("1000000".into()))
    });
    assert_eq!(
        data.read_with(cx, |d, cx| d.order_bar_for_test(cx)),
        ("id DESC".to_owned(), None)
    );
    // Typed text sorts the grid.
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.apply_order_text_for_test("ID asc", w, cx))
    })
    .unwrap();
    wait_for(cx, "sorted asc", |cx| {
        val(cx, &table, 0, 0) == Some(Some("1".into()))
    });
    assert_eq!(
        table.read_with(cx, |t, _| t.delegate().order.clone()),
        vec![("id".to_owned(), Dir::Asc)]
    );
    assert_eq!(data.read_with(cx, |d, cx| d.order_bar_for_test(cx)).0, "id");
    // An expression is refused under the bar and the order stays.
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| {
            d.apply_order_text_for_test("lower(email)", w, cx)
        })
    })
    .unwrap();
    cx.run_until_parked();
    let (_, error) = data.read_with(cx, |d, cx| d.order_bar_for_test(cx));
    assert!(error.is_some_and(|e| e.contains("lower")));
    assert_eq!(
        table.read_with(cx, |t, _| t.delegate().order.clone()),
        vec![("id".to_owned(), Dir::Asc)]
    );
}

#[gpui_kit::test]
fn quick_filters_on_a_table_run_on_the_server_and_show_as_chips(cx: &mut TestAppContext) {
    use crate::grid::QuickOp;
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let (data, table) = open_table(cx, &c, "big");
        let labels = |cx: &mut TestAppContext| {
            table.read_with(cx, |t, _| {
                t.delegate()
                    .value_filters
                    .iter()
                    .map(|f| f.label())
                    .collect::<Vec<_>>()
            })
        };
        // A range on id (column 0): typed, so 10 and 12 bound it numerically.
        table.update(cx, |t, _| t.delegate_mut().select_cell(0, 0, false));
        cx.update_window(c.window, |_, w, cx| {
            data.update(cx, |d, cx| {
                d.quick_filter_for_test(QuickOp::Range, "10", "12", w, cx)
            })
        })
        .unwrap();
        wait_for(cx, "10 ≤ id ≤ 12", |cx| {
            val(cx, &table, 0, 0) == Some(Some("10".into())) && val(cx, &table, 3, 0).is_none()
        });
        assert_eq!(labels(cx), ["id ≥ 10", "id ≤ 12"], "{var}");
        assert_eq!(val(cx, &table, 2, 0), Some(Some("12".into())), "{var}");
        // An empty "contains" is refused in the bar; nothing changes.
        cx.update_window(c.window, |_, w, cx| {
            data.update(cx, |d, cx| {
                d.quick_filter_for_test(QuickOp::Contains, "", "", w, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(labels(cx).len(), 2, "{var}");
    }
}

/// The active tab's data view, once its grid is ready.
pub(crate) fn active_data(cx: &mut TestAppContext, c: &Connected) -> (Entity<DataTab>, Table) {
    let data = c.ws.read_with(cx, |w, cx| {
        w.active
            .and_then(|a| w.tabs.get(a))
            .and_then(|t| t.table_view())
            .expect("a table tab is active")
            .read(cx)
            .data
            .clone()
    });
    wait_for(cx, "table ready", |cx| {
        data.read_with(cx, |d, _| d.is_ready())
    });
    let table = data.read_with(cx, |d, _| d.table_for_test().unwrap());
    (data, table)
}

/// Customers and orders for one test, named `<p>_customers`/`<p>_orders` (tests share servers).
fn fk_sql(p: &str) -> [String; 6] {
    [
        format!("DROP TABLE IF EXISTS {p}_orders"),
        format!("DROP TABLE IF EXISTS {p}_customers"),
        format!("CREATE TABLE {p}_customers (id INT PRIMARY KEY, name TEXT)"),
        format!(
            "CREATE TABLE {p}_orders (id INT PRIMARY KEY, \
             customer_id INT REFERENCES {p}_customers (id), total INT)"
        ),
        format!("INSERT INTO {p}_customers VALUES (1, 'Ada'), (2, 'Grace')"),
        format!("INSERT INTO {p}_orders VALUES (10, 2, 5), (11, 1, 7), (12, 2, 9), (13, NULL, 1)"),
    ]
}

#[gpui_kit::test]
fn from_an_order_go_to_its_customer_back_and_on_to_the_customers_orders(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        for sql in fk_sql("phase12_fknav") {
            run_sql(cx, var, &sql);
        }
        let (orders, orders_grid) = open_table(cx, &c, "phase12_fknav_orders");
        let orders_tab =
            c.ws.read_with(cx, |w, _| w.active.map(|a| w.tabs[a].id))
                .unwrap();
        // Order 10 (row 0) → customer 2 (column 1 is customer_id).
        orders_grid.update(cx, |t, _| t.delegate_mut().select_cell(0, 1, false));
        cx.update_window(c.window, |_, w, cx| {
            orders.update(cx, |d, cx| d.go_to_referenced_row_for_test(w, cx))
        })
        .unwrap();
        let (customers, customers_grid) = active_data(cx, &c);
        wait_for(cx, "customer 2 only", |cx| {
            val(cx, &customers_grid, 0, 1) == Some(Some("Grace".into()))
                && val(cx, &customers_grid, 1, 0).is_none()
        });
        assert_eq!(
            customers_grid.read_with(cx, |t, _| t.delegate().value_filters[0].label()),
            "id = 2",
            "{var}"
        );
        // The back button returns to the orders tab.
        customers.update(cx, |_, cx| {
            cx.emit(crate::data_tab::DataTabEvent::Back(orders_tab))
        });
        cx.run_until_parked();
        assert_eq!(
            c.ws.read_with(cx, |w, _| w.active.map(|a| w.tabs[a].id)),
            Some(orders_tab),
            "{var}: back"
        );
        // A NULL foreign key goes nowhere (order 13, row 3): still on the orders tab.
        orders_grid.update(cx, |t, _| t.delegate_mut().select_cell(3, 1, false));
        cx.update_window(c.window, |_, w, cx| {
            orders.update(cx, |d, cx| d.go_to_referenced_row_for_test(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            c.ws.read_with(cx, |w, _| w.active.map(|a| w.tabs[a].id)),
            Some(orders_tab),
            "{var}: NULL key"
        );
        // From customer 2, its orders: the orders tab is reused, filtered to 10 and 12.
        let customers_tab =
            c.ws.read_with(cx, |w, _| {
                w.tabs
                    .iter()
                    .find(|t| t.title == "phase12_fknav_customers")
                    .map(|t| t.id)
            })
            .unwrap();
        c.ws.update(cx, |w, cx| {
            let ix = w.tabs.iter().position(|t| t.id == customers_tab).unwrap();
            w.active = Some(ix);
            cx.notify();
        });
        customers_grid.update(cx, |t, _| t.delegate_mut().select_cell(0, 0, false));
        cx.update_window(c.window, |_, w, cx| {
            customers.update(cx, |d, cx| d.show_referencing_for_test(0, w, cx))
        })
        .unwrap();
        let (_, grid) = active_data(cx, &c);
        assert!(grid == orders_grid, "{var}: the open orders tab is reused");
        wait_for(cx, "orders of customer 2", |cx| {
            val(cx, &orders_grid, 0, 0) == Some(Some("10".into()))
                && val(cx, &orders_grid, 1, 0) == Some(Some("12".into()))
                && val(cx, &orders_grid, 2, 0).is_none()
        });
        for sql in &fk_sql("phase12_fknav")[..2] {
            run_sql(cx, var, sql);
        }
    }
}

#[gpui_kit::test]
fn foreign_key_columns_are_links_to_their_table(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        for sql in fk_sql("phase16_cols") {
            run_sql(cx, var, &sql);
        }
        let (data, grid) = open_table(cx, &c, "phase16_cols_orders");
        let target = |cx: &mut TestAppContext, column: &str| {
            grid.read_with(cx, |t, _| {
                t.delegate().link_target(column).map(str::to_owned)
            })
        };
        let customers = Some("phase16_cols_customers".to_owned());
        assert_eq!(target(cx, "customer_id"), customers, "{var}");
        assert_eq!(target(cx, "id"), None, "{var}: referenced only");
        assert_eq!(target(cx, "total"), None, "{var}");

        // A pending change holds back virtual columns, but not links.
        grid.update(cx, |t, _| {
            t.delegate_mut()
                .set_input(0, 2, CellInput::Value("6".into()))
                .expect("set");
        });
        let database = data.read_with(cx, |d, _| d.object.database.clone());
        let declare = |cx: &mut TestAppContext, foreign_keys: Vec<VirtualForeignKey>| {
            c.conns.update(cx, |p, cx| {
                let mut declared = VirtualSchema::clone(&p.virtual_schema);
                declared.foreign_keys = foreign_keys;
                p.set_virtual_schema(declared, cx).expect("saved");
            });
            cx.run_until_parked();
        };
        let key = |column: &str, ref_table: &str| VirtualForeignKey {
            database: database.clone(),
            schema: "public".into(),
            table: "phase16_cols_orders".into(),
            columns: vec![column.into()],
            ref_schema: "public".into(),
            ref_table: ref_table.into(),
            ref_columns: vec!["id".into()],
        };
        declare(
            cx,
            vec![
                key("total", "phase16_cols_customers"),
                key("customer_id", "phase16_cols_elsewhere"),
            ],
        );
        assert_eq!(target(cx, "total"), customers, "{var}: declared");
        assert_eq!(
            target(cx, "customer_id"),
            customers,
            "{var}: the real key wins over a virtual one"
        );
        declare(cx, Vec::new());
        assert_eq!(target(cx, "total"), None, "{var}: removed");
        for sql in &fk_sql("phase16_cols")[..2] {
            run_sql(cx, var, sql);
        }
    }
}

/// Where the element with this debug selector was last drawn, if it was.
pub(crate) fn drawn(
    cx: &mut TestAppContext,
    c: &Connected,
    selector: &'static str,
) -> Option<Bounds<Pixels>> {
    VisualTestContext::from_window(c.window, cx).debug_bounds(selector)
}

fn click_on(cx: &mut TestAppContext, c: &Connected, selector: &'static str, modifiers: Modifiers) {
    let at = drawn(cx, c, selector).expect("the link is drawn").center();
    VisualTestContext::from_window(c.window, cx).simulate_click(at, modifiers);
    cx.run_until_parked();
}

/// Whether this notice is on screen. A notice's text is private to the toast, but its id is that
/// text (`notify`), so showing the same one again replaces it instead of adding a second.
fn notice_shown(cx: &mut TestAppContext, c: &Connected, title: &str, body: &str) -> bool {
    cx.update_window(c.window, |_, w, cx| {
        let before = w.notifications(cx).len();
        crate::notify::notify(
            w,
            cx,
            crate::notify::Notice::new(crate::notify::Severity::Info, title, body),
        );
        w.notifications(cx).len() == before
    })
    .unwrap()
}

/// Open the in-cell editor on a cell, type `text` over its value and leave the editor open.
fn type_in_cell(
    cx: &mut TestAppContext,
    c: &Connected,
    data: &Entity<DataTab>,
    grid: &Table,
    (row, col): (usize, usize),
    text: &str,
) {
    // Blur only commits in an active window.
    cx.update_window(c.window, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    grid.update(cx, |t, _| t.delegate_mut().select_cell(row, col, false));
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.begin_inline(row, col, None, w, cx))
    })
    .unwrap();
    frame(cx, c);
    let input = grid
        .read_with(cx, |t, _| t.delegate().editing_input())
        .expect("the editor is open");
    cx.update_window(c.window, |_, w, cx| {
        input.update(cx, |i, cx| i.set_value(text.to_owned(), w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        grid.read_with(cx, |t, _| t.delegate().editing_cell()),
        Some((row, col))
    );
}

#[gpui_kit::test]
fn cmd_click_on_a_foreign_key_value_follows_it_and_a_plain_click_only_selects(
    cx: &mut TestAppContext,
) {
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        for sql in fk_sql("phase16_click") {
            run_sql(cx, var, &sql);
        }
        let click = |cx: &mut TestAppContext, selector: &'static str, modifiers: Modifiers| {
            click_on(cx, &c, selector, modifiers)
        };
        let active =
            |cx: &mut TestAppContext| c.ws.read_with(cx, |w, _| w.active.map(|a| w.tabs[a].id));
        let label = |cx: &mut TestAppContext, grid: &Table| {
            grid.read_with(cx, |t, _| {
                t.delegate().value_filters.first().map(|f| f.label())
            })
        };

        let (orders, grid) = open_table(cx, &c, "phase16_click_orders");
        let orders_tab = active(cx);
        wait_for(cx, "links are drawn", |cx| {
            drawn(cx, &c, "fk-link-0-1").is_some()
        });
        assert_eq!(drawn(cx, &c, "fk-link-3-1"), None, "{var}: NULL");
        assert_eq!(drawn(cx, &c, "fk-link-0-2"), None, "{var}: not a key");

        // Without the modifier the link is an ordinary cell.
        for modifiers in [Modifiers::none(), Modifiers::shift()] {
            click(cx, "fk-link-0-1", modifiers);
            assert_eq!(active(cx), orders_tab, "{var}: {modifiers:?}");
            assert_eq!(
                grid.read_with(cx, |t, _| t.delegate().focus),
                Some((0, 1)),
                "{var}: {modifiers:?}"
            );
        }

        // With it the key is followed, also while the keyboard is in the filter box.
        grid.update(cx, |t, cx| t.set_selected_cell(2, 0, cx));
        cx.update_window(c.window, |_, w, cx| {
            orders.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
        click(cx, "fk-link-0-1", secondary);
        assert_ne!(active(cx), orders_tab, "{var}: followed");
        assert_eq!(
            grid.read_with(cx, |t, _| (t.delegate().focus, t.selected_cell())),
            (Some((0, 1)), Some((0, 1))),
            "{var}: the followed cell is the selected one"
        );
        let (_, customers_grid) = active_data(cx, &c);
        wait_for(cx, "customer 2 only", |cx| {
            val(cx, &customers_grid, 0, 1) == Some(Some("Grace".into()))
                && val(cx, &customers_grid, 1, 0).is_none()
        });
        assert_eq!(
            label(cx, &customers_grid).as_deref(),
            Some("id = 2"),
            "{var}"
        );

        // An edit that is not applied yet: the link follows the value shown.
        c.ws.update(cx, |w, cx| {
            w.active = w.tabs.iter().position(|t| Some(t.id) == orders_tab);
            cx.notify();
        });
        grid.update(cx, |t, cx| {
            t.delegate_mut()
                .set_input(0, 1, CellInput::Value("1".into()))
                .expect("set");
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "fk-link-0-1", secondary);
        assert_ne!(active(cx), orders_tab, "{var}: followed the edit");
        wait_for(cx, "customer 1 only", |cx| {
            val(cx, &customers_grid, 0, 1) == Some(Some("Ada".into()))
        });
        assert_eq!(
            label(cx, &customers_grid).as_deref(),
            Some("id = 1"),
            "{var}"
        );
        grid.update(cx, |t, _| t.delegate_mut().discard_changes());

        // A composite key with a NULL part: the other part is a link that leads nowhere.
        for sql in [
            "DROP TABLE IF EXISTS phase16_click_child",
            "DROP TABLE IF EXISTS phase16_click_parent",
            "CREATE TABLE phase16_click_parent (a INT, b INT, PRIMARY KEY (a, b))",
            "CREATE TABLE phase16_click_child (id INT PRIMARY KEY, a INT, b INT, \
             CONSTRAINT phase16_click_key FOREIGN KEY (a, b) REFERENCES phase16_click_parent)",
            "INSERT INTO phase16_click_child VALUES (1, 1, NULL)",
        ] {
            run_sql(cx, var, sql);
        }
        let (_, child) = open_table(cx, &c, "phase16_click_child");
        let child_tab = active(cx);
        assert_ne!(child_tab, orders_tab, "{var}");
        wait_for(cx, "the child's links are drawn", |cx| {
            drawn(cx, &c, "fk-link-0-1").is_some()
        });
        assert_eq!(drawn(cx, &c, "fk-link-0-2"), None, "{var}: NULL part");
        click(cx, "fk-link-0-1", secondary);
        assert_eq!(active(cx), child_tab, "{var}: goes nowhere");
        assert!(
            notice_shown(
                cx,
                &c,
                "Foreign key",
                "phase16_click_key: b is NULL, so there is no row to go to."
            ),
            "{var}: and says why"
        );
        assert_eq!(
            child.read_with(cx, |t, _| t.delegate().focus),
            Some((0, 1)),
            "{var}: selected all the same"
        );

        for sql in [
            "DROP TABLE phase16_click_child",
            "DROP TABLE phase16_click_parent",
            "DROP TABLE phase16_click_orders",
            "DROP TABLE phase16_click_customers",
        ] {
            run_sql(cx, var, sql);
        }
    }
}

#[gpui_kit::test]
fn following_a_composite_key_uses_what_is_typed_in_the_open_cell_editor(cx: &mut TestAppContext) {
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        for sql in [
            "DROP TABLE IF EXISTS phase16_typed_child",
            "DROP TABLE IF EXISTS phase16_typed_parent",
            "CREATE TABLE phase16_typed_parent (a INT, b INT, PRIMARY KEY (a, b))",
            "CREATE TABLE phase16_typed_child (id INT PRIMARY KEY, a INT, b INT, \
             FOREIGN KEY (a, b) REFERENCES phase16_typed_parent)",
            "INSERT INTO phase16_typed_parent VALUES (1, 1), (1, 2)",
            "INSERT INTO phase16_typed_child VALUES (1, 1, 1)",
        ] {
            run_sql(cx, var, sql);
        }
        let (data, child) = open_table(cx, &c, "phase16_typed_child");
        wait_for(cx, "links are drawn", |cx| {
            drawn(cx, &c, "fk-link-0-1").is_some()
        });
        type_in_cell(cx, &c, &data, &child, (0, 2), "2");
        click_on(cx, &c, "fk-link-0-1", secondary);

        let (_, parent) = active_data(cx, &c);
        assert!(parent != child, "{var}: followed");
        assert_eq!(
            parent.read_with(cx, |t, _| {
                let filters = &t.delegate().value_filters;
                filters.iter().map(|f| f.label()).collect::<Vec<_>>()
            }),
            ["a = 1", "b = 2"],
            "{var}"
        );
        assert_eq!(
            child.read_with(cx, |t, _| t.delegate().pending_count()),
            1,
            "{var}: the typed value is kept"
        );
        child.update(cx, |t, _| t.delegate_mut().discard_changes());
        for sql in [
            "DROP TABLE phase16_typed_child",
            "DROP TABLE phase16_typed_parent",
        ] {
            run_sql(cx, var, sql);
        }
    }
}

#[gpui_kit::test]
fn following_a_key_into_the_same_table_asks_about_what_is_typed_in_the_open_cell_editor(
    cx: &mut TestAppContext,
) {
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        for sql in [
            "DROP TABLE IF EXISTS phase16_emp",
            "CREATE TABLE phase16_emp (id INT PRIMARY KEY, name TEXT, \
             boss INT CONSTRAINT phase16_emp_key REFERENCES phase16_emp (id))",
            "INSERT INTO phase16_emp VALUES (1, 'Ada', NULL), (2, 'Bob', 1)",
        ] {
            run_sql(cx, var, sql);
        }
        let (data, grid) = open_table(cx, &c, "phase16_emp");
        let filters =
            |cx: &mut TestAppContext| grid.read_with(cx, |t, _| t.delegate().value_filters.len());
        let asked = |cx: &mut TestAppContext| {
            cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
                .unwrap()
        };
        wait_for(cx, "links are drawn", |cx| {
            drawn(cx, &c, "fk-link-1-2").is_some()
        });
        type_in_cell(cx, &c, &data, &grid, (0, 1), "Grace");
        click_on(cx, &c, "fk-link-1-2", secondary);
        assert!(asked(cx), "{var}: asks about the pending change");
        assert_eq!(filters(cx), 0, "{var}: not filtered yet");
        assert_eq!(
            grid.read_with(cx, |t, _| t.delegate().pending_count()),
            1,
            "{var}: the typed value is kept"
        );
        cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
        cx.run_until_parked();

        // What was typed is refused (the row is marked for deletion): say so and stay.
        grid.update(cx, |t, _| {
            t.delegate_mut().discard_changes();
            t.delegate_mut().delete_row(0).expect("marked");
        });
        type_in_cell(cx, &c, &data, &grid, (0, 1), "Grace");
        click_on(cx, &c, "fk-link-1-2", secondary);
        assert!(
            notice_shown(
                cx,
                &c,
                "Cannot edit",
                "This row is marked for deletion; revert that first."
            ),
            "{var}"
        );
        assert!(!asked(cx), "{var}: the key is not followed");
        assert_eq!(filters(cx), 0, "{var}");

        // The shortcut works from inside the editor. When the key leads nowhere the grid has the
        // keyboard, not the editor that is gone.
        grid.update(cx, |t, _| t.delegate_mut().discard_changes());
        type_in_cell(cx, &c, &data, &grid, (0, 2), "");
        cx.update_window(c.window, |_, w, cx| {
            w.dispatch_action(Box::new(crate::actions::GoToReferencedRow), cx)
        })
        .unwrap();
        cx.run_until_parked();
        assert!(
            notice_shown(
                cx,
                &c,
                "Foreign key",
                "phase16_emp_key: boss is NULL, so there is no row to go to."
            ),
            "{var}"
        );
        assert_eq!(
            grid.read_with(cx, |t, _| t.delegate().editing_cell()),
            None,
            "{var}"
        );
        assert!(
            cx.update_window(c.window, |_, w, cx| {
                data.read(cx).focus_handle(cx).is_focused(w)
            })
            .unwrap(),
            "{var}: the grid has the keyboard"
        );
        run_sql(cx, var, "DROP TABLE phase16_emp");
    }
}

#[gpui_kit::test]
fn following_a_key_in_the_detail_split_asks_about_what_is_typed_above(cx: &mut TestAppContext) {
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        for sql in [
            "DROP TABLE IF EXISTS phase16_split",
            "CREATE TABLE phase16_split (id INT PRIMARY KEY, name TEXT, \
             boss INT REFERENCES phase16_split (id))",
            "INSERT INTO phase16_split VALUES (1, 'Ada', NULL), (2, 'Bob', 1)",
        ] {
            run_sql(cx, var, sql);
        }
        let (data, grid) = open_table(cx, &c, "phase16_split");
        // Below Ada: Bob, whose boss key leads back to this table.
        grid.update(cx, |t, cx| {
            t.delegate_mut().select_cell(0, 0, false);
            cx.notify();
        });
        let detail = cx
            .update_window(c.window, |_, w, cx| {
                data.update(cx, |d, cx| d.show_below_for_test(0, w, cx))
            })
            .unwrap()
            .expect("detail opens");
        wait_for(cx, "detail ready", |cx| {
            detail.read_with(cx, |d, _| d.is_ready())
        });
        // Only Bob's key is a link: Ada's, in the grid above, is NULL.
        wait_for(cx, "the detail's link is drawn", |cx| {
            drawn(cx, &c, "fk-link-0-2").is_some()
        });
        type_in_cell(cx, &c, &data, &grid, (0, 1), "Grace");
        click_on(cx, &c, "fk-link-0-2", secondary);
        assert!(
            cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
                .unwrap(),
            "{var}: asks about the pending change"
        );
        grid.read_with(cx, |t, _| {
            let d = t.delegate();
            assert!(d.value_filters.is_empty(), "{var}: not filtered yet");
            assert_eq!(d.pending_count(), 1, "{var}: the typed value is kept");
        });
        cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
        run_sql(cx, var, "DROP TABLE phase16_split");
    }
}

#[gpui_kit::test]
fn the_detail_split_follows_the_selected_customer_and_closes_with_the_tab(cx: &mut TestAppContext) {
    let var = "SAVESLOT_TEST_PG_URL";
    let Some(c) = connect_main_window(cx, var) else {
        return;
    };
    for sql in fk_sql("phase12_fkdetail") {
        run_sql(cx, var, &sql);
    }
    let (customers, grid) = open_table(cx, &c, "phase12_fkdetail_customers");
    let tab =
        c.ws.read_with(cx, |w, _| w.active.map(|a| w.tabs[a].id))
            .unwrap();
    let sessions = |cx: &mut TestAppContext| c.conns.read_with(cx, |p, _| p.session_count());
    let before = sessions(cx);
    // Ada (row 0) has order 11.
    grid.update(cx, |t, cx| {
        t.delegate_mut().select_cell(0, 0, false);
        cx.notify();
    });
    let detail = cx
        .update_window(c.window, |_, w, cx| {
            customers.update(cx, |d, cx| d.show_below_for_test(0, w, cx))
        })
        .unwrap()
        .expect("detail opens");
    wait_for(cx, "detail ready", |cx| {
        detail.read_with(cx, |d, _| d.is_ready())
    });
    let rows = detail.read_with(cx, |d, _| d.table_for_test().unwrap());
    wait_for(cx, "Ada's orders", |cx| {
        val(cx, &rows, 0, 0) == Some(Some("11".into())) && val(cx, &rows, 1, 0).is_none()
    });
    assert_eq!(
        sessions(cx),
        before + 1,
        "the detail has its own data session"
    );
    // Selecting Grace (row 1) shows her orders 10 and 12.
    grid.update(cx, |t, cx| {
        t.delegate_mut().select_cell(1, 0, false);
        cx.notify();
    });
    wait_for(cx, "Grace's orders", |cx| {
        val(cx, &rows, 0, 0) == Some(Some("10".into()))
            && val(cx, &rows, 1, 0) == Some(Some("12".into()))
            && val(cx, &rows, 2, 0).is_none()
    });
    // Closing the tab closes both sessions.
    c.ws.update(cx, |ws, cx| {
        let ix = ws.tabs.iter().position(|t| t.id == tab).unwrap();
        ws.close_tab(ix, cx)
    });
    wait_for(cx, "sessions closed", |cx| sessions(cx) == before - 1);
    for sql in &fk_sql("phase12_fkdetail")[..2] {
        run_sql(cx, var, sql);
    }
}

#[gpui_kit::test]
fn the_aggregate_panel_sums_a_table_range_exactly_and_hides_for_one_cell(cx: &mut TestAppContext) {
    use saveslot_core::aggregate::Stat;
    let var = "SAVESLOT_TEST_PG_URL";
    let Some(c) = connect_main_window(cx, var) else {
        return;
    };
    for sql in [
        "DROP TABLE IF EXISTS phase12_agg_ui",
        "CREATE TABLE phase12_agg_ui (id INT PRIMARY KEY, x NUMERIC)",
        "INSERT INTO phase12_agg_ui VALUES (1, 1.25), (2, 2.5), (3, NULL), (4, 10)",
    ] {
        run_sql(cx, var, sql);
    }
    let (tab, grid) = open_table(cx, &c, "phase12_agg_ui");
    let panel = tab.read_with(cx, |d, _| d.aggregates_for_test());
    grid.update(cx, |t, cx| {
        t.delegate_mut().select_cell(0, 1, false);
        t.delegate_mut().select_cell(3, 1, true);
        cx.notify();
    });
    wait_for(cx, "figures", |cx| {
        panel.read_with(cx, |p, _| p.figures_for_test().is_some())
    });
    let a = panel.read_with(cx, |p, _| p.figures_for_test().cloned().unwrap());
    // PostgreSQL: sum(x) = 13.75, avg(x) = 4.5833333333333333.
    assert_eq!((a.count, a.non_null), (4, 3));
    assert_eq!(a.sum, Stat::Exact("13.75".into()));
    assert_eq!(a.avg, Stat::Exact("4.5833333333333333".into()));
    grid.update(cx, |t, cx| {
        t.delegate_mut().select_cell(1, 1, false);
        cx.notify();
    });
    wait_for(cx, "hidden", |cx| {
        panel.read_with(cx, |p, _| !p.is_visible_for_test())
    });
    run_sql(cx, var, "DROP TABLE phase12_agg_ui");
}

#[gpui_kit::test]
fn the_record_view_shows_the_focused_row_with_column_comments(cx: &mut TestAppContext) {
    use crate::grid::GridView;
    let var = "SAVESLOT_TEST_PG_URL";
    let Some(c) = connect_main_window(cx, var) else {
        return;
    };
    for sql in [
        "DROP TABLE IF EXISTS phase12_views",
        "CREATE TABLE phase12_views (id INT PRIMARY KEY, name TEXT)",
        "COMMENT ON COLUMN phase12_views.name IS 'Display name'",
        "INSERT INTO phase12_views VALUES (1, 'Ada'), (2, 'Grace'), (3, NULL)",
    ] {
        run_sql(cx, var, sql);
    }
    let (tab, grid) = open_table(cx, &c, "phase12_views");
    wait_for(cx, "described", |cx| {
        grid.read_with(cx, |t, _| t.delegate().description().is_some())
    });
    grid.update(cx, |t, cx| {
        t.delegate_mut().select_cell(1, 0, false);
        cx.notify();
    });
    cx.update_window(c.window, |_, w, cx| {
        tab.update(cx, |d, cx| d.show_view(GridView::Record, w, cx))
    })
    .unwrap();
    let alt = tab
        .read_with(cx, |d, _| d.alt_view_for_test())
        .expect("record view");
    let (row, fields) = alt.read_with(cx, |a, _| a.record_for_test());
    assert_eq!(row, 1, "opens on the focused row");
    assert_eq!(fields[1], ("name".into(), Some("Grace".into())));
    assert_eq!(
        alt.read_with(cx, |a, _| a.comments_for_test()),
        [None, Some("Display name".into())]
    );
    alt.update(cx, |a, cx| a.step_record_for_test(1, cx));
    let (_, fields) = alt.read_with(cx, |a, _| a.record_for_test());
    assert_eq!(fields[1], ("name".into(), None), "NULL stays NULL");
    run_sql(cx, var, "DROP TABLE phase12_views");
}

#[gpui_kit::test]
fn the_filter_bar_chains_conditions_with_and_and_or(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.conns.update(cx, |p, cx| p.load_model(&db, false, cx));
    wait_for(cx, "model loaded", |cx| {
        c.conns.read_with(cx, |p, _| {
            p.models.get(&db).is_some_and(|m| m.model.is_some())
        })
    });
    let (data, _table) = open_table(cx, &c, "big");
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
    })
    .unwrap();
    frame(cx, &c);
    let type_text = |cx: &mut TestAppContext, text: &str| {
        for ch in text.chars() {
            cx.simulate_input(c.window, &ch.to_string());
        }
        cx.run_until_parked();
    };
    let state = |cx: &mut TestAppContext| {
        data.read_with(cx, |d, cx| {
            (
                d.filter_text_for_test(cx),
                d.filter_suggestions_for_test(cx),
            )
        })
    };
    // Accepting the keyword leaves the caret after a space, ready for the next condition.
    type_text(cx, "id = 1 an");
    cx.simulate_keystrokes(c.window, "enter");
    cx.run_until_parked();
    assert_eq!(state(cx).0, "id = 1 and ");
    type_text(cx, "em");
    let (text, (labels, problem)) = state(cx);
    assert_eq!(text, "id = 1 and em");
    assert!(labels.contains(&"email".to_owned()), "{labels:?}");
    assert_eq!(problem, None);
    // A finished word and a space leave no stale suggestion of that word behind.
    cx.simulate_keystrokes(c.window, "secondary-a backspace");
    type_text(cx, "id = 1 and");
    assert_eq!(state(cx).1.0, vec!["and".to_owned()]);
    type_text(cx, " ");
    assert!(state(cx).1.0.is_empty(), "{:?}", state(cx).1.0);
    // The whole chain applies.
    type_text(cx, "id = 2 or id = 3");
    cx.simulate_keystrokes(c.window, "enter");
    cx.run_until_parked();
    let recent = data.read_with(cx, |d, _| d.recent_filters_for_test().to_vec());
    assert_eq!(
        recent.first().map(String::as_str),
        Some("id = 1 and id = 2 or id = 3")
    );
}

#[gpui_kit::test]
fn a_space_typed_in_the_filter_bar_is_text_not_a_grid_shortcut(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (data, _table) = open_table(cx, &c, "big");
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
    })
    .unwrap();
    frame(cx, &c);
    cx.simulate_keystrokes(c.window, "a n d space i d");
    cx.run_until_parked();
    assert_eq!(
        data.read_with(cx, |d, cx| d.filter_text_for_test(cx)),
        "and id"
    );
}

#[gpui_kit::test]
fn the_filter_bar_offers_an_enum_columns_values_after_the_operator(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            eprintln!("SKIP: {var} not set");
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let (ty, table) = ("phase16_status", "phase16_enum_t");
        for sql in [
            format!("DROP TABLE IF EXISTS {table}"),
            format!("DROP TYPE IF EXISTS {ty}"),
            format!("CREATE TYPE {ty} AS ENUM ('pending', 'approved', 'rejected')"),
            format!(
                "CREATE TABLE {table} (id INT PRIMARY KEY, s {ty} NOT NULL, c TEXT CHECK (c IN ('x', 'y')))"
            ),
            format!("INSERT INTO {table} VALUES (1, 'pending')"),
        ] {
            assert!(
                crate::table_dialog_ui_tests::run_sql(cx, &session, &sql),
                "{sql}"
            );
        }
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
        let (data, _t) = open_table(cx, &c, table);
        cx.update_window(c.window, |_, w, cx| {
            data.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
        })
        .unwrap();
        frame(cx, &c);
        let state = |cx: &mut TestAppContext| {
            data.read_with(cx, |d, cx| {
                (
                    d.filter_text_for_test(cx),
                    d.filter_suggestions_for_test(cx).0,
                )
            })
        };
        let all = vec!["pending".to_owned(), "approved".into(), "rejected".into()];
        for ch in "s =".chars() {
            cx.simulate_input(c.window, &ch.to_string());
        }
        cx.run_until_parked();
        assert_eq!(state(cx).1, all, "{var}: right after the operator");
        // The space after it keeps the list, and the first letters narrow it.
        cx.simulate_input(c.window, " ");
        cx.run_until_parked();
        assert_eq!(state(cx).1, all, "{var}: after a space");
        cx.simulate_input(c.window, "'");
        cx.simulate_input(c.window, "a");
        cx.run_until_parked();
        assert_eq!(state(cx).1, vec!["approved".to_owned()], "{var}");
        cx.simulate_keystrokes(c.window, "enter");
        cx.run_until_parked();
        assert_eq!(state(cx).0, "s = 'approved'", "{var}");
        // A list after IN, and a column that is not an enum, are handled apart.
        cx.simulate_input(c.window, " ");
        for ch in "or s in (".chars() {
            cx.simulate_input(c.window, &ch.to_string());
        }
        cx.run_until_parked();
        assert_eq!(state(cx).1, all, "{var}: inside IN (");
        cx.simulate_keystrokes(c.window, "secondary-a backspace");
        for ch in "id = ".chars() {
            cx.simulate_input(c.window, &ch.to_string());
        }
        cx.run_until_parked();
        assert!(!state(cx).1.contains(&"approved".to_owned()), "{var}");
        // A column limited by a check lists its values the same way, as each engine stores it.
        cx.simulate_keystrokes(c.window, "secondary-a backspace");
        for ch in "c = ".chars() {
            cx.simulate_input(c.window, &ch.to_string());
        }
        cx.run_until_parked();
        assert_eq!(
            state(cx).1,
            vec!["x".to_owned(), "y".into()],
            "{var}: check"
        );
        for sql in [format!("DROP TABLE {table}"), format!("DROP TYPE {ty}")] {
            assert!(
                crate::table_dialog_ui_tests::run_sql(cx, &session, &sql),
                "{sql}"
            );
        }
    }
}

#[gpui_kit::test]
fn the_filter_bar_offers_a_check_lists_values_on_sqlite(cx: &mut TestAppContext) {
    use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};
    let dir = tempfile::tempdir().unwrap();
    let profile = ConnectionProfile::sqlite(
        "filter-values",
        SqliteSettings {
            path: dir.path().join("values.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let c = crate::ui_tests::connect_profile(cx, profile, None, |_| {});
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    for sql in [
        "CREATE TABLE phase16_t (id INTEGER PRIMARY KEY, state TEXT CHECK (state IN ('open', 'it''s closed')), n INTEGER CHECK (n > 0))",
        "INSERT INTO phase16_t VALUES (1, 'open', 1)",
    ] {
        assert!(
            crate::table_dialog_ui_tests::run_sql(cx, &session, sql),
            "{sql}"
        );
    }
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
                        .any(|o| o.meta.name == "phase16_t")
                })
        })
    });
    let (data, _t) = open_relation_no_wait(cx, &c, "main", "phase16_t");
    wait_for(cx, "the grid", |cx| {
        data.read_with(cx, |d, _| d.table_for_test().is_some())
    });
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
    })
    .unwrap();
    frame(cx, &c);
    for ch in "state = ".chars() {
        cx.simulate_input(c.window, &ch.to_string());
    }
    cx.run_until_parked();
    let labels = data.read_with(cx, |d, cx| d.filter_suggestions_for_test(cx).0);
    assert_eq!(labels, vec!["open".to_owned(), "it's closed".into()]);
    cx.simulate_keystrokes(c.window, "down enter");
    cx.run_until_parked();
    assert_eq!(
        data.read_with(cx, |d, cx| d.filter_text_for_test(cx)),
        "state = 'it''s closed'"
    );
    // A check that is only a comparison gives no list.
    cx.simulate_keystrokes(c.window, "secondary-a backspace");
    for ch in "n = ".chars() {
        cx.simulate_input(c.window, &ch.to_string());
    }
    cx.run_until_parked();
    assert!(
        data.read_with(cx, |d, cx| d.filter_suggestions_for_test(cx).0)
            .is_empty()
    );
}

#[gpui_kit::test]
fn the_filter_bar_underlines_problems_and_stays_one_line(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.conns.update(cx, |p, cx| p.load_model(&db, false, cx));
    wait_for(cx, "model loaded", |cx| {
        c.conns.read_with(cx, |p, _| {
            p.models.get(&db).is_some_and(|m| m.model.is_some())
        })
    });
    let (data, _table) = open_table(cx, &c, "big");
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
    })
    .unwrap();
    frame(cx, &c);
    let squiggles =
        |cx: &mut TestAppContext| data.update(cx, |d, cx| d.filter_squiggles_for_test(cx));
    for ch in "nope_col = 1 ".chars() {
        cx.simulate_input(c.window, &ch.to_string());
    }
    cx.run_until_parked();
    assert_eq!(squiggles(cx), 1, "the unknown column is underlined");
    cx.simulate_keystrokes(c.window, "secondary-a backspace");
    for ch in "id = 1".chars() {
        cx.simulate_input(c.window, &ch.to_string());
    }
    cx.run_until_parked();
    assert_eq!(squiggles(cx), 0, "a correct filter has none");
    // Enter applies and leaves no line break behind; a pasted second line is joined.
    cx.simulate_keystrokes(c.window, "enter");
    cx.run_until_parked();
    assert_eq!(
        data.read_with(cx, |d, cx| d.filter_text_for_test(cx)),
        "id = 1"
    );
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(" and\nid > 0".into()));
    cx.simulate_keystrokes(c.window, "secondary-v");
    cx.run_until_parked();
    assert_eq!(
        data.read_with(cx, |d, cx| d.filter_text_for_test(cx)),
        "id = 1 and id > 0"
    );
}

fn op_log(cx: &mut TestAppContext) -> Entity<crate::op_log::OpLogView> {
    cx.update(|cx| crate::op_log::OpLogView::global(cx))
        .expect("the operation log is installed")
}

/// The newest entry named `name` once one has steps of `kind`, with the status bar text.
fn wait_for_action(
    cx: &mut TestAppContext,
    name: &str,
    kind: saveslot_core::timing::OpKind,
) -> (crate::op_log::TestEntry, Option<String>) {
    let log = op_log(cx);
    let find = |l: &crate::op_log::OpLogView| {
        l.entries_for_test()
            .into_iter()
            .find(|e| e.action.as_deref() == Some(name) && e.steps.iter().any(|s| s.0 == kind))
    };
    wait_for(cx, &format!("the action {name:?} is logged"), |cx| {
        log.read_with(cx, |l, _| find(l).is_some())
    });
    log.read_with(cx, |l, _| {
        (find(l).expect("found just now"), l.status_text_for_test())
    })
}

#[gpui_kit::test]
fn opening_a_table_is_one_action_with_its_steps(cx: &mut TestAppContext) {
    use saveslot_core::timing::OpKind;
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let _ = open_table(cx, &c, "big");
        let (open, _) = wait_for_action(cx, "Open public.big", OpKind::PageFetch);
        let kinds: Vec<_> = open.steps.iter().map(|s| s.0).collect();
        assert_eq!(kinds.first(), Some(&OpKind::Connect), "{open:?}");
        assert!(kinds.contains(&OpKind::SchemaLoad), "{open:?}");
        assert!(
            open.steps
                .iter()
                .any(|s| s.0 == OpKind::PageFetch && s.1.as_deref() == Some("public.big")),
            "{open:?}"
        );
        assert!(open.ok, "{open:?}");
    }
}

#[gpui_kit::test]
fn opening_a_table_names_its_steps(cx: &mut TestAppContext) {
    use saveslot_core::timing::OpKind;
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let _ = open_table(cx, &c, "big");
        let _ = wait_for_action(cx, "Open public.big", OpKind::PageFetch);
        // The structure view's DDL read can land after the first page.
        let log = cx
            .update(|cx| crate::op_log::OpLogView::global(cx))
            .expect("the operation log is installed");
        let open = |cx: &mut TestAppContext| {
            log.read_with(cx, |l, _| {
                l.entries_for_test()
                    .into_iter()
                    .find(|e| e.action.as_deref() == Some("Open public.big"))
                    .expect("the open action is logged")
            })
        };
        wait_for(cx, "the DDL read is logged", |cx| {
            open(cx)
                .steps
                .iter()
                .any(|s| s.2.as_deref() == Some("Read DDL"))
        });
        let open = open(cx);
        let names: Vec<&str> = open.steps.iter().filter_map(|s| s.2.as_deref()).collect();
        for want in [
            "Read columns",
            "Check editable",
            "Estimate rows",
            "Describe table",
            "Read DDL",
        ] {
            assert!(names.contains(&want), "{var}: no {want:?} in {names:?}");
        }
        assert!(
            names.iter().any(|n| n.starts_with("Rows 1–")),
            "{var}: no first page in {names:?}"
        );
    }
}

#[gpui_kit::test]
fn scrolling_is_an_action_of_its_own(cx: &mut TestAppContext) {
    use saveslot_core::timing::OpKind;
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (_data, table) = open_table(cx, &c, "big");
    let _ = wait_for_action(cx, "Open public.big", OpKind::PageFetch);
    // Let the open's prefetches settle, so the scroll starts an action of its own.
    wait_for(cx, "the open's pages are in", |cx| {
        table.read_with(cx, |t, _| !t.delegate().is_loading())
    });
    std::thread::sleep(std::time::Duration::from_millis(600));
    scroll_to(cx, &c, &table, 500_000);
    wait_for(cx, "prefetch around the jump", |cx| {
        frame(cx, &c);
        val(cx, &table, 499_600, 0).is_some() && val(cx, &table, 500_600, 0).is_some()
    });
    let (scroll, text) = wait_for_action(cx, "Scroll public.big", OpKind::PageFetch);
    assert!(scroll.steps.len() >= 2, "{scroll:?}");
    assert!(
        text.as_deref()
            .is_some_and(|t| t.starts_with("Scroll public.big · ")),
        "{text:?} {:#?}",
        op_log(cx).read_with(cx, |l, _| l.entries_for_test())
    );
}

#[gpui_kit::test]
fn sorting_is_an_action_of_its_own(cx: &mut TestAppContext) {
    use saveslot_core::timing::OpKind;
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let (_data, table) = open_table(cx, &c, "big");
    let _ = wait_for_action(cx, "Open public.big", OpKind::PageFetch);
    table.update(cx, |t, cx| {
        t.delegate_mut()
            .reload(None, vec![("id".into(), saveslot_core::Dir::Desc)], cx)
    });
    let (sort, text) = wait_for_action(cx, "Sort public.big", OpKind::PageFetch);
    assert!(sort.ok, "{sort:?}");
    assert!(
        text.as_deref()
            .is_some_and(|t| t.starts_with("Sort public.big · ")),
        "{text:?}"
    );
}

#[gpui_kit::test]
fn clearing_the_operation_log_empties_it(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let _ = open_table(cx, &c, "big");
    let log = op_log(cx);
    wait_for(cx, "something is logged", |cx| {
        log.read_with(cx, |l, _| !l.entries_for_test().is_empty())
    });
    log.update(cx, |l, cx| l.clear(cx));
    assert!(log.read_with(cx, |l, _| l.entries_for_test().is_empty()));
    assert!(log.read_with(cx, |l, _| l.status_text_for_test()).is_none());
}

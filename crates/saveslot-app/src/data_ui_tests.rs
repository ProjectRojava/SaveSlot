//! Phase 3 UI tests: the data grid on GPUI's test harness against real PG / CRDB servers.

use std::time::Duration;

use gpui_kit::component::table::{TableDelegate as _, TableEvent, TableState};
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::{
    ConnectionProfile, CoreError, Dir, RelationKind, RelationRef, Secret, TlsMode,
};
use saveslot_pg::SessionHandle;

use crate::data_tab::{CopyFormat, DataTab};
use crate::grid::PagedTableDelegate;
use crate::state::AppState;
use crate::tabs::SubView;
use crate::ui_tests::{Connected, connect_workspace, wait_for};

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
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    let target = RelationRef {
        database: db,
        schema: "public".into(),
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
        data.read_with(cx, |d, _| d.is_ready())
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

fn frame(cx: &mut TestAppContext, c: &Connected) {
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

pub(crate) fn run_sql(cx: &mut TestAppContext, var: &str, sql: &'static str) {
    let (p, pw) = crate::ui_tests::profile_from(var).unwrap();
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let rt2 = rt.clone();
    rt.spawn(async move {
        let s = SessionHandle::connect(&rt2, &p, pw).await.unwrap();
        s.query(sql, 1).await.unwrap();
        let _ = tx.send(());
    });
    wait_for(cx, sql, |_| rx.try_recv().is_ok());
}

#[gpui_kit::test]
fn opening_a_big_table_shows_the_first_page_and_an_estimate(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_workspace(cx, var) else {
            continue;
        };
        let (_data, table) = open_table(cx, &c, "big");
        assert_eq!(val(cx, &table, 0, 0), Some(Some("1".into())));
        assert_eq!(val(cx, &table, 499, 0), Some(Some("500".into())));
        // Row 500 is on the (prefetched) second page; deeper rows are not loaded yet.
        assert!(val(cx, &table, 900_000, 0).is_none());
        let st = table.read_with(cx, |t, _| t.delegate().status());
        assert!(
            st.rows_label.starts_with('≈') || st.rows_label.ends_with("rows"),
            "{}",
            st.rows_label
        );
        assert!(st.elapsed.is_some());
        // NULL vs empty string stay distinct in the raw/display data.
        let d = table.read_with(cx, |t, _| t.delegate().raw_value(9, 1));
        assert_eq!(d, Some(None), "row 10 has a NULL email");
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
        let Some(c) = connect_workspace(cx, var) else {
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
        let Some(c) = connect_workspace(cx, var) else {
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
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
            t.delegate().status().rows_label.starts_with("4 rows")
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
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
        table.read_with(cx, |t, _| t.delegate().status().rows_label),
        "100,000 rows"
    );
}

#[gpui_kit::test]
fn copying_a_range_produces_spreadsheet_safe_tsv(cx: &mut TestAppContext) {
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
        .read_with(cx, |d, cx| d.copy_text(CopyFormat::Tsv, cx))
        .unwrap();
    assert_eq!(
        tsv,
        "1\t\"a\tb\"\t\"line1\nline2\"\t\"q\"\"x\"\n2\t\t\tplain\n3\tx\ty\tz"
    );
    let with_h = data
        .read_with(cx, |d, cx| d.copy_text(CopyFormat::TsvWithHeaders, cx))
        .unwrap();
    assert!(with_h.starts_with("id\tt\tn\tq\n1\t"));
    // The action writes to the clipboard.
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.copy(CopyFormat::Csv, w, cx))
    })
    .unwrap();
    let clip = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert!(clip.starts_with("id,t,n,q\r\n1,"));
    // JSON keeps types and null.
    let json = data
        .read_with(cx, |d, cx| d.copy_text(CopyFormat::Json, cx))
        .unwrap();
    assert!(json.contains("\"id\": 1") && json.contains("\"n\": null"));
    // SQL IN needs one column.
    assert!(
        data.read_with(cx, |d, cx| d.copy_text(CopyFormat::SqlIn, cx))
            .is_err()
    );
    table.update(cx, |t, cx| {
        t.delegate_mut().select_cell(0, 0, false);
        t.delegate_mut().select_cell(2, 0, true);
        cx.notify();
    });
    assert_eq!(
        data.read_with(cx, |d, cx| d.copy_text(CopyFormat::SqlIn, cx))
            .unwrap(),
        "(1, 2, 3)"
    );
    run_sql(cx, "SAVESLOT_TEST_PG_URL", "drop table public.phase3_copy");
}

#[gpui_kit::test]
fn cockroach_hides_rowid_until_asked(cx: &mut TestAppContext) {
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_CRDB_URL") else {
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
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
    cx.simulate_keystrokes(c.window, "down enter");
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
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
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
        let Some(c) = connect_workspace(cx, var) else {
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

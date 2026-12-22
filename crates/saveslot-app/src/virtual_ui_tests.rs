//! Virtual keys and columns (Phase 14p): on tables with no real foreign key, a virtual one makes
//! navigation and join completion work.

use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::extract::CopyAs;
use saveslot_core::{CellInput, Dir, ValueOp};
use saveslot_model::{ObjectId, ObjectKind};

use crate::data_ui_tests::{open_table, run_sql, val};
use crate::main_window::TabView;
use crate::sidebar::{ObjectRef, SidebarEvent};
use crate::ui_tests::{connect_main_window, wait_for};

#[gpui_kit::test]
fn a_virtual_key_is_navigated_and_completed(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            eprintln!("SKIP: {var} not set");
            continue;
        };
        for sql in [
            "DROP TABLE IF EXISTS phase14_vk_orders",
            "DROP TABLE IF EXISTS phase14_vk_customers",
            "CREATE TABLE phase14_vk_customers (id INT PRIMARY KEY, name TEXT)",
            "CREATE TABLE phase14_vk_orders (id INT PRIMARY KEY, customer INT, total INT)",
            "INSERT INTO phase14_vk_customers VALUES (1, 'Ada'), (2, 'Grace')",
            "INSERT INTO phase14_vk_orders VALUES (10, 2, 5), (11, 1, 7)",
        ] {
            run_sql(cx, var, sql);
        }
        let database = c.conns.read_with(cx, |p, _| p.primary_database());
        c.conns.update(cx, |p, cx| {
            p.ddl_executed(&database, Some(&["public".to_owned()]), cx)
        });
        wait_for(cx, "the new tables in the model", |cx| {
            c.conns.read_with(cx, |p, _| {
                p.models
                    .get(&database)
                    .and_then(|m| m.model.as_deref())
                    .and_then(|m| m.schema("public"))
                    .is_some_and(|s| s.objects.iter().any(|o| o.meta.name == "phase14_vk_orders"))
            })
        });
        let (orders, orders_grid) = open_table(cx, &c, "phase14_vk_orders");
        let target = ObjectRef {
            database: database.clone(),
            schema: "public".into(),
            name: "phase14_vk_orders".into(),
            kind: ObjectKind::Table,
            id: ObjectId::path(["public", "phase14_vk_orders"]),
        };
        c.sidebar
            .update(cx, |_, cx| cx.emit(SidebarEvent::VirtualKeys(target)));
        cx.run_until_parked();
        let dialog = c.ws.read_with(cx, |w, _| w.virtual_dialog_for_test());
        let refused = cx
            .update_window(c.window, |_, w, cx| {
                dialog.update(cx, |d, cx| {
                    d.add_key_for_test("nope", "phase14_vk_customers", "id", w, cx)
                })
            })
            .expect("a window");
        assert!(refused.is_some_and(|e| e.contains("no column nope")));
        let refused = cx
            .update_window(c.window, |_, w, cx| {
                dialog.update(cx, |d, cx| {
                    d.add_column_for_test("bad", "1; DROP TABLE x", w, cx)
                })
            })
            .expect("a window");
        assert!(refused.is_some(), "{var}");
        cx.update_window(c.window, |_, w, cx| {
            dialog.update(cx, |d, cx| {
                assert_eq!(
                    d.add_key_for_test("customer", "phase14_vk_customers", "id", w, cx),
                    None
                );
                assert_eq!(d.add_column_for_test("twice", "total * 2", w, cx), None);
            })
        })
        .expect("a window");
        cx.run_until_parked();

        // The open table shows the virtual column after its own, without being opened again.
        wait_for(cx, "the virtual column in the grid", |cx| {
            val(cx, &orders_grid, 0, 3) == Some(Some("10".into()))
        });
        assert_eq!(
            orders_grid.read_with(cx, |t, _| t.delegate().column_name(3).map(str::to_owned)),
            Some("twice".into())
        );
        // It cannot be written, sorted into SQL, exported or named in SQL about the table.
        orders_grid.update(cx, |t, _| {
            let d = t.delegate_mut();
            let refused = d.set_input(0, 3, CellInput::Value("1".into()));
            assert!(refused.is_err_and(|e| e.contains("virtual")), "{var}");
            assert_eq!(d.export_columns(), ["id", "customer", "total"], "{var}");
            assert!(!d.insertable_columns().contains(&"twice".to_owned()));
            d.select_cell(0, 3, false);
            assert!(d.value_filter_from_selection(ValueOp::Eq).is_none());
            d.select_cell(0, 0, false);
            d.select_cell(0, 3, true);
        });
        // Nothing can ask the server to sort by it.
        orders_grid.update(cx, |t, tcx| {
            t.delegate_mut()
                .reload(None, vec![("twice".into(), Dir::Asc)], tcx);
        });
        wait_for(cx, "reloaded unsorted", |cx| {
            val(cx, &orders_grid, 0, 3) == Some(Some("10".into()))
        });
        assert!(orders_grid.read_with(cx, |t, _| t.delegate().order.is_empty()));
        let copy =
            |cx: &mut TestAppContext, format| orders.read_with(cx, |d, cx| d.copy_text(format, cx));
        let insert = copy(cx, CopyAs::SqlInsert).expect("copied");
        assert!(
            insert.contains("total") && !insert.contains("twice"),
            "{insert}"
        );
        let csv = copy(cx, CopyAs::Csv).expect("copied");
        assert!(csv.contains("10,2,5,10"), "{csv}");

        // Deleting and changing rows sends nothing about the virtual column.
        orders_grid.update(cx, |t, _| {
            let d = t.delegate_mut();
            d.set_input(0, 2, CellInput::Value("6".into()))
                .expect("set");
            d.delete_row(1).expect("deleted");
        });
        let plan = orders.read_with(cx, |d, cx| d.plan(cx)).expect("planned");
        cx.update_window(c.window, |_, w, cx| {
            orders.update(cx, |d, cx| d.apply(plan, w, cx))
        })
        .expect("a window");
        wait_for(cx, "applied", |cx| {
            !orders.read_with(cx, |d, _| d.applying())
        });
        assert_eq!(
            orders_grid.read_with(cx, |t, _| t.delegate().pending_count()),
            0,
            "{var}"
        );
        wait_for(cx, "the new value", |cx| {
            val(cx, &orders_grid, 0, 3) == Some(Some("12".into()))
        });

        cx.update_window(c.window, |_, w, cx| {
            c.ws.update(cx, |ws, cx| ws.new_query_tab(database.clone(), None, w, cx))
        })
        .expect("a window");
        let query =
            c.ws.read_with(cx, |w, _| match w.tabs.last().map(|t| &t.view) {
                Some(TabView::Query(q)) => q.clone(),
                _ => panic!("no query tab"),
            });

        // Completion joins along the virtual key.
        let text = "SELECT * FROM phase14_vk_orders o JOIN ";
        query.update(cx, |q, cx| q.analyse_for_test(cx));
        wait_for(cx, "a join over the virtual key", |cx| {
            // Past the debounce, so that the analysis runs.
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
            query.read_with(cx, |q, _| {
                q.completions_for_test(text, text.len())
                    .iter()
                    .any(|l| l.contains("phase14_vk_customers") && l.contains("= o.customer"))
            })
        });

        // Order 10 (row 0) → customer 2, along the virtual key.
        orders_grid.update(cx, |t, _| t.delegate_mut().select_cell(0, 1, false));
        cx.update_window(c.window, |_, w, cx| {
            orders.update(cx, |d, cx| d.go_to_referenced_row_for_test(w, cx))
        })
        .expect("a window");
        let (_, customers_grid) = crate::data_ui_tests::active_data(cx, &c);
        wait_for(cx, "customer 2 only", |cx| {
            val(cx, &customers_grid, 0, 1) == Some(Some("Grace".into()))
                && val(cx, &customers_grid, 1, 0).is_none()
        });

        // A rejected expression shows the server's error; removing it brings the rows back.
        let declare = |cx: &mut TestAppContext, expression: &str| {
            c.conns.update(cx, |p, cx| {
                let mut declared = saveslot_core::VirtualSchema::clone(&p.virtual_schema);
                for column in &mut declared.columns {
                    column.expression = expression.into();
                }
                p.set_virtual_schema(declared, cx).expect("saved");
            });
        };
        declare(cx, "no_such_column + 1");
        wait_for(cx, "the server's error", |cx| {
            orders_grid.read_with(cx, |t, _| t.delegate().error.is_some())
        });
        declare(cx, "total * 2");
        wait_for(cx, "the rows again", |cx| {
            orders_grid.read_with(cx, |t, _| t.delegate().error.is_none())
                && val(cx, &orders_grid, 0, 3) == Some(Some("12".into()))
        });

        // While a change is pending the columns stay as they are.
        orders_grid.update(cx, |t, _| {
            t.delegate_mut()
                .set_input(0, 2, CellInput::Value("9".into()))
                .expect("set");
        });
        c.conns.update(cx, |p, cx| {
            let mut declared = saveslot_core::VirtualSchema::clone(&p.virtual_schema);
            declared.foreign_keys.clear();
            declared.columns.clear();
            p.set_virtual_schema(declared, cx).expect("saved");
        });
        assert_eq!(
            orders_grid.read_with(cx, |t, _| t.delegate().shown_len()),
            4,
            "{var}"
        );
        orders_grid.update(cx, |t, cx| {
            t.delegate_mut().discard_changes();
            cx.notify();
        });
        wait_for(cx, "the column gone", |cx| {
            orders_grid.read_with(cx, |t, _| t.delegate().shown_len() == 3)
                && val(cx, &orders_grid, 0, 2) == Some(Some("6".into()))
        });

        for sql in [
            "DROP TABLE phase14_vk_orders",
            "DROP TABLE phase14_vk_customers",
        ] {
            run_sql(cx, var, sql);
        }
    }
}

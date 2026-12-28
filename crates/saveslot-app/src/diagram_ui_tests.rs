//! ER diagrams (Phase 14r): opening from a table and a schema, dragging and reopening, virtual
//! edges and export, on every engine.

use gpui_kit::{Entity, TestAppContext};
use saveslot_core::{
    ConnectionProfile, SqliteOpenMode, SqliteSettings, VirtualForeignKey, VirtualSchema,
};

use crate::diagram_tab::{DiagramTab, Format};
use crate::main_window::TabView;
use crate::sidebar::SidebarEvent;
use crate::table_dialog_ui_tests::run_sql;
use crate::ui_tests::{Connected, connect_main_window, connect_profile, wait_for};

pub(crate) fn open(
    cx: &mut TestAppContext,
    c: &Connected,
    schema: &str,
    table: Option<&str>,
) -> Entity<DiagramTab> {
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    let event = SidebarEvent::ShowDiagram {
        database,
        schema: schema.into(),
        table: table.map(str::to_owned),
    };
    c.sidebar.update(cx, |_, cx| cx.emit(event));
    cx.run_until_parked();
    let view =
        c.ws.read_with(cx, |w, _| match w.tabs.last().map(|t| &t.view) {
            Some(TabView::Diagram(v)) => v.clone(),
            _ => panic!("no diagram tab"),
        });
    settle(cx, &view);
    view
}

fn settle(cx: &mut TestAppContext, view: &Entity<DiagramTab>) {
    cx.run_until_parked();
    wait_for(cx, "the diagram", |cx| view.read_with(cx, |v, _| v.ready()));
}

fn check(cx: &mut TestAppContext, c: &Connected, schema: &str, name: &str) {
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let q = |t: &str| format!("{schema}.phase14_dg_{t}");
    for sql in [
        format!("DROP TABLE IF EXISTS {}", q("lines")),
        format!("DROP TABLE IF EXISTS {}", q("orders")),
        format!("DROP TABLE IF EXISTS {}", q("customers")),
        format!("DROP TABLE IF EXISTS {}", q("notes")),
        format!("CREATE TABLE {} (id INT PRIMARY KEY)", q("customers")),
        format!(
            "CREATE TABLE {} (id INT PRIMARY KEY, customer INT REFERENCES {} (id))",
            q("orders"),
            // SQLite takes no schema in a reference.
            if schema == "main" {
                "phase14_dg_customers".to_owned()
            } else {
                q("customers")
            }
        ),
        format!(
            "CREATE TABLE {} (id INT PRIMARY KEY, about INT)",
            q("notes")
        ),
    ] {
        assert!(run_sql(cx, &session, &sql), "{name}: {sql}");
    }

    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    let key = VirtualForeignKey {
        database,
        schema: schema.into(),
        table: "phase14_dg_notes".into(),
        columns: vec!["about".into()],
        ref_schema: schema.into(),
        ref_table: "phase14_dg_customers".into(),
        ref_columns: vec!["id".into()],
    };

    // From a table: it and what is one reference away.
    let from_table = open(cx, c, schema, Some("phase14_dg_orders"));
    from_table.read_with(cx, |v, _| {
        assert_eq!(
            v.table_names(),
            ["phase14_dg_customers", "phase14_dg_orders"],
            "{name}"
        );
        assert_eq!((v.edges(), v.virtual_edges()), (1, 0), "{name}");
    });

    assert!(
        from_table.read_with(cx, |v, _| v.painted()),
        "{name}: drawn"
    );

    // A virtual key declared while it is open appears, marked as virtual.
    c.conns.update(cx, |p, cx| {
        let declared = VirtualSchema {
            foreign_keys: vec![key.clone()],
            columns: vec![],
        };
        p.set_virtual_schema(declared, cx).expect("saved");
    });
    settle(cx, &from_table);
    from_table.update(cx, |v, cx| v.set_depth_for_test(2, cx));
    settle(cx, &from_table);
    from_table.read_with(cx, |v, _| {
        assert_eq!(v.table_names().len(), 3, "{name}");
        assert_eq!((v.edges(), v.virtual_edges()), (2, 1), "{name}");
    });

    // From the schema: every table of it.
    let whole = open(cx, c, schema, None);
    whole.read_with(cx, |v, _| {
        let tables = v.table_names();
        for t in ["customers", "notes", "orders"] {
            assert!(
                tables.contains(&format!("phase14_dg_{t}")),
                "{name}: {tables:?}"
            );
        }
    });

    // A dragged table stays where it was put when the diagram is opened again.
    let was = from_table
        .read_with(cx, |v, _| v.position("phase14_dg_orders"))
        .expect("shown");
    from_table.update(cx, |v, cx| {
        v.drag_for_test("phase14_dg_orders", 250.0, 120.0, cx)
    });
    let moved = from_table
        .read_with(cx, |v, _| v.position("phase14_dg_orders"))
        .expect("shown");
    assert!(
        (moved.x - was.x - 250.0).abs() < 0.5 && (moved.y - was.y - 120.0).abs() < 0.5,
        "{name}: {was:?} to {moved:?}"
    );
    from_table.read_with(cx, |v, _| {
        assert_eq!(v.selected_name().as_deref(), Some("phase14_dg_orders"));
    });

    // Removing and adding tables is remembered too.
    from_table.update(cx, |v, cx| v.remove_for_test(cx));
    settle(cx, &from_table);
    let again = open(cx, c, schema, Some("phase14_dg_orders"));
    assert_eq!(
        again.read_with(cx, |v, _| v.table_names().len()),
        2,
        "{name}"
    );
    again.update(cx, |v, cx| v.add_for_test("no_such_table", cx));
    assert!(
        again
            .read_with(cx, |v, _| v.message())
            .is_some_and(|m| m.is_err_and(|e| e.contains("no table"))),
        "{name}"
    );
    again.update(cx, |v, cx| v.add_for_test("phase14_dg_orders", cx));
    settle(cx, &again);
    assert_eq!(
        again.read_with(cx, |v, _| v.position("phase14_dg_orders")),
        Some(moved),
        "{name}"
    );
    // Re-layout forgets the arrangement.
    again.update(cx, |v, cx| v.relayout_for_test(cx));
    settle(cx, &again);
    assert_ne!(
        again.read_with(cx, |v, _| v.position("phase14_dg_orders")),
        Some(moved),
        "{name}"
    );

    let dir = tempfile::tempdir().expect("tempdir");
    for (format, file, expected) in [
        (Format::Svg, "d.svg", "<svg"),
        (Format::Png, "d.png", "PNG"),
        (Format::Mermaid, "d.mmd", "erDiagram"),
        (Format::PlantUml, "d.puml", "@startuml"),
        (Format::Dbml, "d.dbml", "Table "),
    ] {
        let path = dir.path().join(file);
        again.update(cx, |v, cx| v.export_for_test(format, path.clone(), cx));
        wait_for(cx, "the export", |cx| {
            again
                .read_with(cx, |v, _| v.message())
                .is_some_and(|m| m.is_ok_and(|m| m.contains(file)))
        });
        let bytes = std::fs::read(&path).expect("written");
        assert!(
            String::from_utf8_lossy(&bytes).contains(expected),
            "{name}: {file}"
        );
    }

    c.conns.update(cx, |p, cx| {
        p.set_virtual_schema(VirtualSchema::default(), cx)
            .expect("saved");
    });
    for t in ["orders", "customers", "notes"] {
        let sql = format!("DROP TABLE {}", q(t));
        assert!(run_sql(cx, &session, &sql), "{name}: {sql}");
    }
}

#[gpui_kit::test]
fn a_diagram_is_opened_arranged_and_exported_on_both_servers(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            eprintln!("SKIP: {var} not set");
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        assert!(run_sql(
            cx,
            &session,
            "CREATE SCHEMA IF NOT EXISTS phase14_dg"
        ));
        check(cx, &c, "phase14_dg", var);
        assert!(run_sql(cx, &session, "DROP SCHEMA phase14_dg"), "{var}");
    }
}

#[gpui_kit::test]
fn a_diagram_is_opened_arranged_and_exported_on_sqlite(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let profile = ConnectionProfile::sqlite(
        "diagram",
        SqliteSettings {
            path: dir.path().join("diagram.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let c = connect_profile(cx, profile, None, |_| {});
    check(cx, &c, "main", "sqlite");
}
